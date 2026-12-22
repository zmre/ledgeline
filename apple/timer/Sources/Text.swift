import Foundation
import TimerFFI

/// Presentation of the figures the core hands over. The core decides what
/// they are; this only writes them.
enum Text {
    /// What shows where the running timer would: the panel, the menu, the
    /// status item's tooltip. The core's toast for a stop with nothing
    /// running says the same.
    static let noActiveTimer = "No active timer"

    /// My running timer in one line, its label and the figure the menu bar
    /// shows: the right-click menu's first line, and the quit prompt's.
    static func running(_ running: TimerRunning) -> String {
        "▶ \(running.label) · \(running.shownText)"
    }

    /// The menu bar title, from `TimerState.title`. A one-digit minute count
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

/// Why the chosen books can't be timed, if they can't: the panel's message
/// and Settings' line under the books, in one wording. The core's own
/// `problem` text is used wherever it gives one.
struct BooksTrouble: Equatable {
    /// The panel's heading.
    let title: String
    /// What to do, or the core's reason: the panel's body, Settings' line.
    let detail: String
    /// Books are chosen but can't be read (red in Settings), as against
    /// none chosen or not set up.
    let isUnusable: Bool

    init?(_ state: TimerState) {
        if let problem = state.problem, state.books == nil {
            title = problem // the core's "No books chosen"
            detail = "Choose the books' main journal, or open the menu bar timer from the Invoicer (Settings → Appearance → Time tracker) to time the books it has open."
            isUnusable = false
        } else if let problem = state.problem {
            title = "These books can't be used"
            detail = problem
            isUnusable = true
        } else if !state.configured {
            title = "Time tracking isn't set up"
            detail = "Set up time tracking for these books in the Invoicer, then come back here."
            isUnusable = false
        } else {
            return nil
        }
    }
}

extension Error {
    /// What a failed call says to the user, in a toast or an alert: the
    /// core's own words (`TimerError` carries them; its `localizedDescription`
    /// is a debug dump).
    var timerMessage: String {
        guard let error = self as? TimerError else { return localizedDescription }
        return switch error {
        case let .NoBooks(message), let .NotSetUp(message), let .SlotEmpty(message),
             let .Books(message), let .Write(message):
            message
        }
    }
}
