import XCTest

final class LogLineTests: XCTestCase {
    private let us = Locale(identifier: "en_US")
    private let german = Locale(identifier: "de_DE")

    func testNumbersUseAPointWhateverTheRegionTypes() {
        XCTAssertEqual(LogLine.word(.number("3.1"), locale: self.us), "3.1")
        XCTAssertEqual(LogLine.word(.number("3,1"), locale: self.german), "3.1")
        XCTAssertNil(LogLine.word(.number("  "), locale: self.us))
    }

    func testDurations() {
        XCTAssertEqual(LogLine.word(.duration(hours: "1", minutes: "30"), locale: self.us), "1h30m")
        XCTAssertEqual(LogLine.word(.duration(hours: "", minutes: "45"), locale: self.us), "45m")
        XCTAssertNil(LogLine.word(.duration(hours: "", minutes: ""), locale: self.us))
    }

    func testSpansRunForwards() {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = .gmt
        let nine = Date(timeIntervalSince1970: 9 * 3600)
        let later = nine.addingTimeInterval(95 * 60)
        XCTAssertEqual(LogLine.word(.span(start: nine, end: later), calendar: utc), "9:00-10:35")
        XCTAssertNil(LogLine.word(.span(start: later, end: nine), calendar: utc))
    }

    func testNotesStayOnTheLine() {
        XCTAssertEqual(LogLine.line("3.1", note: " easy\nflat "), "3.1 ; easy flat")
        XCTAssertEqual(LogLine.line("3.1", note: " "), "3.1")
    }

    func testAnAnswerReplacesTheWordNotTheNote() {
        XCTAssertEqual(
            LogLine.answer("$5 coffee ; coffee with Al", word: "coffee", account: "expenses:coffee"),
            "$5 expenses:coffee ; coffee with Al"
        )
        XCTAssertEqual(LogLine.answer("$5 tea", word: "coffee", account: "x"), "$5 tea")
    }

    func testScales() {
        XCTAssertEqual(LogLine.scale("1-5"), [1, 2, 3, 4, 5])
        XCTAssertEqual(LogLine.scale("1-100"), [])
        XCTAssertEqual(LogLine.scale(nil), [])
    }

    func testStepsByTheLastPlaceShown() {
        XCTAssertEqual(LogLine.stepped("176.8", up: true, locale: self.us), "176.9")
        XCTAssertEqual(LogLine.stepped("1000", up: false, locale: self.us), "999")
        XCTAssertEqual(LogLine.stepped("176,8", up: true, locale: self.german), "176,9")
        XCTAssertNil(LogLine.stepped("", up: true, locale: self.us))
    }

    func testNamesAreAsShortAsTellsThemApart() {
        let names = AccountNames.short(["body:weight", "lift:bench:weight", "fitness:run", "body:weight", "run"])
        XCTAssertEqual(names["body:weight"], "body weight")
        XCTAssertEqual(names["lift:bench:weight"], "bench weight")
        XCTAssertEqual(names["fitness:run"], "fitness run")
        XCTAssertEqual(names["run"], "run")
        XCTAssertEqual(AccountNames.short(["fitness:run"]), ["fitness:run": "run"])
    }
}
