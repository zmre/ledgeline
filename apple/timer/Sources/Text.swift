import Foundation
import TimerFFI

/// Presentation of the figures the core hands over. The core decides what
/// they are; this only writes them.
enum Text {
    /// "0m", "45m", "1h 05m": the panel's totals and the menu's running line,
    /// written as the core writes the menu bar title (and as the Invoicer
    /// writes its figures).
    static func minutes(_ minutes: Int64) -> String {
        let value = max(0, minutes)
        guard value >= 60 else { return "\(value)m" }
        let rest = value % 60
        return "\(value / 60)h \(rest < 10 ? "0" : "")\(rest)m"
    }

    /// The menu bar title, from `TimerCore.title()`. A one-digit minute count
    /// ("9m", the first ten minutes) gets a FIGURE SPACE (U+2007) in front,
    /// so with monospaced digits it takes the width of "10m" and the
    /// neighbouring status items don't shift on a minute tick. Past the hour
    /// the core pads the minutes itself ("1h 05m").
    static func menuBarTitle(_ title: String) -> String {
        guard title.hasSuffix("m") else { return title }
        let start = title.lastIndex(of: " ").map { title.index(after: $0) } ?? title.startIndex
        let digits = title[start..<title.index(before: title.endIndex)]
        guard digits.count == 1, digits.allSatisfy(\.isNumber) else { return title }
        return title[..<start] + "\u{2007}" + title[start...]
    }

    /// A path with the home folder written as `~`.
    static func abbreviated(_ path: String) -> String {
        (path as NSString).abbreviatingWithTildeInPath
    }
}

extension Error {
    /// What a failed action says to the user, in a toast or an alert.
    var timerMessage: String {
        guard let error = self as? TimerError else { return localizedDescription }
        return switch error {
        case .NoBooks: "No books chosen"
        case .NotSetUp: "Time tracking isn't set up in these books"
        case let .SlotEmpty(slot): "Slot \(slot) is empty"
        case let .Books(message), let .Write(message): message
        }
    }
}
