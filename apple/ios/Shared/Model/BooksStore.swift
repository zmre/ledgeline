import Foundation
import Observation

/// Security-scoped access to an entry's folder (or file), held for as long as
/// the engine reading it lives, and released when this goes.
final class ScopedAccess: @unchecked Sendable {
    let url: URL
    private let scoped: Bool

    init(url: URL, scoped: Bool) {
        self.url = url
        self.scoped = scoped
    }

    deinit {
        if scoped { url.stopAccessingSecurityScopedResource() }
    }

    var path: String {
        self.url.path(percentEncoded: false)
    }
}

enum BooksAccessError: LocalizedError {
    case accessDenied(String)
    case bookmarkUnresolvable(String)
    case notInside(file: String, folder: String)
    /// This app has no bookmark that resolves: "Allow Access…".
    case needsAccess(String)

    var errorDescription: String? {
        let app = Self.appName
        return switch self {
        case let .accessDenied(path):
            "iOS no longer lets \(app) read \(path). Allow access again to restore it."
        case let .bookmarkUnresolvable(reason):
            "\(app) could not find this any more (\(reason)). Allow access again to restore it."
        case let .notInside(file, folder):
            "\(file) is not inside \(folder). Pick the folder that contains the journal."
        case let .needsAccess(name):
            "\(app) needs your permission to read \(name). Pick its folder once to allow it."
        }
    }

    /// Whether picking the folder (or file) again is the fix.
    var wantsAccess: Bool {
        if case .notInside = self { return false }
        return true
    }

    private static var appName: String {
        (Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String) ?? "This app"
    }
}

/// The saved entries, persisted as JSON in the App Group's defaults
/// (`SharedStorage`): the list both apps show. Bookmarks are per app;
/// the sample is per app; Face ID is per entry, shared.
///
/// The other app may change the list while this one is in the background, so
/// every change re-reads the stored list first (`mutate`) and the list is
/// re-read when the app comes back (`reload`).
@MainActor
@Observable
final class BooksStore {
    /// The entries this app lists, in the shared order.
    private(set) var ledgers: [SavedBooks] = []
    var lastError: String?
    /// Not an error: e.g. an "Open in Ledgeline" link to an entry this app
    /// cannot open yet.
    var notice: String?
    /// Entries whose bookmarks all failed to resolve this launch: their rows
    /// say "Allow access" even though a bookmark is stored.
    private(set) var unresolvable: Set<UUID> = []

    let storage: SharedStorage
    private let config: ShellConfig
    private let bundleID = SharedStorage.bundleID
    /// Every entry, including other apps' samples (kept, never shown here).
    private var all: [SavedBooks] = []
    private let sampleSeededKey = "ledgeline.sampleSeeded"

    init(config: ShellConfig) {
        self.config = config
        self.storage = SharedStorage.resolve(config)
        self.reload()
        // Seed the sample once, so a first launch has something to open; a
        // removed sample stays removed (Add › Sample brings it back). Per
        // app, like the sample itself.
        if config.sample != nil, !UserDefaults.standard.bool(forKey: self.sampleSeededKey) {
            UserDefaults.standard.set(true, forKey: self.sampleSeededKey)
            if !self.hasSample { self.addSample() }
        }
    }

    func ledger(_ id: UUID) -> SavedBooks? {
        self.ledgers.first { $0.id == id }
    }

    var hasSample: Bool {
        self.ledgers.contains { $0.scope == .sample }
    }

    /// Whether the row should say "Allow access": no bookmark of this app's
    /// own, or none that resolved.
    func needsAccess(_ entry: SavedBooks) -> Bool {
        !entry.hasBookmark(for: self.bundleID) || self.unresolvable.contains(entry.id)
    }

    // MARK: Changes

    func addSample() {
        guard let sample = config.sample, !self.hasSample else { return }
        let entry = SavedBooks(
            id: UUID(), name: sample.name, scope: .sample, mainFile: sample.mainFile,
            location: sample.location, owner: self.bundleID
        )
        self.mutate { $0.insert(entry, at: 0) }
    }

    /// Remembers a journal file the picker (or Files) handed over. A file
    /// already in the list is not added twice (it gains this app's bookmark
    /// if it had none).
    @discardableResult
    func add(file url: URL) async -> SavedBooks? {
        let path = url.standardizedFileURL.path(percentEncoded: false)
        do {
            let bookmark = try await Self.makeBookmark(url)
            if let existing = all.first(where: { $0.scope == .file && $0.location == path }) {
                if existing.bookmarks[self.bundleID] == nil {
                    self.update(existing.id) { $0.bookmarks[self.bundleID] = bookmark }
                }
                return self.ledger(existing.id)
            }
            let entry = SavedBooks(
                id: UUID(), name: Self.displayName(url.lastPathComponent), scope: .file,
                mainFile: url.lastPathComponent, bookmarks: [self.bundleID: bookmark], location: path
            )
            self.mutate { $0.append(entry) }
            Log.info("ledger added: file \(path)")
            return entry
        } catch {
            self.lastError = "Could not remember that file: \(error.localizedDescription)"
            return nil
        }
    }

    /// Remembers a folder and the journal inside it (`mainFile`, relative).
    /// With `replacing`, the existing entry becomes this one, keeping its id
    /// and name (Grant Folder Access for a file whose journal has includes).
    /// Replacing drops the other apps' bookmarks: they were of the old file.
    @discardableResult
    func add(folder url: URL, mainFile: String, replacing id: UUID? = nil) async -> SavedBooks? {
        do {
            let bookmark = try await Self.makeBookmark(url)
            let location = url.appending(path: mainFile).standardizedFileURL.path(percentEncoded: false)
            if let id, self.all.contains(where: { $0.id == id }) {
                self.update(id) {
                    $0.scope = .folder
                    $0.mainFile = mainFile
                    $0.bookmarks = [self.bundleID: bookmark]
                    $0.location = location
                }
                Log.info("ledger \(id) now opens through its folder \(url.path(percentEncoded: false))")
                return self.ledger(id)
            }
            let entry = SavedBooks(
                id: UUID(), name: Self.displayName((mainFile as NSString).lastPathComponent), scope: .folder,
                mainFile: mainFile, bookmarks: [self.bundleID: bookmark], location: location
            )
            self.mutate { $0.append(entry) }
            Log.info("ledger added: folder \(url.path(percentEncoded: false)), main \(mainFile)")
            return entry
        } catch {
            self.lastError = "Could not remember that folder: \(error.localizedDescription)"
            return nil
        }
    }

    /// "Allow access": stores this app's bookmark of `url`, the folder
    /// (or, for a file entry, the journal) the owner picked for `id`. The
    /// entry's journal must be there; the location follows the pick.
    @discardableResult
    func grant(_ id: UUID, url: URL) async -> Bool {
        guard let entry = all.first(where: { $0.id == id }) else { return false }
        let journal = entry.scope == .folder ? url.appending(path: entry.mainFile) : url
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard FileManager.default.fileExists(atPath: journal.path(percentEncoded: false)) else {
            self.lastError = BooksAccessError.notInside(
                file: entry.mainFile, folder: url.lastPathComponent
            ).localizedDescription
            return false
        }
        do {
            let bookmark = try await Self.makeBookmark(url)
            let location = journal.standardizedFileURL.path(percentEncoded: false)
            self.update(id) {
                $0.bookmarks[self.bundleID] = bookmark
                $0.location = location
            }
            self.unresolvable.remove(id)
            Log.info("ledger \(id): access granted to this app at \(location)")
            return true
        } catch {
            self.lastError = "Could not remember that folder: \(error.localizedDescription)"
            return false
        }
    }

    /// Locate…: remembers `url`, the file or folder the user picked for the
    /// include `path` (its in-folder name, as the engine reported it), as
    /// this app's bookmark on the entry. Replaces any earlier pick for it, in
    /// every app (those bookmarks were of the old place).
    @discardableResult
    func locate(_ id: UUID, path: String, url: URL) async -> Bool {
        guard self.all.contains(where: { $0.id == id }) else { return false }
        do {
            let bookmark = try await Self.makeBookmark(url)
            self.update(id) { $0.setLocated(path, bookmark: bookmark, for: self.bundleID, replacing: true) }
            Log.info("ledger \(id): located \(path)")
            return true
        } catch {
            self.lastError = "Could not remember that location: \(error.localizedDescription)"
            return false
        }
    }

    /// Forgets the pick for `path` (both apps: the list is shared). The next
    /// open asks for it again if the journal still needs it.
    func forgetLocated(_ id: UUID, path: String) {
        self.update(id) { $0.removeLocated(path) }
        Log.info("ledger \(id): forgot located \(path)")
    }

    func rename(_ id: UUID, to name: String) {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        self.update(id) { $0.name = trimmed }
    }

    func setRequiresUnlock(_ id: UUID, _ required: Bool) {
        self.update(id) { $0.requireUnlock = required }
        Log.info("ledger \(id): require unlock \(required)")
    }

    func setLogWithoutUnlock(_ id: UUID, _ allowed: Bool) {
        self.update(id) { $0.logWithoutUnlock = allowed ? true : nil }
        Log.info("ledger \(id): log without unlock \(allowed)")
    }

    func setAllowInWidgets(_ id: UUID, _ allowed: Bool) {
        self.update(id) { $0.allowInWidgets = allowed }
        Log.info("ledger \(id): allow in widgets \(allowed)")
    }

    /// Forgets an entry (in both apps: the list is shared) and deletes this
    /// app's scratch folder for it. The journal itself is never touched (nor
    /// is the sample's copy in Documents).
    func remove(_ id: UUID) {
        self.mutate { $0.removeAll { $0.id == id } }
        let cache = AppPaths.cacheFolder(for: id)
        Task.detached(priority: .utility) {
            try? FileManager.default.removeItem(at: cache)
        }
    }

    // MARK: Opening

    /// Resolves the entry's bookmark and starts security-scoped access. Off
    /// the main thread: resolving can wait on the file provider. This app's
    /// own bookmark first; failing that, the other app's (it may not
    /// resolve here, so the log says whether it did), which, when it resolves,
    /// is turned into a bookmark of this app's own. A stale bookmark is
    /// re-saved. No bookmark that resolves is `BooksAccessError.needsAccess`
    /// (or the own bookmark's own failure).
    /// Keeps `location` where the bookmark last resolved: the other app's
    /// "Allow access" picker opens there (`SavedBooks.savedFolder`), and
    /// entries migrated from before the App Group had none. `url` is the
    /// granted folder (`.folder`) or the journal itself (`.file`).
    private func recordLocation(of entry: SavedBooks, at url: URL) {
        let journal = entry.scope == .folder ? url.appending(path: entry.mainFile) : url
        let location = journal.standardizedFileURL.path(percentEncoded: false)
        guard location != entry.location else { return }
        Log.info("ledger \(entry.id): location recorded")
        self.update(entry.id) { $0.location = location }
    }

    func access(_ entry: SavedBooks) async throws -> ScopedAccess {
        if entry.scope == .sample {
            guard let sample = config.sample else { throw BooksAccessError.needsAccess(entry.name) }
            let folder = AppPaths.sampleFolder
            try await sample.install(folder)
            // An entry saved by an earlier version names that version's
            // journal (Ledgeline's was sample.journal): keep it current.
            if entry.mainFile != sample.mainFile || entry.location != sample.location {
                self.update(entry.id) {
                    $0.mainFile = sample.mainFile
                    $0.location = sample.location
                }
            }
            return ScopedAccess(url: folder, scoped: false)
        }
        var ownFailure: Error?
        if let own = entry.bookmarks[self.bundleID] {
            do {
                let (access, fresh) = try await Task.detached(priority: .userInitiated) {
                    try Self.resolve(own)
                }.value
                if let fresh {
                    Log.info("bookmark stale for ledger \(entry.id); refreshed")
                    self.update(entry.id) { $0.bookmarks[self.bundleID] = fresh }
                }
                self.recordLocation(of: entry, at: access.url)
                self.unresolvable.remove(entry.id)
                return access
            } catch {
                ownFailure = error
                Log.info("ledger \(entry.id): own bookmark did not resolve: \(error.localizedDescription)")
            }
        }
        for (app, data) in entry.otherBookmarks(than: self.bundleID) {
            do {
                let (access, _) = try await Task.detached(priority: .userInitiated) {
                    try Self.resolve(data)
                }.value
                Log.info("ledger \(entry.id): \(app)'s bookmark resolved in this app")
                if let mine = try? await Self.makeBookmark(access.url) {
                    self.update(entry.id) { $0.bookmarks[self.bundleID] = mine }
                }
                self.recordLocation(of: entry, at: access.url)
                self.unresolvable.remove(entry.id)
                return access
            } catch {
                Log.info("ledger \(entry.id): \(app)'s bookmark did not resolve here: "
                    + "\(error.localizedDescription)")
            }
        }
        self.unresolvable.insert(entry.id)
        throw ownFailure ?? BooksAccessError.needsAccess(entry.name)
    }

    /// Resolves the entry's located includes (`SavedBooks.located`) and
    /// starts access to each, for the session's lifetime: in-folder name →
    /// access. This app's bookmark first, then the other app's, which,
    /// when it resolves, becomes a bookmark of this app's own; a stale one is
    /// re-saved. A pick that resolves nowhere is left out — the engine then
    /// asks for it again, and Locate… replaces it. Folder entries only.
    func locatedAccess(_ entry: SavedBooks) async -> [String: ScopedAccess] {
        guard entry.scope == .folder else { return [:] }
        var resolved: [String: ScopedAccess] = [:]
        for path in entry.locatedPaths {
            for (app, data) in entry.locatedBookmarks(path, for: self.bundleID) {
                do {
                    let (access, fresh) = try await Task.detached(priority: .userInitiated) {
                        try Self.resolve(data)
                    }.value
                    if app == self.bundleID, let fresh {
                        self.update(entry.id) {
                            $0.setLocated(path, bookmark: fresh, for: self.bundleID, replacing: false)
                        }
                    } else if app != self.bundleID, let mine = try? await Self.makeBookmark(access.url) {
                        Log.info("ledger \(entry.id): \(app)'s pick for \(path) resolved in this app")
                        self.update(entry.id) {
                            $0.setLocated(path, bookmark: mine, for: self.bundleID, replacing: false)
                        }
                    }
                    resolved[path] = access
                    break
                } catch {
                    Log.info("ledger \(entry.id): pick for \(path) (\(app)) did not resolve: "
                        + "\(error.localizedDescription)")
                }
            }
        }
        return resolved
    }

    nonisolated static func resolve(_ bookmark: Data) throws -> (ScopedAccess, Data?) {
        var isStale = false
        let url: URL
        do {
            url = try URL(resolvingBookmarkData: bookmark, options: [], relativeTo: nil, bookmarkDataIsStale: &isStale)
        } catch {
            throw BooksAccessError.bookmarkUnresolvable(error.localizedDescription)
        }
        let scoped = url.startAccessingSecurityScopedResource()
        let access = ScopedAccess(url: url, scoped: scoped)
        guard FileManager.default.isReadableFile(atPath: access.path) else {
            throw BooksAccessError.accessDenied(access.path)
        }
        let fresh = isStale
            ? try? url.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
            : nil
        return (access, fresh)
    }

    nonisolated static func makeBookmark(_ url: URL) async throws -> Data {
        try await Task.detached(priority: .userInitiated) {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            return try url.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
        }.value
    }

    /// `2026.journal` → `2026`.
    nonisolated static func displayName(_ fileName: String) -> String {
        let stem = (fileName as NSString).deletingPathExtension
        return stem.isEmpty ? fileName : stem
    }

    // MARK: Persistence

    /// Re-reads the stored list (the other app may have changed it).
    func reload() {
        if let stored = self.readStored() {
            self.all = stored
        }
        self.publish()
    }

    /// One change: re-read what is stored, apply `change`, save, publish.
    private func mutate(_ change: (inout [SavedBooks]) -> Void) {
        var list = self.readStored() ?? self.all
        change(&list)
        self.all = list
        self.save()
        self.publish()
        self.clearWidgets()
    }

    /// Books that were removed, or may no longer show in widgets, leave
    /// nothing there: whichever app it was done in, and at once.
    private func clearWidgets() {
        let allowed = Set(self.all.filter(\.allowsWidgets).map(\.id))
        for id in WidgetFolders(group: AppGroup.identifier)?.empty(except: allowed) ?? [] {
            Log.info("ledger \(id): its widget files could not all be deleted")
        }
    }

    private func update(_ id: UUID, _ change: (inout SavedBooks) -> Void) {
        self.mutate { list in
            guard let index = list.firstIndex(where: { $0.id == id }) else { return }
            change(&list[index])
        }
    }

    /// The stored list in the shared format (`nil` when unreadable, logged).
    private func readStored() -> [SavedBooks]? {
        let data = self.storage.defaults.data(forKey: self.storage.listKey)
        guard let list = BooksMigration.decode(data) else {
            Log.info("ledger list unreadable, keeping what is in memory")
            return nil
        }
        return list.map { $0.adopted(by: self.bundleID) }
    }

    private func publish() {
        let visible = self.all.filter { $0.isVisible(to: self.bundleID) && self.config.scopes.contains($0.scope) }
        if visible != self.ledgers { self.ledgers = visible }
    }

    private func save() {
        do {
            try self.storage.defaults.set(JSONEncoder().encode(self.all), forKey: self.storage.listKey)
        } catch {
            Log.info("ledger list not saved: \(error)")
        }
    }
}
