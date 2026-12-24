import AppIntents
import Foundation
import WidgetKit

// What Siri, Shortcuts, controls and widget buttons ask of the app. These
// types are in the app and in the widget extension (a button needs its
// intent's type); only the app can carry them out.

/// The app's side. Set once, before any intent runs, by `ReporterMobileApp`.
@MainActor
protocol ReporterActions: AnyObject {
    /// Shows something in the app.
    func show(_ request: AppRequest, in books: UUID?)
    /// Writes one entry today, with nothing on screen. Returns what was
    /// logged, in words. `unlessDone` writes nothing for a tracker that is
    /// done already.
    func log(_ line: String, to account: String, in books: UUID, unlessDone: Bool) async throws -> String
}

@MainActor
enum ReporterActionHost {
    static var current: (any ReporterActions)?

    static func actions() throws -> any ReporterActions {
        guard let current else { throw ReporterActionError.openTheApp }
        return current
    }
}

enum ReporterActionError: Error, CustomLocalizedStringResourceConvertible {
    case openTheApp
    case gone(String)
    /// The books ask for Face ID, which nothing outside the app can show.
    case locked(String)
    case refused(String)

    var localizedStringResource: LocalizedStringResource {
        switch self {
        case .openTheApp: "Open Reporter to do this."
        case let .gone(name): "\(name) isn't in Reporter any more."
        case let .locked(name):
            "\(name) asks for Face ID. Log in Reporter, or turn on Log Without Unlocking there."
        case let .refused(why): "\(why)"
        }
    }
}

// MARK: What an intent can name

/// Only books that allow widgets have names here: the rest have no files.
struct TrackerEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Tracker"
    static let defaultQuery = TrackerQuery()

    let id: String
    let name: String
    let unit: String?
    let isCheck: Bool
    /// Named when there are several books.
    let books: String?

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(self.name)", subtitle: self.books.map { "\($0)" })
    }

    var address: NameAddress? { NameAddress(id: self.id) }
}

struct TrackerQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [TrackerEntity] {
        let all = Self.all()
        return identifiers.compactMap { id in all.first { $0.id == id } }
    }

    func entities(matching string: String) async throws -> [TrackerEntity] {
        Self.all().filter { $0.name.localizedCaseInsensitiveContains(string) || $0.id.localizedCaseInsensitiveContains(string) }
    }

    func suggestedEntities() async throws -> [TrackerEntity] {
        Self.all()
    }

    /// What a new widget starts with.
    func defaultResult() async -> TrackerEntity? {
        let first = WidgetStore().flatMap { store in
            store.books.lazy.compactMap { entry -> String? in
                let trackers = store.trackers(entry.id)?.days.first?.trackers ?? []
                let account = trackers.filter { $0.pinned != nil }.min { $0.slot < $1.slot }?.account ?? trackers.first?.account
                return account.map { NameAddress(books: entry.id, name: $0).id }
            }.first
        }
        return Self.all().first { $0.id == first }
    }

    static func all() -> [TrackerEntity] {
        guard let store = WidgetStore() else { return [] }
        let books = store.books
        return books.flatMap { entry in
            let trackers = store.trackers(entry.id)?.days.first?.trackers ?? []
            let names = AccountNames.short(trackers.map(\.account))
            return trackers.map {
                TrackerEntity(
                    id: NameAddress(books: entry.id, name: $0.account).id, name: names[$0.account] ?? $0.label,
                    unit: $0.unit, isCheck: $0.isCheck, books: books.count > 1 ? entry.name : nil
                )
            }
        }
    }
}

struct ReportEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Dashboard"
    static let defaultQuery = ReportQuery()

    let id: String
    let title: String
    let books: String?

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(self.title)", subtitle: self.books.map { "\($0)" })
    }

    var address: NameAddress? { NameAddress(id: self.id) }
}

struct ReportQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [ReportEntity] {
        let all = Self.all()
        return identifiers.compactMap { id in all.first { $0.id == id } }
    }

    func entities(matching string: String) async throws -> [ReportEntity] {
        Self.all().filter { $0.title.localizedCaseInsensitiveContains(string) }
    }

    func suggestedEntities() async throws -> [ReportEntity] {
        Self.all()
    }

    func defaultResult() async -> ReportEntity? {
        Self.all().first
    }

    static func all() -> [ReportEntity] {
        guard let store = WidgetStore() else { return [] }
        let books = store.books
        return books.flatMap { entry in
            (store.index(entry.id)?.reports ?? []).map {
                ReportEntity(
                    id: NameAddress(books: entry.id, name: $0.path).id, title: $0.title,
                    books: books.count > 1 ? entry.name : nil
                )
            }
        }
    }
}

// MARK: Shared by the app and its widgets

/// The log sheet, on one tracker or none: Siri, the Action button, Control
/// Center and the Lock Screen.
struct LogInReporter: AppIntent {
    static let title: LocalizedStringResource = "Log in Reporter"
    static let description = IntentDescription("Opens Reporter's log sheet.")
    static let supportedModes: IntentModes = .foreground

    @Parameter(title: "Tracker") var tracker: TrackerEntity?

    init() {}

    init(tracker: TrackerEntity?) {
        self.tracker = tracker
    }

    static var parameterSummary: some ParameterSummary {
        Summary("Log \(\.$tracker) in Reporter")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        let address = self.tracker?.address
        try ReporterActionHost.actions().show(.log(address.map { .account($0.name, from: nil) }), in: address?.books)
        return .result()
    }
}

/// A widget's Log button. It runs in the app: only the app can write to the
/// books. iOS 26 can't promise that, so widgets there open the sheet instead.
struct CheckOff: AppIntent {
    static let title: LocalizedStringResource = "Check Off"
    static let isDiscoverable = false
    static let supportedModes: IntentModes = .background
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication

    @available(iOS 27.0, macOS 27.0, *)
    static var allowedExecutionTargets: IntentExecutionTargets { .main }

    /// `NameAddress.id`.
    @Parameter(title: "Tracker") var tracker: String

    init() {}

    init(tracker: NameAddress) {
        self.tracker = tracker.id
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        guard let address = NameAddress(id: tracker) else { throw ReporterActionError.openTheApp }
        let actions = try ReporterActionHost.actions()
        let store = WidgetStore()
        do {
            // The button is there until iOS redraws the widget: a second tap
            // must not be a second entry.
            _ = try await actions.log("", to: address.name, in: address.books, unlessDone: true)
            store?.save(nil, for: address.books)
        } catch {
            let why = (error as? ReporterActionError).map { String(localized: $0.localizedStringResource) }
                ?? error.localizedDescription
            store?.save(WidgetFailure(day: WidgetDay.iso(.now), text: "Not logged: \(why)"), for: address.books)
            // iOS redraws a widget only after a button that worked.
            WidgetCenter.shared.reloadAllTimelines()
            throw error
        }
        return .result()
    }
}
