import Foundation

// Today's total from Health put into a tracker that was written a while ago.
// Foundation only: LedgelineTests compiles this file directly.

/// `health-now.json`, written by the widgets: the last they could read. A
/// locked phone lets nobody read Health, and a number must not go back.
struct HealthSeen: Codable, Equatable {
    let day: String
    /// By account.
    var totals: [String: Double]
}

/// `health.json`, written by the app beside Rust's files: what of Health was
/// in the books when `trackers.json` was made of them.
struct HealthRecorded: Codable, Equatable {
    struct Total: Codable, Equatable {
        /// `HealthType`'s id.
        let type: String
        /// The day's total then.
        let value: Double
    }

    /// The day `totals` are of; any other day has none in the books yet.
    let day: String
    let miles: Bool
    /// By account.
    let totals: [String: Total]

    func recorded(_ account: String, on day: String) -> Double {
        day == self.day ? self.totals[account]?.value ?? 0 : 0
    }
}

private extension WidgetTrackers.Tracker.Goal {
    /// Rust's words for a goal that is a most (`toward_goal`).
    var isLimit: Bool {
        guard let words else { return false }
        return words.hasSuffix(" left") || words.hasSuffix(" over") || words == "at the limit"
    }
}

extension WidgetTrackers.Tracker {
    /// With `more` of its unit than the books have. Unchanged where that isn't
    /// simply added: a limit, a reading, a period that isn't running.
    func adding(_ more: Double, locale: Locale = Locale(identifier: "en_US")) -> Self {
        guard self.kind == "sum", self.period != nil, more > 0, self.goal?.isLimit != true else { return self }
        let value = (self.plain.flatMap(Double.init) ?? 0) + more
        // As many places as the books show, or a whole number's none.
        let places = max(0, (self.plain ?? "").split(separator: ".").dropFirst().first?.count ?? (more.rounded() == more ? 0 : 1))
        let grouped = [self.goal?.text, self.value].contains { $0?.contains(",") == true }
        let text = { (number: Double) in
            let digits = number.formatted(.number.precision(.fractionLength(places)).grouping(grouped ? .automatic : .never).locale(locale))
            return self.unit.map { "\(digits) \($0)" } ?? digits
        }
        let goal = self.goal.map { goal -> Goal in
            guard let size = goal.plain.flatMap(Double.init), size > 0 else { return goal }
            let met = value >= size
            return Goal(
                text: goal.text, plain: goal.plain, share: min(value / size, 1), met: met,
                words: met ? "goal met" : "\(text(size - value)) to go", tone: met ? .good : goal.tone
            )
        }
        return Self(
            journal: self.journal, place: self.place, account: self.account, label: self.label, kind: self.kind, unit: self.unit,
            pinned: self.pinned, value: text(value), plain: String(value), period: self.period, goal: goal,
            done: self.done || goal?.met == true, last: self.last, streak: self.streak, dots: self.dots
        )
    }
}
