import Foundation
import ScriptMetaKitFFI

nonisolated let smkStatusOK = SMK_STATUS_OK
nonisolated let smkStatusInvalidArgument = SMK_STATUS_INVALID_ARGUMENT
private nonisolated let smkStatusEngineError = SMK_STATUS_ENGINE_ERROR
nonisolated let smkStatusConflict = SMK_STATUS_CONFLICT

extension ScriptMetaKitError {
    nonisolated static func engineCreationFailed(_ status: SmkStatus) -> Self {
        .engineCreationFailed(Int32(status.rawValue))
    }

    nonisolated static func operationFailed(_ status: SmkStatus, _ message: String) -> Self {
        .operationFailed(Int32(status.rawValue), message)
    }
}

nonisolated final class ScriptMetaKitOperationTicket: @unchecked Sendable {
    private enum State {
        case waiting
        case cancellationRequested
        case active
        case finished
    }

    private let lock = NSLock()
    private var state = State.waiting

    var isCancellationRequested: Bool {
        lock.lock()
        defer { lock.unlock() }
        return state == .cancellationRequested
    }

    func requestCancellation() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        switch state {
        case .waiting:
            state = .cancellationRequested
            return false
        case .active:
            return true
        case .cancellationRequested, .finished:
            return false
        }
    }

    func activate() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        switch state {
        case .waiting:
            state = .active
            return true
        case .cancellationRequested:
            state = .finished
            return false
        case .active, .finished:
            return false
        }
    }

    func finish() {
        lock.lock()
        state = .finished
        lock.unlock()
    }
}

nonisolated final class ScriptMetaKitFFIEngineBox: @unchecked Sendable {
    private let groupUpdateProgress: Bool

    init(groupUpdateProgress: Bool = false) {
        self.groupUpdateProgress = groupUpdateProgress
    }

    private let operationCondition = NSCondition()
    private var operationIsActive = false
    private var operationTickets: [ScriptMetaKitOperationTicket] = []
    private var activeOperationTicket: ScriptMetaKitOperationTicket?
    private let lock = NSLock()
    private let cancellationLock = NSLock()
    private var engine: ScriptMetaKitFFIEngine?
    private var storedConfiguration: ScriptMetaKitConfiguration?
    private var cancellationEngine: ScriptMetaKitFFIEngine?
    private var watchNotificationSink: ScriptMetaKitWatchNotificationSink?
    private var shouldFailNextWatcherStartForTesting = false
    private var shouldCancelNextCacheLoadForTesting = false
    private var shouldCancelNextWatchResumeForTesting = false

    deinit {
        shutdown()
    }

    func runOperation<Result>(
        ticket: ScriptMetaKitOperationTicket,
        _ operation: () throws -> Result
    ) throws -> Result {
        defer { unregisterOperationTicket(ticket) }
        operationCondition.lock()
        while operationIsActive {
            if ticket.isCancellationRequested {
                operationCondition.unlock()
                throw CancellationError()
            }
            operationCondition.wait()
        }
        if ticket.isCancellationRequested {
            operationCondition.unlock()
            throw CancellationError()
        }
        operationIsActive = true
        activeOperationTicket = ticket
        operationCondition.unlock()
        defer {
            operationCondition.lock()
            operationIsActive = false
            activeOperationTicket = nil
            operationCondition.broadcast()
            operationCondition.unlock()
        }

        let reservationEngine = try prepareOperationCancellation()
        defer { reservationEngine.finishOperationReservation() }
        guard ticket.activate() else {
            throw CancellationError()
        }
        defer { ticket.finish() }
        return try operation()
    }

    func registerOperationTicket(_ ticket: ScriptMetaKitOperationTicket) {
        operationCondition.lock()
        operationTickets.append(ticket)
        operationCondition.unlock()
    }

    private func unregisterOperationTicket(_ ticket: ScriptMetaKitOperationTicket) {
        operationCondition.lock()
        operationTickets.removeAll { $0 === ticket }
        operationCondition.unlock()
    }

    func cancelCurrentOrPendingOperation() {
        operationCondition.lock()
        let ticket = activeOperationTicket ?? operationTickets.first
        let shouldCancelNativeOperation = ticket?.requestCancellation() ?? false
        operationCondition.broadcast()
        operationCondition.unlock()
        if shouldCancelNativeOperation {
            cancelCurrentOrReservedOperation()
        }
    }

    func notifyOperationWaiters() {
        operationCondition.lock()
        operationCondition.broadcast()
        operationCondition.unlock()
    }

    private func prepareOperationCancellation() throws -> ScriptMetaKitFFIEngine {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        try engine.reserveNextOperation()
        return engine
    }

    private func ensureEngineLocked() throws -> ScriptMetaKitFFIEngine {
        if let engine {
            return engine
        }
        let engine = try ScriptMetaKitFFIEngine()
        if groupUpdateProgress { try engine.setGroupUpdateProgress(true) }
        if let storedConfiguration { _ = try engine.applyConfiguration(storedConfiguration) }
        self.engine = engine
        cancellationLock.lock()
        cancellationEngine = engine
        cancellationLock.unlock()
        return engine
    }

    public func setCustomMetadataKeys(_ keys: [String]) throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        let changed = try engine.setCustomMetadataKeys(keys)
        storedConfiguration = try engine.configuration()
        return changed
    }

    public func setPreferredLanguages(_ languages: [String]) throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        let changed = try engine.setPreferredLanguages(languages)
        storedConfiguration = try engine.configuration()
        return changed
    }

    func configuration() throws -> ScriptMetaKitConfiguration {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().configuration()
    }

    func cacheRevisions(rootIDs: [String], mode: ScriptMetaScanMode) throws -> [ScriptMetaCacheRevision] {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().cacheRevisions(rootIDs: rootIDs, mode: mode)
    }

    func applyConfiguration(_ configuration: ScriptMetaKitConfiguration) throws -> ScriptMetaKitConfigurationChange {
        lock.lock()
        defer { lock.unlock() }
        try failWatcherReconfigurationIfNeeded()
        let applied = try ensureEngineLocked().applyConfiguration(configuration)
        storedConfiguration = applied.configuration
        if !applied.configuration.watcher.allowsWatching { watchNotificationSink = nil }
        return applied.change
    }

    func invalidateCache(scope: ScriptMetaCacheScope) throws {
        lock.lock()
        defer { lock.unlock() }
        try ensureEngineLocked().invalidateCache(scope: scope)
    }

    func notifyChangedPaths(_ fileURLs: [URL], overflowed: Bool) throws {
        lock.lock()
        defer { lock.unlock() }
        try ensureEngineLocked().notifyChangedPaths(fileURLs, overflowed: overflowed)
    }

    func refreshDirtyRoots(mode: ScriptMetaScanMode) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().refreshDirtyRoots(mode: mode)
    }

    func pauseWatching(rootIDs: [String]) throws {
        lock.lock()
        defer { lock.unlock() }
        try failWatcherReconfigurationIfNeeded()
        try ensureEngineLocked().pauseWatching(rootIDs: rootIDs)
    }

    func resumeWatching(rootIDs: [String]) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        try failWatcherReconfigurationIfNeeded()
        let engine = try ensureEngineLocked()
        if shouldCancelNextWatchResumeForTesting {
            shouldCancelNextWatchResumeForTesting = false
            engine.cancelCurrentOrReservedOperation()
        }
        return try engine.resumeWatching(rootIDs: rootIDs)
    }

    func cancelNextWatchResumeForTesting() {
        lock.lock()
        defer { lock.unlock() }
        shouldCancelNextWatchResumeForTesting = true
    }

    func isWatchingPaused(rootID: String) throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().isWatchingPaused(rootID: rootID)
    }

    func pausedWatchRoots(rootIDs: [String]) throws -> Set<String> {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        return try Set(rootIDs.filter { try engine.isWatchingPaused(rootID: $0) })
    }

    private func updateConfiguration(_ update: (ScriptMetaKitFFIEngine) throws -> Void) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        try update(engine)
        storedConfiguration = try engine.configuration()
    }

    public func cancelCurrentOperation() {
        cancellationLock.lock()
        let engine = cancellationEngine
        cancellationLock.unlock()
        engine?.cancelCurrentOperation()
    }

    public func cancelCurrentOrReservedOperation() {
        cancellationLock.lock()
        let engine = cancellationEngine
        cancellationLock.unlock()
        engine?.cancelCurrentOrReservedOperation()
    }

    public func shutdown() {
        lock.lock()
        let engineToRelease = engine
        engineToRelease?.stopWatching()
        watchNotificationSink = nil
        shouldFailNextWatcherStartForTesting = false
        shouldCancelNextCacheLoadForTesting = false
        shouldCancelNextWatchResumeForTesting = false
        engine = nil
        lock.unlock()

        cancellationLock.lock()
        cancellationEngine = nil
        cancellationLock.unlock()
    }

    public func scan(
        folderURLs: [URL],
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().scan(folderURLs: folderURLs, checkUpdates: checkUpdates, onProgress: onProgress)
    }

    public func checkUpdate(
        item: ScriptMetaItem,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> UpdateCheckResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().checkUpdate(item: item, onProgress: onProgress)
    }

    public func checkUpdates(
        items: [ScriptMetaItem],
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> UpdateCheckResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().checkUpdates(items: items, onProgress: onProgress)
    }

    public func setRoots(_ roots: [ScriptMetaKitRoot]) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        try failWatcherReconfigurationIfNeeded()
        try engine.setRoots(roots)
    }

    public func replaceRootGroup(_ roots: [ScriptMetaKitRoot], groupID: String) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        try failWatcherReconfigurationIfNeeded()
        try engine.replaceRootGroup(roots, groupID: groupID)
    }

    public func insertRootsIntoGroup(_ roots: [ScriptMetaKitRoot], groupID: String) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        try failWatcherReconfigurationIfNeeded()
        try engine.insertRootsIntoGroup(roots, groupID: groupID)
    }

    public func setVisibleRoot(_ rootID: String?) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        try failWatcherReconfigurationIfNeeded()
        try engine.setVisibleRoot(rootID)
    }

    public func preflightRoot(_ root: ScriptMetaKitRoot) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().preflightRoot(root)
    }

    func failNextWatcherStartForTesting() throws {
        lock.lock()
        defer { lock.unlock() }
        _ = try ensureEngineLocked()
        shouldFailNextWatcherStartForTesting = true
    }

    func cancelNextCacheLoadForTesting() throws {
        lock.lock()
        defer { lock.unlock() }
        _ = try ensureEngineLocked()
        shouldCancelNextCacheLoadForTesting = true
    }

    public func scanRegisteredRoots(
        mode: ScriptMetaScanMode,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().scanRegisteredRoots(mode: mode, checkUpdates: checkUpdates, onProgress: onProgress)
    }

    public func scanRoots(
        rootIDs: [String],
        mode: ScriptMetaScanMode,
        checkUpdates: Bool,
        onProgress: (@Sendable (UpdateCheckProgress) -> Void)? = nil
    ) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().scanRoots(rootIDs: rootIDs, mode: mode, checkUpdates: checkUpdates, onProgress: onProgress)
    }

    public func cachedRoots(
        rootIDs: [String],
        mode: ScriptMetaScanMode
    ) throws -> ScriptMetaScanResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().cachedRoots(rootIDs: rootIDs, mode: mode)
    }

    public func startWatching(
        onChange: @escaping @Sendable () -> Void,
        reconciliationDelivery: ScriptMetaKitReconciliationDeliveryPolicy = .complete
    ) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        let sink = ScriptMetaKitWatchNotificationSink(onChange: onChange)
        do {
            try engine.startWatching(
                notificationSink: sink,
                reconciliationDelivery: reconciliationDelivery
            )
            watchNotificationSink = sink
        } catch {
            throw error
        }
    }

    public func startWatching(folderURLs: [URL], onChange: @escaping @Sendable () -> Void) throws {
        lock.lock()
        defer { lock.unlock() }
        let engine = try ensureEngineLocked()
        _ = try engine.scan(folderURLs: folderURLs, checkUpdates: false)
        let sink = ScriptMetaKitWatchNotificationSink(onChange: onChange)
        do {
            try engine.startWatching(notificationSink: sink)
            watchNotificationSink = sink
        } catch {
            throw error
        }
    }

    public func stopWatching() {
        lock.lock()
        defer { lock.unlock() }
        engine?.stopWatching()
        watchNotificationSink = nil
    }

    private func failWatcherReconfigurationIfNeeded() throws {
        guard watchNotificationSink != nil, shouldFailNextWatcherStartForTesting else { return }
        shouldFailNextWatcherStartForTesting = false
        throw ScriptMetaKitError.operationFailed(
            smkStatusEngineError,
            "injected watcher start failure"
        )
    }

    public func setResolveMacOSAlias(_ enabled: Bool) throws {
        try updateConfiguration { try $0.setResolveMacOSAlias(enabled) }
    }

    public func setDecompileCompiledOSADuringScan(_ enabled: Bool) throws {
        try updateConfiguration { try $0.setDecompileCompiledOSADuringScan(enabled) }
    }

    public func setNativeEventLatencyMillis(_ latencyMillis: UInt64) throws {
        try updateConfiguration {
            try failWatcherReconfigurationIfNeeded()
            try $0.setNativeEventLatencyMillis(latencyMillis)
        }
    }

    public func setOperationalPolicy(_ policy: ScriptMetaKitOperationalPolicy) throws {
        try updateConfiguration {
            try failWatcherReconfigurationIfNeeded()
            try $0.setOperationalPolicy(policy)
        }
    }

    public func setRootPreflightOptions(_ options: ScriptMetaRootPreflightOptions) throws {
        try updateConfiguration { try $0.setRootPreflightOptions(options) }
    }

    public func loadCache(from fileURL: URL, maximumBytes: UInt64) throws {
        lock.lock()
        defer { lock.unlock() }
        _ = try loadCacheLocked(from: fileURL, maximumBytes: maximumBytes)
    }

    func loadCacheRevisions(from fileURL: URL, maximumBytes: UInt64, rootIDs: [String], mode: ScriptMetaScanMode) throws -> [ScriptMetaCacheRevision] {
        lock.lock()
        defer { lock.unlock() }
        let engine = try loadCacheLocked(from: fileURL, maximumBytes: maximumBytes)
        // Complete bookkeeping within the same operation, without a cancellable
        // task hand-off after native cache adoption has already succeeded.
        return try engine.cacheRevisions(rootIDs: rootIDs, mode: mode)
    }

    private func loadCacheLocked(from fileURL: URL, maximumBytes: UInt64) throws -> ScriptMetaKitFFIEngine {
        if shouldCancelNextCacheLoadForTesting {
            shouldCancelNextCacheLoadForTesting = false
            throw CancellationError()
        }
        let engine = try ensureEngineLocked()
        try engine.loadCache(from: fileURL, maximumBytes: maximumBytes)
        return engine
    }

    public func saveCache(
        to fileURL: URL,
        scope: ScriptMetaCacheScope,
        maximumBytes: UInt64
    ) throws {
        lock.lock()
        defer { lock.unlock() }
        try ensureEngineLocked().saveCache(
            to: fileURL,
            scope: scope,
            maximumBytes: maximumBytes
        )
    }

    public func writeScriptMetadata(
        fileURL: URL,
        draft: ScriptMetadataDraft,
        mode: ScriptMetaWriteMode,
        backupRootURL: URL?,
        expectedSourceFingerprint: String?
    ) throws -> ScriptMetadataFileWriteResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().writeScriptMetadata(
            fileURL: fileURL,
            draft: draft,
            mode: mode,
            backupRootURL: backupRootURL,
            expectedSourceFingerprint: expectedSourceFingerprint
        )
    }

    public func readScriptMetadataDraft(fileURL: URL) throws -> ScriptMetadataEditReadResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().readScriptMetadataDraft(fileURL: fileURL)
    }

    public func readScriptMetadataEditPreview(
        fileURL: URL,
        maxBytes: Int = 8 * 1024
    ) throws -> ScriptMetadataEditPreviewResult {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().readScriptMetadataEditPreview(fileURL: fileURL, maxBytes: maxBytes)
    }

    public func renderDistributionMetadata(records: [DistributionMetadataDraft]) throws -> String {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().renderDistributionMetadata(records: records)
    }

    public func generateEditPasswordSHA256(password: String) throws -> String {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().generateEditPasswordSHA256(password: password)
    }

    public func verifyEditPasswordSHA256(password: String, storedValue: String) throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().verifyEditPasswordSHA256(password: password, storedValue: storedValue)
    }

    public func scriptMetaBackupGenerations(
        fileURL: URL,
        backupRootURL: URL
    ) throws -> [ScriptMetaBackupGeneration] {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().scriptMetaBackupGenerations(fileURL: fileURL, backupRootURL: backupRootURL)
    }

    public func createScriptMetaBackup(
        fileURL: URL,
        backupRootURL: URL,
        reason: ScriptMetaBackupReason
    ) throws -> ScriptMetaBackupRecord {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().createScriptMetaBackup(
            fileURL: fileURL,
            backupRootURL: backupRootURL,
            reason: reason
        )
    }

    public func restoreScriptMetaBackup(
        fileURL: URL,
        backupRootURL: URL,
        generationID: String
    ) throws -> ScriptMetaBackupRecord {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().restoreScriptMetaBackup(
            fileURL: fileURL,
            backupRootURL: backupRootURL,
            generationID: generationID
        )
    }

    public func restoreInitialScriptMetaBackup(
        fileURL: URL, backupRootURL: URL, generationID: String
    ) throws {
        lock.lock()
        defer { lock.unlock() }
        try ensureEngineLocked().restoreInitialScriptMetaBackup(
            fileURL: fileURL, backupRootURL: backupRootURL, generationID: generationID
        )
    }

    public func clearScriptMetaBackups(fileURL: URL, backupRootURL: URL) throws {
        lock.lock()
        defer { lock.unlock() }
        try ensureEngineLocked().clearScriptMetaBackups(fileURL: fileURL, backupRootURL: backupRootURL)
    }

    public func resetScriptMetaBackupsWithCurrentAsInitial(
        fileURL: URL,
        backupRootURL: URL
    ) throws -> ScriptMetaBackupRecord {
        lock.lock()
        defer { lock.unlock() }
        return try ensureEngineLocked().resetScriptMetaBackupsWithCurrentAsInitial(
            fileURL: fileURL,
            backupRootURL: backupRootURL
        )
    }

    public func pollWatchChanges(dirtyOnly: Bool = false) throws -> ScriptMetaScanResult? {
        lock.lock()
        defer { lock.unlock() }
        guard let engine else { return nil }
        return try engine.pollWatchChanges(dirtyOnly: dirtyOnly)
    }
}

nonisolated final class SmkInputStringArena: @unchecked Sendable {
    private var allocations: [(pointer: UnsafeMutablePointer<UInt8>, count: Int)] = []

    func slice(_ value: String?) -> SmkUtf8Slice {
        guard let value, !value.isEmpty else {
            return SmkUtf8Slice()
        }
        var mutableValue = value
        return mutableValue.withUTF8 { buffer in
            guard let baseAddress = buffer.baseAddress else {
                return SmkUtf8Slice()
            }
            let pointer = UnsafeMutablePointer<UInt8>.allocate(capacity: buffer.count)
            pointer.initialize(from: baseAddress, count: buffer.count)
            allocations.append((pointer, buffer.count))
            return SmkUtf8Slice(ptr: UnsafePointer(pointer), len: buffer.count)
        }
    }

    deinit {
        for allocation in allocations {
            allocation.pointer.deinitialize(count: allocation.count)
            allocation.pointer.deallocate()
        }
    }
}
