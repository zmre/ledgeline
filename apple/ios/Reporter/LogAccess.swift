// What the log sheet may show and do. LedgelineTests compiles this file directly.

/// The sheet comes up over the lock cover, so it keeps the lock itself.
enum LogAccess: Equatable {
    /// Unlocked, or books that never ask.
    case open
    /// "Log Without Unlocking": it logs, and shows nothing already in the books.
    case blind
    /// Nothing until Face ID passes.
    case locked

    /// `isOpen`: the books are open. `isCovered`: their lock cover is up.
    init(requiresUnlock: Bool, allowsBlind: Bool, isOpen: Bool, isCovered: Bool) {
        self = if !requiresUnlock || (isOpen && !isCovered) {
            .open
        } else {
            allowsBlind ? .blind : .locked
        }
    }
}
