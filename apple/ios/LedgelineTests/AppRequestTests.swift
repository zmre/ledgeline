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
            .log(nil), .log(.slot(0)), .log(.account("body:weight", from: nil, journal: nil)),
            .log(.account("time:admin", from: nil, journal: "2026/my & work+.journal")),
            .log(.account("expenses:R&D", from: "assets:cash", journal: nil)), .metrics, .report(path: nil), .report(path: "reports/a b+c&d.md")
        ]
        for request in requests {
            XCTAssertEqual(AppRequest(link: request.link(scheme: self.scheme), scheme: self.scheme), request)
        }
    }

    func testAWidgetsLinkNamesItsBooks() throws {
        let books = UUID()
        for request in [AppRequest.log(nil), .log(.account("body:weight", from: nil, journal: "a.journal")), .report(path: "a.md"), .metrics] {
            let link = request.link(scheme: self.scheme, books: books)
            XCTAssertEqual(AppRequest(link: link, scheme: self.scheme), request)
            XCTAssertEqual(AppRequest.books(in: link), books)
        }
        XCTAssertNil(try AppRequest.books(in: XCTUnwrap(URL(string: "ledgeline-reporter-app://log"))))
        XCTAssertNil(try AppRequest.books(in: XCTUnwrap(URL(string: "ledgeline-reporter-app://log?books=x"))))
    }

    func testAReportsPageEscapesItsPath() {
        XCTAssertEqual(
            AppRequest.report(path: "reports/a b+c&d.md").page, "/app/?tab=reports&report=reports/a%20b%2Bc%26d.md"
        )
    }
}
