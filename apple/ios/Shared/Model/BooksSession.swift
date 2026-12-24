import Foundation
import Observation
import UIKit
import WebKit

/// One open entry: the app's in-process server for it (its `Engine`) and the
/// web page showing it. Dropping it drops the engine first, then the
/// security-scoped access the engine read through.
@MainActor
@Observable
final class BooksSession {
    let ledgerID: UUID
    let engine: any Engine
    let page: WebPage
    let info: PageInfo
    /// Why the last refresh could not load the journal (it no longer parses);
    /// the last good snapshot is still on screen.
    var refreshProblem: String?
    /// With `refreshProblem`: includes outside the folder the journal now
    /// needs. The banner offers Locate…, which reopens the entry to ask.
    var refreshNeedsLocate: [LocateItem] = []

    /// Held for the session's lifetime: dropping it ends the access the
    /// engine reads through. Declared after `engine` so it outlives it.
    private let access: ScopedAccess
    /// The located includes' access (`SavedBooks.located`), held as `access`
    /// is: for the session's lifetime, released when it goes.
    private let located: [ScopedAccess]
    private let decider: LinkPolicy
    /// The SPA's first page (`ShellConfig.startURL`).
    private let startURL: URL
    /// `ShellConfig.pageAppliesRefresh`.
    private let pageAppliesRefresh: Bool
    private var watcher: Task<Void, Never>?
    private var pendingRefresh: Task<Void, Never>?
    private var refreshing = false
    /// A refresh asked for while one ran: run once more when it ends, so a
    /// download retry landing during the user's own refresh is not lost.
    private var refreshAgain = false
    /// Counts the times what the books say may have changed: a refresh that
    /// applied something, or a new day.
    private(set) var revision = 0
    /// Consecutive `.pending` refreshes: the retry backs off with it.
    private var pendingStreak = 0
    /// Closed: no more refreshes are scheduled.
    private var closed = false
    /// The screen's edges, pt (`BooksScreen` measures them).
    private var insets = UIEdgeInsets.zero

    // MARK: Opening

    /// An engine and the access it reads through: the engine goes first.
    struct Opened {
        let engine: any Engine
        let access: ScopedAccess
        let located: [ScopedAccess]
    }

    /// Opens `ledger` with the app's engine (`ShellConfig.open`), with no page.
    /// Everything slow (resolving the bookmark, parsing the journal) runs off
    /// the main thread.
    static func openEngine(
        _ ledger: SavedBooks,
        store: BooksStore,
        coordinator: FileCoordinatorBridge,
        config: ShellConfig
    ) async throws -> Opened {
        let access = try await store.access(ledger)
        let located = await store.locatedAccess(ledger)
        let start = ContinuousClock.now
        var request = EngineOpenRequest(
            booksID: ledger.id,
            scope: ledger.scope,
            root: access.path,
            // The sample's journal is the app's to name, whatever an older
            // saved entry says.
            mainFile: ledger.scope == .sample ? (config.sample?.mainFile ?? ledger.mainFile) : ledger.mainFile,
            cacheDir: AppPaths.cacheFolder(for: ledger.id).path(percentEncoded: false),
            configDir: store.storage.configFolder.path(percentEncoded: false),
            // The sample is inside the app's own container: plain writes are right.
            coordinator: ledger.scope == .sample ? nil : coordinator
        )
        request.located = located.mapValues(\.path)
        let open = config.open
        let engine = try await Task.detached(priority: .userInitiated) {
            try open(request)
        }.value
        Log.info("open: \(ledger.scope.rawValue) \(config.wording.itemNameLower) in \(millis(since: start))ms "
            + engine.openLogDetail)
        return Opened(engine: engine, access: access, located: Array(located.values))
    }

    static func open(
        _ ledger: SavedBooks,
        store: BooksStore,
        coordinator: FileCoordinatorBridge,
        config: ShellConfig
    ) async throws -> BooksSession {
        let opened = try await self.openEngine(ledger, store: store, coordinator: coordinator, config: config)
        return BooksSession(
            ledgerID: ledger.id, engine: opened.engine, access: opened.access, located: opened.located, config: config
        )
    }

    private init(
        ledgerID: UUID, engine: any Engine, access: ScopedAccess, located: [ScopedAccess], config: ShellConfig
    ) {
        self.ledgerID = ledgerID
        self.engine = engine
        self.access = access
        self.located = located
        self.startURL = config.startURL
        self.pageAppliesRefresh = config.pageAppliesRefresh
        let relay = AppMessageRelay()
        let info = PageInfo(sectionSymbol: config.sectionSymbol, onAppMessage: relay.receive)
        let decider = LinkPolicy(scheme: config.scheme, host: config.host)
        var configuration = WebPage.Configuration()
        configuration.urlSchemeHandlers[URLScheme(config.scheme)!] = EngineSchemeHandler(engine: engine)
        NativeBridge.install(
            in: &configuration,
            tokenScript: engine.tokenInitScript(origin: nil),
            receiver: NativeMessageReceiver(info: info, scheme: config.scheme)
        )
        let page = WebPage(configuration: configuration, navigationDecider: decider)
        #if DEBUG
            page.isInspectable = true
        #endif
        decider.page = page
        self.page = page
        self.info = info
        self.decider = decider
        relay.send = { [weak self] message in
            if let self { config.onMessage(message, self) }
        }
    }

    /// Loads the SPA and starts watching for a crashed WebContent process.
    /// `path`: a page of the SPA's to open on, else its first.
    func start(path: String? = nil) async {
        self.watcher = Task { [weak self] in await self?.watchNavigations() }
        // Opened without files still in the cloud (the invoicer's notes):
        // follow their downloads as after a `.pending` refresh.
        if self.engine.pendingDownloads > 0 { self.retryRefresh() }
        #if DEBUG
            await self.load(path.map(self.pageURL) ?? self.debugStartURL(), label: "first page")
            await self.runDebugScript()
        #else
            await self.load(path.map(self.pageURL) ?? self.startURL, label: "first page")
        #endif
    }

    #if DEBUG
        /// Screenshots without a tap: `SIMCTL_CHILD_LEDGELINE_START_PATH=
        /// "/reports?tab=balance-sheet"` opens that page first.
        private func debugStartURL() -> URL {
            guard let path = ProcessInfo.processInfo.environment["LEDGELINE_START_PATH"], path.hasPrefix("/"),
                  let url = URL(string: path, relativeTo: self.startURL)?.absoluteURL
            else { return self.startURL }
            return url
        }

        /// `SIMCTL_CHILD_LEDGELINE_DEBUG_JS="…"`: evaluated once after the first
        /// load (and a short settle), e.g. to open a drawer or an overlay.
        private func runDebugScript() async {
            guard let script = ProcessInfo.processInfo.environment["LEDGELINE_DEBUG_JS"], !script.isEmpty else { return }
            try? await Task.sleep(for: .milliseconds(1500))
            do {
                let result = try await self.page.callJavaScript(script)
                Log.info("debug js: \(String(describing: result))")
            } catch {
                Log.info("debug js failed: \(error)")
            }
        }
    #endif

    /// The web view runs under the home indicator (and a page that fills the
    /// screen under the notch), so the page cannot see them; tell it (and
    /// tell every new document, `applyInsets`).
    func setInsets(_ insets: UIEdgeInsets) {
        guard insets != self.insets else { return }
        self.insets = insets
        Task { await self.applyInsets() }
    }

    private func applyInsets() async {
        await NativeBridge.setInsets(self.insets, in: self.page)
    }

    func close() {
        self.closed = true
        self.watcher?.cancel()
        self.watcher = nil
        self.pendingRefresh?.cancel()
        self.pendingRefresh = nil
    }

    @discardableResult
    func load(_ url: URL, label: String) async -> Bool {
        let start = ContinuousClock.now
        do {
            for try await event in self.page.load(URLRequest(url: url)) where event == .finished {
                Log.info("\(label): finished in \(millis(since: start))ms")
                await self.applyInsets()
                return true
            }
        } catch {
            Log.info("\(label): \(url.path()) failed: \(error)")
        }
        return false
    }

    /// Shows a page of the SPA's (`/app/?tab=metrics`).
    func show(path: String) async {
        self.info.reset()
        await self.load(self.pageURL(path), label: "asked for")
    }

    private func pageURL(_ path: String) -> URL {
        URL(string: path, relativeTo: self.startURL)?.absoluteURL ?? self.startURL
    }

    /// Reloads the page on screen (or the SPA's root, when there is none).
    func reload(why: String) async {
        guard self.page.url != nil else {
            await self.load(self.startURL, label: "reload (\(why))")
            return
        }
        Log.info("reload: \(why)")
        self.info.reset()
        do {
            for try await event in self.page.reload() where event == .finished {
                await self.applyInsets()
                break
            }
        } catch {
            Log.info("reload: failed: \(error)")
        }
    }

    // MARK: Freshness

    /// Picks up changes made outside the app (foreground, the Refresh menu
    /// item, a pending download landing). `Reloaded` reloads the page;
    /// `Pending` tries again shortly; `Failed` keeps the last good snapshot
    /// and says why. `refetchPage` (the menu's Refresh) also has the page
    /// re-fetch what it shows when the files were unchanged, so one button
    /// renews both the engine's snapshot and the screen.
    func refresh(reason: String, refetchPage: Bool = false) async {
        guard !self.closed else { return }
        guard !self.refreshing else {
            self.refreshAgain = true
            return
        }
        self.refreshing = true
        await self.refreshOnce(reason: reason, refetchPage: refetchPage)
        self.refreshing = false
        if self.refreshAgain {
            self.refreshAgain = false
            await self.refresh(reason: "\(reason), again")
        }
    }

    private func refreshOnce(reason: String, refetchPage: Bool) async {
        do {
            let summary = try await engine.refresh()
            Log.info("refresh (\(reason)): \(summary.outcome) in \(summary.durationMs)ms "
                + "notDownloaded=\(summary.notDownloaded) editable=\(summary.editable)")
            if summary.outcome == .reloaded || summary.outcome == .pending { self.revision += 1 }
            if summary.outcome != .pending { self.pendingStreak = 0 }
            switch summary.outcome {
            case .unchanged:
                self.refreshProblem = nil
                self.refreshNeedsLocate = []
                if refetchPage { _ = await NativeBridge.refreshPage(in: self.page) }
            case .reloaded:
                self.refreshProblem = nil
                self.refreshNeedsLocate = []
                if !self.pageAppliesRefresh { await self.reload(why: "journal changed") }
            case .pending:
                // What did arrive is applied already (the page heard of it);
                // the rest is followed until it lands.
                self.pendingStreak += 1
                self.retryRefresh()
            case .failed:
                self.refreshProblem = summary.message ?? "The journal could not be read."
                self.refreshNeedsLocate = summary.needsLocate
            }
        } catch {
            Log.info("refresh (\(reason)): failed: \(error)")
        }
    }

    /// Files are downloading: refresh again once they may have landed. 3 s
    /// at first, then backing off (×1.5 each time still pending) to 30 s, so
    /// a download that can't finish (offline) costs a stat of the folder
    /// twice a minute, until it lands, a refresh finds nothing pending, or
    /// the session closes.
    private func retryRefresh() {
        guard !self.closed else { return }
        let seconds = min(30.0, 3.0 * pow(1.5, Double(max(0, self.pendingStreak - 1))))
        self.pendingRefresh?.cancel()
        self.pendingRefresh = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            await self?.refresh(reason: "downloads")
        }
    }

    /// A page that applies refreshes itself may stay on screen for days
    /// (`pageAppliesRefresh`): look for outside changes once a minute. Runs
    /// until its task is cancelled.
    func refreshWhileShown() async {
        guard self.pageAppliesRefresh else { return }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(60))
            guard !Task.isCancelled, !self.closed else { return }
            await self.refresh(reason: "on screen")
        }
    }

    /// Midnight, or the clock changed: "today" moved, so the page is drawn
    /// again though no file changed.
    func dayChanged() {
        guard self.pageAppliesRefresh, !self.closed else { return }
        Log.info("the day changed; drawing the page again")
        self.revision += 1
        Task { _ = await NativeBridge.refreshPage(in: self.page) }
    }

    // MARK: Recovery

    /// Follows every navigation. WebKit kills a WebContent process under
    /// memory pressure (and reclaims backgrounded ones); the page would stay
    /// blank, so it is reloaded.
    private func watchNavigations() async {
        while !Task.isCancelled {
            do {
                for try await _ in self.page.navigations {}
                return
            } catch WebPage.NavigationError.webContentProcessTerminated {
                Log.info("page: web content process terminated; reloading")
                self.info.reset()
                await self.load(self.page.url ?? self.startURL, label: "reload after crash")
            } catch {
                // A failed navigation ends this sequence; keep watching.
                Log.info("page: navigation failed: \(error)")
            }
        }
    }
}

/// Hands the page's messages to the session made just after the page's info.
@MainActor
private final class AppMessageRelay {
    var send: ([String: Any]) -> Void = { _ in }

    func receive(_ message: [String: Any]) {
        self.send(message)
    }
}

/// Where a navigation may go. The SPA stays on its origin (`ledgeline://
/// localhost`, `ledgeline-invoicer://localhost`); http(s) and anything else
/// opens in the system's handler (Safari, Mail…); `blob:`, `data:` and
/// `about:` load in place.
@MainActor
private final class LinkPolicy: WebPage.NavigationDeciding {
    weak var page: WebPage?
    private let scheme: String
    private let host: String

    init(scheme: String, host: String) {
        self.scheme = scheme
        self.host = host
    }

    func decidePolicy(
        for action: WebPage.NavigationAction,
        preferences _: inout WebPage.NavigationPreferences
    ) async -> WKNavigationActionPolicy {
        guard let url = action.request.url, let scheme = url.scheme?.lowercased() else { return .allow }
        switch scheme {
        case self.scheme:
            guard url.host()?.lowercased() == self.host else {
                Log.info("link: refused \(self.scheme):// host \(url.host() ?? "-")")
                return .cancel
            }
            // `target="_blank"`: no tabs to open it in, so open it here.
            if action.target == nil, let page {
                Task {
                    do {
                        for try await event in page.load(URLRequest(url: url)) where event == .finished {
                            break
                        }
                    } catch {
                        Log.info("link: \(url.path()) failed: \(error)")
                    }
                }
                return .cancel
            }
            return .allow
        case "about", "data", "blob":
            return .allow
        default:
            Log.info("link: opening a \(scheme): link outside the app")
            await UIApplication.shared.open(url)
            return .cancel
        }
    }
}
