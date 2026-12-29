import Foundation

// The files the app writes for its widgets (Rust: `write_widget_files`), and
// where they are. Foundation only, no UIKit and no Rust: the widget extension
// and LedgelineTests compile this file directly.

enum ReporterLinks {
    /// The scheme other apps, and the widgets, open Reporter with. Declared as
    /// a URL type in project.yml.
    static let scheme = "ledgeline-reporter-app"
    /// The App Group the app and its widgets share.
    static let appGroup = "group.com.zmre.ledgeline"
}

/// A colour in light and dark.
struct PairedColor: Decodable, Equatable {
    let light: String
    let dark: String
}

enum Tone: String, Decodable {
    case good, warn, bad, info, none

    init(from decoder: Decoder) throws {
        self = try Tone(rawValue: decoder.singleValueContainer().decode(String.self)) ?? .none
    }
}

/// `index.json`: every report, and which of its blocks a widget can show.
struct WidgetIndex: Decodable {
    struct Report: Decodable {
        let path: String
        let title: String
        let blocks: [Block]
    }

    struct Block: Decodable {
        /// A hash of the block's text: a new one after an edit.
        let id: String
        let title: String
        let kind: String
        let file: String?
        /// Why it has no file.
        let unavailable: String?
    }

    let reports: [Report]

    /// The block `address` was chosen as: the same text, else the only one in
    /// its report still called that. Never a guess by position: a widget must
    /// not show another block's numbers.
    func block(_ address: BlockAddress) -> Block? {
        guard let report = reports.first(where: { $0.path == address.report }) else { return nil }
        if let same = report.blocks.first(where: { $0.id == address.block }) { return same }
        let named = report.blocks.filter { $0.title == address.title }
        return named.count == 1 ? named[0] : nil
    }
}

/// `block-….json`: what one block shows today, and tomorrow if nothing more
/// is logged.
struct WidgetBlock: Decodable {
    struct Day: Decodable {
        let day: String
        let figures: [Figure]
        let problem: String?
    }

    let report: String
    let reportTitle: String
    let title: String
    let days: [Day]
}

/// `trackers.json`.
struct WidgetTrackers: Decodable {
    struct Day: Decodable {
        let day: String
        let trackers: [Tracker]
    }

    struct Tracker: Decodable, Equatable {
        struct Goal: Decodable, Equatable {
            let text: String
            /// The same as a bare number, as `Tracker.plain` is `value`.
            var plain: String?
            let share: Double
            let met: Bool
            let words: String?
            let tone: Tone
        }

        struct Streak: Decodable, Equatable {
            let current: Int
            let best: Int
            let unit: String
        }

        struct Dot: Decodable, Equatable {
            let day: String
            let state: DotState
        }

        /// The journal it is in, and what to call that one when another tracks
        /// the same account.
        let journal: String?
        let place: String?
        let account: String
        let label: String
        let kind: String
        let unit: String?
        /// Its favourite slot, from 1.
        let pinned: Int?
        let value: String?
        var plain: String?
        let period: String?
        let goal: Goal?
        let done: Bool
        let last: String?
        let streak: Streak?
        let dots: [Dot]

        var isCheck: Bool { self.kind == "check" }

        /// How far a check is toward a goal longer than a day: `2 of 5 this
        /// week`. `done` says only whether today is.
        var progress: String? {
            guard self.isCheck, let goal, let period, period != "today" else { return nil }
            return "\(self.plain ?? "0") of \(goal.plain ?? goal.text) \(period)"
        }

        /// Where it comes: the favourites first.
        var slot: Int { self.pinned ?? .max }
    }

    let days: [Day]
    /// Why some may be missing.
    let problem: String?

    /// Whether the tracker is done on `day` (a check), or for its period. A
    /// widget has no button for a check that is.
    func isDone(_ tracker: TrackerAddress, on day: String) -> Bool {
        self.days.first { $0.day == day }?.trackers.contains {
            $0.account == tracker.account && (tracker.journal == nil || $0.journal == tracker.journal) && $0.done
        } ?? false
    }
}

enum DotState: String, Decodable {
    case done, missed, rest, notYet

    init(from decoder: Decoder) throws {
        self = try DotState(rawValue: decoder.singleValueContainer().decode(String.self)) ?? .rest
    }
}

/// What one display draws. A kind this version doesn't know is `unknown`.
enum Figure: Decodable, Equatable {
    case value(Value)
    case change(Change)
    case average(Average)
    case top(Top)
    case bar(Plot)
    case line(Plot)
    case goal(Goals)
    case streak(Streaks)
    case calendar(Days)
    case unknown

    struct Value: Decodable, Equatable {
        struct Goal: Decodable, Equatable {
            let text: String
            let share: Double
            let state: String?
            let tone: Tone
        }

        let title: String
        let alt: String
        let label: String
        let value: String
        let period: String?
        let goal: Goal?
        let spark: [Double]
        let color: PairedColor
    }

    struct Change: Decodable, Equatable {
        enum Direction: String, Decodable {
            case up, down, flat, none

            init(from decoder: Decoder) throws {
                self = try Direction(rawValue: decoder.singleValueContainer().decode(String.self)) ?? .none
            }
        }

        let title: String
        let alt: String
        let label: String
        let value: String
        let delta: String?
        let direction: Direction
        let tone: Tone
        let compared: String?
        let period: String?
        let spark: [Double]
        let color: PairedColor
    }

    struct Average: Decodable, Equatable {
        struct End: Decodable, Equatable {
            let text: String
            let position: Double
        }

        let title: String
        let alt: String
        let label: String
        let value: String
        let period: String?
        let low: End?
        let high: End?
        let position: Double
        let latest: String?
        let spark: [Double]
        let color: PairedColor
    }

    struct Top: Decodable, Equatable {
        struct Row: Decodable, Equatable {
            let label: String
            let value: String
            let share: Double
            let color: PairedColor
        }

        let title: String
        let alt: String
        let rows: [Row]
    }

    struct Plot: Decodable, Equatable {
        struct Point: Decodable, Equatable {
            let key: String
            let tick: String
            let label: String
        }

        struct Series: Decodable, Equatable {
            let name: String
            let label: String
            let color: PairedColor
            let values: [Double?]
        }

        struct Tick: Decodable, Equatable {
            let value: Double
            let text: String
        }

        let title: String
        let alt: String
        let points: [Point]
        let series: [Series]
        let ticks: [Tick]
        let stacked: Bool?
        let horizontal: Bool?
        let area: Bool?
        let goalLine: Tick?
    }

    struct Goals: Decodable, Equatable {
        struct Row: Decodable, Equatable {
            let label: String
            let actual: String
            let goal: String
            let words: String
            let share: Double
            let marker: Double
            let pace: Double?
            let tone: Tone
        }

        let title: String
        let alt: String
        /// `Dec 2026 · day 23 of 31`.
        let period: String?
        let rows: [Row]
    }

    struct Streaks: Decodable, Equatable {
        struct Row: Decodable, Equatable {
            let label: String
            let count: Int
            let unit: String
            let best: Int?
            let score: Double?
            let color: PairedColor
            let dots: [DotState]
        }

        let title: String
        let alt: String
        let rows: [Row]
    }

    struct Days: Decodable, Equatable {
        struct Day: Decodable, Equatable {
            let day: String
            let level: Int
            let text: String
        }

        let title: String
        let alt: String
        let weekStart: String
        let days: [Day]
        let color: PairedColor
    }

    private enum CodingKeys: String, CodingKey { case kind }

    init(from decoder: Decoder) throws {
        let kind = try decoder.container(keyedBy: CodingKeys.self).decode(String.self, forKey: .kind)
        self = switch kind {
        case "value": try .value(Value(from: decoder))
        case "change": try .change(Change(from: decoder))
        case "average": try .average(Average(from: decoder))
        case "top": try .top(Top(from: decoder))
        case "bar": try .bar(Plot(from: decoder))
        case "line": try .line(Plot(from: decoder))
        case "goal": try .goal(Goals(from: decoder))
        case "streak": try .streak(Streaks(from: decoder))
        case "calendar": try .calendar(Days(from: decoder))
        default: .unknown
        }
    }

    /// What a screen reader says, and the title.
    var words: (title: String, alt: String) {
        switch self {
        case let .value(f): (f.title, f.alt)
        case let .change(f): (f.title, f.alt)
        case let .average(f): (f.title, f.alt)
        case let .top(f): (f.title, f.alt)
        case let .bar(f), let .line(f): (f.title, f.alt)
        case let .goal(f): (f.title, f.alt)
        case let .streak(f): (f.title, f.alt)
        case let .calendar(f): (f.title, f.alt)
        case .unknown: ("", "")
        }
    }
}

/// `books.json`, written by the app beside Rust's files.
struct WidgetBooks: Codable, Equatable, Identifiable {
    let id: UUID
    let name: String
    /// A widget may log into them with one tap: no Face ID stands in between.
    let logsDirectly: Bool
}

/// `failure.json`: why a widget's button logged nothing. iOS shows no error
/// for one, so the widget says it, until something is logged or the day ends.
struct WidgetFailure: Codable, Equatable {
    let day: String
    let text: String
}

/// The widget files of every books that allow widgets, one folder each.
struct WidgetStore {
    private let place: WidgetFolders

    init(root: URL) {
        self.place = WidgetFolders(root: root)
    }

    /// The App Group's; `nil` in a build without the group.
    init?() {
        guard let place = WidgetFolders(group: ReporterLinks.appGroup) else { return nil }
        self.place = place
    }

    func folder(_ books: UUID) -> URL { self.place.folder(books) }

    /// The ids that have a folder, whatever is in it.
    var folders: [UUID] { self.place.ids }

    /// By name.
    var books: [WidgetBooks] {
        self.folders.compactMap { self.read("books.json", of: $0, as: WidgetBooks.self) }
            .sorted { ($0.name, $0.id.uuidString) < ($1.name, $1.id.uuidString) }
    }

    func books(_ id: UUID) -> WidgetBooks? {
        self.read("books.json", of: id, as: WidgetBooks.self)
    }

    func index(_ books: UUID) -> WidgetIndex? {
        self.read("index.json", of: books, as: WidgetIndex.self)
    }

    func trackers(_ books: UUID) -> WidgetTrackers? {
        self.read("trackers.json", of: books, as: WidgetTrackers.self)
    }

    /// Every books' trackers, those `pick` takes, each under a name no other
    /// has: `admin`, or `business admin` beside another journal's or books'.
    func listed(_ pick: (WidgetBooks, WidgetTrackers) -> [WidgetTrackers.Tracker]) -> [ListedTracker] {
        let all = self.books.flatMap { entry -> [ListedTracker] in
            let trackers = self.trackers(entry.id).map { pick(entry, $0) } ?? []
            let names = AccountNames.short(trackers.map(\.account))
            return trackers.map {
                let name = names[$0.account] ?? $0.label
                return ListedTracker(
                    address: TrackerAddress(books: entry.id, account: $0.account, journal: $0.journal),
                    name: $0.place.map { "\($0) \(name)" } ?? name, books: entry, tracker: $0
                )
            }
        }
        return all.map { one in
            let isShared = all.contains { $0.books.id != one.books.id && $0.name == one.name }
            return isShared ? one.named("\(one.books.name) \(one.name)") : one
        }
    }

    func block(_ block: WidgetIndex.Block, of books: UUID) -> WidgetBlock? {
        block.file.flatMap { self.read($0, of: books, as: WidgetBlock.self) }
    }

    /// Writes `books.json`; whether it changed.
    func save(_ books: WidgetBooks) throws -> Bool {
        guard self.books(books.id) != books else { return false }
        let folder = self.folder(books.id)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try JSONEncoder().encode(books).write(to: folder.appending(path: "books.json"), options: .atomic)
        return true
    }

    func failure(_ books: UUID, on day: String) -> String? {
        self.read("failure.json", of: books, as: WidgetFailure.self).flatMap { $0.day == day ? $0.text : nil }
    }

    /// `nil` takes it back.
    func save(_ failure: WidgetFailure?, for books: UUID) {
        let file = self.folder(books).appending(path: "failure.json")
        if let failure {
            try? JSONEncoder().encode(failure).write(to: file, options: .atomic)
        } else {
            try? FileManager.default.removeItem(at: file)
        }
    }

    func health(_ books: UUID) -> HealthRecorded? {
        self.read("health.json", of: books, as: HealthRecorded.self)
    }

    /// `nil` takes it away. Returns whether it changed.
    func save(health: HealthRecorded?, for books: UUID) -> Bool {
        guard self.health(books) != health else { return false }
        return self.write(health, "health.json", of: books)
    }

    func healthSeen(_ books: UUID) -> HealthSeen? {
        self.read("health-now.json", of: books, as: HealthSeen.self)
    }

    func save(_ seen: HealthSeen, for books: UUID) {
        _ = self.write(seen, "health-now.json", of: books)
    }

    private func write(_ value: (some Encodable)?, _ name: String, of books: UUID) -> Bool {
        let file = self.folder(books).appending(path: name)
        guard let value else { return (try? FileManager.default.removeItem(at: file)) != nil }
        return (try? JSONEncoder().encode(value).write(to: file, options: .atomic)) != nil
    }

    /// Everything a widget knew of these books.
    func remove(_ books: UUID) throws {
        try FileManager.default.removeItem(at: self.folder(books))
    }

    private func read<T: Decodable>(_ name: String, of books: UUID, as _: T.Type) -> T? {
        // A file name from index.json, never a path.
        guard !name.contains("/"), let data = try? Data(contentsOf: self.folder(books).appending(path: name)) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }
}

/// Which of a file's days to show on a date.
enum WidgetDay {
    /// The day's own, or the latest before it with `asOf`: the day those
    /// numbers were true. `nil` with nothing to show.
    static func pick<Day>(_ days: [Day], on today: String, day: (Day) -> String) -> (shown: Day, asOf: String?)? {
        if let exact = days.first(where: { day($0) == today }) { return (exact, nil) }
        // Past the last day written: the first one is what was really known.
        if let first = days.first, day(first) < today { return (first, day(first)) }
        return days.first.map { ($0, nil) }
    }

    /// `date` as the files write it, in this device's time zone.
    static func iso(_ date: Date, calendar: Calendar = .current) -> String {
        var gregorian = Calendar(identifier: .gregorian)
        gregorian.timeZone = calendar.timeZone
        let day = gregorian.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", day.year ?? 1970, day.month ?? 1, day.day ?? 1)
    }

    static func date(_ iso: String, calendar: Calendar = .current) -> Date? {
        let parts = iso.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        var gregorian = Calendar(identifier: .gregorian)
        gregorian.timeZone = calendar.timeZone
        return gregorian.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
    }

    /// `as of Tuesday`; a date once that weekday would be ambiguous.
    static func asOf(_ iso: String, now: Date, calendar: Calendar = .current, locale: Locale = .current) -> String {
        guard let date = self.date(iso, calendar: calendar) else { return "as of \(iso)" }
        let days = calendar.dateComponents([.day], from: date, to: now).day ?? 0
        let style = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone)
        return "as of \(date.formatted(days < 7 ? style.weekday(.wide) : style.month(.abbreviated).day()))"
    }
}

/// Names a thing inside some books, as a widget remembers it.
protocol BooksAddress: Equatable {
    var books: UUID { get }
    var parts: [String] { get }
    init?(books: UUID, parts: [String])
}

extension BooksAddress {
    /// `<books>|<part>|…`, each part percent-encoded.
    var id: String {
        ([self.books.uuidString] + self.parts.map {
            $0.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
        }).joined(separator: "|")
    }

    init?(id: String) {
        let all = id.split(separator: "|", omittingEmptySubsequences: false).map { String($0).removingPercentEncoding ?? "" }
        guard let books = all.first.flatMap(UUID.init(uuidString:)) else { return nil }
        self.init(books: books, parts: Array(all.dropFirst()))
    }
}

struct BlockAddress: BooksAddress {
    let books: UUID
    let report: String
    let block: String
    let title: String

    init(books: UUID, report: String, block: String, title: String) {
        self.books = books
        self.report = report
        self.block = block
        self.title = title
    }

    var parts: [String] { [self.report, self.block, self.title] }

    init?(books: UUID, parts: [String]) {
        guard parts.count == 3 else { return nil }
        self.init(books: books, report: parts[0], block: parts[1], title: parts[2])
    }
}

/// A tracker. The same account may be tracked in several journals, so it takes
/// both to say which. An address from before journals were in it has none.
struct TrackerAddress: BooksAddress {
    let books: UUID
    let account: String
    let journal: String?

    init(books: UUID, account: String, journal: String?) {
        self.books = books
        self.account = account
        self.journal = journal
    }

    var parts: [String] { [self.account] + (self.journal.map { [$0] } ?? []) }

    init?(books: UUID, parts: [String]) {
        guard (1 ... 2).contains(parts.count) else { return nil }
        self.init(books: books, account: parts[0], journal: parts.count == 2 ? parts[1] : nil)
    }

    /// The one of `all` this is. With no journal to go by, the only one with
    /// the account: never one of two by guess.
    func find(in all: [ListedTracker]) -> ListedTracker? {
        if let exact = all.first(where: { $0.address == self }) { return exact }
        guard self.journal == nil else { return nil }
        let same = all.filter { $0.address.books == self.books && $0.address.account == self.account }
        return same.count == 1 ? same[0] : nil
    }
}

/// A tracker where names are chosen from: widgets, Siri, Shortcuts.
struct ListedTracker {
    let address: TrackerAddress
    let name: String
    let books: WidgetBooks
    let tracker: WidgetTrackers.Tracker

    fileprivate func named(_ name: String) -> ListedTracker {
        ListedTracker(address: self.address, name: name, books: self.books, tracker: self.tracker)
    }
}

/// A report by its path.
struct NameAddress: BooksAddress {
    let books: UUID
    let name: String

    init(books: UUID, name: String) {
        self.books = books
        self.name = name
    }

    var parts: [String] { [self.name] }

    init?(books: UUID, parts: [String]) {
        guard parts.count == 1 else { return nil }
        self.init(books: books, name: parts[0])
    }
}
