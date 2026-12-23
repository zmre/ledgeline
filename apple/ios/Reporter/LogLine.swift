import Foundation

// What the log sheet's inputs mean as a quick-log line, and the days it
// offers. Foundation only: LedgelineTests compiles this file directly. The
// line itself is read by Rust (`/api/track/quick`), the one parser.

/// What a tracker counts (`TrackerKind` in reporter/web/src/lib/track/types.ts).
enum TrackerKind: String, Decodable {
    case sum, level, check, duration, score, money
}

/// The value typed into a tracker's own input.
enum LogValue: Equatable {
    case check
    /// As typed on this device's number pad.
    case number(String)
    case duration(hours: String, minutes: String)
    case span(start: Date, end: Date)
}

enum LogLine {
    /// The value as a quick-log word; `nil` while there is nothing to log yet.
    static func word(_ value: LogValue, locale: Locale = .current, calendar: Calendar = .current) -> String? {
        switch value {
        case .check:
            return ""
        case let .number(typed):
            return self.number(typed, locale: locale)
        case let .duration(hours, minutes):
            let parts = [(hours, "h"), (minutes, "m")].compactMap { typed, unit in
                self.number(typed, locale: locale).map { $0 + unit }
            }
            return parts.isEmpty ? nil : parts.joined()
        case let .span(start, end):
            let clock = { (date: Date) in
                let time = calendar.dateComponents([.hour, .minute], from: date)
                return String(format: "%d:%02d", time.hour ?? 0, time.minute ?? 0)
            }
            return start < end ? "\(clock(start))-\(clock(end))" : nil
        }
    }

    /// A line: the value, then the note.
    static func line(_ word: String, note: String) -> String {
        // A line break would end the entry; the rest is the parser's to judge.
        let note = note.split(whereSeparator: \.isNewline).joined(separator: " ").trimmingCharacters(in: .whitespaces)
        return note.isEmpty ? word : "\(word) ; \(note)"
    }

    /// The number pad types this region's decimal separator; the books' lines
    /// use a point.
    static func number(_ typed: String, locale: Locale = .current) -> String? {
        let trimmed = typed.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return nil }
        return trimmed.replacingOccurrences(of: locale.decimalSeparator ?? ".", with: ".")
    }

    /// `line` with its first word `word` replaced by `account`: a word that
    /// named several accounts, answered. A note is left alone.
    static func answer(_ line: String, word: String, account: String) -> String {
        let halves = line.split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
        var words = halves[0].split(separator: " ", omittingEmptySubsequences: false).map(String.init)
        guard let at = words.firstIndex(of: word) else { return line }
        words[at] = account
        return ([words.joined(separator: " ")] + halves.dropFirst().map(String.init)).joined(separator: ";")
    }

    /// A score's buttons (`1-5`); empty for a scale too wide to tap, or none.
    static func scale(_ text: String?) -> [Int] {
        let ends = (text ?? "").split(separator: "-").compactMap { Int($0.trimmingCharacters(in: .whitespaces)) }
        guard ends.count == 2, ends[0] < ends[1], ends[1] - ends[0] < 11 else { return [] }
        return Array(ends[0] ... ends[1])
    }

    /// `typed` one step up or down, in this region's writing: by the last
    /// decimal place it shows.
    static func stepped(_ typed: String, up: Bool, locale: Locale = .current) -> String? {
        guard let text = self.number(typed, locale: locale), let value = Decimal(string: text) else { return nil }
        let places = text.split(separator: ".", omittingEmptySubsequences: false).dropFirst().first?.count ?? 0
        let step = Decimal(sign: .plus, exponent: -places, significand: 1)
        let next = up ? value + step : value - step
        return next.formatted(.number.precision(.fractionLength(places)).grouping(.never).locale(locale))
    }

    /// `date` as the books write it, in this device's time zone.
    static func iso(_ date: Date, calendar: Calendar = .current) -> String {
        var gregorian = Calendar(identifier: .gregorian)
        gregorian.timeZone = calendar.timeZone
        let day = gregorian.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", day.year ?? 1970, day.month ?? 1, day.day ?? 1)
    }

    /// Each account by as few of its last parts as tell it from the others:
    /// `body weight` beside `bench weight`, else just `weight`.
    static func names(_ accounts: [String]) -> [String: String] {
        let all = Set(accounts).map { $0.split(separator: ":").map(String.init) }
        return Dictionary(uniqueKeysWithValues: all.map { parts in
            let count = (1 ... max(parts.count, 1)).first { count in
                all.count { $0.suffix(count) == parts.suffix(count) } == 1
            }
            return (parts.joined(separator: ":"), parts.suffix(count ?? parts.count).joined(separator: " "))
        })
    }

    /// The part of an account a small button has room for.
    static func leaf(_ account: String) -> String {
        account.split(separator: ":").last.map(String.init) ?? account
    }
}
