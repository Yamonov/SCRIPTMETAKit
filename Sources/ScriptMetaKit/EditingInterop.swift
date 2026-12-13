import Foundation
import ScriptMetaKitFFI

nonisolated func smkScriptMetadataDraft(
    from draft: ScriptMetadataDraft,
    arena: SmkInputStringArena
) -> SmkScriptMetadataDraft {
    SmkScriptMetadataDraft(
        script_id: arena.slice(draft.scriptID),
        version: arena.slice(draft.version),
        description: arena.slice(draft.itemDescription),
        target_app: arena.slice(draft.targetApp),
        min_target_version: arena.slice(draft.minTargetVersion),
        meta_url: arena.slice(draft.metaURL),
        name: arena.slice(draft.name),
        author: arena.slice(draft.author),
        release_date: arena.slice(draft.releaseDate),
        edit_password_sha256: arena.slice(draft.editPasswordSHA256)
    )
}

nonisolated func withMetadataEditExtensions<T>(
    _ value: MetadataEditExtensions?, arena: SmkInputStringArena,
    body: (UnsafePointer<SmkMetadataEditExtensions>?) -> T
) -> T {
    guard let value else { return body(nil) }
    let names = value.names.sorted { $0.key < $1.key }.map {
        SmkLocalizedText(language: arena.slice($0.key), value: arena.slice($0.value))
    }
    let authors = value.authors.sorted { $0.key < $1.key }.map {
        SmkLocalizedText(language: arena.slice($0.key), value: arena.slice($0.value))
    }
    let tags = value.tags.map { arena.slice($0) }
    return names.withUnsafeBufferPointer { nameBuffer in
        authors.withUnsafeBufferPointer { authorBuffer in
            tags.withUnsafeBufferPointer { tagBuffer in
                var input = SmkMetadataEditExtensions(
                    has_extensions: 1, default_language: arena.slice(value.defaultLanguage),
                    names: SmkLocalizedTextSlice(ptr: nameBuffer.baseAddress, len: nameBuffer.count),
                    authors: SmkLocalizedTextSlice(ptr: authorBuffer.baseAddress, len: authorBuffer.count),
                    tags: SmkUtf8SliceSlice(ptr: tagBuffer.baseAddress, len: tagBuffer.count)
                )
                return withUnsafePointer(to: &input) { body($0) }
            }
        }
    }
}

/// Update resolution consumes identity, Script-ID, Version and Meta-URL only.
/// Keep the existing ABI while avoiding copies of display text and edit state.
nonisolated func smkUpdateItem(
    from item: ScriptMetaItem,
    arena: SmkInputStringArena
) -> SmkScriptItem {
    SmkScriptItem(
        root_id: arena.slice(item.rootID),
        file_path: arena.slice(item.filePath),
        identity_path: arena.slice(item.identityPath),
        runtime_kind: SmkUtf8Slice(),
        shebang: SmkUtf8Slice(),
        script_id: arena.slice(item.scriptID),
        version: arena.slice(item.version),
        name: SmkUtf8Slice(),
        description: SmkUtf8Slice(),
        target_app: SmkUtf8Slice(),
        min_target_version: SmkUtf8Slice(),
        meta_url: arena.slice(item.metaURL),
        author: SmkUtf8Slice(),
        release_date: SmkUtf8Slice(),
        edit_password_sha256: SmkUtf8Slice(),
        has_scriptmeta: 0,
        has_scriptmeta_edit_password: 0,
        is_file_locked: 0,
        is_read_only: 0,
        can_edit_scriptmeta: 0,
        can_append_scriptmeta: 0,
        scriptmeta_edit_state: SmkUtf8Slice()
    )
}

nonisolated func smkDistributionMetadataDraft(
    from draft: DistributionMetadataDraft,
    arena: SmkInputStringArena
) -> SmkDistributionMetadataDraft {
    SmkDistributionMetadataDraft(
        script_id: arena.slice(draft.scriptID),
        version: arena.slice(draft.version),
        latest_url: arena.slice(draft.latestURL),
        latest_page_url: arena.slice(draft.latestPageURL)
    )
}

nonisolated func scriptMetadataFileWriteResult(
    from result: SmkScriptMetadataFileWriteResult
) -> ScriptMetadataFileWriteResult {
    ScriptMetadataFileWriteResult(
        filePath: string(result.file_path),
        operation: ScriptMetaWriteOperation(rawValue: string(result.operation)) ?? .unknown,
        backup: result.has_backup != 0 ? scriptMetaBackupRecord(from: result.backup) : nil
    )
}

nonisolated func scriptMetadataEditReadResult(
    from result: SmkScriptMetadataEditReadResult,
    existingLines: [String],
    unknownLines: [String]
) -> ScriptMetadataEditReadResult {
    ScriptMetadataEditReadResult(
        filePath: string(result.file_path),
        draft: scriptMetadataDraft(from: result.draft),
        commentStyle: string(result.comment_style),
        lineEnding: string(result.line_ending),
        hasExistingBlock: result.has_existing_block != 0,
        existingLines: existingLines,
        unknownLines: unknownLines,
        existingBlockText: optionalString(result.existing_block_text),
        sourceFingerprint: string(result.source_fingerprint)
    )
}

nonisolated func scriptMetadataEditPreviewResult(
    from result: SmkScriptMetadataEditPreviewResult
) -> ScriptMetadataEditPreviewResult {
    ScriptMetadataEditPreviewResult(
        filePath: string(result.file_path),
        previewText: string(result.preview_text),
        previewByteCount: result.preview_byte_count,
        fileSize: result.has_file_size != 0 ? result.file_size : nil,
        commentStyle: optionalString(result.comment_style),
        lineEnding: string(result.line_ending),
        hasScriptmetaMarkerInPreview: result.has_scriptmeta_marker_in_preview != 0,
        isTruncated: result.is_truncated != 0,
        requiresFullRead: result.requires_full_read != 0,
        fileStateFingerprint: string(result.file_state_fingerprint)
    )
}

private nonisolated func scriptMetadataDraft(from draft: SmkScriptMetadataDraft) -> ScriptMetadataDraft {
    ScriptMetadataDraft(
        scriptID: string(draft.script_id),
        version: optionalString(draft.version),
        itemDescription: optionalString(draft.description),
        targetApp: optionalString(draft.target_app),
        minTargetVersion: optionalString(draft.min_target_version),
        metaURL: optionalString(draft.meta_url),
        name: optionalString(draft.name),
        author: optionalString(draft.author),
        releaseDate: optionalString(draft.release_date),
        editPasswordSHA256: optionalString(draft.edit_password_sha256)
    )
}

nonisolated func normalizeVersionStringViaFFI(_ value: String) throws -> String? {
    let arena = SmkInputStringArena()
    var hasVersion: UInt8 = 0
    var result: OpaquePointer?
    let status = withExtendedLifetime(arena) {
        smk_normalize_version_string(arena.slice(value), &hasVersion, &result)
    }
    guard status == smkStatusOK else {
        throw ScriptMetaKitError.operationFailed(status, "SCRIPTMETAKit version normalization failed.")
    }
    guard hasVersion != 0, let result else {
        return nil
    }
    defer {
        smk_edit_result_free(result)
    }
    var text = SmkUtf8Slice()
    try check(smk_edit_result_text(result, &text))
    return string(text)
}

nonisolated func validateVersionStringViaFFI(_ value: String) throws -> Bool {
    let arena = SmkInputStringArena()
    var isValid: UInt8 = 0
    let status = withExtendedLifetime(arena) {
        smk_validate_version_string(arena.slice(value), &isValid)
    }
    guard status == smkStatusOK else {
        throw ScriptMetaKitError.operationFailed(status, "SCRIPTMETAKit version validation failed.")
    }
    return isValid != 0
}

nonisolated func compareVersionsViaFFI(_ lhs: String, _ rhs: String) throws -> ScriptMetaVersionOrdering {
    let arena = SmkInputStringArena()
    var ordering: Int32 = 0
    let status = withExtendedLifetime(arena) {
        smk_compare_versions(arena.slice(lhs), arena.slice(rhs), &ordering)
    }
    guard status == smkStatusOK else {
        throw ScriptMetaKitError.operationFailed(status, "SCRIPTMETAKit version comparison failed.")
    }
    guard let result = ScriptMetaVersionOrdering(rawValue: ordering) else {
        throw ScriptMetaKitError.operationFailed(4, "SCRIPTMETAKit version comparison returned an invalid value.")
    }
    return result
}

nonisolated func validateEditPasswordSHA256FormatViaFFI(_ value: String) throws -> Bool {
    let arena = SmkInputStringArena()
    var isValid: UInt8 = 0
    let status = withExtendedLifetime(arena) {
        smk_validate_edit_password_sha256_format(arena.slice(value), &isValid)
    }
    guard status == smkStatusOK else {
        throw ScriptMetaKitError.operationFailed(status, "SCRIPTMETAKit edit password SHA256 validation failed.")
    }
    return isValid != 0
}

nonisolated func validateScriptIDUniquenessViaFFI(
    in items: [ScriptIdUniquenessItem]
) throws -> ScriptIdUniquenessReport {
    let arena = SmkInputStringArena()
    let ffiItems = scriptItemsForUniqueness(from: items, arena: arena)
    var result: OpaquePointer?
    let status = withExtendedLifetime(arena) {
        ffiItems.withUnsafeBufferPointer { buffer in
            smk_validate_script_id_uniqueness(
                buffer.baseAddress,
                buffer.count,
                &result
            )
        }
    }
    guard status == smkStatusOK, let result else {
        throw ScriptMetaKitError.operationFailed(status, "SCRIPTMETAKit Script-ID uniqueness validation failed.")
    }
    defer {
        smk_script_id_uniqueness_result_free(result)
    }
    return try scriptIDUniquenessReport(from: result)
}

private nonisolated func scriptItemsForUniqueness(
    from items: [ScriptIdUniquenessItem],
    arena: SmkInputStringArena
) -> [SmkScriptIdUniquenessItem] {
    items.map { item in
        SmkScriptIdUniquenessItem(
            item_id: arena.slice(item.itemID),
            file_path: arena.slice(item.filePath),
            script_id: arena.slice(item.scriptID)
        )
    }
}

private nonisolated func scriptIDUniquenessReport(from result: OpaquePointer) throws -> ScriptIdUniquenessReport {
    var report = SmkScriptIdUniquenessReport()
    try check(smk_script_id_uniqueness_result_report(result, &report))

    var duplicateSlice = SmkScriptIdDuplicateSlice()
    try check(smk_script_id_uniqueness_result_duplicates(result, &duplicateSlice))

    var itemIDSlice = SmkUtf8SliceSlice()
    try check(smk_script_id_uniqueness_result_item_ids(result, &itemIDSlice))
    let itemIDs = buffer(from: itemIDSlice).map(string)

    var filePathSlice = SmkUtf8SliceSlice()
    try check(smk_script_id_uniqueness_result_file_paths(result, &filePathSlice))
    let filePaths = buffer(from: filePathSlice).map(string)

    var duplicates: [ScriptIdDuplicate] = []
    duplicates.reserveCapacity(report.duplicate_count)
    for duplicate in buffer(from: duplicateSlice) {
        guard let itemIDRange = safeRange(
            start: duplicate.first_item_id_index,
            count: duplicate.item_id_count,
            upperBound: itemIDs.count
        ),
            let filePathRange = safeRange(
                start: duplicate.first_file_path_index,
                count: duplicate.file_path_count,
                upperBound: filePaths.count
            ) else {
            throw ScriptMetaKitError.operationFailed(4, "invalid Script-ID uniqueness result")
        }
        duplicates.append(
            ScriptIdDuplicate(
                scriptID: string(duplicate.script_id),
                itemIDs: Array(itemIDs[itemIDRange]),
                filePaths: Array(filePaths[filePathRange])
            )
        )
    }

    return ScriptIdUniquenessReport(
        totalItems: report.total_items,
        uniqueScriptIDs: report.unique_script_ids,
        duplicates: duplicates
    )
}

nonisolated func backupRecord(from result: OpaquePointer) throws -> ScriptMetaBackupRecord {
    var hasRecord: UInt8 = 0
    var record = SmkScriptMetaBackupRecord()
    try check(smk_edit_result_backup_record(result, &hasRecord, &record))
    guard hasRecord != 0 else {
        throw ScriptMetaKitError.operationFailed(4, "backup record was not returned")
    }
    return scriptMetaBackupRecord(from: record)
}

private nonisolated func scriptMetaBackupRecord(
    from record: SmkScriptMetaBackupRecord
) -> ScriptMetaBackupRecord {
    ScriptMetaBackupRecord(
        id: string(record.id),
        createdAtMillis: record.created_at_millis,
        backupFileName: string(record.backup_file_name),
        backupFilePath: string(record.backup_file_path),
        fileSize: record.file_size,
        reason: ScriptMetaBackupReason(rawValue: string(record.reason)) ?? .unknown
    )
}

nonisolated func scriptMetaBackupGeneration(
    from generation: SmkScriptMetaBackupGeneration, initialID: String?
) -> ScriptMetaBackupGeneration {
    ScriptMetaBackupGeneration(
        id: string(generation.id),
        sequenceNumber: generation.sequence_number,
        createdAtMillis: generation.created_at_millis,
        filePath: string(generation.file_path),
        fileSize: generation.file_size,
        reason: ScriptMetaBackupReason(rawValue: string(generation.reason)) ?? .unknown,
        isCurrentFile: generation.is_current_file != 0,
        initialGeneration: initialID == string(generation.id)
    )
}

extension ScriptMetaWriteMode {
    nonisolated var ffiValue: UInt32 {
        switch self {
        case .insertOrReplace:
            0
        case .insertOnly:
            1
        case .replaceOnly:
            2
        }
    }
}

extension ScriptMetaBackupReason {
    nonisolated var ffiValue: UInt32? {
        switch self {
        case .beforeSave:
            0
        case .beforeRestore:
            1
        case .resetInitial:
            2
        case .unknown:
            nil
        }
    }
}
