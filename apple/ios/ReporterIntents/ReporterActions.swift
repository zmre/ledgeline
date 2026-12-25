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
    func log(_ line: String, to tracker: TrackerAddress, unlessDone: Bool) async throws -> String
    /// Reads Apple Health into the books it is on for. Returns their name.
    func updateHealth() async throws -> String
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
    /// The tracker there is: `id` may be from before journals were in it.
    let address: TrackerAddress

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(self.name)", subtitle: self.books.map { "\($0)" })
    }

    init(_ listed: ListedTracker, id: String? = nil, isAlone: Bool) {
        self.id = id ?? listed.address.id
        self.name = listed.name
        self.unit = listed.tracker.unit
        self.isCheck = listed.tracker.isCheck
        self.books = isAlone ? nil : listed.books.name
        self.address = listed.address
    }
}

struct TrackerQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [TrackerEntity] {
        let all = Self.listed()
        return identifiers.compactMap { id in
            // Asked for by an id, it answers to that one.
            TrackerAddress(id: id)?.find(in: all).map { TrackerEntity($0, id: id, isAlone: Self.isAlone(all)) }
        }
    }

    func entities(matching string: String) async throws -> [TrackerEntity] {
        Self.all().filter { 
            $0.name.localizedCaseInsensitiveContains(string) || $0.address.account.localizedCaseInsensitiveContains(string)
        }
    }

    func suggestedEntities() async throws -> [TrackerEntity] {
        Self.all()
    }

    /// What a new widget starts with.
    func defaultResult() async -> TrackerEntity? {
        let all = Self.listed()
        let first = all.filter { $0.books.id == all.first?.books.id }
        return (first.filter { $0.tracker.pinned != nil }.min { $0.tracker.slot < $1.tracker.slot } ?? first.first)
            .map { TrackerEntity($0, isAlone: Self.isAlone(all)) }
    }

    static func all() -> [TrackerEntity] {
        let all = self.listed()
        return all.map { TrackerEntity($0, isAlone: self.isAlone(all)) }
    }

    private static func listed() -> [ListedTracker] {
        WidgetStore()?.listed { _, trackers in trackers.days.first?.trackers ?? [] } ?? []
    }

    /// Only one books has trackers: no need to name it.
    private static func isAlone(_ all: [ListedTracker]) -> Bool {
        Set(all.map(\.books.id)).count < 2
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
        try ReporterActionHost.actions().show(.log(address.map { .account($0.account, from: nil, journal: $0.journal) }), in: address?.books)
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

    /// `TrackerAddress.id`.
    @Parameter(title: "Tracker") var tracker: String

    init() {}

    init(tracker: TrackerAddress) {
        self.tracker = tracker.id
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        guard let address = TrackerAddress(id: tracker) else { throw ReporterActionError.openTheApp }
        let actions = try ReporterActionHost.actions()
        let store = WidgetStore()
        do {
            // The button is there until iOS redraws the widget: a second tap
            // must not be a second entry.
            _ = try await actions.log("", to: address, unlessDone: true)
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
