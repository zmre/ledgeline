import XCTest

final class AppRequestTests: XCTestCase {
    private let scheme = "ledgeline-reporter-app"

    private func read(_ link: String) -> AppRequest? {
        URL(string: link).flatMap { AppRequest(link: $0, scheme: self.scheme) }
    }

    func testReadsEachLink() {
        XCTAssertEqual(self.read("ledgeline-reporter-app://log"), .log(nil))
        XCTAssertEqual(self.read("ledgeline-reporter-app://log?slot=2"), .log(.slot(2)))
        XCTAssertEqual(self.read("ledgeline-reporter-app://metrics"), .metrics)
        XCTAssertEqual(self.read("ledgeline-reporter-app://open"), .report(path: nil))
        XCTAssertEqual(
            self.read("ledgeline-reporter-app://open?report=reports/fitness.md"), .report(path: "reports/fitness.md")
        )
    }

    func testLeavesOtherLinksToTheShell() {
        XCTAssertNil(self.read("ledgeline-reporter-app://open?books=1"))
        XCTAssertNil(self.read("ledgeline-app://log"))
        XCTAssertNil(self.read("ledgeline-reporter-app://delete"))
    }

    func testAnUnknownFavouriteOpensThePlainSheet() {
        XCTAssertEqual(self.read("ledgeline-reporter-app://log?slot=12"), .log(nil))
        XCTAssertEqual(self.read("ledgeline-reporter-app://log?slot=x"), .log(nil))
    }

    func testLinksSurviveTheRoundTrip() {
        let requests: [AppRequest] = [
            .log(nil), .log(.slot(0)), .log(.account("body:weight", from: nil)),
            .log(.account("expenses:R&D", from: "assets:cash")), .metrics, .report(path: nil), .report(path: "reports/a b+c&d.md")
        ]
        for request in requests {
            XCTAssertEqual(AppRequest(link: request.link(scheme: self.scheme), scheme: self.scheme), request)
        }
    }

    func testAReportsPageEscapesItsPath() {
        XCTAssertEqual(
            AppRequest.report(path: "reports/a b+c&d.md").page, "/app/?tab=reports&report=reports/a%20b%2Bc%26d.md"
        )
    }
}
