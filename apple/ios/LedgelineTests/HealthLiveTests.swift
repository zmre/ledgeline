import XCTest

final class HealthLiveTests: XCTestCase {
    private typealias Tracker = WidgetTrackers.Tracker

    private func tracker(
        _ value: String?, _ plain: String?, unit: String = "steps", goal: Tracker.Goal? = nil, kind: String = "sum", period: String? = "today"
    ) -> Tracker {
        Tracker(
            journal: nil, place: nil, account: "health:steps", label: "steps", kind: kind, unit: unit, pinned: nil, value: value, plain: plain,
            period: period, goal: goal, done: false, last: nil, streak: nil, dots: []
        )
    }

    private func goal(_ text: String, _ plain: String, _ share: Double, _ words: String) -> Tracker.Goal {
        Tracker.Goal(text: text, plain: plain, share: share, met: false, words: words, tone: .none)
    }

    func testWhatHealthCountedSinceIsAdded() {
        let goal = self.goal("10,000 steps", "10000", 0.8421, "1,579 steps to go")
        let more = self.tracker("8,421 steps", "8421", goal: goal).adding(1000)
        XCTAssertEqual(more.value, "9,421 steps")
        XCTAssertEqual(more.goal?.words, "579 steps to go")
        XCTAssertEqual(more.goal?.share ?? 0, 0.9421, accuracy: 0.0001)
        XCTAssertFalse(more.done)

        let met = self.tracker("8,421 steps", "8421", goal: goal).adding(1600)
        XCTAssertEqual(met.value, "10,021 steps")
        XCTAssertEqual(met.goal?.words, "goal met")
        XCTAssertTrue(met.done)
    }

    func testANewDayStartsFromNothing() {
        XCTAssertEqual(self.tracker(nil, nil).adding(312).value, "312 steps")
        XCTAssertEqual(self.tracker(nil, nil, unit: "min").adding(12.34).value, "12.3 min")
    }

    func testDecimalsAndGroupingAreTheBooks() {
        XCTAssertEqual(self.tracker("4.25 km", "4.25", unit: "km").adding(1).value, "5.25 km")
        XCTAssertEqual(
            self.tracker("8421 steps", "8421", goal: self.goal("10000 steps", "10000", 0.84, "1579 steps to go")).adding(1).value, "8422 steps"
        )
    }

    func testNothingElseMoves() {
        let limit = self.tracker("900 kcal", "900", goal: self.goal("1,000 kcal", "1000", 1, "100 kcal left"))
        let reading = self.tracker("56 bpm", "56", unit: "bpm", kind: "level", period: nil)
        let same = self.tracker("8,421 steps", "8421")
        XCTAssertEqual(limit.adding(200), limit)
        XCTAssertEqual(reading.adding(3), reading)
        XCTAssertEqual(same.adding(0), same)
        XCTAssertEqual(same.adding(-5), same)
    }

    func testYesterdaysTotalIsNotTodays() {
        let recorded = HealthRecorded(day: "2026-12-24", miles: true, totals: ["health:steps": .init(type: "steps", value: 8421)])
        XCTAssertEqual(recorded.recorded("health:steps", on: "2026-12-24"), 8421)
        XCTAssertEqual(recorded.recorded("health:steps", on: "2026-12-25"), 0)
        XCTAssertEqual(recorded.recorded("health:flights", on: "2026-12-24"), 0)
    }

    /// The files the app and Rust write are read together.
    func testTheFilesAreKeptBesideRusts() throws {
        let root = URL.temporaryDirectory.appending(path: "health-live-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: root) }
        let (store, books) = (WidgetStore(root: root), UUID())
        _ = try store.save(WidgetBooks(id: books, name: "Mine", logsDirectly: false))
        let recorded = HealthRecorded(day: "2026-12-24", miles: false, totals: ["health:steps": .init(type: "steps", value: 1)])
        XCTAssertTrue(store.save(health: recorded, for: books))
        XCTAssertFalse(store.save(health: recorded, for: books))
        XCTAssertEqual(store.health(books), recorded)
        XCTAssertTrue(store.save(health: nil, for: books))
        XCTAssertNil(store.health(books))
    }
}
