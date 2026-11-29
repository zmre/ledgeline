import Foundation

/// The App Group both apps belong to (plans/51-invoicer-ios.md, V2): the
/// saved-books list and the config folder live in it, so an entry added (or
/// a theme chosen) in one app shows in the other.
enum AppGroup {
    static let identifier = "group.com.zmre.ledgeline"
    /// The shared list's key in the group's defaults (JSON `[SavedBooks]`).
    static let listKey = "ledgeline.books.v1"
    /// Set in this app's standard defaults once its pre-group list and
    /// config folder were moved in.
    static let migratedKey = "ledgeline.appGroupMigration.v1"
}

/// Where the shared list and config folder are this launch: the App Group's
/// when its container resolves, else this app's own (an unsigned build, a
/// profile without the group), logged, so the app still works on its own.
struct SharedStorage {
    let defaults: UserDefaults
    let listKey: String
    /// `ui-prefs.toml` and the rest of the config (Rust's `configDir`).
    let configFolder: URL
    /// Whether this is the App Group's (shared with the other app).
    let isShared: Bool

    /// The group's storage, after this app's one-time migration into it; or
    /// the app's own pre-group storage when the group is unavailable.
    static func resolve(_ config: ShellConfig) -> SharedStorage {
        let fileManager = FileManager.default
        if let container = fileManager.containerURL(forSecurityApplicationGroupIdentifier: AppGroup.identifier),
           let defaults = UserDefaults(suiteName: AppGroup.identifier) {
            let storage = SharedStorage(
                defaults: defaults,
                listKey: AppGroup.listKey,
                configFolder: container.appending(
                    path: "Library/Application Support/Ledgeline", directoryHint: .isDirectory
                ),
                isShared: true
            )
            Log.info("app group: \(AppGroup.identifier) at \(container.path(percentEncoded: false))")
            storage.migrateIfNeeded(config)
            return storage
        }
        Log.info("app group: \(AppGroup.identifier) unavailable (no entitlement in this build?); "
            + "using this app's own list and config folder")
        return SharedStorage(
            defaults: .standard,
            listKey: config.legacyListKey ?? AppGroup.listKey,
            configFolder: config.legacyConfigFolder ?? AppPaths.ownConfigFolder,
            isShared: false
        )
    }

    /// Once per app: copies the app's pre-group config files into the
    /// group's config folder (only files the group does not have yet) and
    /// merges its pre-group list into the group's (`BooksMigration.merge`:
    /// the group's entries win). The old list and files stay where they were
    /// (the fallback above still reads them). Anything that fails is retried
    /// at the next launch; both steps are idempotent.
    private func migrateIfNeeded(_ config: ShellConfig) {
        guard let legacyKey = config.legacyListKey else { return }
        let standard = UserDefaults.standard
        guard !standard.bool(forKey: AppGroup.migratedKey) else { return }
        var complete = true

        if let old = config.legacyConfigFolder {
            do {
                let copied = try BooksMigration.copyMissing(from: old, to: self.configFolder)
                Log.info("app group: config folder migrated (\(copied.count) item(s) copied)")
            } catch {
                complete = false
                Log.info("app group: config folder not migrated: \(error.localizedDescription)")
            }
        }

        let legacyData = standard.data(forKey: legacyKey)
        if let legacy = BooksMigration.decode(legacyData) {
            if !legacy.isEmpty {
                if let shared = BooksMigration.decode(self.defaults.data(forKey: self.listKey)) {
                    let merged = BooksMigration.merge(legacy: legacy, into: shared, bundleID: Self.bundleID)
                    do {
                        try self.defaults.set(JSONEncoder().encode(merged), forKey: self.listKey)
                        let saved = BooksMigration.decode(self.defaults.data(forKey: self.listKey))
                        if saved?.count == merged.count {
                            Log.info("app group: \(legacy.count) saved entr(ies) migrated "
                                + "(\(merged.count - shared.count) new)")
                        } else {
                            complete = false
                            Log.info("app group: list migration did not read back; will retry")
                        }
                    } catch {
                        complete = false
                        Log.info("app group: list not migrated: \(error)")
                    }
                } else {
                    // Never overwrite a list another app wrote and this one
                    // cannot read (a newer format): leave both alone.
                    complete = false
                    Log.info("app group: the group's list is unreadable; not migrating into it")
                }
            }
        } else {
            // Unreadable before the update too (the old code started empty):
            // nothing to carry over. Kept in place regardless.
            Log.info("app group: the old list is unreadable; nothing migrated")
        }

        if complete {
            standard.set(true, forKey: AppGroup.migratedKey)
        }
    }

    /// This app's key in `SavedBooks.bookmarks`.
    static var bundleID: String {
        Bundle.main.bundleIdentifier ?? "unknown"
    }
}

/// Where the app keeps things of its own (per app, never shared).
enum AppPaths {
    /// The app's sample journal, under Documents so it is writable and shows
    /// up in Files (UIFileSharingEnabled).
    static var sampleFolder: URL {
        URL.documentsDirectory.appending(path: "Sample", directoryHint: .isDirectory)
    }

    /// Per-entry scratch (dropped statements' staging area). Per app.
    static func cacheFolder(for id: UUID) -> URL {
        URL.cachesDirectory.appending(path: "ledgers/\(id.uuidString)", directoryHint: .isDirectory)
    }

    /// The app's own config folder: where Ledgeline kept `ui-prefs.toml`
    /// before the App Group, and the fallback without one.
    static var ownConfigFolder: URL {
        URL.applicationSupportDirectory.appending(path: "Ledgeline", directoryHint: .isDirectory)
    }
}
