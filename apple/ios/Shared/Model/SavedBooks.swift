import Foundation

// The saved-books list both apps share,
// and the pure parts of moving Ledgeline's pre-App-Group list into it.
// Foundation only: LedgelineTests compiles this file directly.

/// A saved entry: a journal file the user granted, a folder plus the journal
/// inside it, or an app's sample. One list, shared through the App Group;
/// access is per app (`bookmarks`).
struct SavedBooks: Identifiable, Codable, Hashable {
    enum Scope: String, Codable, Hashable {
        /// The bookmark is the folder; `mainFile` is relative to it.
        case folder
        /// The bookmark is the journal file itself (`mainFile` is its name).
        /// Its `include`s are out of reach: opening one that has any asks
        /// for the folder.
        case file
        /// An app's sample journal, written into its Documents/Sample on
        /// every open. Shown only in the app that owns it (`owner`).
        case sample
    }

    var id: UUID
    /// Shown in the list and as the bar's subtitle. Starts as the journal's
    /// name; the user can rename it.
    var name: String
    var scope: Scope
    /// The journal, relative to the folder (`scope == .folder`), or its file
    /// name.
    var mainFile: String
    /// Plain `bookmarkData()` of the granted URL, per app (bundle id → data):
    /// a bookmark one app made may not resolve in the other.
    /// (On iOS a plain bookmark of a security-scoped URL carries the grant.)
    /// Empty for a sample.
    var bookmarks: [String: Data] = [:]
    /// Where the journal was when last granted (a plain path), for the
    /// list's second line and as the folder picker's starting point when an
    /// app needs its own access (`savedFolder`).
    var location: String
    /// Face ID / Touch ID / passcode before opening. Shared by both
    /// apps. `nil` (an entry saved before the setting existed) means on.
    var requireUnlock: Bool? = nil
    /// Reporter's log sheet may write to a locked entry without asking for
    /// Face ID; it shows none of what the books hold. `nil` means no.
    var logWithoutUnlock: Bool? = nil
    /// Reporter may show their numbers and names outside the app: widgets, the
    /// icon's quick actions, Siri. `nil`: only when they don't ask for Face ID.
    var allowInWidgets: Bool? = nil
    /// The bundle id of the app whose sample this is; `nil` otherwise.
    var owner: String? = nil
    /// Files and folders the journal includes from OUTSIDE the granted folder
    /// (a symlink out of it, or a link iCloud did not sync), located by the
    /// user with the picker: in-folder name (the include's path relative to
    /// the folder, `shared.journal`, `archive`) → per-app bookmark of the
    /// pick (bundle id → data, as `bookmarks`: one app's bookmark may not
    /// resolve in the other). Passed to the engine on open, which reads
    /// and writes those includes where the picks are. Folder entries only.
    /// Absent in entries saved before it existed (decoded as empty).
    var located: [String: [String: Data]] = [:]
    /// The single `bookmark` of the pre-App-Group format (Ledgeline only),
    /// whose app is not recorded in the entry: `adopted(by:)`
    /// files it under the app that read it. Decoded, never encoded.
    var legacyBookmark: Data? = nil

    private enum CodingKeys: String, CodingKey {
        case id, name, scope, mainFile, bookmarks, location, requireUnlock, owner, located, logWithoutUnlock
        case allowInWidgets
        case legacyBookmark = "bookmark"
    }

    init(
        id: UUID, name: String, scope: Scope, mainFile: String, bookmarks: [String: Data] = [:],
        location: String, requireUnlock: Bool? = nil, owner: String? = nil
    ) {
        self.id = id
        self.name = name
        self.scope = scope
        self.mainFile = mainFile
        self.bookmarks = bookmarks
        self.location = location
        self.requireUnlock = requireUnlock
        self.owner = owner
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try container.decode(UUID.self, forKey: .id)
        self.name = try container.decode(String.self, forKey: .name)
        self.scope = try container.decode(Scope.self, forKey: .scope)
        self.mainFile = try container.decode(String.self, forKey: .mainFile)
        self.bookmarks = try container.decodeIfPresent([String: Data].self, forKey: .bookmarks) ?? [:]
        self.location = try container.decodeIfPresent(String.self, forKey: .location) ?? ""
        self.requireUnlock = try container.decodeIfPresent(Bool.self, forKey: .requireUnlock)
        self.owner = try container.decodeIfPresent(String.self, forKey: .owner)
        self.logWithoutUnlock = try container.decodeIfPresent(Bool.self, forKey: .logWithoutUnlock)
        self.allowInWidgets = try container.decodeIfPresent(Bool.self, forKey: .allowInWidgets)
        self.located = try container.decodeIfPresent([String: [String: Data]].self, forKey: .located) ?? [:]
        self.legacyBookmark = try container.decodeIfPresent(Data.self, forKey: .legacyBookmark)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(self.id, forKey: .id)
        try container.encode(self.name, forKey: .name)
        try container.encode(self.scope, forKey: .scope)
        try container.encode(self.mainFile, forKey: .mainFile)
        try container.encode(self.bookmarks, forKey: .bookmarks)
        try container.encode(self.location, forKey: .location)
        try container.encodeIfPresent(self.requireUnlock, forKey: .requireUnlock)
        try container.encodeIfPresent(self.owner, forKey: .owner)
        try container.encodeIfPresent(self.logWithoutUnlock, forKey: .logWithoutUnlock)
        try container.encodeIfPresent(self.allowInWidgets, forKey: .allowInWidgets)
        // Only when there is something: an entry without picks keeps the
        // exact shape it had before they existed.
        if !self.located.isEmpty {
            try container.encode(self.located, forKey: .located)
        }
    }

    /// Whether opening this entry, or coming back to it, asks the owner first.
    var requiresUnlock: Bool {
        self.requireUnlock ?? true
    }

    /// Whether their names and numbers may show outside the app.
    var allowsWidgets: Bool {
        self.allowInWidgets ?? !self.requiresUnlock
    }

    /// Whether an entry may be written with no Face ID in between.
    var logsDirectly: Bool {
        !self.requiresUnlock || self.logWithoutUnlock == true
    }

    /// Whether `bundleID`'s app lists this entry: everything but another
    /// app's sample.
    func isVisible(to bundleID: String) -> Bool {
        self.scope != .sample || self.owner == nil || self.owner == bundleID
    }

    /// Whether `bundleID`'s app has a bookmark of its own (a sample needs none).
    func hasBookmark(for bundleID: String) -> Bool {
        self.scope == .sample || self.bookmarks[bundleID] != nil
    }

    /// The other apps' bookmarks, in a stable order: what `bundleID`'s app
    /// tries when it has none of its own.
    func otherBookmarks(than bundleID: String) -> [(app: String, data: Data)] {
        self.bookmarks.filter { $0.key != bundleID }.sorted { $0.key < $1.key }.map { (app: $0.key, data: $0.value) }
    }

    /// The in-folder names located so far, sorted.
    var locatedPaths: [String] {
        self.located.keys.sorted()
    }

    /// The bookmarks to try for the pick at `path`, `bundleID`'s own first,
    /// then the other apps' in a stable order (they may not resolve).
    func locatedBookmarks(_ path: String, for bundleID: String) -> [(app: String, data: Data)] {
        guard let picks = self.located[path] else { return [] }
        let own = picks[bundleID].map { [(app: bundleID, data: $0)] } ?? []
        let others = picks.filter { $0.key != bundleID }.sorted { $0.key < $1.key }
            .map { (app: $0.key, data: $0.value) }
        return own + others
    }

    /// Records `bundleID`'s bookmark of the pick for `path`. A pick made
    /// again replaces every app's old one: they were bookmarks of the old
    /// place.
    mutating func setLocated(_ path: String, bookmark: Data, for bundleID: String, replacing: Bool) {
        if replacing || self.located[path] == nil {
            self.located[path] = [bundleID: bookmark]
        } else {
            self.located[path]?[bundleID] = bookmark
        }
    }

    /// Forgets the pick for `path`, in every app.
    mutating func removeLocated(_ path: String) {
        self.located[path] = nil
    }

    /// The folder the picker opens at when this app needs its own access:
    /// the granted folder (`.folder`), or the one holding the journal
    /// (`.file`). From the last-known `location`; `nil` for a sample or an
    /// entry with no location.
    var savedFolder: URL? {
        guard self.scope != .sample, self.location.hasPrefix("/") else { return nil }
        let journal = URL(filePath: self.location)
        switch self.scope {
        case .file, .sample:
            return journal.deletingLastPathComponent()
        case .folder:
            let depth = self.mainFile.split(separator: "/").count
            var folder = journal
            for _ in 0 ..< max(depth, 1) {
                folder = folder.deletingLastPathComponent()
            }
            return folder
        }
    }

    /// This entry in the shared format, read by `bundleID`'s app: a legacy
    /// single bookmark becomes that app's (never replacing one it already
    /// has), and a sample with no owner becomes its sample.
    func adopted(by bundleID: String) -> SavedBooks {
        var entry = self
        if let legacy = entry.legacyBookmark, entry.bookmarks[bundleID] == nil {
            entry.bookmarks[bundleID] = legacy
        }
        entry.legacyBookmark = nil
        if entry.scope == .sample, entry.owner == nil {
            entry.owner = bundleID
            entry.bookmarks = [:]
        }
        return entry
    }
}

/// Moving an app's pre-App-Group list into the shared one.
enum BooksMigration {
    /// `legacy` (this app's old list) merged into `shared` (the group's).
    /// Never overwrites the group's data: an entry already there (same id)
    /// keeps everything it has and only gains this app's bookmark when it
    /// had none for this app. New entries are appended in their old order.
    /// An owned sample already in the group wins over the legacy one.
    /// Running it again on its own output changes nothing.
    static func merge(legacy: [SavedBooks], into shared: [SavedBooks], bundleID: String) -> [SavedBooks] {
        var merged = shared.map { $0.adopted(by: bundleID) }
        for old in legacy.map({ $0.adopted(by: bundleID) }) {
            if let index = merged.firstIndex(where: { $0.id == old.id }) {
                if merged[index].bookmarks[bundleID] == nil, let mine = old.bookmarks[bundleID] {
                    merged[index].bookmarks[bundleID] = mine
                }
                continue
            }
            if old.scope == .sample, merged.contains(where: { $0.scope == .sample && $0.owner == old.owner }) {
                continue
            }
            merged.append(old)
        }
        return merged
    }

    /// Decodes a saved list; unreadable data is `nil`, absent data empty.
    static func decode(_ data: Data?) -> [SavedBooks]? {
        guard let data else { return [] }
        return try? JSONDecoder().decode([SavedBooks].self, from: data)
    }

    /// Copies every top-level item of `old` that `new` does not have yet into
    /// `new` (created if missing). Never overwrites, never deletes `old`.
    /// Returns the names copied. A missing `old` copies nothing.
    @discardableResult
    static func copyMissing(from old: URL, to new: URL, fileManager: FileManager = .default) throws -> [String] {
        guard let names = try? fileManager.contentsOfDirectory(atPath: old.path(percentEncoded: false)) else {
            return []
        }
        try fileManager.createDirectory(at: new, withIntermediateDirectories: true)
        var copied: [String] = []
        for name in names.sorted() {
            let target = new.appending(path: name)
            if (try? fileManager.attributesOfItem(atPath: target.path(percentEncoded: false))) != nil { continue }
            try fileManager.copyItem(at: old.appending(path: name), to: target)
            copied.append(name)
        }
        return copied
    }
}

/// Links other apps open this one with: `<scheme>://open?books=<id>`.
enum AppLink {
    /// The books id `url` asks to open; `nil` when `url` is not such a link
    /// (another scheme, another action, no or a malformed id).
    static func booksID(in url: URL, scheme: String) -> UUID? {
        guard url.scheme?.lowercased() == scheme.lowercased(), url.host()?.lowercased() == "open",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let value = items.first(where: { $0.name == "books" })?.value
        else { return nil }
        return UUID(uuidString: value)
    }

    /// Whether `url` uses `scheme` at all (a malformed link still belongs to
    /// this app, and gets a message rather than being taken for a document).
    static func isAppLink(_ url: URL, scheme: String) -> Bool {
        url.scheme?.lowercased() == scheme.lowercased()
    }

    /// The link that opens `id` in the app answering `scheme`.
    static func url(scheme: String, booksID id: UUID) -> URL {
        URL(string: "\(scheme)://open?books=\(id.uuidString)")!
    }
}
