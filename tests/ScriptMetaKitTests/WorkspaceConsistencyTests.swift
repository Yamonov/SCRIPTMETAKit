import Foundation
import XCTest
import ScriptMetaKit

final class WorkspaceConsistencyTests: XCTestCase {
    private func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("ScriptMetaConsistency-\(UUID())", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        addTeardownBlock { try FileManager.default.removeItem(at: url) }
        return url
    }

    private func writeScript(_ id: String, in root: URL, distribution: URL? = nil) throws -> URL {
        let script = root.appendingPathComponent("\(id).jsx")
        let link = distribution.map { "Meta-URL=\($0.absoluteString)\n" } ?? ""
        let contents = "/*\nSCRIPTMETA-BEGIN\nScript-ID=example.\(id)\nVersion=1.0\n\(link)SCRIPTMETA-END\n*/\n"
        try Data(contents.utf8).write(to: script)
        return script
    }

    func testBackupIdentitySurvivesGapsAndCannotResetFromALaterCopy() async throws {
        let root = try directory()
        let backups = try directory()
        let file = try writeScript("edit", in: root)
        let engine = ScriptMetaKitEngine()
        let first = try await engine.createScriptMetaBackup(fileURL: file, backupRootURL: backups)
        let second = try await engine.createScriptMetaBackup(fileURL: file, backupRootURL: backups)
        let all = try await engine.scriptMetaBackupGenerations(fileURL: file, backupRootURL: backups)
        XCTAssertEqual(all.filter(\.isInitial).map(\.id), [first.id])
        let initial = URL(fileURLWithPath: first.backupFilePath)
        let missing = root.appendingPathComponent("saved")
        try FileManager.default.moveItem(at: initial, to: missing)
        let remaining = try await engine.scriptMetaBackupGenerations(fileURL: file, backupRootURL: backups)
        XCTAssertEqual(remaining.first?.id, second.id)
        XCTAssertFalse(remaining.contains(where: \.isInitial))
        let current = Data("latest".utf8)
        try current.write(to: file)
        do {
            try await engine.restoreInitialScriptMetaBackup(fileURL: file, backupRootURL: backups, generationID: second.id)
            XCTFail("Missing original must not promote the next generation")
        } catch is ScriptMetaKitError {}
        XCTAssertEqual(try Data(contentsOf: file), current)
        try FileManager.default.moveItem(at: missing, to: initial)
        let original = try Data(contentsOf: initial)
        try await engine.restoreInitialScriptMetaBackup(fileURL: file, backupRootURL: backups, generationID: first.id)
        XCTAssertEqual(try Data(contentsOf: file), original)
        let empty = try await engine.scriptMetaBackupGenerations(fileURL: file, backupRootURL: backups)
        XCTAssertTrue(empty.isEmpty)
    }

    func testIndependentEnginesRejectOneStaleCommit() async throws {
        let file = try writeScript("commit", in: directory())
        let backups = try directory()
        let a = ScriptMetaKitEngine()
        let b = ScriptMetaKitEngine()
        let left = try await a.beginScriptMetadataEditSession(fileURL: file)
        let right = try await b.beginScriptMetadataEditSession(fileURL: file)
        @Sendable func commit(_ engine: ScriptMetaKitEngine, _ session: ScriptMetadataEditSession,
                              version: String) async throws -> String? {
            var draft = session.draft
            draft.version = version
            do {
                let result = try await engine.commitScriptMetadataEditSession(session, draft: draft, backupRootURL: backups)
                return try XCTUnwrap(result.backup?.id)
            } catch ScriptMetaKitError.sourceConflict { return nil }
        }
        async let savedA = commit(a, left, version: "1.1")
        async let savedB = commit(b, right, version: "1.2")
        let results = try await [savedA, savedB]
        let ids = results.compactMap { $0 }
        XCTAssertEqual(ids.count, 1)
        let entries = try await a.scriptMetaBackupGenerations(fileURL: file, backupRootURL: backups)
        XCTAssertEqual(entries.filter { !$0.isCurrentFile }.map(\.id), ids)
    }

    func testRefreshingOneViewLeavesTheOtherPendingInEitherOrder() async throws {
        for first in [ScriptMetaScanMode.metadataOnly, .fileListOnly] {
            let root = try directory()
            let registration = ScriptMetaKitRoot(rootID: "r", url: root, watchPolicy: .allRegistered)
            let workspace = ScriptMetaKitWorkspace()
            _ = try writeScript("a", in: root)
            _ = try await workspace.scanRoots([registration], replacingGroup: "group", rootIDs: ["r"], mode: .fileListAndMetadata)
            let newFile = try writeScript("b", in: root)
            try await workspace.notifyChangedPaths([newFile])
            _ = try await workspace.refreshDirtyRoots(mode: first)
            let partial = try await workspace.cachedScanResult(rootIDs: ["r"], mode: .fileListAndMetadata)
            XCTAssertEqual(partial.roots.first?.isDirty, true)
            let files = try await workspace.cachedFileListStates(rootIDs: ["r"], cacheScope: nil)
            XCTAssertEqual(files["r"]?.isFullyCurrent, first == .fileListOnly)
            let result = try await workspace.refreshDirtyRoots(mode: .fileListAndMetadata)
            XCTAssertEqual(result.fileListSnapshots.first?.children?.count, 2)
            XCTAssertEqual(result.catalogSnapshot?.fileItems.count, 2)
            XCTAssertEqual(result.roots.first?.isDirty, false)
        }
    }

    func testDisablingMemoryDoesNotDeletePersistentFiles() async throws {
        let root = try directory()
        _ = try writeScript("cached", in: root)
        let store = ScriptMetaKitPersistentCacheStore(directoryURL: try directory())
        let registration = ScriptMetaKitRoot(rootID: "a", url: root)
        let workspace = ScriptMetaKitWorkspace(configuration: .init(cacheStore: store))
        _ = try await workspace.scanRoots([registration], replacingGroup: "g", rootIDs: ["a"],
                                          mode: .fileListOnly, cacheScope: .fileList)
        let url = store.writableCacheFileURL(scope: .fileList)
        let data = try Data(contentsOf: url)
        var config = try await workspace.engineConfiguration()
        config.cache.memoryCache = false
        _ = try await workspace.applyConfiguration(config)
        try await workspace.registerRoots([registration], replacingGroup: "g", cacheScope: .fileList)
        XCTAssertEqual(try Data(contentsOf: url), data)
        config.cache.memoryCache = true
        _ = try await workspace.applyConfiguration(config)
        let loaded = try await workspace.activateFileListRoot("a")
        XCTAssertEqual(loaded?.source, .persistentCache)
        XCTAssertFalse(try XCTUnwrap(loaded).isFullyCurrent)
    }

    func testCachedFailuresAreDistinctFromCurrentScanErrors() async throws {
        let engine = ScriptMetaKitEngine()
        let a = try directory()
        let b = try directory()
        let distribution = a.appendingPathComponent("update.txt")
        let contents = "SCRIPTMETA-DIST-BEGIN\nScript-ID=example.a\nLatest-Version=2.0\nSCRIPTMETA-DIST-END\n"
        try Data(contents.utf8).write(to: distribution)
        _ = try writeScript("a", in: a, distribution: distribution)
        _ = try writeScript("b", in: b, distribution: b.appendingPathComponent("missing.txt"))
        try await engine.setRoots([.init(rootID: "a", url: a), .init(rootID: "b", url: b)])
        _ = try await engine.scanRoots(rootIDs: ["a", "b"], mode: .metadataOnly, checkUpdates: true)
        let scoped = try await engine.cachedRoots(rootIDs: ["a"], mode: .metadataOnly)
        XCTAssertEqual(scoped.updateCheckResult?.operation?.failedUnits, 0)
        XCTAssertEqual(scoped.updateCheckResult?.operation?.totalUnits, 1)
        _ = try await engine.scanRoots(rootIDs: ["a"], mode: .metadataOnly, checkUpdates: true)
        let other = try await engine.cachedRoots(rootIDs: ["b"], mode: .metadataOnly)
        XCTAssertEqual(other.operation?.failedUnits, 0)
        XCTAssertEqual(other.updateCheckResult?.operation?.failedUnits, 1)
        XCTAssertEqual(other.updateCheckResult?.errorsByItemID.count, 1)
    }
}

#if os(macOS)
extension WorkspaceConsistencyTests {
    private final class FailureLog: @unchecked Sendable {
        private let lock = NSLock()
        private var ids = [String]()

        func receive(_ progress: UpdateCheckProgress) {
            guard progress.typedPhase == .failedItem, let id = progress.itemID else { return }
            lock.withLock { ids.append(id) }
        }

        var failures: [String] { lock.withLock { ids } }
    }

    func testGroupedProgressPreservesAliasAndSourceAfterEngineRestart() async throws {
        let parent = try directory()
        let target = try directory()
        let dist = try directory().appendingPathComponent("SCRIPTMETA.txt")
        let data = "SCRIPTMETA-DIST-BEGIN\nScript-ID=example.unrelated\nLatest-Version=2.0\nSCRIPTMETA-DIST-END\n"
        try Data(data.utf8).write(to: dist)
        let script = try writeScript("sample", in: target, distribution: dist)
        let alias = parent.appendingPathComponent("LinkedScripts")
        try URL.writeBookmarkData(target.bookmarkData(options: .suitableForBookmarkFile), to: alias)
        let paths = Set([script.path, alias.appendingPathComponent(script.lastPathComponent).path])

        for group in [false, true] {
            var configuration = ScriptMetaKitWorkspaceConfiguration()
            configuration.groupUpdateProgress = group
            let workspace = ScriptMetaKitWorkspace(configuration: configuration)
            for _ in 0..<2 {
                let events = FailureLog()
                let result = try await workspace.scanRoots(
                    [.init(rootID: "alias", url: parent), .init(rootID: "target", url: target)],
                    replacingGroup: "test", rootIDs: ["alias", "target"], mode: .metadataOnly,
                    checkUpdates: true, onProgress: { events.receive($0) })
                let updates = try XCTUnwrap(result.updateCheckResult)
                XCTAssertEqual(Set(result.fileItems.map(\.filePath)), paths)
                XCTAssertEqual(Set(result.fileItems.map(\.identityPath)).count, 1)
                XCTAssertEqual(result.allItems.count, 1)
                XCTAssertEqual(Set(updates.failuresByItemID.keys), paths)
                XCTAssertEqual(updates.operation?.failedUnits, 2)
                XCTAssertEqual(events.failures.count, group ? 1 : 2)
                XCTAssertTrue(Set(events.failures).isSubset(of: paths))
                await workspace.shutdown()
            }
        }
    }
}
#endif
