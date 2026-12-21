import Foundation
import TimerFFI

/// Presentation of the figures the core hands over. The core decides what
/// they are; this only writes them.
enum Text {
    /// "0m", "45m", "1h 23m": the panel's totals and the menu's running line.
    static func minutes(_ minutes: Int64) -> String {
        let value = max(0, minutes)
        return value >= 60 ? "\(value / 60)h \(value % 60)m" : "\(value)m"
    }

    /// The menu bar title, from `TimerCore.title()`. A one-digit minute count
    /// gets a FIGURE SPACE (U+2007) in front, so with monospaced digits "9m"
    /// and "10m" (and "1h 9m" and "1h 10m") take the same width and the
    /// neighbouring status items don't shift on a minute tick.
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
