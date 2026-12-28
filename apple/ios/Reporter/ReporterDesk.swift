import SwiftUI
import UIKit

/// Reporter's own layer over the shared shell: the log sheet, its Undo, and
/// the requests that arrive from outside the page.
struct ReporterDeskView: View {
    let model: AppModel
    let desk: LogDesk
    let outside: ReporterOutside
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        @Bindable var desk = desk
        // The stack is there while the notice isn't: modifiers on an empty view
        // (the sheet, the task) never run.
        ZStack { LoggedNotice(desk: desk) }
            .animation(.snappy, value: desk.done)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .sheet(isPresented: $desk.isShown, onDismiss: self.model.logSheetClosed) {
                LogSheet(
                    desk: desk, books: self.model.sessionLedgerName, isOpen: self.model.session != nil,
                    openProblem: self.model.openProblem, fullEntry: self.fullEntry,
                    unlock: self.unlock
                )
            }
            .background { HealthSheetHost(desk: self.outside.health, isLocked: self.model.lock.locked) }
            .onChange(of: self.access, initial: true) { _, access in
                self.desk.access = access
            }
            .onChange(of: self.model.openProblem, initial: true) { _, problem in
                self.desk.openProblem = problem
            }
            // The open books, however they came to be open.
            .task(id: self.model.session.map(ObjectIdentifier.init)) { await self.attach() }
            .onChange(of: self.scenePhase) { _, phase in
                if phase == .background {
                    ReporterShortcuts.update(self.model, slots: desk.slots)
                    self.outside.leftTheScreen()
                } else if phase == .active {
                    self.outside.health.cameBack()
                }
            }
            // A refresh, a new day, a switch turned, books added or removed.
            .onChange(of: self.model.session?.revision) {
                self.outside.booksChanged()
                // A tracker or a whole journal may be new: so are the names.
                Task { await self.desk.load() }
            }
            .onChange(of: self.model.store.ledgers) { self.outside.settingsChanged() }
    }

    private var access: LogAccess {
        guard let books = model.booksForRequest else { return .locked }
        return self.model.logAccess(to: books)
    }

    private var unlock: (() -> Void)? {
        self.model.lock.locked ? { self.model.unlock() } : nil
    }

    private func attach() async {
        guard let session = model.session, let books = model.store.ledger(session.ledgerID) else {
            self.desk.detach()
            return
        }
        let client = TrackClient(engine: session.engine, origin: self.model.config.origin)
        await self.desk.attach(client, books: books.id, keepsSlots: books.allowsWidgets)
        ReporterShortcuts.update(self.model, slots: self.desk.slots)
        self.outside.booksChanged()
    }

    /// Several rows, or a template: the web page's form.
    private func fullEntry(_ slot: TrackClient.Slot?) {
        guard let session = model.session else { return }
        self.desk.isShown = false
        Task {
            await NativeBridge.send(
                "ledgeline-reporter:full-entry", detail: slot.map { ["slot": $0.key] } ?? [:], in: session.page
            )
        }
    }
}

extension AppModel {
    func logAccess(to books: SavedBooks) -> LogAccess {
        LogAccess(
            requiresUnlock: books.requiresUnlock, allowsBlind: books.logWithoutUnlock == true,
            isOpen: self.session?.ledgerID == books.id, isCovered: self.lock.locked
        )
    }
}

/// Carries out an `AppRequest`, opening the books it needs first.
@MainActor
enum ReporterRouter {
    /// `id`: the books it names, else those on screen or opened last.
    static func perform(_ request: AppRequest, in id: UUID? = nil, model: AppModel, desk: LogDesk) {
        guard let books = id == nil ? model.booksForRequest : id.flatMap(model.store.ledger) else {
            model.showHome()
            model.store.notice = id == nil ? "Open some books first." : "Those books are not in Reporter's list any more."
            return
        }
        if case let .log(target) = request {
            model.logSheetUp = true
            desk.access = model.logAccess(to: books)
            desk.prepare(for: books.id, keepsSlots: books.allowsWidgets)
            desk.show(target)
        }
        model.show(books, page: request.page)
    }

    static let desk = LogDesk()
}

/// The icon's quick actions (long-press): Log…, two favourites, the last
/// report. Books not allowed in widgets show no names there.
@MainActor
enum ReporterShortcuts {
    private static let type = "com.zmre.ledgeline.reporter.request"
    private static let lastReportKey = "reporter.lastReport"

    /// The report on screen (the page's `report` message), for its action.
    static func remember(report path: String, title: String, books: UUID) {
        UserDefaults.standard.set(["path": path, "title": title, "books": books.uuidString], forKey: self.lastReportKey)
    }

    static func update(_ model: AppModel, slots: [TrackClient.Slot]) {
        guard let books = model.booksForRequest else {
            UIApplication.shared.shortcutItems = []
            return
        }
        let named = books.allowsWidgets
        let favourites = named ? slots.filter { !$0.missing && $0.template == nil }.prefix(2) : []
        let last = UserDefaults.standard.dictionary(forKey: self.lastReportKey) as? [String: String]
        let title = last?["books"] == books.id.uuidString && named ? last?["title"] : nil
        UIApplication.shared.shortcutItems =
            [self.item(.log(nil), "Log…", "square.and.pencil")]
            + favourites.map { self.item(.log(.account($0.account, from: $0.from, journal: $0.journal)), "Log \($0.label(among: slots))", "plus.circle") }
            + [self.item(.report(path: nil), title ?? "Last Dashboard", "square.grid.2x2")]
    }

    private static func item(_ request: AppRequest, _ title: String, _ symbol: String) -> UIApplicationShortcutItem {
        UIApplicationShortcutItem(
            type: self.type, localizedTitle: title, localizedSubtitle: nil,
            icon: UIApplicationShortcutIcon(systemImageName: symbol),
            userInfo: ["link": request.link(scheme: ReporterShell.appLinkScheme).absoluteString as NSString]
        )
    }

    static func request(_ item: UIApplicationShortcutItem) -> AppRequest? {
        guard let link = (item.userInfo?["link"] as? String).flatMap(URL.init(string:)) else { return nil }
        return AppRequest(link: link, scheme: ReporterShell.appLinkScheme)
    }
}

/// Quick actions reach an app through its scene delegate only: at launch in
/// the connection options, later as a call.
final class ReporterAppDelegate: NSObject, UIApplicationDelegate {
    /// Where a request goes; set by the app before its first scene connects.
    static var perform: (AppRequest, UUID?) -> Void = { _, _ in }

    func application(
        _: UIApplication, configurationForConnecting session: UISceneSession, options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        if let request = options.shortcutItem.flatMap(ReporterShortcuts.request) { Self.perform(request, nil) }
        let configuration = UISceneConfiguration(name: nil, sessionRole: session.role)
        configuration.delegateClass = ReporterSceneDelegate.self
        return configuration
    }
}

final class ReporterSceneDelegate: NSObject, UIWindowSceneDelegate {
    func windowScene(
        _: UIWindowScene, performActionFor item: UIApplicationShortcutItem, completionHandler: @escaping (Bool) -> Void
    ) {
        let request = ReporterShortcuts.request(item)
        if let request { ReporterAppDelegate.perform(request, nil) }
        completionHandler(request != nil)
    }
}
