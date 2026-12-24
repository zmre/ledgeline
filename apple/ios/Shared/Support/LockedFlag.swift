import Foundation

/// A Bool shared across threads.
final class LockedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false

    func get() -> Bool {
        self.lock.withLock { self.value }
    }

    func set(_ new: Bool) {
        self.lock.withLock { self.value = new }
    }
}
