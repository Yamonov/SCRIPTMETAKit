import Foundation
import ScriptMetaKitFFI

private nonisolated struct SmkStringStorageKey: Hashable {
    let address: UInt
    let length: Int
}

/// Lives only while one C result is decoded. Returned values own their storage;
/// C addresses are never cached across result lifetimes or language changes.
nonisolated final class SmkResultDecoder {
    private var customFieldMaps: [Range<Int>: [String: [String]]] = [:]

    func customFields(in range: Range<Int>, from values: [(String, String)]) -> [String: [String]] {
        guard !range.isEmpty else { return [:] }
        if let value = customFieldMaps[range] { return value }
        var fields: [String: [String]] = [:]
        for (key, value) in values[range] {
            fields[key, default: []].append(value)
        }
        customFieldMaps[range] = fields
        return fields
    }
    private var strings: [SmkStringStorageKey: String] = [:]
    private var tagArrays: [Range<Int>: [String]] = [:]
    private var diagnosticArrays: [Range<Int>: [MetadataDiagnostic]] = [:]

    func string(_ slice: SmkUtf8Slice) -> String {
        guard let pointer = slice.ptr, slice.len > 0 else { return "" }
        let key = SmkStringStorageKey(address: UInt(bitPattern: pointer), length: slice.len)
        if let value = strings[key] { return value }
        let value = String(decoding: UnsafeBufferPointer(start: pointer, count: slice.len), as: UTF8.self)
        strings[key] = value
        return value
    }

    func optionalString(_ slice: SmkUtf8Slice) -> String? {
        let value = string(slice)
        return value.isEmpty ? nil : value
    }

    func tags(in range: Range<Int>, from values: [String]) -> [String] {
        guard !range.isEmpty else { return [] }
        if let value = tagArrays[range] { return value }
        let value = Array(values[range])
        tagArrays[range] = value
        return value
    }

    func diagnostics(in range: Range<Int>, from values: [MetadataDiagnostic]) -> [MetadataDiagnostic] {
        guard !range.isEmpty else { return [] }
        if let value = diagnosticArrays[range] { return value }
        let value = Array(values[range])
        diagnosticArrays[range] = value
        return value
    }
}

nonisolated func makeResult(from result: OpaquePointer) throws -> ScriptMetaScanResult {
    let decoder = SmkResultDecoder()
    var customSlice = SmkCustomMetadataValueSlice()
    try check(smk_scan_result_custom_metadata_values(result, &customSlice))
    let customMetadataValues = buffer(ptr: customSlice.ptr, len: customSlice.len).map { (decoder.string($0.key), decoder.string($0.value)) }
    var languageSlice = SmkUtf8SliceSlice()
    try check(smk_scan_result_preferred_languages(result, &languageSlice))
    let preferredLanguages = buffer(ptr: languageSlice.ptr, len: languageSlice.len).map(decoder.string)
    var tagSlice = SmkUtf8SliceSlice()
    try check(smk_scan_result_metadata_tags(result, &tagSlice))
    let metadataTags = buffer(ptr: tagSlice.ptr, len: tagSlice.len).map(decoder.string)
    var diagnosticSlice = SmkMetadataDiagnosticSlice()
    try check(smk_scan_result_metadata_diagnostics(result, &diagnosticSlice))
    let metadataDiagnostics = buffer(ptr: diagnosticSlice.ptr, len: diagnosticSlice.len).map { metadataDiagnostic(from: $0, decoder: decoder) }
    let itemPresentations = try metadataPresentations(from: result, collection: 0, tags: metadataTags, diagnostics: metadataDiagnostics, customValues: customMetadataValues, decoder: decoder)
    let fileItemPresentations = try metadataPresentations(from: result, collection: 1, tags: metadataTags, diagnostics: metadataDiagnostics, customValues: customMetadataValues, decoder: decoder)
    let fileEntryPresentations = try metadataPresentations(from: result, collection: 2, tags: metadataTags, diagnostics: metadataDiagnostics, customValues: customMetadataValues, decoder: decoder)
    let candidatePresentations = try metadataPresentations(from: result, collection: 3, tags: metadataTags, diagnostics: metadataDiagnostics, customValues: customMetadataValues, decoder: decoder)
    var rootSlice = SmkRootSnapshotSlice()
    try check(smk_scan_result_roots(result, &rootSlice))
    var rootRevisionSlice = SmkRootSnapshotRevisionSlice()
    try check(smk_scan_result_root_revisions(result, &rootRevisionSlice))
    let rootRevisions = buffer(from: rootRevisionSlice)
    try validateSnapshotSidecarIndices(
        expectedCount: rootSlice.len,
        indices: rootRevisions.map(\.root_index),
        label: "root revision"
    )
    let roots = buffer(from: rootSlice).enumerated().map { index, root -> RootSnapshot in
        let code = decoder.string(root.error_code)
        let message = decoder.string(root.error_message)
        let error = code.isEmpty && message.isEmpty ? nil : RootError(code: code, message: message)
        var snapshot = RootSnapshot(
            rootID: decoder.string(root.root_id),
            path: decoder.string(root.path),
            status: decoder.string(root.status),
            isDirty: root.is_dirty != 0,
            lastLoadedAt: root.has_last_loaded_at != 0 ? root.last_loaded_at : nil,
            lastEventAt: root.has_last_event_at != 0 ? root.last_event_at : nil,
            itemCount: root.item_count,
            error: error
        )
        snapshot.stateRevision = ScriptMetaKitRevision(
            workspaceEpoch: decoder.string(rootRevisions[index].workspace_epoch),
            sequence: rootRevisions[index].sequence
        )
        return snapshot
    }

    var fileEntrySlice = SmkFileEntrySlice()
    try check(smk_scan_result_file_entries(result, &fileEntrySlice))
    let ffiFileEntries = buffer(from: fileEntrySlice)
    guard fileEntryPresentations.count == ffiFileEntries.count else {
        throw ScriptMetaKitError.operationFailed(4, "file-entry metadata count mismatch")
    }

    var directoryStateSlice = SmkDirectoryStateEntrySlice()
    try check(smk_scan_result_directory_states(result, &directoryStateSlice))
    let ffiDirectoryStates = buffer(from: directoryStateSlice)

    var directoryStateRangeSlice = SmkFileListDirectoryStateRangeSlice()
    try check(smk_scan_result_file_list_directory_state_ranges(result, &directoryStateRangeSlice))
    let ffiDirectoryStateRanges = buffer(from: directoryStateRangeSlice)

    var fileListSlice = SmkFileListSnapshotSlice()
    try check(smk_scan_result_file_lists(result, &fileListSlice))
    var fileListDetailsSlice = SmkFileListSnapshotDetailsSlice()
    try check(smk_scan_result_file_list_details(result, &fileListDetailsSlice))
    let fileListDetails = buffer(from: fileListDetailsSlice)
    try validateSnapshotSidecarIndices(
        expectedCount: fileListSlice.len,
        indices: fileListDetails.map(\.file_list_index),
        label: "file-list details"
    )
    let fileListSnapshots = buffer(from: fileListSlice).enumerated().map { index, snapshot -> FileListSnapshot in
        let root = roots.indices.contains(snapshot.root_index)
            ? roots[snapshot.root_index]
            : RootSnapshot(
                rootID: "",
                path: "",
                status: "missing",
                isDirty: false,
                lastLoadedAt: nil,
                lastEventAt: nil,
                itemCount: 0,
                error: RootError(code: "invalid_root_index", message: "invalid root index returned by SCRIPTMETAKit")
            )
        let directoryStateRange = ffiDirectoryStateRanges.indices.contains(index)
            ? ffiDirectoryStateRanges[index]
            : SmkFileListDirectoryStateRange(first_directory_state_index: 0, directory_state_count: 0)
        let details = fileListDetails[index]
        var fileList = FileListSnapshot(
            root: root,
            children: details.has_children != 0 ? fileEntries(
                from: ffiFileEntries,
                firstIndex: snapshot.first_child_index,
                count: snapshot.child_count,
                presentations: fileEntryPresentations,
                decoder: decoder
            ) : nil,
            directoryStates: directoryStates(
                from: ffiDirectoryStates,
                firstIndex: directoryStateRange.first_directory_state_index,
                count: directoryStateRange.directory_state_count
            ),
            truncated: snapshot.truncated != 0
        )
        fileList.contentRevision = ScriptMetaKitRevision(
            workspaceEpoch: decoder.string(details.workspace_epoch),
            sequence: details.content_sequence
        )
        return fileList
    }

    var itemSlice = SmkScriptItemSlice()
    try check(smk_scan_result_items(result, &itemSlice))
    guard itemPresentations.count == itemSlice.len else {
        throw ScriptMetaKitError.operationFailed(4, "item metadata count mismatch")
    }
    let allItems = scriptItems(from: buffer(from: itemSlice), presentations: itemPresentations, decoder: decoder)

    var fileItemSlice = SmkScriptItemSlice()
    try check(smk_scan_result_file_items(result, &fileItemSlice))
    guard fileItemPresentations.count == fileItemSlice.len else {
        throw ScriptMetaKitError.operationFailed(4, "file-item metadata count mismatch")
    }
    let fileItems = scriptItems(from: buffer(from: fileItemSlice), presentations: fileItemPresentations, decoder: decoder)

    let updateCheckResult = try updateResult(from: result)
    let changeSummary = try scanChangeSummary(from: result, decoder: decoder)
    let operationInfo = try operationInfo(from: result)
    let fileIssues = try fileIssues(from: result)
    let catalogInfo = try catalogInfo(from: result)
    let hasCatalog = catalogInfo.has_catalog != 0
    let catalog: ScriptMetaCatalogSnapshot?
    if hasCatalog {
        catalog = ScriptMetaCatalogSnapshot(
            sourceRevision: decoder.string(catalogInfo.source_revision),
            roots: roots,
            allItems: allItems,
            fileItems: fileItems,
            candidateCache: CandidateCache(
                schemaVersion: catalogInfo.candidate_cache_schema_version,
                builtAt: catalogInfo.candidate_cache_built_at,
                registeredRoots: try registeredRootSignatures(from: result),
                records: try candidateRecords(from: result, presentations: candidatePresentations, decoder: decoder)
            ),
            updateCheckResult: updateCheckResult
        )
    } else {
        catalog = nil
    }

    var watchDeliveryInfo = SmkWatchDeliveryInfo()
    try check(smk_scan_result_watch_delivery_info(result, &watchDeliveryInfo))
    return ScriptMetaScanResult(
        roots: roots,
        fileListSnapshots: fileListSnapshots,
        catalogSnapshot: catalog,
        operation: operationInfo,
        fileIssues: fileIssues,
        updateCheckResult: updateCheckResult,
        changeSummary: changeSummary,
        watchChangeBatch: try watchChangeBatch(from: result),
        watchDelivery: watchDeliveryInfo.is_watch_update != 0 ? ScriptMetaKitWatchDelivery(
            isReconciliation: watchDeliveryInfo.is_reconciliation != 0,
            coversAllWatchedRoots: watchDeliveryInfo.covers_all_watched_roots != 0,
            streamID: nil,
            sequence: nil
        ) : nil,
        preferredLanguages: preferredLanguages
    )
}

nonisolated func metadataDiagnostic(from value: SmkMetadataDiagnostic, decoder: SmkResultDecoder) -> MetadataDiagnostic {
    MetadataDiagnostic(code: decoder.string(value.code), field: decoder.string(value.field),
                       language: decoder.optionalString(value.language), line: value.has_line != 0 ? value.line : nil)
}

private nonisolated func metadataPresentations(from result: OpaquePointer, collection: UInt32,
                                             tags: [String], diagnostics: [MetadataDiagnostic], customValues: [(String, String)], decoder: SmkResultDecoder) throws -> [MetadataPresentation] {
    var values = SmkMetadataPresentationSlice()
    try check(smk_scan_result_metadata_presentations(result, collection, &values))
    var customSlice = SmkCustomMetadataRangeSlice()
    if !customValues.isEmpty {
        try check(smk_scan_result_custom_metadata_ranges(result, collection, &customSlice))
    }
    let customRanges = buffer(ptr: customSlice.ptr, len: customSlice.len)
    guard customRanges.isEmpty || customRanges.count == values.len else {
        throw ScriptMetaKitError.operationFailed(4, "invalid custom metadata range count")
    }
    return try buffer(ptr: values.ptr, len: values.len).enumerated().map { index, value in
        let custom = customRanges.isEmpty ? SmkCustomMetadataRange() : customRanges[index]
        guard let customRange = safeRange(start: custom.first_value_index, count: custom.value_count, upperBound: customValues.count) else {
            throw ScriptMetaKitError.operationFailed(4, "invalid custom metadata range")
        }
        guard let tagRange = safeRange(start: value.first_tag_index, count: value.tag_count, upperBound: tags.count),
              let diagnosticRange = safeRange(start: value.first_diagnostic_index, count: value.diagnostic_count, upperBound: diagnostics.count) else {
            throw ScriptMetaKitError.operationFailed(4, "invalid metadata presentation range")
        }
        return MetadataPresentation(defaultLanguage: decoder.optionalString(value.default_language),
                                    nameLanguage: decoder.optionalString(value.name_language),
                                    authorLanguage: decoder.optionalString(value.author_language),
                                    descriptionLanguage: decoder.optionalString(value.description_language),
                                    tags: decoder.tags(in: tagRange, from: tags),
                                    diagnostics: decoder.diagnostics(in: diagnosticRange, from: diagnostics),
                                    customFields: decoder.customFields(in: customRange, from: customValues))
    }
}

nonisolated func validateSnapshotSidecarIndices(
    expectedCount: Int,
    indices: [Int],
    label: String
) throws {
    guard indices.count == expectedCount,
          indices.enumerated().allSatisfy({ $0.offset == $0.element }) else {
        throw ScriptMetaKitError.operationFailed(
            smkStatusInvalidArgument,
            "invalid \(label) sidecar"
        )
    }
}

private nonisolated func catalogInfo(from result: OpaquePointer) throws -> SmkCatalogInfo {
    var info = SmkCatalogInfo()
    try check(smk_scan_result_catalog_info(result, &info))
    return info
}

private nonisolated func registeredRootSignatures(from result: OpaquePointer) throws -> [RegisteredRootSignature] {
    var rootSlice = SmkRegisteredRootSignatureSlice()
    try check(smk_scan_result_registered_root_signatures(result, &rootSlice))
    return buffer(from: rootSlice).map { signature in
        RegisteredRootSignature(
            rootID: string(signature.root_id),
            path: string(signature.path)
        )
    }
}

private nonisolated func candidateRecords(from result: OpaquePointer, presentations: [MetadataPresentation], decoder: SmkResultDecoder) throws -> [CandidateRecord] {
    var recordSlice = SmkCandidateRecordSlice()
    try check(smk_scan_result_candidate_records(result, &recordSlice))
    guard presentations.count == recordSlice.len else {
        throw ScriptMetaKitError.operationFailed(4, "candidate metadata count mismatch")
    }
    return buffer(from: recordSlice).enumerated().map { index, record in
        CandidateRecord(
            rootID: decoder.string(record.root_id),
            rootPath: decoder.string(record.root_path),
            filePath: decoder.string(record.file_path),
            identityPath: decoder.string(record.identity_path),
            pathKind: decoder.optionalString(record.path_kind),
            resolutionStatus: decoder.optionalString(record.resolution_status),
            resolutionMessage: decoder.optionalString(record.resolution_message),
            runtimeKind: decoder.optionalString(record.runtime_kind),
            shebang: decoder.optionalString(record.shebang),
            hasScriptMeta: record.has_scriptmeta != 0,
            hasScriptMetaEditPassword: record.has_scriptmeta_edit_password != 0,
            isFileLocked: record.is_file_locked != 0,
            isReadOnly: record.is_read_only != 0,
            canEditScriptMeta: record.can_edit_scriptmeta != 0,
            canAppendScriptMeta: record.can_append_scriptmeta != 0,
            scriptMetaEditState: decoder.optionalString(record.scriptmeta_edit_state),
            fileSize: record.has_file_size != 0 ? record.file_size : nil,
            contentModifiedAt: record.has_content_modified_at != 0 ? record.content_modified_at : nil,
            item: record.has_item != 0 ? scriptItem(from: record.item, presentation: presentations[index], decoder: decoder) : nil
        )
    }
}

private nonisolated func scriptItems(from ffiItems: UnsafeBufferPointer<SmkScriptItem>, presentations: [MetadataPresentation], decoder: SmkResultDecoder) -> [ScriptMetaItem] {
    ffiItems.enumerated().map { index, item in scriptItem(from: item, presentation: presentations[index], decoder: decoder) }
}

private nonisolated func scriptItem(from item: SmkScriptItem, presentation: MetadataPresentation, decoder: SmkResultDecoder) -> ScriptMetaItem {
    ScriptMetaItem(
        rootID: decoder.string(item.root_id),
        filePath: decoder.string(item.file_path),
        identityPath: decoder.string(item.identity_path),
        runtimeKind: decoder.optionalString(item.runtime_kind),
        shebang: decoder.optionalString(item.shebang),
        scriptID: decoder.string(item.script_id),
        version: decoder.optionalString(item.version),
        itemDescription: decoder.optionalString(item.description),
        targetApp: decoder.optionalString(item.target_app),
        minTargetVersion: decoder.optionalString(item.min_target_version),
        metaURL: decoder.optionalString(item.meta_url),
        name: decoder.optionalString(item.name),
        author: decoder.optionalString(item.author),
        releaseDate: decoder.optionalString(item.release_date),
        editPasswordSHA256: decoder.optionalString(item.edit_password_sha256),
        hasScriptMeta: item.has_scriptmeta != 0,
        hasScriptMetaEditPassword: item.has_scriptmeta_edit_password != 0,
        isFileLocked: item.is_file_locked != 0,
        isReadOnly: item.is_read_only != 0,
        canEditScriptMeta: item.can_edit_scriptmeta != 0,
        canAppendScriptMeta: item.can_append_scriptmeta != 0,
        scriptMetaEditState: decoder.string(item.scriptmeta_edit_state),
        presentation: presentation
    )
}

private nonisolated func scanChangeSummary(from result: OpaquePointer, decoder: SmkResultDecoder) throws -> ScanChangeSummary? {
    var changeInfo = SmkScanChangeInfo()
    try check(smk_scan_result_change_info(result, &changeInfo))
    guard changeInfo.has_change_summary != 0 else { return nil }

    var changeSlice = SmkFileEntryChangeSlice()
    try check(smk_scan_result_file_entry_changes(result, &changeSlice))
    let changes = buffer(from: changeSlice).map { change in
        FileEntryChange(
            rootID: decoder.string(change.root_id),
            kind: decoder.string(change.kind),
            displayPath: decoder.string(change.display_path),
            resolvedPath: decoder.string(change.resolved_path),
            pathKind: decoder.string(change.path_kind),
            resolutionStatus: decoder.string(change.resolution_status),
            resolutionMessage: decoder.optionalString(change.resolution_message),
            isDirectory: change.is_directory != 0,
            fileSize: change.has_file_size != 0 ? change.file_size : nil,
            contentModifiedAt: change.has_content_modified_at != 0 ? change.content_modified_at : nil,
            identity: change.has_identity != 0 ? fileIdentity(from: change.identity) : nil,
            runtimeKind: decoder.optionalString(change.runtime_kind),
            shebang: decoder.optionalString(change.shebang),
            hasScriptMeta: change.has_scriptmeta != 0,
            hasScriptMetaEditPassword: change.has_scriptmeta_edit_password != 0,
            isFileLocked: change.is_file_locked != 0,
            isReadOnly: change.is_read_only != 0,
            canEditScriptMeta: change.can_edit_scriptmeta != 0,
            canAppendScriptMeta: change.can_append_scriptmeta != 0,
            scriptMetaEditState: decoder.string(change.scriptmeta_edit_state)
        )
    }

    return ScanChangeSummary(
        addedCount: changeInfo.added_count,
        removedCount: changeInfo.removed_count,
        modifiedCount: changeInfo.modified_count,
        changes: changes
    )
}

nonisolated func updateResult(from result: OpaquePointer) throws -> UpdateCheckResult? {
    var updateInfo = SmkUpdateCheckInfo()
    try check(smk_scan_result_update_info(result, &updateInfo))
    guard updateInfo.has_update_check != 0 else { return nil }

    var statusSlice = SmkUpdateStatusEntrySlice()
    try check(smk_scan_result_update_statuses(result, &statusSlice))
    let statuses = Dictionary(uniqueKeysWithValues: buffer(from: statusSlice).map {
        (string($0.item_id), string($0.status))
    })

    var historySlice = SmkUtf8SliceSlice()
    try check(smk_scan_result_latest_url_history_urls(result, &historySlice))
    let historyURLs = buffer(from: historySlice).map(string)

    var resolutionSlice = SmkDistributionResolutionEntrySlice()
    try check(smk_scan_result_update_resolutions(result, &resolutionSlice))
    let resolutions = Dictionary(uniqueKeysWithValues: buffer(from: resolutionSlice).map { resolution in
        let historyRange = safeRange(
            start: resolution.first_latest_url_history_index,
            count: resolution.latest_url_history_count,
            upperBound: historyURLs.count
        )
        let latestURLHistory = historyRange.map { Array(historyURLs[$0]) } ?? []
        return (
            string(resolution.item_id),
            DistributionResolution(
                latestVersion: optionalString(resolution.latest_version),
                latestPageURL: optionalString(resolution.latest_page_url),
                finalPageURL: string(resolution.final_page_url),
                latestURLHistory: latestURLHistory,
                checkedAt: resolution.checked_at,
                isUnresolved: resolution.is_unresolved != 0,
                note: optionalString(resolution.note),
                redirectCount: resolution.has_redirect_count != 0 ? resolution.redirect_count : nil
            )
        )
    })

    var failureSlice = SmkUpdateFailureEntrySlice()
    try check(smk_scan_result_update_failures(result, &failureSlice))
    let failures = Dictionary(uniqueKeysWithValues: buffer(from: failureSlice).map { failure in
        (
            string(failure.item_id),
            UpdateFailure(
                code: string(failure.code),
                message: string(failure.message),
                itemID: string(failure.item_id),
                filePath: string(failure.file_path),
                scriptID: string(failure.script_id),
                currentVersion: optionalString(failure.current_version),
                metaURL: optionalString(failure.meta_url),
                sourceURL: optionalString(failure.source_url),
                checkedAt: failure.checked_at
            )
        )
    })

    var errorSlice = SmkUpdateErrorEntrySlice()
    try check(smk_scan_result_update_errors(result, &errorSlice))
    let errors = Dictionary(uniqueKeysWithValues: buffer(from: errorSlice).map {
        (string($0.item_id), string($0.message))
    })

    return UpdateCheckResult(
        checkedAt: updateInfo.checked_at,
        operation: try updateOperationInfo(from: result),
        resolutionsByItemID: resolutions,
        failuresByItemID: failures,
        errorsByItemID: errors,
        statusesByItemID: statuses
    )
}

private nonisolated func operationInfo(from result: OpaquePointer) throws -> OperationInfo? {
    var info = SmkOperationInfo()
    try check(smk_scan_result_operation_info(result, &info))
    return decodeOperation(info)
}

private nonisolated func updateOperationInfo(from result: OpaquePointer) throws -> OperationInfo? {
    var info = SmkOperationInfo()
    try check(smk_scan_result_update_operation_info(result, &info))
    return decodeOperation(info)
}

private nonisolated func decodeOperation(_ info: SmkOperationInfo) -> OperationInfo? {
    let status = string(info.status)
    guard !status.isEmpty else { return nil }
    return OperationInfo(
        status: status,
        totalUnits: info.total_units,
        completedUnits: info.completed_units,
        failedUnits: info.failed_units,
        cancelled: info.cancelled != 0,
        timedOut: info.timed_out != 0,
        reasonCode: optionalString(info.reason_code),
        message: optionalString(info.message)
    )
}

private nonisolated func fileIssues(from result: OpaquePointer) throws -> [FileIssue] {
    var issueSlice = SmkFileIssueSlice()
    try check(smk_scan_result_file_issues(result, &issueSlice))
    return buffer(from: issueSlice).map { issue in
        FileIssue(
            rootID: issue.has_root_id != 0 ? string(issue.root_id) : nil,
            path: string(issue.path),
            code: string(issue.code),
            message: string(issue.message),
            pathKind: optionalString(issue.path_kind),
            resolutionStatus: optionalString(issue.resolution_status),
            isDirectory: issue.is_directory != 0
        )
    }
}

private nonisolated func watchChangeBatch(from result: OpaquePointer) throws -> WatchChangeBatch? {
    var info = SmkWatchChangeInfo()
    try check(smk_scan_result_watch_change_info(result, &info))
    guard info.has_watch_change != 0 else { return nil }

    var eventSlice = SmkWatchPathEventSlice()
    try check(smk_scan_result_watch_events(result, &eventSlice))
    let events = buffer(from: eventSlice).map { event in
        WatchPathEvent(
            rootID: string(event.root_id),
            path: string(event.path),
            kind: string(event.kind),
            isDirectory: event.is_directory != 0,
            rescanDirectory: string(event.rescan_directory)
        )
    }

    var ignoredSlice = SmkIgnoredWatchPathSlice()
    try check(smk_scan_result_ignored_watch_paths(result, &ignoredSlice))
    let ignoredPaths = buffer(from: ignoredSlice).map { ignored in
        IgnoredWatchPath(
            rootID: ignored.has_root_id != 0 ? string(ignored.root_id) : nil,
            path: string(ignored.path),
            reason: string(ignored.reason)
        )
    }

    var renameSlice = SmkWatchRenameCandidateSlice()
    try check(smk_scan_result_watch_rename_candidates(result, &renameSlice))
    let renameCandidates = buffer(from: renameSlice).map { candidate in
        WatchRenameCandidate(
            rootID: string(candidate.root_id),
            oldPath: string(candidate.old_path),
            newPath: string(candidate.new_path),
            confidence: string(candidate.confidence)
        )
    }

    var targetSlice = SmkWatchRescanTargetSlice()
    try check(smk_scan_result_watch_rescan_targets(result, &targetSlice))
    let rescanTargets = buffer(from: targetSlice).map { target in
        WatchRescanTarget(
            rootID: string(target.root_id),
            path: string(target.path),
            reason: string(target.reason)
        )
    }

    return WatchChangeBatch(
        overflowed: info.overflowed != 0,
        events: events,
        ignoredPaths: ignoredPaths,
        renameCandidates: renameCandidates,
        rescanTargets: rescanTargets
    )
}

private nonisolated func fileIdentity(from identity: SmkFileIdentity) -> FileIdentity {
    FileIdentity(
        stableID: string(identity.stable_id),
        volumeID: optionalString(identity.volume_id),
        fileID: optionalString(identity.file_id),
        fileSize: identity.has_file_size != 0 ? identity.file_size : nil,
        contentModifiedAt: identity.has_content_modified_at != 0 ? identity.content_modified_at : nil
    )
}

private nonisolated func directoryStates(
    from ffiStates: UnsafeBufferPointer<SmkDirectoryStateEntry>,
    firstIndex: Int,
    count: Int
) -> [String: DirectoryState] {
    guard let range = safeRange(start: firstIndex, count: count, upperBound: ffiStates.count) else {
        return [:]
    }
    return Dictionary(uniqueKeysWithValues: range.map { index in
        let state = ffiStates[index]
        return (
            string(state.path),
            DirectoryState(
                modificationTimeMillis: state.has_modification_time_millis != 0
                    ? state.modification_time_millis
                    : nil,
                childCount: state.child_count,
                childFingerprint: state.child_fingerprint,
                identity: state.has_identity != 0 ? fileIdentity(from: state.identity) : nil
            )
        )
    })
}

private nonisolated func fileEntries(
    from ffiEntries: UnsafeBufferPointer<SmkFileEntry>,
    firstIndex: Int,
    count: Int,
    presentations: [MetadataPresentation],
    decoder: SmkResultDecoder
) -> [FileSystemEntry] {
    guard let range = safeRange(start: firstIndex, count: count, upperBound: ffiEntries.count) else {
        return []
    }
    return range.map { index in
        let entry = ffiEntries[index]
        return FileSystemEntry(
            displayPath: decoder.string(entry.display_path),
            resolvedPath: decoder.string(entry.resolved_path),
            pathKind: decoder.string(entry.path_kind),
            resolutionStatus: decoder.string(entry.resolution_status),
            resolutionMessage: decoder.optionalString(entry.resolution_message),
            isDirectory: entry.is_directory != 0,
            fileSize: entry.has_file_size != 0 ? entry.file_size : nil,
            contentModifiedAt: entry.has_content_modified_at != 0 ? entry.content_modified_at : nil,
            identity: entry.has_identity != 0 ? fileIdentity(from: entry.identity) : nil,
            runtimeKind: decoder.optionalString(entry.runtime_kind),
            shebang: decoder.optionalString(entry.shebang),
            hasScriptMeta: entry.has_scriptmeta != 0,
            hasScriptMetaEditPassword: entry.has_scriptmeta_edit_password != 0,
            isFileLocked: entry.is_file_locked != 0,
            isReadOnly: entry.is_read_only != 0,
            canEditScriptMeta: entry.can_edit_scriptmeta != 0,
            canAppendScriptMeta: entry.can_append_scriptmeta != 0,
            scriptMetaEditState: decoder.string(entry.scriptmeta_edit_state),
            scriptMetaItem: entry.has_scriptmeta_item != 0 ? scriptItem(from: entry.scriptmeta_item, presentation: presentations[index], decoder: decoder) : nil,
            children: fileEntries(
                from: ffiEntries,
                firstIndex: entry.first_child_index,
                count: entry.child_count,
                presentations: presentations,
                decoder: decoder
            )
        )
    }
}

nonisolated func safeRange(start: Int, count: Int, upperBound: Int) -> Range<Int>? {
    guard start >= 0, count >= 0, start <= upperBound else { return nil }
    let (end, overflowed) = start.addingReportingOverflow(count)
    guard !overflowed, end >= start, end <= upperBound else { return nil }
    return start..<end
}
