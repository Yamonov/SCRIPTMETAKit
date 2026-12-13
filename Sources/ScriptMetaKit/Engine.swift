import Foundation
import ScriptMetaKitFFI

public nonisolated enum ScriptMetaKitError: LocalizedError {
    case engineCreationFailed(Int32)
    case operationFailed(Int32, String)
    case sourceConflict(String)

    public var errorDescription: String? {
        switch self {
        case .engineCreationFailed(let status):
            "SCRIPTMETAKit engineを作成できませんでした。status=\(status)"
        case .operationFailed(_, let message):
            message.isEmpty ? "SCRIPTMETAKit FFI呼び出しに失敗しました。" : message
        case .sourceConflict(let message):
            message.isEmpty ? "The script changed after it was loaded." : message
        }
    }
}

public nonisolated enum ScriptMetaVersionOrdering: Int32, Sendable, Codable {
    case less = -1
    case equal = 0
    case greater = 1

    public var comparisonResult: ComparisonResult {
        switch self {
        case .less:
            .orderedAscending
        case .equal:
            .orderedSame
        case .greater:
            .orderedDescending
        }
    }
}

public nonisolated final class ScriptMetaKitEngine: @unchecked Sendable {
    private let engineBox: ScriptMetaKitFFIEngineBox
    private static let operationPriority: TaskPriority = .utility
    public static let maximumCacheFileBytes: UInt64 = 64 * 1024 * 1024

    public convenience init() { self.init(groupUpdateProgress: false) }

    init(groupUpdateProgress: Bool) {
        engineBox = ScriptMetaKitFFIEngineBox(groupUpdateProgress: groupUpdateProgress)
    }

    public func configuration() async throws -> ScriptMetaKitConfiguration {
        try await runOperation { try $0.configuration() }
    }

    func cacheRevisions(rootIDs: [String], mode: ScriptMetaScanMode) async throws -> [ScriptMetaCacheRevision] {
        try await runOperation { try $0.cacheRevisions(rootIDs: rootIDs, mode: mode) }
    }

    func loadCacheRevisions(from fileURL: URL, maximumBytes: UInt64, rootIDs: [String], mode: ScriptMetaScanMode) async throws -> [ScriptMetaCacheRevision] {
        try await runOperation {
            try $0.loadCacheRevisions(from: fileURL, maximumBytes: maximumBytes, rootIDs: rootIDs, mode: mode)
        }
    }

    /// Validates and applies settings together. Invalid input leaves the engine unchanged.
    /// When refreshRequired is true, refresh or scan roots to apply the new read settings.
    @discardableResult
    public func applyConfiguration(_ configuration: ScriptMetaKitConfiguration) async throws -> ScriptMetaKitConfigurationChange {
        try await runOperation { try $0.applyConfiguration(configuration) }
    }

    /// Invalidates engine caches and marks roots for a full refresh. Does not delete files.
    public func invalidateCache(scope: ScriptMetaCacheScope = .all) async throws {
        try await runOperation { try $0.invalidateCache(scope: scope) }
    }

    /// Records externally observed changes. Call refreshDirtyRoots to process them.
    public func notifyChangedPaths(_ fileURLs: [URL], overflowed: Bool = false) async throws {
        try await runOperation { try $0.notifyChangedPaths(fileURLs, overflowed: overflowed) }
    }

    public func refreshDirtyRoots(mode: ScriptMetaScanMode = .fileListAndMetadata) async throws -> ScriptMetaScanResult {
        try await runOperation { try $0.refreshDirtyRoots(mode: mode) }
    }

    /// Pauses event-driven reads for registered root IDs; explicit scans remain available.
    /// Repeated calls are idempotent. Empty input and unknown IDs throw without changes.
    public func pauseWatching(rootIDs: [String]) async throws {
        try await runOperation { try $0.pauseWatching(rootIDs: rootIDs) }
    }

    /// Fully rereads the requested roots before resuming their watch policies.
    /// File metadata is read even when size and modification time are unchanged.
    /// Incomplete results leave the entire batch paused. No network checks occur.
    public func resumeWatching(rootIDs: [String]) async throws -> ScriptMetaScanResult {
        try await runOperation { try $0.resumeWatching(rootIDs: rootIDs) }
    }

    /// Unknown root IDs return false.
    public func isWatchingPaused(rootID: String) async throws -> Bool {
        try await runOperation { try $0.isWatchingPaused(rootID: rootID) }
    }

    func pausedWatchRoots(rootIDs: [String]) async throws -> Set<String> {
        try await runOperation { try $0.pausedWatchRoots(rootIDs: rootIDs) }
    }

    private func runOperation<Result: Sendable>(
        _ operation: @escaping @Sendable (ScriptMetaKitFFIEngineBox) throws -> Result
    ) async throws -> Result {
        // Once a worker is created, join it even if cancellation arrives during
        // hand-off. Returning early could release Workspace serialization while
        // the native operation was still changing its state.
        try Task.checkCancellation()
        let ticket = ScriptMetaKitOperationTicket()
        engineBox.registerOperationTicket(ticket)
        let task = Task.detached(priority: Self.operationPriority) { [engineBox] in
            try engineBox.runOperation(ticket: ticket) {
                try operation(engineBox)
            }
        }
        return try await withTaskCancellationHandler {
            return try await task.value
        } onCancel: { [engineBox] in
            let shouldCancelActiveOperation = ticket.requestCancellation()
            engineBox.notifyOperationWaiters()
            if shouldCancelActiveOperation {
                engineBox.cancelCurrentOrReservedOperation()
            }
        }
    }

    private func runTerminationOperation(
        _ operation: @escaping @Sendable (ScriptMetaKitFFIEngineBox) -> Void
    ) async {
        let ticket = ScriptMetaKitOperationTicket()
        engineBox.registerOperationTicket(ticket)
        let task = Task.detached(priority: Self.operationPriority) { [engineBox] in
            try engineBox.runOperation(ticket: ticket) {
                operation(engineBox)
            }
        }
        _ = try? await task.value
    }

    public static func normalizeVersionString(_ value: String) throws -> String? {
        try normalizeVersionStringViaFFI(value)
    }

    public static func validateVersionString(_ value: String) throws -> Bool {
        try validateVersionStringViaFFI(value)
    }

    public static func compareVersions(_ lhs: String, _ rhs: String) throws -> ScriptMetaVersionOrdering {
        try compareVersionsViaFFI(lhs, rhs)
    }

    public static func validateEditPasswordSHA256Format(_ value: String) throws -> Bool {
        try validateEditPasswordSHA256FormatViaFFI(value)
    }

    public static func renderDistributionMetadata(records: [DistributionMetadataDraft]) throws -> String {
        try ScriptMetaKitFFIEngineBox().renderDistributionMetadata(records: records)
    }

    public static func validateScriptIDUniqueness(
        in items: [ScriptIdUniquenessItem]
    ) throws -> ScriptIdUniquenessReport {
        try validateScriptIDUniquenessViaFFI(in: items)
    }

    public static func validateScriptIDUniqueness(in items: [ScriptMetaItem]) throws -> ScriptIdUniquenessReport {
        try validateScriptIDUniqueness(
            in: items.map {
                ScriptIdUniquenessItem(
                    itemID: $0.filePath,
                    filePath: $0.filePath,
                    scriptID: $0.scriptID
                )
            }
        )
    }

    public func scan(folderURL: URL, checkUpdates: Bool) async throws -> ScriptMetaScanResult {
        try await scan(folderURLs: [folderURL], checkUpdates: checkUpdates)
    }

    public func scan(
        folderURLs: [URL],
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) async throws -> ScriptMetaScanResult {
        try await runOperation { engineBox in
            try engineBox.scan(folderURLs: folderURLs, checkUpdates: checkUpdates, onProgress: onProgress)
        }
    }

    public func checkUpdate(
        item: ScriptMetaItem,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) async throws -> UpdateCheckResult {
        try await runOperation { engineBox in
            try engineBox.checkUpdate(item: item, onProgress: onProgress)
        }
    }

    public func checkUpdates(
        items: [ScriptMetaItem],
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) async throws -> UpdateCheckResult {
        try await runOperation { engineBox in
            try engineBox.checkUpdates(items: items, onProgress: onProgress)
        }
    }

    public func setRoots(_ roots: [ScriptMetaKitRoot]) async throws {
        try await runOperation { engineBox in
            try engineBox.setRoots(roots)
        }
    }

    /// Select complete custom keys, or ["X-"] for all. Empty input retains none.
    @discardableResult
    public func setCustomMetadataKeys(_ keys: [String]) async throws -> Bool {
        try await runOperation { engineBox in
            try engineBox.setCustomMetadataKeys(keys)
        }
    }

    /// Explicit consumer priorities, for example ["ja", "en", "fr"].
    /// Empty input uses metadata defaults. No OS language settings are read.
    @discardableResult
    public func setPreferredLanguages(_ languages: [String]) async throws -> Bool {
        try await runOperation { engineBox in
            try engineBox.setPreferredLanguages(languages)
        }
    }

    public func replaceRootGroup(_ roots: [ScriptMetaKitRoot], groupID: String) async throws {
        try await runOperation { engineBox in
            try engineBox.replaceRootGroup(roots, groupID: groupID)
        }
    }

    public func insertRootsIntoGroup(_ roots: [ScriptMetaKitRoot], groupID: String) async throws {
        try await runOperation { engineBox in
            try engineBox.insertRootsIntoGroup(roots, groupID: groupID)
        }
    }

    public func setVisibleRoot(_ rootID: String?) async throws {
        try await runOperation { engineBox in
            try engineBox.setVisibleRoot(rootID)
        }
    }

    public func clearVisibleRoot() async throws {
        try await setVisibleRoot(nil)
    }

    public func preflightRoot(_ root: ScriptMetaKitRoot) async throws -> ScriptMetaScanResult {
        try await runOperation { engineBox in
            try engineBox.preflightRoot(root)
        }
    }

    func failNextWatcherStartForTesting() async throws {
        try await runOperation { engineBox in
            try engineBox.failNextWatcherStartForTesting()
        }
    }

    func cancelNextCacheLoadForTesting() async throws {
        try await runOperation { engineBox in
            try engineBox.cancelNextCacheLoadForTesting()
        }
    }

    func cancelNextWatchResumeForTesting() async throws {
        try await runOperation { $0.cancelNextWatchResumeForTesting() }
    }

    public func cancelCurrentOperation() {
        engineBox.cancelCurrentOperation()
    }

    func cancelCurrentOrPendingOperationForTermination() {
        engineBox.cancelCurrentOrPendingOperation()
    }

    public func shutdown(cancelCurrentOperation: Bool = false) async {
        if cancelCurrentOperation {
            engineBox.cancelCurrentOrPendingOperation()
        }
        await runTerminationOperation { engineBox in
            engineBox.shutdown()
        }
    }

    public func scanRegisteredRoots(
        mode: ScriptMetaScanMode = .fileListAndMetadata,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) async throws -> ScriptMetaScanResult {
        try await runOperation { engineBox in
            try engineBox.scanRegisteredRoots(mode: mode, checkUpdates: checkUpdates, onProgress: onProgress)
        }
    }

    public func scanRoots(
        rootIDs: [String],
        mode: ScriptMetaScanMode = .fileListAndMetadata,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) async throws -> ScriptMetaScanResult {
        try await runOperation { engineBox in
            try engineBox.scanRoots(rootIDs: rootIDs, mode: mode, checkUpdates: checkUpdates, onProgress: onProgress)
        }
    }

    public func cachedRoots(
        rootIDs: [String],
        mode: ScriptMetaScanMode = .fileListAndMetadata
    ) async throws -> ScriptMetaScanResult {
        try await runOperation { engineBox in
            try engineBox.cachedRoots(rootIDs: rootIDs, mode: mode)
        }
    }

    public func scanRoot(
        rootID: String,
        mode: ScriptMetaScanMode = .fileListAndMetadata,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) async throws -> ScriptMetaScanResult {
        try await scanRoots(rootIDs: [rootID], mode: mode, checkUpdates: checkUpdates, onProgress: onProgress)
    }

    public func startWatching(
        onChange: @escaping @Sendable () -> Void,
        reconciliationDelivery: ScriptMetaKitReconciliationDeliveryPolicy = .complete
    ) async throws {
        try await runOperation { engineBox in
            try engineBox.startWatching(
                onChange: onChange,
                reconciliationDelivery: reconciliationDelivery
            )
        }
    }

    public func startWatching(folderURLs: [URL], onChange: @escaping @Sendable () -> Void) async throws {
        try await runOperation { engineBox in
            try engineBox.startWatching(folderURLs: folderURLs, onChange: onChange)
        }
    }

    public func stopWatching(cancelCurrentOperation: Bool = false) async {
        if cancelCurrentOperation {
            engineBox.cancelCurrentOrPendingOperation()
        }
        await runTerminationOperation { engineBox in
            engineBox.stopWatching()
        }
    }

    public func setResolveMacOSAlias(_ enabled: Bool) async throws {
        try await runOperation { engineBox in
            try engineBox.setResolveMacOSAlias(enabled)
        }
    }

    public func setDecompileCompiledOSADuringScan(_ enabled: Bool) async throws {
        try await runOperation { engineBox in
            try engineBox.setDecompileCompiledOSADuringScan(enabled)
        }
    }

    public func setNativeEventLatencyMillis(_ latencyMillis: UInt64) async throws {
        try await runOperation { engineBox in
            try engineBox.setNativeEventLatencyMillis(latencyMillis)
        }
    }

    public func setOperationalPolicy(_ policy: ScriptMetaKitOperationalPolicy) async throws {
        try await runOperation { engineBox in
            try engineBox.setOperationalPolicy(policy)
        }
    }

    public func setRootPreflightOptions(_ options: ScriptMetaRootPreflightOptions) async throws {
        try await runOperation { engineBox in
            try engineBox.setRootPreflightOptions(options)
        }
    }

    public func loadCache(
        from fileURL: URL,
        maximumBytes: UInt64 = ScriptMetaKitEngine.maximumCacheFileBytes
    ) async throws {
        try await runOperation { engineBox in
            try engineBox.loadCache(from: fileURL, maximumBytes: maximumBytes)
        }
    }

    public func saveCache(
        to fileURL: URL,
        scope: ScriptMetaCacheScope = .all,
        maximumBytes: UInt64 = ScriptMetaKitEngine.maximumCacheFileBytes
    ) async throws {
        try await runOperation { engineBox in
            try engineBox.saveCache(to: fileURL, scope: scope, maximumBytes: maximumBytes)
        }
    }

    public func writeScriptMetadata(
        fileURL: URL,
        draft: ScriptMetadataDraft,
        mode: ScriptMetaWriteMode = .insertOrReplace,
        backupRootURL: URL? = nil,
        expectedSourceFingerprint: String? = nil
    ) async throws -> ScriptMetadataFileWriteResult {
        try await runOperation { engineBox in
            try engineBox.writeScriptMetadata(
                fileURL: fileURL,
                draft: draft,
                mode: mode,
                backupRootURL: backupRootURL,
                expectedSourceFingerprint: expectedSourceFingerprint
            )
        }
    }

    public func readScriptMetadataDraft(fileURL: URL) async throws -> ScriptMetadataEditReadResult {
        try await runOperation { engineBox in
            try engineBox.readScriptMetadataDraft(fileURL: fileURL)
        }
    }

    public func readScriptMetadataEditPreview(
        fileURL: URL,
        maxBytes: Int = 8 * 1024
    ) async throws -> ScriptMetadataEditPreviewResult {
        try await runOperation { engineBox in
            try engineBox.readScriptMetadataEditPreview(fileURL: fileURL, maxBytes: maxBytes)
        }
    }

    public func renderDistributionMetadata(records: [DistributionMetadataDraft]) async throws -> String {
        try await runOperation { engineBox in
            try engineBox.renderDistributionMetadata(records: records)
        }
    }

    public func generateEditPasswordSHA256(password: String) async throws -> String {
        try await runOperation { engineBox in
            try engineBox.generateEditPasswordSHA256(password: password)
        }
    }

    public func verifyEditPasswordSHA256(password: String, storedValue: String) async throws -> Bool {
        try await runOperation { engineBox in
            try engineBox.verifyEditPasswordSHA256(password: password, storedValue: storedValue)
        }
    }

    public func scriptMetaBackupGenerations(
        fileURL: URL,
        backupRootURL: URL
    ) async throws -> [ScriptMetaBackupGeneration] {
        try await runOperation { engineBox in
            try engineBox.scriptMetaBackupGenerations(fileURL: fileURL, backupRootURL: backupRootURL)
        }
    }

    public func createScriptMetaBackup(
        fileURL: URL,
        backupRootURL: URL,
        reason: ScriptMetaBackupReason = .beforeSave
    ) async throws -> ScriptMetaBackupRecord {
        try await runOperation { engineBox in
            try engineBox.createScriptMetaBackup(fileURL: fileURL, backupRootURL: backupRootURL, reason: reason)
        }
    }

    public func restoreScriptMetaBackup(
        fileURL: URL,
        backupRootURL: URL,
        generationID: String
    ) async throws -> ScriptMetaBackupRecord {
        try await runOperation { engineBox in
            try engineBox.restoreScriptMetaBackup(
                fileURL: fileURL,
                backupRootURL: backupRootURL,
                generationID: generationID
            )
        }
    }

    /// Restores the verified original and clears history in one Kit transaction.
    public func restoreInitialScriptMetaBackup(
        fileURL: URL, backupRootURL: URL, generationID: String
    ) async throws {
        try await runOperation { engine in
            try engine.restoreInitialScriptMetaBackup(
                fileURL: fileURL, backupRootURL: backupRootURL, generationID: generationID
            )
        }
    }

    public func clearScriptMetaBackups(fileURL: URL, backupRootURL: URL) async throws {
        try await runOperation { engineBox in
            try engineBox.clearScriptMetaBackups(fileURL: fileURL, backupRootURL: backupRootURL)
        }
    }

    public func resetScriptMetaBackupsWithCurrentAsInitial(
        fileURL: URL,
        backupRootURL: URL
    ) async throws -> ScriptMetaBackupRecord {
        try await runOperation { engineBox in
            try engineBox.resetScriptMetaBackupsWithCurrentAsInitial(
                fileURL: fileURL,
                backupRootURL: backupRootURL
            )
        }
    }

    public func validateScriptIDUniqueness(in items: [ScriptMetaItem]) throws -> ScriptIdUniquenessReport {
        try Self.validateScriptIDUniqueness(in: items)
    }

    public func pollWatchChanges(dirtyOnly: Bool = false) async throws -> ScriptMetaScanResult? {
        try await runOperation { engineBox in
            try engineBox.pollWatchChanges(dirtyOnly: dirtyOnly)
        }
    }
}
