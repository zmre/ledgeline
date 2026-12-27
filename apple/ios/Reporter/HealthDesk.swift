import HealthKit
import Observation
import UIKit

/// Apple Health in one set of books: what the settings sheet asks for, and the
/// updates that follow. Nothing here touches HealthKit until the user turns it
/// on. What was chosen is in the books (`[health]` in ledgeline.toml); that
/// this device does the writing is kept on the device, and in the books by name
/// so that no second one does.
@MainActor
@Observable
final class HealthDesk {
    /// What this device writes, and to which books. In the app's own defaults.
    struct Here: Codable, Equatable {
        let books: UUID
        /// `HealthType` ids, as the books had them last.
        var data: [String]
        /// The last day read; the next update starts early enough to reach it.
        var through: String
        var updated: Date
        /// The latest day each type had something on.
        var latest: [String: String] = [:]
        /// Today's totals as they are in the books (`HealthRecorded`).
        var recorded: HealthRecorded?
        /// Why the last update wrote nothing.
        var problem: String?
    }

    /// How Health stands with the books on screen.
    enum State: Equatable {
        case loading
        /// Why these books, or this device, can't.
        case unavailable(String)
        case off(journals: [String])
        /// Set up, and this device writes.
        case on(HealthSettings)
        /// Set up, and nothing writes from here. `writer`: the device that
        /// does; `nil` when it was this one.
        case paused(HealthSettings, writer: String?)
        case failed(String)
    }

    /// Settled days are left alone: a late Watch sync is days old at most.
    private static let again = 14
    /// While the app is on screen, Health may report every few minutes.
    private static let rest: TimeInterval = 60
    private static let hereKey = "reporter.health"
    private static let nameKey = "reporter.health.device"

    private(set) var here: Here? {
        didSet {
            let data = self.here.flatMap { try? JSONEncoder().encode($0) }
            UserDefaults.standard.set(data, forKey: Self.hereKey)
        }
    }

    private(set) var state = State.loading
    /// What is going on, for the sheet; `nil` when nothing is.
    private(set) var work: String?
    var isShown = false

    private let model: AppModel
    private unowned let outside: ReporterOutside
    /// Made on first use: nothing of Health is touched before.
    @ObservationIgnored private lazy var store = HKHealthStore()
    @ObservationIgnored private var observers: [HKObserverQuery] = []
    /// Health's observers that wait for the next update to finish.
    @ObservationIgnored private var waiting: [HKObserverQueryCompletionHandler] = []

    init(model: AppModel, outside: ReporterOutside) {
        self.model = model
        self.outside = outside
        self.here = UserDefaults.standard.data(forKey: Self.hereKey).flatMap { try? JSONDecoder().decode(Here.self, from: $0) }
    }

    /// `iPhone 4F6C`: iOS gives an app no better name for the device.
    let name: String = {
        if let name = UserDefaults.standard.string(forKey: nameKey) { return name }
        let name = "\(UIDevice.current.model) \(String(format: "%04X", UInt16.random(in: 0 ... .max)))"
        UserDefaults.standard.set(name, forKey: nameKey)
        return name
    }()

    static let types: [HealthDataType] = healthDataTypes()

    /// UniFFI's own description of an error is its name in Swift.
    static func words(_ error: any Error) -> String {
        switch error {
        case let HealthError.OtherDevice(writer): "\(writer) writes Health data to these books."
        case let HealthError.NotDownloaded(paths): "Still downloading: \(paths.joined(separator: ", ")). Try again in a moment."
        case HealthError.NotSetUp: "Apple Health isn't set up in these books."
        case HealthError.Nothing: "Health returned nothing, so nothing was written. iOS doesn't say whether access was refused: "
            + "check it in the Health app, under your picture → Apps → Reporter."
            + (UIDevice.current.userInterfaceIdiom == .pad ? " An iPad also needs Health to sync through iCloud." : "")
        case let HealthError.Failed(message): message
        case let error as MobileError: EngineOpenError(error).localizedDescription
        default: error.localizedDescription
        }
    }

    private var shown: SavedBooks? { self.model.session.flatMap { self.model.store.ledger($0.ledgerID) } }

    // MARK: The sheet

    func show() {
        self.state = .loading
        self.isShown = true
        Task { await self.load() }
    }

    func load() async {
        guard let books = self.shown else {
            self.state = .unavailable("Open some books first.")
            return
        }
        guard HKHealthStore.isHealthDataAvailable() else {
            self.state = .unavailable("There is no Health data on this device.")
            return
        }
        guard books.scope == .folder else {
            self.state = .unavailable("The sample is written anew each time it opens. Open your own books to add Health data.")
            return
        }
        do {
            let settings = try await self.inBooks(books) { try $0.settings() }
            guard let settings else {
                if self.here?.books == books.id { self.stop() }
                self.state = .off(journals: try await self.inBooks(books) { try $0.journals() })
                return
            }
            if settings.writer != self.name {
                if self.here?.books == books.id { self.stop() }
                self.state = .paused(settings, writer: settings.writer)
            } else {
                self.state = self.here?.books == books.id ? .on(settings) : .paused(settings, writer: nil)
            }
        } catch {
            self.state = .failed(Self.words(error))
        }
    }

    /// Other books this device writes to: one set at a time.
    var elsewhere: SavedBooks? {
        guard let here, here.books != self.shown?.id else { return nil }
        return self.model.store.ledger(here.books)
    }

    /// What `setup` would write, or why it can't be.
    func plan(_ setup: HealthSetup) async throws -> HealthPlan {
        guard let books = self.shown else { throw ReporterActionError.openTheApp }
        return try await self.inBooks(books) { try $0.plan(setup: setup) }
    }

    func setUp(_ setup: HealthSetup, from start: Date) async throws {
        try await self.working("Reading Health…") { books in
            let types = setup.data.compactMap(HealthType.init(rawValue:))
            try await self.ask(for: types)
            let parts = try await self.reader(setup.units).parts(types, from: start, now: Self.latest(setup.feed))
            self.work = "Writing \(setup.folder)…"
            let settings = try await self.inTurn(books) { try $0.setUp(setup: setup, parts: parts) }
            self.begin(books, settings, parts)
        }
    }

    /// Write from this device: again, or instead of another one. From the last
    /// day the books have, however long nothing was written.
    func resume() async throws {
        try await self.working("Reading Health…") { books in
            let settings = try await self.inTurn(books) { [name] in try $0.takeOver(writer: name) }
            try await self.ask(for: settings.data.compactMap(HealthType.init(rawValue:)))
            let last = try await self.inBooks(books) { try $0.lastDay() }
            self.begin(books, settings, [], through: last ?? settings.start)
            try await self.write(since: nil)
        }
    }

    func choose(_ data: [String]) async throws {
        try await self.working("Reading Health…") { books in
            guard case let .on(before) = self.state else { return }
            let new = data.filter { !before.data.contains($0) }.compactMap(HealthType.init(rawValue:))
            try await self.ask(for: new)
            let settings = try await self.inTurn(books) { try $0.choose(data: data) }
            self.here?.data = settings.data
            self.observe()
            if !new.isEmpty { try await self.write(new, since: settings.start) }
        }
    }

    /// Every day from the start, not only the recent ones.
    func readAgain() async throws {
        try await self.working("Reading Health…") { _ in
            guard case let .on(settings) = self.state else { return }
            try await self.write(since: settings.start)
        }
    }

    func updateNow() async throws {
        try await self.working("Reading Health…") { _ in try await self.write(since: nil) }
    }

    /// Stops reading. The files stay.
    func turnOff() async {
        self.stop()
        await self.outside.renew(nil)
        await self.load()
    }

    /// Takes Health's files out of the books.
    func remove() async throws {
        try await self.working("Removing…") { books in
            try await self.inTurn(books) { try $0.remove() }
            if self.here?.books == books.id { self.stop() }
        }
    }

    private func working(_ what: String, _ job: (SavedBooks) async throws -> Void) async throws {
        guard self.work == nil, let books = self.shown else { return }
        self.work = what
        let time = BackgroundTime(name: "health")
        defer {
            self.work = nil
            time.end()
        }
        do {
            try await job(books)
        } catch {
            await self.load()
            throw error
        }
        await self.load()
        await self.outside.renew(books.id)
    }

    /// iOS asks for those it hasn't asked for yet, and never says what the
    /// answer was.
    private func ask(for types: [HealthType]) async throws {
        guard !types.isEmpty else { return }
        try await self.store.requestAuthorization(toShare: [], read: types.reduce(into: []) { $0.formUnion($1.asked) })
    }

    private func begin(
        _ books: SavedBooks, _ settings: HealthSettings, _ parts: [HealthPart], through: String = LogLine.iso(.now)
    ) {
        self.here = Here(books: books.id, data: settings.data, through: through, updated: .now)
        self.note(parts, settings)
        self.observe()
    }

    private func stop() {
        self.observers.forEach(self.store.stop)
        self.observers = []
        self.here = nil
        self.store.disableAllBackgroundDelivery { _, error in
            if let error { Log.info("health: background delivery stays on: \(error.localizedDescription)") }
        }
    }

    // MARK: Updates

    /// At launch, also one in the background: iOS hands news to observers that
    /// are there by then.
    func started() {
        guard self.here != nil else { return }
        self.observe()
    }

    private func observe() {
        self.observers.forEach(self.store.stop)
        self.observers = (self.here?.data ?? []).compactMap(HealthType.init(rawValue:)).map { type in
            let query = HKObserverQuery(sampleType: type.watched, predicate: nil) { [weak self] _, done, error in
                Task { @MainActor in
                    guard let self, error == nil else { return done() }
                    self.heard(done)
                }
            }
            self.store.execute(query)
            // Apple slows down what changes all the time, steps to hourly.
            self.store.enableBackgroundDelivery(for: type.watched, frequency: .immediate) { _, error in
                if let error { Log.info("health: no background delivery of \(type.rawValue): \(error.localizedDescription)") }
            }
            return query
        }
    }

    /// Several types come at once: one update answers them all.
    private func heard(_ done: @escaping HKObserverQueryCompletionHandler) {
        self.waiting.append(done)
        guard self.waiting.count == 1 else { return }
        Task {
            let isShown = UIApplication.shared.applicationState == .active
            let since = self.here.map { Date.now.timeIntervalSince($0.updated) } ?? 0
            try? await Task.sleep(for: .seconds(isShown ? max(1, Self.rest - since) : 1))
            let answered = self.waiting
            self.waiting = []
            await self.update(why: "news")
            answered.forEach { $0() }
        }
    }

    /// The app is on screen again.
    func cameBack() {
        guard let here, Date.now.timeIntervalSince(here.updated) > Self.rest else { return }
        Task { await self.update(why: "opened") }
    }

    private func update(why: String) async {
        do {
            try await self.write(since: nil)
        } catch {
            Log.info("health: not updated (\(why)): \(Self.words(error))")
        }
    }

    /// The Shortcuts action.
    func updateFromOutside() async throws -> String {
        guard let here else { throw ReporterActionError.refused("Apple Health isn't turned on in Reporter's settings.") }
        do {
            try await self.write(since: nil)
        } catch {
            throw ReporterActionError.refused("Not updated: \(Self.words(error))")
        }
        return self.model.store.ledger(here.books)?.name ?? ""
    }

    /// Reads the recent days (or those from `since` on) and writes what
    /// changed. The widgets follow while iOS lets the app run. Throws when
    /// nothing was read, also when this device no longer writes.
    private func write(_ only: [HealthType]? = nil, since: String?) async throws {
        self.model.store.reload()
        guard let here else { return }
        guard let books = self.model.store.ledger(here.books) else {
            self.stop()
            throw HealthError.Failed(message: "The books aren't in Reporter any more.")
        }
        do {
            let settings = try await self.inBooks(books) { try $0.settings() }
            guard let settings else { throw HealthError.NotSetUp }
            guard settings.writer == self.name else { throw HealthError.OtherDevice(writer: settings.writer) }
            let types = only ?? settings.data.compactMap(HealthType.init(rawValue:))
            let start = ContinuousClock.now
            let parts = try await self.reader(settings.units)
                .parts(types, from: self.first(settings, since: since), now: Self.latest(settings.feed))
            let changed = try await self.inTurn(books) { [name] in try $0.write(writer: name, parts: parts) }
            Log.info("health: \(parts.reduce(0) { $0 + $1.rows.count }) row(s) in \(millis(since: start))ms, changed=\(changed)")
            if only == nil { self.here?.through = LogLine.iso(.now) }
            self.note(parts, settings)
            if changed { await self.outside.renew(books.id) }
        } catch HealthError.NotSetUp {
            self.stop()
            throw HealthError.NotSetUp
        } catch let HealthError.OtherDevice(writer) {
            self.stop()
            throw HealthError.OtherDevice(writer: writer)
        } catch {
            // Locked is how it is most of the time, not a problem.
            if !(error is HealthReadError) { self.here?.problem = Self.words(error) }
            throw error
        }
    }

    /// The last moment to read. An imported day is imported once, so it has to
    /// be final: the Watch may be two days late.
    private static func latest(_ feed: HealthFeed) -> Date {
        let calendar = Calendar.current
        guard feed == .import, let yesterday = calendar.date(byAdding: .day, value: -1, to: calendar.startOfDay(for: .now)) else { return .now }
        return yesterday.addingTimeInterval(-1)
    }

    /// The day to read from: two weeks back, or as far as the last update
    /// reached if that is longer ago, but never before the start.
    private func first(_ settings: HealthSettings, since: String?) -> Date {
        let calendar = Calendar.current
        let start = WidgetDay.date(settings.start) ?? .now
        if let since { return WidgetDay.date(since) ?? start }
        let reached = [self.here.flatMap { WidgetDay.date($0.through) } ?? .now, .now].min()!
        return max(start, calendar.date(byAdding: .day, value: 1 - Self.again, to: reached) ?? start)
    }

    /// What `parts` had, for the sheet and the widgets.
    private func note(_ parts: [HealthPart], _ settings: HealthSettings) {
        guard var here else { return }
        here.updated = .now
        here.problem = nil
        here.data = settings.data
        let today = LogLine.iso(.now)
        var totals = here.recorded.flatMap { $0.day == today ? $0.totals : nil } ?? [:]
        for part in parts {
            if let last = part.rows.map(\.day).max() { here.latest[part.data] = max(last, here.latest[part.data] ?? "") }
            // A sum's metric is called as its type is, and so is its account.
            if HealthType(rawValue: part.data)?.quantity(miles: false)?.figure == .total, let row = part.rows.last(where: { $0.day == today }) {
                totals["health:\(part.data)"] = .init(type: part.data, value: row.value)
            }
        }
        // Those with nothing yet today are Health's, too.
        for id in settings.data where HealthType(rawValue: id)?.quantity(miles: false)?.figure == .total {
            totals["health:\(id)"] = totals["health:\(id)"] ?? .init(type: id, value: 0)
        }
        here.recorded = HealthRecorded(day: today, miles: settings.units == .us, totals: totals)
        self.here = here
    }

    private func reader(_ units: HealthUnits) -> HealthReader {
        HealthReader(store: self.store, units: units)
    }

    // MARK: The books

    /// Writing waits its turn: a log entry or a widget file may be under way.
    private func inTurn<T: Sendable>(_ books: SavedBooks, _ use: @escaping @Sendable (HealthBooks) throws -> T) async throws -> T {
        try await self.outside.inTurn { try await self.inBooks(books, use) }
    }

    private func inBooks<T: Sendable>(_ books: SavedBooks, _ use: @escaping @Sendable (HealthBooks) throws -> T) async throws -> T {
        let access = try await self.model.store.access(books)
        let located = await self.model.store.locatedAccess(books)
        // The access has to outlive the last read and write.
        defer { withExtendedLifetime((access, located)) {} }
        let (path, main, places, coordinator) = (access.path, books.mainFile, located.mapValues(\.path), self.model.coordinator)
        return try await Task.detached(priority: .userInitiated) {
            try use(HealthBooks.open(rootPath: path, mainFile: main, coordinator: coordinator, located: places))
        }.value
    }
}
