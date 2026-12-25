import XCTest

final class HealthNightsTests: XCTestCase {
    private var calendar = Calendar(identifier: .gregorian)

    override func setUp() {
        self.calendar.timeZone = TimeZone(identifier: "America/Denver")!
    }

    private func at(_ text: String) -> Date {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_US_POSIX")
        format.timeZone = self.calendar.timeZone
        format.dateFormat = "yyyy-MM-dd HH:mm"
        return format.date(from: text)!
    }

    private func sample(_ from: String, _ to: String, _ stage: SleepStage) -> SleepSample {
        SleepSample(start: self.at(from), end: self.at(to), stage: stage)
    }

    private func days(_ samples: [SleepSample]) -> [SleepDay] { HealthNights.days(samples, calendar: self.calendar) }

    private func check(_ day: SleepDay?, _ hours: [SleepStage: Double], file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(day?.hours.mapValues { ($0 * 1000).rounded() / 1000 }, hours, file: file, line: line)
    }

    func testANightBelongsToTheDayItEnds() {
        let days = self.days([
            self.sample("2026-12-21 23:10", "2026-12-22 02:10", .core), self.sample("2026-12-22 02:10", "2026-12-22 02:25", .awake),
            self.sample("2026-12-22 02:25", "2026-12-22 03:55", .deep), self.sample("2026-12-22 03:55", "2026-12-22 06:55", .rem)
        ])
        XCTAssertEqual(days.map(\.day), [self.at("2026-12-22 00:00")])
        self.check(days.first, [.core: 3, .awake: 0.25, .deep: 1.5, .rem: 3])
        XCTAssertEqual(days.first?.wakeups, 1)
        XCTAssertEqual(days.first?.start, self.at("2026-12-21 23:10"))
        XCTAssertEqual(days.first?.end, self.at("2026-12-22 06:55"))
    }

    func testAfterMidnightIsTheSameNight() {
        let days = self.days([self.sample("2026-12-22 00:30", "2026-12-22 07:30", .core)])
        XCTAssertEqual(days.map(\.day), [self.at("2026-12-22 00:00")])
    }

    func testANapAddsToTheDayAndTheNightKeepsTheTimes() {
        let days = self.days([
            self.sample("2026-12-21 23:00", "2026-12-22 06:00", .core), self.sample("2026-12-22 14:00", "2026-12-22 14:30", .core)
        ])
        XCTAssertEqual(days.count, 1)
        self.check(days.first, [.core: 7.5])
        XCTAssertEqual(days.first?.end, self.at("2026-12-22 06:00"))
    }

    func testANightPastTheLastDayCountsForNeither() {
        // Asleep before midnight on the last day: that is the next day's night.
        let samples = [
            self.sample("2026-12-21 23:00", "2026-12-22 06:00", .core), self.sample("2026-12-22 22:00", "2026-12-22 23:30", .core),
            self.sample("2026-12-22 23:30", "2026-12-23 05:00", .deep)
        ]
        let days = HealthNights.days(samples, from: self.at("2026-12-22 00:00"), through: self.at("2026-12-22 23:59"), calendar: self.calendar)
        XCTAssertEqual(days.map(\.day), [self.at("2026-12-22 00:00")])
        self.check(days.first, [.core: 7])
    }

    func testTwoNightsAreTwoDays() {
        let days = self.days([
            self.sample("2026-12-22 23:00", "2026-12-23 06:00", .core), self.sample("2026-12-21 23:00", "2026-12-22 05:00", .core)
        ])
        XCTAssertEqual(days.map(\.day), [self.at("2026-12-22 00:00"), self.at("2026-12-23 00:00")])
        XCTAssertEqual(days.map { $0.hours[.core] }, [6, 7])
    }

    func testThePhoneAndTheWatchCountOnce() {
        // The iPhone's whole night over the Watch's stages.
        let staged = self.days([
            self.sample("2026-12-21 22:45", "2026-12-22 07:00", .unspecified),
            self.sample("2026-12-21 23:00", "2026-12-22 03:00", .core), self.sample("2026-12-22 03:00", "2026-12-22 06:30", .rem)
        ])
        self.check(staged.first, [.core: 4, .rem: 3.5])
        // Two apps' stages, half on top of each other.
        let both = self.days([
            self.sample("2026-12-21 23:00", "2026-12-22 03:00", .core), self.sample("2026-12-22 01:00", "2026-12-22 05:00", .core)
        ])
        self.check(both.first, [.core: 6])
    }

    func testANightTheClocksChangeIsAsLongAsItWas() {
        // Back an hour on 2026-11-01, ahead an hour on 2026-03-08.
        self.check(self.days([self.sample("2026-10-31 23:00", "2026-11-01 07:00", .core)]).first, [.core: 9])
        self.check(self.days([self.sample("2026-03-07 23:00", "2026-03-08 07:00", .core)]).first, [.core: 7])
    }

    func testLyingAwakeIsNoNight() {
        XCTAssertEqual(self.days([self.sample("2026-12-21 23:00", "2026-12-22 01:00", .awake)]), [])
        XCTAssertEqual(self.days([]), [])
    }
}
