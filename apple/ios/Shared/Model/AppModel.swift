import Foundation
import Observation

/// A screen on the navigation stack.
enum Route: Hashable {
    case ledger(UUID)
}

/// App-wide state: the saved list, navigation, and the open session. Shared
/// by both apps; `config` is what makes it one or the other.
@MainActor
@Observable
final class AppModel {
    let config: ShellConfig
    let store: BooksStore
    let coordinator = FileCoordinatorBridge()
    let lock = AppLock()

    var path: [Route] = []
    /// The session on screen. One at a time: opening another closes it.
    private(set) var session: BooksSession?
    /// Why the entry on screen is not open: locked, or an error. `nil` while
    /// it opens and once it is.
    var openProblem: String?
    /// The app's log sheet is up (`ShellConfig.logs`): books that allow it
    /// open behind their cover without Face ID.
    var logSheetUp = false
    /// The page the next open starts on.
    private var nextPage: String?
    private static let lastBooksKey = "ledgeline.lastBooks"

    init(config: ShellConfig) {
        self.config = config
        self.store = BooksStore(config: config)
        #if DEBUG
            assert(FNV1a.selfCheck(), "FNV-1a 64 does not match the README's test vectors")
        #endif
    }

    // MARK: Sessions

    func open(_ ledger: SavedBooks) async throws -> BooksSession {
        if let previous = session {
            self.session = nil
            previous.close()
        }
        let opened = try await BooksSession.open(
            ledger, store: self.store, coordinator: self.coordinator, config: self.config
        )
        // Opening doesn't stop when its screen goes: by now other books may
        // be on screen, or open. These are nobody's then.
        guard !Task.isCancelled else {
            opened.close()
            throw CancellationError()
        }
        self.session = opened
        UserDefaults.standard.set(ledger.id.uuidString, forKey: Self.lastBooksKey)
        return opened
    }

    /// The books opened last in this app, while it can still read them.
    var lastBooks: SavedBooks? {
        UserDefaults.standard.string(forKey: Self.lastBooksKey).flatMap(UUID.init).flatMap(self.store.ledger)
            .flatMap { $0.hasBookmark(for: SharedStorage.bundleID) ? $0 : nil }
    }

    /// The books a request that names none is for: those on screen, else the
    /// last ones, else the only ones.
    var booksForRequest: SavedBooks? {
        if case let .ledger(id)? = path.last, let shown = store.ledger(id) { return shown }
        return self.lastBooks ?? (self.store.ledgers.count == 1 ? self.store.ledgers.first : nil)
    }

    /// Shows `books`, on `page` when one is named.
    func show(_ books: SavedBooks, page: String?) {
        if self.path == [.ledger(books.id)] {
            guard let page else { return }
            if let session { Task { await session.show(path: page) } } else { self.nextPage = page }
            return
        }
        self.nextPage = page
        self.lock.clear()
        self.path = [.ledger(books.id)]
    }

    /// The page to start on, once.
    func takeNextPage() -> String? {
        defer { self.nextPage = nil }
        return self.nextPage
    }

    /// At launch, before anything else was asked for.
    func reopenLastBooks() {
        guard self.config.reopensLastBooks, self.path.isEmpty, let last = lastBooks else { return }
        self.path = [.ledger(last.id)]
    }

    /// Logging into these books needs no Face ID, and the sheet is up for it.
    func logsWithoutUnlock(_ books: SavedBooks) -> Bool {
        self.logSheetUp && books.requiresUnlock && books.logWithoutUnlock == true
    }

    /// The log sheet closed: books it opened behind their cover are asked
    /// for now.
    func logSheetClosed() {
        self.logSheetUp = false
        if self.lock.locked { self.unlock() }
    }

    func close(_ closing: BooksSession) {
        guard self.session === closing else { return }
        self.session = nil
        closing.close()
    }

    /// Back to the ledger list.
    func showHome() {
        self.path = []
        self.lock.clear()
    }

    /// The ledger on screen asks for Face ID / passcode.
    var sessionRequiresUnlock: Bool {
        guard let session else { return false }
        return self.store.ledger(session.ledgerID)?.requiresUnlock ?? false
    }

    /// The on-screen ledger's name, for the unlock prompt.
    var sessionLedgerName: String {
        (self.session.flatMap { self.store.ledger($0.ledgerID) } ?? self.booksForRequest)?.name ?? self.config.displayName
    }

    /// A URL handed to the app: this app's link (`ShellConfig.appLinkScheme`),
    /// else a document.
    func openURL(_ url: URL) {
        if let scheme = config.appLinkScheme, AppLink.isAppLink(url, scheme: scheme) {
            self.openAppLink(url, scheme: scheme)
        } else {
            self.openDocument(url)
        }
    }

    /// `<scheme>://open?books=<id>` (the invoicer's Open in Ledgeline): opens
    /// that saved entry, over whatever is on screen. An id not in the list,
    /// or one this app cannot read yet, shows the list with a message instead.
    func openAppLink(_ url: URL, scheme: String) {
        guard let id = AppLink.booksID(in: url, scheme: scheme) else {
            Log.info("link: not an open link: \(url.host() ?? "-")")
            self.showHome()
            self.store.notice = "That link did not name any \(self.config.wording.itemNameLower) to open."
            return
        }
        self.store.reload()
        guard let entry = store.ledger(id) else {
            Log.info("link: open \(id): not in the list")
            self.showHome()
            self.store.notice = "That \(self.config.wording.itemNameLower) is not in "
                + "\(self.config.displayName)'s list."
            return
        }
        guard entry.hasBookmark(for: SharedStorage.bundleID) else {
            // Another app's grant may resolve here: the row's Allow
            // Access tries it before the picker.
            Log.info("link: open \(id): no access of this app's own yet")
            self.showHome()
            self.store.notice = "Allow \(self.config.displayName) to read \(entry.name): tap it below."
            return
        }
        Log.info("link: open \(id)")
        self.store.notice = nil
        // Already on screen: leave it (and its lock cover, if up) alone.
        guard self.path != [.ledger(id)] else { return }
        // Another entry: its screen asks for Face ID itself when it needs
        // to, as a tap on the list would.
        self.lock.clear()
        self.path = [.ledger(id)]
    }

    /// A journal handed to the app (Files' Open In, a tap on a .journal): saved
    /// to the list (once) and opened, over whatever is on screen.
    func openDocument(_ url: URL) {
        Log.info("document: open \(url.lastPathComponent)")
        Task {
            guard let ledger = await self.store.add(file: url) else { return }
            self.path = [.ledger(ledger.id)]
        }
    }

    // MARK: Lifecycle

    /// Back in the foreground (or the app switcher dismissed): pick up edits
    /// made elsewhere. Cheap when nothing changed.
    func didBecomeActive() {
        // The other app may have changed the shared list meanwhile.
        self.store.reload()
        self.lock.didBecomeActive(requiresUnlock: self.sessionRequiresUnlock)
        let logging = self.session.flatMap { self.store.ledger($0.ledgerID) }.map(self.logsWithoutUnlock) ?? false
        if self.lock.locked, !logging { self.unlock() }
        guard let session else { return }
        Task { await session.refresh(reason: "foreground") }
    }

    /// Off to the background: the relock clock starts.
    func didEnterBackground() {
        self.lock.didEnterBackground()
    }

    /// Ask the owner to lift the lock cover.
    func unlock() {
        let name = self.sessionLedgerName
        Task { await self.lock.unlock(reason: "Unlock \(name)") }
    }
}
