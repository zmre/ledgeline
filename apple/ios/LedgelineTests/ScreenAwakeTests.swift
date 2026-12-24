import XCTest

final class ScreenAwakeTests: XCTestCase {
    func testFollowsTheChargerUntilTheMenuSaysOtherwise() {
        XCTAssertTrue(ScreenAwake.staysOn(chosen: nil, charging: true))
        XCTAssertFalse(ScreenAwake.staysOn(chosen: nil, charging: false))
        XCTAssertFalse(ScreenAwake.staysOn(chosen: false, charging: true))
        XCTAssertTrue(ScreenAwake.staysOn(chosen: true, charging: false))
    }
}
