import Foundation
import Observation

/// The log sheet's state, one for the app: what asked for it, what is typed,
/// and what was logged last (for Undo). It may be up before any books are:
/// a quick action shows it at once and the books open behind it.
@MainActor
@Observable
final class LogDesk {
    /// The sheet is up.
    var isShown = false
    private(set) var slots: [TrackClient.Slot] = []
    private(set) var trackers: [TrackClient.Tracker] = []
    /// The favourite being logged, or `nil`: the slots and the typed line.
    var pick: TrackClient.Slot? { didSet { self.startInput() } }
    var typed = ""
    var number = ""
    var minutes = ""
    var usesClock = false
    var start = Date.now
    var end = Date.now
    var note = ""
    var date = Date.now

    private(set) var preview: TrackClient.Preview?
    private(set) var ask: TrackClient.Ask?
    /// The journals a line could go to, until one is chosen.
    private(set) var which: [TrackClient.Place] = []
    private var journal: String?
    private(set) var problem: String?
    /// Why the books didn't open (`AppModel.openProblem`): the sheet shows it,
    /// and there is nothing to wait for.
    var openProblem: String?
    /// Writing, or waiting for the books to open to write.
    private(set) var busy = false
    /// What was logged last, while Undo is offered.
    private(set) var done: Done?

    struct Done: Equatable {
        let what: String
        let undo: String?
        var failed: String?
    }

    /// An entry was written, or taken back.
    var onWrite: @MainActor () -> Void = {}

    /// How long Undo is offered.
    private static let undoFor = Duration.seconds(6)

    /// What the sheet may show, kept up to date by `ReporterDeskView`.
    /// Locked until told otherwise.
    var access = LogAccess.locked {
        didSet {
            guard self.access != oldValue, let pick else { return }
            // Take back a reading that was filled in, or fill one in now.
            if oldValue == .open, self.number == self.filledIn { self.number = "" }
            if self.access == .open, self.number.isEmpty { self.fillIn(pick) }
        }
    }

    /// The reading the input started from.
    private(set) var filledIn: String?
    /// What was asked for, until the slots are there to pick from.
    private var wanted: LogTarget?
    private var previewed: Request?
    private var doneTimer: Task<Void, Never>?
    private var client: TrackClient?
    private var booksID: UUID?

    /// What the sheet would send now.
    struct Request: Equatable {
        let line: String
        let date: String
        let pick: TrackClient.Slot?
        var journal: String?
    }

    // MARK: Showing

    func show(_ target: LogTarget?) {
        self.clear()
        self.wanted = target
        self.isShown = true
        self.pickWanted()
    }

    private func clear() {
        self.pick = nil
        self.typed = ""
        self.note = ""
        self.date = .now
        self.preview = nil
        self.previewed = nil
        self.ask = nil
        self.which = []
        self.journal = nil
        self.problem = nil
    }

    private func pickWanted() {
        guard let wanted, let slot = slots.first(where: { $0.matches(wanted) }) ?? self.tracker(wanted) else { return }
        self.wanted = nil
        self.pick = slot.missing ? nil : slot
        if slot.missing { self.problem = "\(self.label(slot)) isn't in these books any more." }
    }

    /// A widget and Siri can name any tracker, not just a favourite.
    private func tracker(_ target: LogTarget) -> TrackClient.Slot? {
        guard case let .account(account, nil, journal) = target,
              let tracker = self.tracker(account, in: journal) else { return nil }
        // No journal was named: the server asks, if there are several.
        return TrackClient.Slot(
            key: -1, kind: "tracker", account: account, from: nil, commodity: nil, template: nil,
            trackerKind: tracker.kind, missing: false, journal: journal
        )
    }

    private func tracker(_ account: String, in journal: String?) -> TrackClient.Tracker? {
        self.trackers.first { $0.account == account && (journal == nil || $0.journal == journal) }
    }

    /// The books to log into, before they are open: their favourites as last
    /// seen. Books that ask for Face ID (`keepsSlots` false) have none saved,
    /// and what an earlier open left here goes.
    func prepare(for id: UUID, keepsSlots: Bool) {
        guard self.client == nil || self.booksID != id else { return }
        if self.booksID != id || !keepsSlots {
            self.slots = keepsSlots ? LogDeskCache.load(id) : []
            self.trackers = []
        }
        self.client = nil
        self.booksID = id
        self.pickWanted()
    }

    /// The books are open. `keepsSlots` is false for books that ask for Face
    /// ID: nothing of theirs is kept outside them.
    func attach(_ client: TrackClient, books id: UUID, keepsSlots: Bool) async {
        self.prepare(for: id, keepsSlots: keepsSlots)
        self.client = client
        await self.load()
        LogDeskCache.save(keepsSlots ? self.slots : [], for: id)
    }

    /// The books closed: their readings go with them.
    func detach() {
        self.client = nil
        self.trackers = []
    }

    func load() async {
        guard let client else { return }
        do {
            self.slots = try await client.slots()
            self.pickWanted()
            self.trackers = try await client.trackers()
            self.pickWanted()
            if self.wanted != nil {
                self.wanted = nil
                self.problem = "That isn't in these books any more."
            }
            // The last value arrived after the input did.
            if let pick, self.number.isEmpty { self.fillIn(pick) }
        } catch {
            self.problem = error.localizedDescription
        }
    }

    func label(_ slot: TrackClient.Slot) -> String {
        slot.label(among: self.slots)
    }

    // MARK: Input

    var tracker: TrackClient.Tracker? {
        self.pick.flatMap { self.tracker($0.account, in: $0.journal) }
    }

    /// A check already done on the sheet's day. Not said of locked books, nor
    /// known of a day more than a week back.
    func isDone(_ slot: TrackClient.Slot) -> Bool {
        guard self.access == .open, slot.tracker == .check else { return false }
        let day = LogLine.iso(self.date)
        return self.tracker(slot.account, in: slot.journal)?.card?.days?.contains { $0.date == day && $0.done } ?? false
    }

    private func startInput() {
        self.number = ""
        self.filledIn = nil
        if let pick { self.fillIn(pick) }
        self.minutes = ""
        self.usesClock = false
        self.end = .now
        self.start = Date.now.addingTimeInterval(-30 * 60)
        self.preview = nil
        self.previewed = nil
        self.ask = nil
        self.which = []
        self.journal = nil
        self.problem = nil
    }

    /// A level starts from its latest reading, in this region's writing.
    private func fillIn(_ slot: TrackClient.Slot) {
        guard self.access == .open, slot.tracker == .level, let last = self.tracker(slot.account, in: slot.journal)?.card?.value else { return }
        self.number = last.replacingOccurrences(of: ".", with: Locale.current.decimalSeparator ?? ".")
        self.filledIn = self.number
    }

    var request: Request? {
        let word: String?
        if let pick {
            let value: LogValue = switch pick.tracker {
            case .check: .check
            case .duration where self.usesClock: .span(start: self.start, end: self.end)
            case .duration: .duration(hours: self.number, minutes: self.minutes)
            default: .number(self.number)
            }
            word = LogLine.word(value)
        } else {
            let line = self.typed.trimmingCharacters(in: .whitespaces)
            return line.isEmpty ? nil : Request(line: line, date: LogLine.iso(self.date), pick: nil, journal: self.journal)
        }
        return word.map {
            Request(line: LogLine.line($0, note: self.note), date: LogLine.iso(self.date), pick: self.pick, journal: self.journal)
        }
    }

    /// The entry on screen is the one that would be written.
    var isPreviewed: Bool {
        self.preview != nil && self.previewed == self.request
    }

    /// A picked tracker's value says what it writes. A typed line and money
    /// are written only once read back.
    var canLog: Bool {
        guard !self.busy, self.access != .locked, let request else { return false }
        return request.pick?.tracker != nil || self.isPreviewed
    }

    /// Reads the line back, a moment after typing stops.
    func readBack() async {
        guard let request, let client else {
            if self.request == nil { self.preview = nil; self.ask = nil; self.which = []; self.problem = nil }
            return
        }
        try? await Task.sleep(for: .milliseconds(200))
        guard !Task.isCancelled else { return }
        do {
            let answer = try await self.send(request, to: client, log: false)
            guard !Task.isCancelled, request == self.request else { return }
            self.preview = answer.preview
            self.previewed = request
            self.ask = answer.ask
            self.which = answer.which ?? []
            self.problem = nil
        } catch {
            guard !Task.isCancelled, request == self.request else { return }
            self.preview = nil
            self.ask = nil
            self.which = []
            self.problem = error.localizedDescription
        }
    }

    func choose(_ account: String) {
        guard let ask else { return }
        self.typed = LogLine.answer(self.typed, word: ask.word, account: account)
    }

    func choose(_ place: TrackClient.Place) {
        self.which = []
        self.journal = place.journal
    }

    private func send(_ request: Request, to client: TrackClient, log: Bool) async throws -> TrackClient.Answer {
        let pick = request.pick.map { TrackClient.Pick(account: $0.account, from: $0.from, commodity: $0.commodity, journal: $0.journal) }
        return try await client.quick(line: request.line, date: request.date, pick: pick, journal: request.journal, log: log)
    }

    // MARK: Writing

    /// Writes what is on screen. Pressed before the books are open, it waits
    /// for them, unless what is on screen changes or they don't open. The
    /// sheet closes (or, for `another`, is cleared) only once
    /// the entry is in the books; a failure leaves it as it was, with why.
    func log(another: Bool = false) async {
        guard !self.busy, self.access != .locked, let request else { return }
        self.busy = true
        defer { self.busy = false }
        self.problem = nil
        do {
            while self.client == nil {
                try await Task.sleep(for: .milliseconds(100))
                guard self.isShown, self.access != .locked, self.openProblem == nil, request == self.request else { return }
            }
            guard let client else { return }
            let answer = try await self.send(request, to: client, log: true)
            guard let logged = answer.logged else {
                self.ask = answer.ask
                return
            }
            Log.info("log sheet: wrote an entry")
            Haptics.play(NativeHapticStyle.success.rawValue)
            self.onWrite()
            self.offerUndo(Done(what: answer.preview?.what ?? "the entry", undo: logged.undo))
            self.clear()
            if !another { self.isShown = false }
            await self.load()
        } catch is CancellationError {
        } catch {
            Haptics.play(NativeHapticStyle.warning.rawValue)
            self.problem = error.localizedDescription
        }
    }

    private func offerUndo(_ done: Done) {
        self.done = done
        self.doneTimer?.cancel()
        self.doneTimer = Task {
            try? await Task.sleep(for: Self.undoFor)
            if !Task.isCancelled { self.done = nil }
        }
    }

    func undo() async {
        guard let token = done?.undo, let client else { return }
        self.doneTimer?.cancel()
        do {
            try await client.undo(token)
            Haptics.play(NativeHapticStyle.light.rawValue)
            self.done = nil
            self.onWrite()
            await self.load()
        } catch {
            Haptics.play(NativeHapticStyle.warning.rawValue)
            self.offerUndo(Done(what: "", undo: nil, failed: error.localizedDescription))
        }
    }
}

/// The favourites as last seen, per books, in this app's own defaults.
enum LogDeskCache {
    private static func key(_ id: UUID) -> String {
        "reporter.slots.\(id.uuidString)"
    }

    static func load(_ id: UUID) -> [TrackClient.Slot] {
        UserDefaults.standard.data(forKey: self.key(id))
            .flatMap { try? JSONDecoder().decode([TrackClient.Slot].self, from: $0) } ?? []
    }

    /// Nothing to keep removes what was.
    static func save(_ slots: [TrackClient.Slot], for id: UUID) {
        let data = slots.isEmpty ? nil : try? JSONEncoder().encode(slots)
        UserDefaults.standard.set(data, forKey: self.key(id))
    }
}
