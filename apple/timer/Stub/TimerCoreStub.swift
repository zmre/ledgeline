// A stand-in for the UniFFI bindings of `invoicer-ffi --features timer`.
//
// The declarations mirror, name for name, the Swift UniFFI 0.33 generates for
// the Rust `TimerCore` surface (compare apple/ios/Generated/): records are
// structs with camelCase fields and a memberwise `public init`, plain enums
// have lowerCamelCase cases, the error enum keeps its Rust variant names, a
// named constructor is a static func, and a `with_foreign` trait is a protocol
// plus an `…Impl` class. The app compiles against either file unchanged:
// build.sh builds this one into the `TimerFFI` module when it has no Rust
// library, and the generated `invoicer_ffi.swift` otherwise.
//
// Behind the declarations is an in-memory fake, enough to drive the UI:
// nine slots, a running timer, search, pins, notes and the menu bar title.
// Nothing is saved. Environment switches, for checking the panel's states:
//   LEDGELINE_TIMER_STUB=nobooks | unconfigured | problem | stopped
//   LEDGELINE_TIMER_STUB_EXTERNAL=<seconds>   an outside switch every N seconds,
//                                             reported through the listener

import Foundation

// MARK: - Records

public struct TimerSettings: Equatable, Hashable {
    public var books: String?
    public var hotkey: String
    public var directKeys: Bool
    public var toast: Bool
    public var runningShows: RunningShows

    public init(books: String?, hotkey: String, directKeys: Bool, toast: Bool, runningShows: RunningShows) {
        self.books = books
        self.hotkey = hotkey
        self.directKeys = directKeys
        self.toast = toast
        self.runningShows = runningShows
    }
}

#if compiler(>=6)
extension TimerSettings: Sendable {}
#endif

public struct TimerState: Equatable, Hashable {
    public var books: String?
    public var booksName: String?
    public var configured: Bool
    public var problem: String?
    public var person: String?
    public var step: Int64
    public var slots: [TimerSlot]
    public var running: TimerRunning?
    public var todayMinutes: Int64

    public init(
        books: String?, booksName: String?, configured: Bool, problem: String?, person: String?,
        step: Int64, slots: [TimerSlot], running: TimerRunning?, todayMinutes: Int64
    ) {
        self.books = books
        self.booksName = booksName
        self.configured = configured
        self.problem = problem
        self.person = person
        self.step = step
        self.slots = slots
        self.running = running
        self.todayMinutes = todayMinutes
    }
}

#if compiler(>=6)
extension TimerState: Sendable {}
#endif

public struct TimerSlot: Equatable, Hashable {
    public var key: UInt8
    public var kind: TimerSlotKind
    public var account: String?
    public var label: String?
    public var todayMinutes: Int64
    public var running: Bool

    public init(key: UInt8, kind: TimerSlotKind, account: String?, label: String?, todayMinutes: Int64, running: Bool) {
        self.key = key
        self.kind = kind
        self.account = account
        self.label = label
        self.todayMinutes = todayMinutes
        self.running = running
    }
}

#if compiler(>=6)
extension TimerSlot: Sendable {}
#endif

public struct TimerRunning: Equatable, Hashable {
    public var account: String
    public var label: String
    public var slot: UInt8?
    public var since: String
    public var sessionMinutes: Int64
    public var shownMinutes: Int64
    public var note: String?

    public init(
        account: String, label: String, slot: UInt8?, since: String,
        sessionMinutes: Int64, shownMinutes: Int64, note: String?
    ) {
        self.account = account
        self.label = label
        self.slot = slot
        self.since = since
        self.sessionMinutes = sessionMinutes
        self.shownMinutes = shownMinutes
        self.note = note
    }
}

#if compiler(>=6)
extension TimerRunning: Sendable {}
#endif

public struct TimerChange: Equatable, Hashable {
    public var kind: TimerChangeKind
    public var started: String?
    public var stopped: String?
    public var stoppedMinutes: Int64?
    public var slot: UInt8?
    public var text: String

    public init(
        kind: TimerChangeKind, started: String?, stopped: String?,
        stoppedMinutes: Int64?, slot: UInt8?, text: String
    ) {
        self.kind = kind
        self.started = started
        self.stopped = stopped
        self.stoppedMinutes = stoppedMinutes
        self.slot = slot
        self.text = text
    }
}

#if compiler(>=6)
extension TimerChange: Sendable {}
#endif

public struct TimerAccount: Equatable, Hashable {
    public var account: String
    public var label: String

    public init(account: String, label: String) {
        self.account = account
        self.label = label
    }
}

#if compiler(>=6)
extension TimerAccount: Sendable {}
#endif

// MARK: - Enums

public enum RunningShows: Equatable, Hashable {
    case account
    case day
    case session
}

#if compiler(>=6)
extension RunningShows: Sendable {}
#endif

public enum TimerSlotKind: Equatable, Hashable {
    case pinned
    case recent
    case other
}

#if compiler(>=6)
extension TimerSlotKind: Sendable {}
#endif

public enum TimerChangeKind: Equatable, Hashable {
    case started
    case stopped
    case switched
    case adjusted
    case snapped
    case nothing
}

#if compiler(>=6)
extension TimerChangeKind: Sendable {}
#endif

public enum TimerError: Swift.Error, Equatable, Hashable, Foundation.LocalizedError {
    case NoBooks
    case NotSetUp
    case SlotEmpty(slot: UInt8)
    case Books(message: String)
    case Write(message: String)

    public var errorDescription: String? {
        String(reflecting: self)
    }
}

#if compiler(>=6)
extension TimerError: Sendable {}
#endif

// MARK: - Listener

public protocol TimerListener: AnyObject, Sendable {
    func onChange(change: TimerChange?, state: TimerState)
}

/// UniFFI's wrapper for a listener implemented in Rust. Unused by the app.
open class TimerListenerImpl: TimerListener, @unchecked Sendable {
    public init() {}

    open func onChange(change: TimerChange?, state: TimerState) {}
}

// MARK: - TimerCore

public protocol TimerCoreProtocol: AnyObject, Sendable {
    func accounts(query: String) -> [TimerAccount]
    func adjust(minutes: Int64) throws -> TimerChange
    func saveSettings(settings: TimerSettings) throws
    func secondsToNextMinute() -> Double?
    func setNote(note: String) throws
    func setPin(slot: UInt8, account: String?) throws
    func settings() -> TimerSettings
    func snap() throws -> TimerChange
    func state() -> TimerState
    func stop() throws -> TimerChange
    func title() -> String?
    func toggleAccount(account: String) throws -> TimerChange
    func toggleSlot(slot: UInt8) throws -> TimerChange
    func unwatch()
    func watch(listener: TimerListener)
}

open class TimerCore: TimerCoreProtocol, @unchecked Sendable {
    private let fake: FakeTracker

    private init(fake: FakeTracker) {
        self.fake = fake
    }

    public static func `open`() -> TimerCore {
        TimerCore(fake: FakeTracker(mode: ProcessInfo.processInfo.environment["LEDGELINE_TIMER_STUB"] ?? ""))
    }

    open func accounts(query: String) -> [TimerAccount] { fake.accounts(query: query) }
    open func adjust(minutes: Int64) throws -> TimerChange { try fake.adjust(minutes: minutes) }
    open func saveSettings(settings: TimerSettings) throws { try fake.saveSettings(settings) }
    open func secondsToNextMinute() -> Double? { fake.secondsToNextMinute() }
    open func setNote(note: String) throws { try fake.setNote(note) }
    open func setPin(slot: UInt8, account: String?) throws { try fake.setPin(slot: slot, account: account) }
    open func settings() -> TimerSettings { fake.currentSettings() }
    open func snap() throws -> TimerChange { try fake.snap() }
    open func state() -> TimerState { fake.currentState() }
    open func stop() throws -> TimerChange { try fake.stop() }
    open func title() -> String? { fake.title() }
    open func toggleAccount(account: String) throws -> TimerChange { try fake.toggle(account: account, slot: nil) }
    open func toggleSlot(slot: UInt8) throws -> TimerChange { try fake.toggleSlot(slot) }
    open func unwatch() { fake.setListener(nil) }
    open func watch(listener: TimerListener) { fake.setListener(listener) }
}

// MARK: - The fake

/// In-memory books. Every entry point takes the lock; the listener is called
/// outside it, on a background queue, as the Rust watcher does.
private final class FakeTracker: @unchecked Sendable {
    private struct Banked {
        var minutes: Int64
    }

    private struct Run {
        var account: String
        var start: Date
        var note: String?
    }

    private static let catalogue: [TimerAccount] = [
        ("clients:acme:website", "Acme · website"),
        ("clients:acme:support", "Acme · support"),
        ("clients:beta:support", "Beta · support"),
        ("clients:beta:migration", "Beta · migration"),
        ("clients:gamma:design", "Gamma · design"),
        ("clients:gamma:research", "Gamma · research"),
        ("clients:delta:audit", "Delta · audit"),
        ("internal:admin", "Admin"),
        ("internal:sales", "Sales"),
        ("internal:learning", "Learning"),
        ("internal:bookkeeping", "Bookkeeping"),
    ].map { TimerAccount(account: $0.0, label: $0.1) }

    private let lock = NSLock()
    private let mode: String
    private var settings: TimerSettings
    private var pins: [UInt8: String] = [
        1: "clients:acme:website",
        2: "clients:beta:support",
        3: "internal:admin",
    ]
    private var recents = ["clients:gamma:design", "internal:sales", "clients:acme:support", "internal:learning"]
    private var slotZero: String?
    private var banked: [String: Int64] = [
        "clients:acme:website": 83,
        "clients:beta:support": 45,
        "internal:admin": 2,
        "clients:gamma:design": 20,
    ]
    private var run: Run?
    private var lastEnd: Date?
    private var listener: TimerListener?
    private var externalTimer: DispatchSourceTimer?

    init(mode: String) {
        self.mode = mode
        settings = TimerSettings(
            books: mode == "nobooks" ? nil : "/Users/example/books/acme.journal",
            hotkey: "ctrl+alt+cmd+t",
            directKeys: false,
            toast: true,
            runningShows: .account
        )
        if mode != "stopped" {
            // 58 minutes in, so the title passes 59m → 1h 0m soon after launch.
            run = Run(account: "clients:acme:website", start: Date().addingTimeInterval(-58 * 60), note: nil)
        }
        lastEnd = Date().addingTimeInterval(-90 * 60)
        if let seconds = ProcessInfo.processInfo.environment["LEDGELINE_TIMER_STUB_EXTERNAL"].flatMap(Double.init), seconds > 0 {
            startExternalChanges(every: seconds)
        }
    }

    // MARK: Reads

    func currentSettings() -> TimerSettings {
        lock.withLock { settings }
    }

    func currentState() -> TimerState {
        lock.withLock { stateLocked(now: Date()) }
    }

    func accounts(query: String) -> [TimerAccount] {
        let words = query.lowercased().split(separator: " ")
        let matches = Self.catalogue.filter { candidate in
            let haystack = "\(candidate.account) \(candidate.label)".lowercased()
            return words.allSatisfy { haystack.contains($0) }
        }
        return Array(matches.prefix(50))
    }

    func title() -> String? {
        lock.withLock {
            guard let run else { return nil }
            return Self.format(shownMinutesLocked(run: run, now: Date()))
        }
    }

    func secondsToNextMinute() -> Double? {
        lock.withLock {
            guard let run else { return nil }
            let elapsed = max(0, Date().timeIntervalSince(run.start))
            return 60 - elapsed.truncatingRemainder(dividingBy: 60)
        }
    }

    // MARK: Writes

    func saveSettings(_ new: TimerSettings) throws {
        lock.withLock { settings = new }
    }

    func setPin(slot: UInt8, account: String?) throws {
        try lock.withLock {
            try requireBooksLocked()
            guard (1...5).contains(slot) else { throw TimerError.Write(message: "Only slots 1–5 can be pinned") }
            pins[slot] = account
        }
    }

    func setNote(_ note: String) throws {
        try lock.withLock {
            try requireBooksLocked()
            guard run != nil else { throw TimerError.Write(message: "Nothing is running") }
            run?.note = note.isEmpty ? nil : note
        }
    }

    func toggleSlot(_ slot: UInt8) throws -> TimerChange {
        let account: String = try lock.withLock {
            try requireBooksLocked()
            guard let account = slotsLocked().first(where: { $0.key == slot })?.account else {
                throw TimerError.SlotEmpty(slot: slot)
            }
            return account
        }
        return try toggle(account: account, slot: slot)
    }

    func toggle(account: String, slot: UInt8?) throws -> TimerChange {
        try lock.withLock {
            try requireBooksLocked()
            let now = Date()
            if let current = run, current.account == account {
                return stopLocked(now: now)
            }
            if slot == nil, !pins.values.contains(account), !recents.contains(account) {
                slotZero = account
            }
            let previous = run.map { ($0, Self.wholeMinutes(from: $0.start, to: now)) }
            if let previous { bankLocked(previous.0, now: now) }
            run = Run(account: account, start: now, note: nil)
            let label = Self.label(account)
            let startedSlot = slotsLocked().first(where: { $0.account == account })?.key
            if let (old, minutes) = previous {
                return TimerChange(
                    kind: .switched, started: label, stopped: Self.label(old.account), stoppedMinutes: minutes,
                    slot: startedSlot, text: "⇄ \(label) (\(Self.label(old.account)) \(Self.format(minutes)))"
                )
            }
            let suffix = startedSlot.map { " (\($0))" } ?? ""
            return TimerChange(
                kind: .started, started: label, stopped: nil, stoppedMinutes: nil,
                slot: startedSlot, text: "▶ Started \(label)\(suffix)"
            )
        }
    }

    func stop() throws -> TimerChange {
        try lock.withLock {
            try requireBooksLocked()
            return stopLocked(now: Date())
        }
    }

    func adjust(minutes: Int64) throws -> TimerChange {
        try lock.withLock {
            try requireBooksLocked()
            guard let current = run else { throw TimerError.Write(message: "Nothing is running") }
            let shifted = current.start.addingTimeInterval(TimeInterval(-minutes * 60))
            run?.start = min(shifted, Date())
            let sign = minutes >= 0 ? "+" : "−"
            let label = Self.label(current.account)
            return TimerChange(
                kind: .adjusted, started: nil, stopped: nil, stoppedMinutes: nil, slot: nil,
                text: "\(sign)\(Self.format(abs(minutes))) \(label)"
            )
        }
    }

    func snap() throws -> TimerChange {
        try lock.withLock {
            try requireBooksLocked()
            guard let current = run, let lastEnd else { throw TimerError.Write(message: "Nothing to snap to") }
            run?.start = lastEnd
            let label = Self.label(current.account)
            return TimerChange(
                kind: .snapped, started: nil, stopped: nil, stoppedMinutes: nil, slot: nil,
                text: "⇤ \(label) from \(Self.clock(lastEnd))"
            )
        }
    }

    func setListener(_ new: TimerListener?) {
        lock.withLock { listener = new }
    }

    // MARK: Locked helpers

    private func requireBooksLocked() throws {
        switch mode {
        case "nobooks" where settings.books == nil: throw TimerError.NoBooks
        case "unconfigured": throw TimerError.NotSetUp
        case "problem": throw TimerError.Books(message: "acme.journal: line 12: unbalanced transaction")
        default: break
        }
    }

    private func stopLocked(now: Date) -> TimerChange {
        guard let current = run else {
            return TimerChange(kind: .nothing, started: nil, stopped: nil, stoppedMinutes: nil, slot: nil, text: "")
        }
        let minutes = Self.wholeMinutes(from: current.start, to: now)
        bankLocked(current, now: now)
        run = nil
        lastEnd = now
        let label = Self.label(current.account)
        return TimerChange(
            kind: .stopped, started: nil, stopped: label, stoppedMinutes: minutes,
            slot: slotsLocked().first(where: { $0.account == current.account })?.key,
            text: "■ Stopped \(label) · \(Self.format(minutes))"
        )
    }

    private func bankLocked(_ run: Run, now: Date) {
        banked[run.account, default: 0] += Self.wholeMinutes(from: run.start, to: now)
        recents.removeAll { $0 == run.account }
        recents.insert(run.account, at: 0)
    }

    private func slotsLocked() -> [TimerSlot] {
        var slots: [TimerSlot] = []
        var used = Set<String>()
        for key in UInt8(1)...5 {
            let account = pins[key]
            if let account { used.insert(account) }
            slots.append(slot(key: key, kind: .pinned, account: account))
        }
        var recentQueue = recents.filter { !used.contains($0) }.makeIterator()
        for key in UInt8(6)...9 {
            slots.append(slot(key: key, kind: .recent, account: recentQueue.next()))
        }
        slots.append(slot(key: 0, kind: .other, account: slotZero))
        return slots
    }

    private func slot(key: UInt8, kind: TimerSlotKind, account: String?) -> TimerSlot {
        TimerSlot(
            key: key, kind: kind, account: account, label: account.map(Self.label),
            todayMinutes: account.map { todayLocked($0, now: Date()) } ?? 0,
            running: account != nil && run?.account == account
        )
    }

    private func todayLocked(_ account: String, now: Date) -> Int64 {
        let live = run.map { $0.account == account ? Self.wholeMinutes(from: $0.start, to: now) : 0 } ?? 0
        return banked[account, default: 0] + live
    }

    private func shownMinutesLocked(run: Run, now: Date) -> Int64 {
        switch settings.runningShows {
        case .session: Self.wholeMinutes(from: run.start, to: now)
        case .account: todayLocked(run.account, now: now)
        case .day: banked.values.reduce(0, +) + Self.wholeMinutes(from: run.start, to: now)
        }
    }

    private func stateLocked(now: Date) -> TimerState {
        let books = settings.books
        let usable = books != nil && mode != "problem"
        return TimerState(
            books: books,
            booksName: books.map { URL(fileURLWithPath: $0).deletingPathExtension().lastPathComponent.capitalized },
            configured: usable && mode != "unconfigured",
            problem: mode == "problem" ? "acme.journal: line 12: unbalanced transaction" : nil,
            person: "Pat",
            step: 5,
            slots: usable ? slotsLocked() : [],
            running: run.map { current in
                TimerRunning(
                    account: current.account, label: Self.label(current.account),
                    slot: slotsLocked().first(where: { $0.account == current.account })?.key,
                    since: Self.clock(current.start),
                    sessionMinutes: Self.wholeMinutes(from: current.start, to: now),
                    shownMinutes: shownMinutesLocked(run: current, now: now),
                    note: current.note
                )
            },
            todayMinutes: banked.values.reduce(0, +) + (run.map { Self.wholeMinutes(from: $0.start, to: now) } ?? 0)
        )
    }

    // MARK: Outside changes

    private func startExternalChanges(every seconds: Double) {
        let timer = DispatchSource.makeTimerSource(queue: .global())
        timer.schedule(deadline: .now() + seconds, repeating: seconds)
        timer.setEventHandler { [weak self] in self?.externalSwitch() }
        timer.resume()
        externalTimer = timer
    }

    /// Something else (the Invoicer, the CLI) switched to the next recent account.
    private func externalSwitch() {
        let (change, state, listener): (TimerChange?, TimerState, TimerListener?) = lock.withLock {
            let now = Date()
            let next = recents.first { $0 != run?.account } ?? "internal:admin"
            let previous = run.map { ($0, Self.wholeMinutes(from: $0.start, to: now)) }
            if let previous { bankLocked(previous.0, now: now) }
            run = Run(account: next, start: now, note: nil)
            let label = Self.label(next)
            let change: TimerChange = if let (old, minutes) = previous {
                TimerChange(
                    kind: .switched, started: label, stopped: Self.label(old.account), stoppedMinutes: minutes,
                    slot: nil, text: "⇄ \(label) (\(Self.label(old.account)) \(Self.format(minutes)))"
                )
            } else {
                TimerChange(kind: .started, started: label, stopped: nil, stoppedMinutes: nil, slot: nil, text: "▶ Started \(label)")
            }
            return (change, stateLocked(now: now), self.listener)
        }
        listener?.onChange(change: change, state: state)
    }

    // MARK: Formatting

    private static func label(_ account: String) -> String {
        catalogue.first { $0.account == account }?.label ?? account
    }

    private static func wholeMinutes(from start: Date, to end: Date) -> Int64 {
        Int64(max(0, end.timeIntervalSince(start)) / 60)
    }

    private static func format(_ minutes: Int64) -> String {
        minutes >= 60 ? "\(minutes / 60)h \(minutes % 60)m" : "\(minutes)m"
    }

    private static func clock(_ date: Date) -> String {
        let parts = Calendar.current.dateComponents([.hour, .minute], from: date)
        return String(format: "%02d:%02d", parts.hour ?? 0, parts.minute ?? 0)
    }
}
