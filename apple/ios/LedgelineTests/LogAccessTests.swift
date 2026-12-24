import XCTest

final class LogAccessTests: XCTestCase {
    private func access(requires: Bool = true, blind: Bool = false, open: Bool, covered: Bool) -> LogAccess {
        LogAccess(requiresUnlock: requires, allowsBlind: blind, isOpen: open, isCovered: covered)
    }

    func testBooksThatNeverAskAreOpen() {
        XCTAssertEqual(self.access(requires: false, open: false, covered: false), .open)
    }

    func testLockedUntilTheBooksAreOpenAndUncovered() {
        XCTAssertEqual(self.access(open: false, covered: false), .locked)
        // Away too long: open, and covered again.
        XCTAssertEqual(self.access(open: true, covered: true), .locked)
        XCTAssertEqual(self.access(open: true, covered: false), .open)
    }

    func testBlindOnlyWhereItIsAllowedAndNotOnceUnlocked() {
        XCTAssertEqual(self.access(blind: true, open: false, covered: false), .blind)
        XCTAssertEqual(self.access(blind: true, open: true, covered: true), .blind)
        XCTAssertEqual(self.access(blind: true, open: true, covered: false), .open)
    }
}
