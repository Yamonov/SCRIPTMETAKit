import Foundation

public nonisolated struct ScriptMetaKitPersistentCacheStore: Sendable {
    public static let defaultMaximumCacheBytes = 64 * 1024 * 1024

    public var directoryURL: URL
    public var maximumCacheBytes: Int

    public init(
        directoryURL: URL,
        maximumCacheBytes: Int = Self.defaultMaximumCacheBytes
    ) {
        self.directoryURL = directoryURL
        self.maximumCacheBytes = maximumCacheBytes
    }

    public var validatedMaximumCacheBytes: UInt64? {
        guard maximumCacheBytes > 0,
              maximumCacheBytes <= Int(ScriptMetaKitEngine.maximumCacheFileBytes) else {
            return nil
        }
        return UInt64(maximumCacheBytes)
    }

    public static func applicationSupport(
        bundleIdentifier: String,
        maximumCacheBytes: Int = Self.defaultMaximumCacheBytes,
        fileManager: FileManager = .default
    ) -> ScriptMetaKitPersistentCacheStore? {
        guard let baseURL = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
            return nil
        }
        return ScriptMetaKitPersistentCacheStore(
            directoryURL: baseURL.appendingPathComponent(bundleIdentifier, isDirectory: true),
            maximumCacheBytes: maximumCacheBytes
        )
    }

    public func readableCacheFileURL(scope: ScriptMetaCacheScope) -> URL? {
        let url = cacheFileURL(scope: scope)
        if isReadableCacheFile(url) {
            return url
        }
        if scope == .root {
            let legacyURL = legacyRootCacheFileURL()
            return isReadableCacheFile(legacyURL) ? legacyURL : nil
        }
        return nil
    }

    public func writableCacheFileURL(scope: ScriptMetaCacheScope) -> URL {
        cacheFileURL(scope: scope)
    }

    public func enforceSizeLimit(scope: ScriptMetaCacheScope) {
        guard let maximumCacheBytes = validatedMaximumCacheBytes else { return }
        var urls = [cacheFileURL(scope: scope)]
        if scope == .root {
            urls.append(legacyRootCacheFileURL())
        }
        for url in urls {
            guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
                  values.isRegularFile == true,
                  let fileSize = values.fileSize,
                  UInt64(fileSize) > maximumCacheBytes else {
                continue
            }
            try? FileManager.default.removeItem(at: url)
        }
    }

    public func remove(scope: ScriptMetaCacheScope) {
        try? FileManager.default.removeItem(at: cacheFileURL(scope: scope))
        if scope == .root {
            try? FileManager.default.removeItem(at: legacyRootCacheFileURL())
        }
    }

    private func cacheFileURL(scope: ScriptMetaCacheScope) -> URL {
        directoryURL.appendingPathComponent(fileName(scope: scope), isDirectory: false)
    }

    private func fileName(scope: ScriptMetaCacheScope) -> String {
        switch scope {
        case .catalog:
            "ScriptMetaKitCatalogCache.cache"
        case .fileList:
            "ScriptMetaKitFileListCache.cache"
        case .all:
            "ScriptMetaKitCache.cache"
        case .root:
            "ScriptMetaKitFileListCache.cache"
        }
    }

    private func legacyRootCacheFileURL() -> URL {
        directoryURL.appendingPathComponent("ScriptMetaKitRootCache.cache", isDirectory: false)
    }

    private func isReadableCacheFile(_ url: URL) -> Bool {
        guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
              values.isRegularFile == true,
              let fileSize = values.fileSize else {
            return false
        }
        return fileSize <= maximumCacheBytes
    }
}


extension ScriptMetaCacheConfiguration {
    // The native loader needs resident storage for a persistent snapshot.
    var canUsePersistentStore: Bool { enabled && memoryCache && persistentCache }
}
