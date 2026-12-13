import Foundation
import ScriptMetaKitFFI

private nonisolated final class ScriptMetaKitProgressSink: @unchecked Sendable {
    private let onProgress: @Sendable (UpdateCheckProgress) -> Void

    init(onProgress: @escaping @Sendable (UpdateCheckProgress) -> Void) {
        self.onProgress = onProgress
    }

    func emit(_ progress: UpdateCheckProgress) {
        onProgress(progress)
    }
}

nonisolated final class ScriptMetaKitWatchNotificationSink: @unchecked Sendable {
    private let onChange: @Sendable () -> Void

    init(onChange: @escaping @Sendable () -> Void) {
        self.onChange = onChange
    }

    func emit() {
        onChange()
    }
}

private nonisolated let updateProgressCallback: SmkUpdateProgressCallback = { progressPointer, context in
    guard let progressPointer, let context else { return }
    let sink = Unmanaged<ScriptMetaKitProgressSink>.fromOpaque(context).takeUnretainedValue()
    let progress = progressPointer.pointee
    sink.emit(updateProgress(from: progress))
}

private nonisolated let watchNotificationCallback: SmkWatchNotificationCallback = { context in
    guard let context else { return }
    let sink = Unmanaged<ScriptMetaKitWatchNotificationSink>.fromOpaque(context).takeUnretainedValue()
    sink.emit()
}

nonisolated final class ScriptMetaKitFFIEngine: @unchecked Sendable {
    private var handle: OpaquePointer?

    init() throws {
        var engine: OpaquePointer?
        let status = smk_engine_create_default(&engine)
        guard status == smkStatusOK, let engine else {
            throw ScriptMetaKitError.engineCreationFailed(status)
        }
        handle = engine
    }

    deinit {
        smk_engine_free(handle)
    }

    func configuration() throws -> ScriptMetaKitConfiguration {
        try ScriptMetaService.decode { smk_engine_configuration_json(handle, $0) }
    }

    func cacheRevisions(rootIDs: [String], mode: ScriptMetaScanMode) throws -> [ScriptMetaCacheRevision] {
        try ScriptMetaService.withStrings(rootIDs) { roots, count in
            try ScriptMetaService.decode { smk_engine_cache_revisions_json(handle, roots, count, mode.rawValue, $0) }
        }
    }

    func applyConfiguration(_ configuration: ScriptMetaKitConfiguration) throws -> AppliedScriptMetaConfiguration {
        try ScriptMetaService.withJSON(configuration) { input in
            try ScriptMetaService.decode { smk_engine_apply_configuration_json(handle, input, $0) }
        }
    }

    func invalidateCache(scope: ScriptMetaCacheScope) throws {
        try ScriptMetaService.complete { smk_engine_invalidate_cache(handle, scope.rawValue, $0) }
    }

    func notifyChangedPaths(_ fileURLs: [URL], overflowed: Bool) throws {
        guard fileURLs.allSatisfy(\.isFileURL) else {
            throw ScriptMetaKitError.operationFailed(smkStatusInvalidArgument, "Changed paths must be file URLs.")
        }
        try ScriptMetaService.withStrings(fileURLs.map(\.path)) { paths, count in
            try ScriptMetaService.complete { smk_engine_notify_changed_paths(handle, paths, count, overflowed ? 1 : 0, $0) }
        }
    }

    func refreshDirtyRoots(mode: ScriptMetaScanMode) throws -> ScriptMetaScanResult {
        var result: OpaquePointer?
        let status = smk_engine_refresh_dirty_roots(handle, mode.rawValue, &result)
        defer { smk_scan_result_free(result) }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return try makeResult(from: result)
    }

    func pauseWatching(rootIDs: [String]) throws {
        let status = ScriptMetaService.withStrings(rootIDs) { ids, count in
            smk_engine_pause_root_watching(handle, ids, count)
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    func resumeWatching(rootIDs: [String]) throws -> ScriptMetaScanResult {
        var result: OpaquePointer?
        let status = ScriptMetaService.withStrings(rootIDs) { ids, count in
            smk_engine_resume_root_watching(handle, ids, count, &result)
        }
        defer { smk_scan_result_free(result) }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return try makeResult(from: result)
    }

    func isWatchingPaused(rootID: String) throws -> Bool {
        let arena = SmkInputStringArena()
        var paused: UInt8 = 0
        let status = withExtendedLifetime(arena) {
            smk_engine_is_root_watching_paused(handle, arena.slice(rootID), &paused)
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return paused != 0
    }

    public func setCustomMetadataKeys(_ keys: [String]) throws -> Bool {
        let arena = SmkInputStringArena()
        let values = keys.map { arena.slice($0) }
        var changed: UInt8 = 0
        let status = withExtendedLifetime(arena) {
            values.withUnsafeBufferPointer { smk_engine_set_custom_metadata_keys(handle, $0.baseAddress, $0.count, &changed) }
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return changed != 0
    }

    public func setPreferredLanguages(_ languages: [String]) throws -> Bool {
        let arena = SmkInputStringArena()
        let values = languages.map { arena.slice($0) }
        var changed: UInt8 = 0
        let status = withExtendedLifetime(arena) {
            values.withUnsafeBufferPointer { smk_engine_set_preferred_languages(handle, $0.baseAddress, $0.count, &changed) }
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return changed != 0
    }

    public func scan(
        folderURLs: [URL],
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> ScriptMetaScanResult {
        let inputArena = SmkInputStringArena()
        let pathSlices = folderURLs.map { inputArena.slice($0.standardizedFileURL.path) }
        let progressSink = onProgress.map { ScriptMetaKitProgressSink(onProgress: $0) }
        let progressContext = progressSink.map { Unmanaged.passUnretained($0).toOpaque() }
        var result: OpaquePointer?
        let status = withExtendedLifetime(inputArena) {
            withExtendedLifetime(progressSink) {
                pathSlices.withUnsafeBufferPointer { buffer in
                    if progressSink != nil {
                        smk_engine_scan_folders_with_progress(
                            handle,
                            buffer.baseAddress,
                            buffer.count,
                            checkUpdates ? 1 : 0,
                            updateProgressCallback,
                            progressContext,
                            &result
                        )
                    } else {
                        smk_engine_scan_folders(handle, buffer.baseAddress, buffer.count, checkUpdates ? 1 : 0, &result)
                    }
                }
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        return try makeResult(from: result)
    }

    public func setRoots(_ roots: [ScriptMetaKitRoot]) throws {
        let arena = SmkInputStringArena()
        let registrations = rootRegistrations(from: roots, arena: arena)
        let status = withExtendedLifetime(arena) {
            registrations.withUnsafeBufferPointer { buffer in
                smk_engine_set_roots(handle, buffer.baseAddress, buffer.count)
            }
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func replaceRootGroup(_ roots: [ScriptMetaKitRoot], groupID: String) throws {
        let arena = SmkInputStringArena()
        let registrations = rootRegistrations(from: roots, arena: arena)
        let status = withExtendedLifetime(arena) {
            registrations.withUnsafeBufferPointer { buffer in
                smk_engine_replace_root_group(
                    handle,
                    arena.slice(groupID),
                    buffer.baseAddress,
                    buffer.count
                )
            }
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func insertRootsIntoGroup(_ roots: [ScriptMetaKitRoot], groupID: String) throws {
        let arena = SmkInputStringArena()
        let registrations = rootRegistrations(from: roots, arena: arena)
        let status = withExtendedLifetime(arena) {
            registrations.withUnsafeBufferPointer { buffer in
                smk_engine_insert_roots_into_group(
                    handle,
                    arena.slice(groupID),
                    buffer.baseAddress,
                    buffer.count
                )
            }
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    private func rootRegistrations(
        from roots: [ScriptMetaKitRoot],
        arena: SmkInputStringArena
    ) -> [SmkRootRegistration] {
        roots.map { root in
            SmkRootRegistration(
                root_id: arena.slice(root.rootID),
                path: arena.slice(root.url.standardizedFileURL.path),
                display_name: arena.slice(root.displayName),
                purpose: root.purpose.rawValue,
                watch_policy: root.watchPolicy.rawValue,
                cache_policy: root.cachePolicy.rawValue,
                refresh_policy: root.refreshPolicy.rawValue,
                priority: root.priority.rawValue
            )
        }
    }

    public func setVisibleRoot(_ rootID: String?) throws {
        let arena = SmkInputStringArena()
        let rootIDSlice = arena.slice(rootID)
        let status = withExtendedLifetime(arena) {
            smk_engine_set_visible_root(handle, rootIDSlice, rootID == nil ? 0 : 1)
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func preflightRoot(_ root: ScriptMetaKitRoot) throws -> ScriptMetaScanResult {
        let arena = SmkInputStringArena()
        var registration = rootRegistrations(from: [root], arena: arena)[0]
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            withUnsafePointer(to: &registration) { rootPointer in
                smk_engine_preflight_root(handle, rootPointer, &result)
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        return try makeResult(from: result)
    }

    public func scanRegisteredRoots(
        mode: ScriptMetaScanMode,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> ScriptMetaScanResult {
        let progressSink = onProgress.map { ScriptMetaKitProgressSink(onProgress: $0) }
        let progressContext = progressSink.map { Unmanaged.passUnretained($0).toOpaque() }
        var result: OpaquePointer?
        let status = withExtendedLifetime(progressSink) {
            if progressSink != nil {
                smk_engine_scan_registered_roots_with_progress(
                    handle,
                    mode.rawValue,
                    checkUpdates ? 1 : 0,
                    updateProgressCallback,
                    progressContext,
                    &result
                )
            } else {
                smk_engine_scan_registered_roots(handle, mode.rawValue, checkUpdates ? 1 : 0, &result)
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        return try makeResult(from: result)
    }

    public func scanRoots(
        rootIDs: [String],
        mode: ScriptMetaScanMode,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> ScriptMetaScanResult {
        let arena = SmkInputStringArena()
        let rootIDSlices = rootIDs.map { arena.slice($0) }
        let progressSink = onProgress.map { ScriptMetaKitProgressSink(onProgress: $0) }
        let progressContext = progressSink.map { Unmanaged.passUnretained($0).toOpaque() }
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            withExtendedLifetime(progressSink) {
                rootIDSlices.withUnsafeBufferPointer { buffer in
                    if progressSink != nil {
                        smk_engine_scan_roots_with_progress(
                            handle,
                            buffer.baseAddress,
                            buffer.count,
                            mode.rawValue,
                            checkUpdates ? 1 : 0,
                            updateProgressCallback,
                            progressContext,
                            &result
                        )
                    } else {
                        smk_engine_scan_roots(
                            handle,
                            buffer.baseAddress,
                            buffer.count,
                            mode.rawValue,
                            checkUpdates ? 1 : 0,
                            &result
                        )
                    }
                }
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        return try makeResult(from: result)
    }

    public func cachedRoots(
        rootIDs: [String],
        mode: ScriptMetaScanMode
    ) throws -> ScriptMetaScanResult {
        let arena = SmkInputStringArena()
        let rootIDSlices = rootIDs.map { arena.slice($0) }
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            rootIDSlices.withUnsafeBufferPointer { buffer in
                smk_engine_cached_roots(
                    handle,
                    buffer.baseAddress,
                    buffer.count,
                    mode.rawValue,
                    &result
                )
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        return try makeResult(from: result)
    }

    public func checkUpdate(
        item: ScriptMetaItem,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> UpdateCheckResult {
        let arena = SmkInputStringArena()
        var ffiItem = smkUpdateItem(from: item, arena: arena)
        let progressSink = onProgress.map { ScriptMetaKitProgressSink(onProgress: $0) }
        let progressContext = progressSink.map { Unmanaged.passUnretained($0).toOpaque() }
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            withExtendedLifetime(progressSink) {
                withUnsafePointer(to: &ffiItem) { itemPointer in
                    if progressSink != nil {
                        smk_engine_check_update_item_with_progress(
                            handle,
                            itemPointer,
                            updateProgressCallback,
                            progressContext,
                            &result
                        )
                    } else {
                        smk_engine_check_update_item(handle, itemPointer, &result)
                    }
                }
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        guard let updateResult = try updateResult(from: result) else {
            throw ScriptMetaKitError.operationFailed(4, "update check result was not returned")
        }
        return updateResult
    }

    public func checkUpdates(
        items: [ScriptMetaItem],
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> UpdateCheckResult {
        let arena = SmkInputStringArena()
        let ffiItems = items.map { smkUpdateItem(from: $0, arena: arena) }
        let progressSink = onProgress.map { ScriptMetaKitProgressSink(onProgress: $0) }
        let progressContext = progressSink.map { Unmanaged.passUnretained($0).toOpaque() }
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            withExtendedLifetime(progressSink) {
                ffiItems.withUnsafeBufferPointer { buffer in
                    if progressSink != nil {
                        smk_engine_check_updates_for_items_with_progress(
                            handle,
                            buffer.baseAddress,
                            buffer.count,
                            updateProgressCallback,
                            progressContext,
                            &result
                        )
                    } else {
                        smk_engine_check_updates_for_items(
                            handle,
                            buffer.baseAddress,
                            buffer.count,
                            &result
                        )
                    }
                }
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_scan_result_free(result)
        }
        guard let updateResult = try updateResult(from: result) else {
            throw ScriptMetaKitError.operationFailed(4, "update check result was not returned")
        }
        return updateResult
    }

    func setGroupUpdateProgress(_ enabled: Bool) throws {
        let status = smk_engine_set_group_update_progress(handle, enabled ? 1 : 0)
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func setResolveMacOSAlias(_ enabled: Bool) throws {
        let status = smk_engine_set_resolve_macos_alias(handle, enabled ? 1 : 0)
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func setDecompileCompiledOSADuringScan(_ enabled: Bool) throws {
        let status = smk_engine_set_decompile_compiled_osa_during_scan(handle, enabled ? 1 : 0)
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func setNativeEventLatencyMillis(_ latencyMillis: UInt64) throws {
        let status = smk_engine_set_native_event_latency_millis(handle, latencyMillis)
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func setOperationalPolicy(_ policy: ScriptMetaKitOperationalPolicy) throws {
        guard policy.maxConcurrentMetaURLChecks >= 0,
              policy.retryAttempts >= 0,
              policy.watcherMaxPendingPaths >= 0 else {
            throw ScriptMetaKitError.operationFailed(
                smkStatusInvalidArgument,
                "operational policy limits must not be negative"
            )
        }
        var ffiPolicy = SmkOperationalPolicy(
            max_concurrent_meta_url_checks: policy.maxConcurrentMetaURLChecks,
            retry_attempts: policy.retryAttempts,
            retry_initial_delay_millis: policy.retryInitialDelayMillis,
            retry_backoff_multiplier: policy.retryBackoffMultiplier,
            max_retry_delay_millis: policy.maxRetryDelayMillis,
            request_timeout_millis: policy.requestTimeoutMillis,
            resource_timeout_millis: policy.resourceTimeoutMillis,
            watcher_debounce_delay_millis: policy.watcherDebounceDelayMillis,
            watcher_max_delivery_delay_millis: policy.watcherMaxDeliveryDelayMillis,
            watcher_max_pending_paths: policy.watcherMaxPendingPaths
        )
        let status = withUnsafePointer(to: &ffiPolicy) {
            smk_engine_set_operational_policy(handle, $0)
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func setRootPreflightOptions(_ options: ScriptMetaRootPreflightOptions) throws {
        guard options.maxScannedItems >= 0,
              options.minScannedFileCountForLargeRoot >= 0,
              options.minScriptRatioDenominator >= 0,
              options.minScannedItemsForTimeLimit >= 0 else {
            throw ScriptMetaKitError.operationFailed(
                smkStatusInvalidArgument,
                "root preflight thresholds must not be negative"
            )
        }
        let status = smk_engine_set_root_preflight_options(
            handle,
            options.rejectTrashRoots ? 1 : 0,
            options.rejectRestrictedRoots ? 1 : 0,
            options.rejectLowScriptDensityLargeRoots ? 1 : 0,
            options.maxScannedItems,
            options.maxDurationMillis,
            options.minScannedFileCountForLargeRoot,
            options.minScriptRatioDenominator,
            options.minScannedItemsForTimeLimit
        )
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func loadCache(from fileURL: URL, maximumBytes: UInt64) throws {
        let arena = SmkInputStringArena()
        let status = withExtendedLifetime(arena) {
            smk_engine_load_cache_file_with_limit(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                maximumBytes
            )
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func saveCache(
        to fileURL: URL,
        scope: ScriptMetaCacheScope,
        maximumBytes: UInt64
    ) throws {
        let arena = SmkInputStringArena()
        let status = withExtendedLifetime(arena) {
            smk_engine_save_cache_file_with_limit(
                handle,
                scope.rawValue,
                arena.slice(fileURL.standardizedFileURL.path),
                maximumBytes
            )
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func cancelCurrentOperation() {
        _ = smk_engine_cancel_current_operation(handle)
    }

    public func reserveNextOperation() throws {
        let status = smk_engine_reserve_next_operation(handle)
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func finishOperationReservation() {
        _ = smk_engine_finish_operation_reservation(handle)
    }

    public func cancelCurrentOrReservedOperation() {
        _ = smk_engine_cancel_current_or_reserved_operation(handle)
    }

    public func writeScriptMetadata(
        fileURL: URL,
        draft: ScriptMetadataDraft,
        mode: ScriptMetaWriteMode,
        backupRootURL: URL?,
        expectedSourceFingerprint: String?
    ) throws -> ScriptMetadataFileWriteResult {
        let arena = SmkInputStringArena()
        var request = SmkScriptMetadataWriteRequest(
            file_path: arena.slice(fileURL.standardizedFileURL.path),
            backup_root_path: arena.slice(backupRootURL?.standardizedFileURL.path),
            write_mode: mode.ffiValue,
            draft: smkScriptMetadataDraft(from: draft, arena: arena)
        )
        var result: OpaquePointer?
        let status = try ScriptMetaService.withJSON(draft.customFields) { customFields in
            withExtendedLifetime(arena) {
                withMetadataEditExtensions(draft.extensions, arena: arena) { extensions in
                    withUnsafePointer(to: &request) { requestPointer in
                        smk_engine_write_script_metadata_file_if_unchanged_v3(
                            handle, requestPointer, extensions, customFields,
                            arena.slice(expectedSourceFingerprint), &result
                        )
                    }
                }
            }
        }
        if status == smkStatusConflict {
            throw ScriptMetaKitError.sourceConflict(lastErrorMessage())
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        var writeResult = SmkScriptMetadataFileWriteResult()
        try check(smk_edit_result_file_write_result(result, &writeResult))
        return scriptMetadataFileWriteResult(from: writeResult)
    }

    public func readScriptMetadataDraft(fileURL: URL) throws -> ScriptMetadataEditReadResult {
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_read_script_metadata_draft_file(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        var readResult = SmkScriptMetadataEditReadResult()
        try check(smk_edit_result_metadata_edit_read_result(result, &readResult))
        var existingLineSlice = SmkUtf8SliceSlice()
        try check(smk_edit_result_existing_lines(result, &existingLineSlice))
        var unknownLineSlice = SmkUtf8SliceSlice()
        try check(smk_edit_result_unknown_lines(result, &unknownLineSlice))
        var decoded = scriptMetadataEditReadResult(
            from: readResult,
            existingLines: buffer(from: existingLineSlice).map(string),
            unknownLines: buffer(from: unknownLineSlice).map(string)
        )
        var customFields = SmkUtf8Slice()
        try check(smk_edit_result_custom_metadata_fields(result, &customFields))
        if customFields.len > 0 {
            decoded.draft.customFields = try JSONDecoder().decode([String: [String]].self, from: Data(buffer: buffer(ptr: customFields.ptr, len: customFields.len)))
        }
        var extensions = SmkMetadataEditExtensions()
        try check(smk_edit_result_metadata_extensions(result, &extensions))
        if extensions.has_extensions != 0 {
            let names = buffer(ptr: extensions.names.ptr, len: extensions.names.len)
            let authors = buffer(ptr: extensions.authors.ptr, len: extensions.authors.len)
            decoded.draft.extensions = MetadataEditExtensions(
                defaultLanguage: optionalString(extensions.default_language),
                names: Dictionary(names.map { (string($0.language), string($0.value)) }, uniquingKeysWith: { first, second in first + " " + second }),
                authors: Dictionary(authors.map { (string($0.language), string($0.value)) }, uniquingKeysWith: { first, second in first + " " + second }),
                tags: buffer(from: extensions.tags).map(string)
            )
        }
        var diagnosticSlice = SmkMetadataDiagnosticSlice()
        try check(smk_edit_result_metadata_diagnostics(result, &diagnosticSlice))
        let decoder = SmkResultDecoder()
        decoded.diagnostics = buffer(ptr: diagnosticSlice.ptr, len: diagnosticSlice.len).map { metadataDiagnostic(from: $0, decoder: decoder) }
        return decoded
    }

    public func readScriptMetadataEditPreview(
        fileURL: URL,
        maxBytes: Int
    ) throws -> ScriptMetadataEditPreviewResult {
        guard maxBytes >= 0 else {
            throw ScriptMetaKitError.operationFailed(
                smkStatusInvalidArgument,
                "metadata preview byte limit must not be negative"
            )
        }
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_read_script_metadata_edit_preview_file(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                maxBytes,
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        var previewResult = SmkScriptMetadataEditPreviewResult()
        try check(smk_edit_result_metadata_edit_preview_result(result, &previewResult))
        return scriptMetadataEditPreviewResult(from: previewResult)
    }

    public func renderDistributionMetadata(records: [DistributionMetadataDraft]) throws -> String {
        let arena = SmkInputStringArena()
        let ffiRecords = records.map { smkDistributionMetadataDraft(from: $0, arena: arena) }
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            ffiRecords.withUnsafeBufferPointer { buffer in
                smk_engine_render_distribution_metadata(handle, buffer.baseAddress, buffer.count, &result)
            }
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        var text = SmkUtf8Slice()
        try check(smk_edit_result_text(result, &text))
        return string(text)
    }

    public func generateEditPasswordSHA256(password: String) throws -> String {
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_generate_edit_password_sha256(
                handle,
                arena.slice(password),
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        var text = SmkUtf8Slice()
        try check(smk_edit_result_text(result, &text))
        return string(text)
    }

    public func verifyEditPasswordSHA256(password: String, storedValue: String) throws -> Bool {
        let arena = SmkInputStringArena()
        var isMatch: UInt8 = 0
        let status = withExtendedLifetime(arena) {
            smk_engine_verify_edit_password_sha256(
                handle,
                arena.slice(password),
                arena.slice(storedValue),
                &isMatch
            )
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return isMatch != 0
    }

    public func scriptMetaBackupGenerations(
        fileURL: URL,
        backupRootURL: URL
    ) throws -> [ScriptMetaBackupGeneration] {
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_scriptmeta_backup_generations(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                arena.slice(backupRootURL.standardizedFileURL.path),
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        var generationSlice = SmkScriptMetaBackupGenerationSlice()
        try check(smk_edit_result_backup_generations(result, &generationSlice))
        var initialID = SmkUtf8Slice()
        try check(smk_edit_result_initial_backup_id(result, &initialID))
        let initial = optionalString(initialID)
        return buffer(from: generationSlice).map { scriptMetaBackupGeneration(from: $0, initialID: initial) }
    }

    public func createScriptMetaBackup(
        fileURL: URL,
        backupRootURL: URL,
        reason: ScriptMetaBackupReason
    ) throws -> ScriptMetaBackupRecord {
        guard let reasonValue = reason.ffiValue else {
            throw ScriptMetaKitError.operationFailed(3, "backup reason is unknown")
        }
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_create_scriptmeta_backup(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                arena.slice(backupRootURL.standardizedFileURL.path),
                reasonValue,
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        return try backupRecord(from: result)
    }

    public func restoreScriptMetaBackup(
        fileURL: URL,
        backupRootURL: URL,
        generationID: String
    ) throws -> ScriptMetaBackupRecord {
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_restore_scriptmeta_backup(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                arena.slice(backupRootURL.standardizedFileURL.path),
                arena.slice(generationID),
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        return try backupRecord(from: result)
    }

    public func restoreInitialScriptMetaBackup(
        fileURL: URL, backupRootURL: URL, generationID: String
    ) throws {
        let arena = SmkInputStringArena()
        let status = withExtendedLifetime(arena) {
            smk_engine_restore_initial_scriptmeta_backup(
                handle, arena.slice(fileURL.standardizedFileURL.path),
                arena.slice(backupRootURL.standardizedFileURL.path), arena.slice(generationID)
            )
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func clearScriptMetaBackups(fileURL: URL, backupRootURL: URL) throws {
        let arena = SmkInputStringArena()
        let status = withExtendedLifetime(arena) {
            smk_engine_clear_scriptmeta_backups(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                arena.slice(backupRootURL.standardizedFileURL.path)
            )
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func resetScriptMetaBackupsWithCurrentAsInitial(
        fileURL: URL,
        backupRootURL: URL
    ) throws -> ScriptMetaBackupRecord {
        let arena = SmkInputStringArena()
        var result: OpaquePointer?
        let status = withExtendedLifetime(arena) {
            smk_engine_reset_scriptmeta_backups_with_current_as_initial(
                handle,
                arena.slice(fileURL.standardizedFileURL.path),
                arena.slice(backupRootURL.standardizedFileURL.path),
                &result
            )
        }
        guard status == smkStatusOK, let result else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        defer {
            smk_edit_result_free(result)
        }
        return try backupRecord(from: result)
    }

    public func startWatching(
        notificationSink: ScriptMetaKitWatchNotificationSink?,
        reconciliationDelivery: ScriptMetaKitReconciliationDeliveryPolicy = .complete
    ) throws {
        let notificationContext = notificationSink.map { Unmanaged.passUnretained($0).toOpaque() }
        let status = smk_engine_start_watching_with_callback_v2(
            handle,
            notificationSink == nil ? nil : watchNotificationCallback,
            notificationContext,
            reconciliationDelivery.rawValue
        )
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
    }

    public func stopWatching() {
        _ = smk_engine_stop_watching(handle)
    }

    public func watcherRequiresRestart() throws -> Bool {
        var requiresRestart: UInt8 = 0
        let status = smk_engine_watcher_requires_restart(handle, &requiresRestart)
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        return requiresRestart != 0
    }

    public func pollWatchChanges(dirtyOnly: Bool = false) throws -> ScriptMetaScanResult? {
        var changed: UInt8 = 0
        var result: OpaquePointer?
        let status = if dirtyOnly {
            smk_engine_poll_watcher_scan_dirty_only(handle, &changed, &result)
        } else {
            smk_engine_poll_watcher_scan(handle, &changed, &result)
        }
        guard status == smkStatusOK else {
            throw ScriptMetaKitError.operationFailed(status, lastErrorMessage())
        }
        guard changed != 0, let result else { return nil }
        defer {
            smk_scan_result_free(result)
        }
        return try makeResult(from: result)
    }

    private func lastErrorMessage() -> String {
        var message = SmkUtf8Slice()
        let status = smk_engine_last_error(handle, &message)
        guard status == smkStatusOK else { return "" }
        return string(message)
    }
}
