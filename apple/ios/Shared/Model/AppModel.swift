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
        self.session = opened
        return opened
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

    /// The ledger on screen asks for Face ID / passcode (plan 42).
    var sessionRequiresUnlock: Bool {
        guard let session else { return false }
        return self.store.ledger(session.ledgerID)?.requiresUnlock ?? false
    }

    /// The on-screen ledger's name, for the unlock prompt.
    var sessionLedgerName: String {
        self.session.flatMap { self.store.ledger($0.ledgerID)?.name } ?? self.config.displayName
    }

    /// A URL handed to the app: this app's link (`ShellConfig.appLinkScheme`,
    /// V10), else a document.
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
            self.store.notice = "That link did not name a \(self.config.wording.itemNameLower) to open."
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
            // Another app's grant may resolve here (V3): the row's Allow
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
        if self.lock.locked { self.unlock() }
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
