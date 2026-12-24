import XCTest

final class WidgetFilesTests: XCTestCase {
    private let books = UUID(uuidString: "6A1C2B3D-0000-4000-8000-000000000001")!
    private var root = URL.temporaryDirectory

    override func setUpWithError() throws {
        self.root = URL.temporaryDirectory.appending(path: "widget-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: self.root)
    }

    // MARK: Addresses

    func testAnAddressSurvivesAnyNames() {
        let block = BlockAddress(books: books, report: "a|b/50% é.md", block: "lr-1", title: "Runs | total?")
        XCTAssertEqual(BlockAddress(id: block.id), block)
        let tracker = NameAddress(books: books, name: "body:weight|x")
        XCTAssertEqual(NameAddress(id: tracker.id), tracker)
        XCTAssertNil(NameAddress(id: block.id))
        XCTAssertNil(BlockAddress(id: "not-an-id|a|b|c"))
        XCTAssertNil(NameAddress(id: ""))
    }

    // MARK: Finding a block again

    private func index(_ blocks: [(id: String, title: String)]) throws -> WidgetIndex {
        let json: [String: Any] = ["reports": [["path": "r.md", "title": "R", "blocks": blocks.map {
            ["id": $0.id, "title": $0.title, "kind": "bar", "file": "block-\($0.id).json"]
        }]]]
        return try JSONDecoder().decode(WidgetIndex.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testAnEditedBlockIsFoundByItsNameAndNeverByGuess() throws {
        let address = BlockAddress(books: books, report: "r.md", block: "old", title: "Steps")
        XCTAssertEqual(try self.index([("x", "Steps"), ("old", "Renamed")]).block(address)?.id, "old")
        XCTAssertEqual(try self.index([("x", "Sleep"), ("new", "Steps")]).block(address)?.id, "new")
        XCTAssertNil(try self.index([("x", "Steps"), ("y", "Steps")]).block(address))
        XCTAssertNil(try self.index([("x", "Sleep")]).block(address))
        let elsewhere = BlockAddress(books: books, report: "other.md", block: "old", title: "Steps")
        XCTAssertNil(try self.index([("old", "Steps")]).block(elsewhere))
    }

    // MARK: Days

    func testTheDaysOwnNumbersElseWhatWasKnownLast() throws {
        let days = ["2026-12-31", "2027-01-01"]
        let pick = { (today: String) in WidgetDay.pick(days, on: today, day: { $0 }) }
        XCTAssertEqual(pick("2026-12-31")?.shown, "2026-12-31")
        XCTAssertNil(try XCTUnwrap(pick("2026-12-31")).asOf)
        XCTAssertEqual(pick("2027-01-01")?.shown, "2027-01-01")
        XCTAssertNil(try XCTUnwrap(pick("2027-01-01")).asOf)
        // Tomorrow's version was a guess: past it, the day it was written.
        XCTAssertEqual(pick("2027-01-02")?.shown, "2026-12-31")
        XCTAssertEqual(pick("2027-01-02")?.asOf, "2026-12-31")
        // The phone's date went back.
        XCTAssertNil(try XCTUnwrap(pick("2026-12-01")).asOf)
        XCTAssertNil(WidgetDay.pick([String](), on: "2026-12-31", day: { $0 }))
    }

    func testAsOfNamesTheWeekdayWhileThatIsClear() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "America/Denver"))
        let now = try XCTUnwrap(WidgetDay.date("2026-12-24", calendar: calendar)).addingTimeInterval(9 * 3600)
        let words = { WidgetDay.asOf($0, now: now, calendar: calendar, locale: Locale(identifier: "en_US")) }
        XCTAssertEqual(words("2026-12-22"), "as of Tuesday")
        XCTAssertEqual(words("2026-12-10"), "as of Dec 10")
        XCTAssertEqual(WidgetDay.iso(now, calendar: calendar), "2026-12-24")
    }

    // MARK: The store

    func testBooksAreSavedOnceAndRemovedWhole() throws {
        let store = WidgetStore(root: root)
        XCTAssertEqual(store.books, [])
        let entry = WidgetBooks(id: books, name: "Health", logsDirectly: false)
        XCTAssertTrue(try store.save(entry))
        XCTAssertFalse(try store.save(entry))
        XCTAssertTrue(try store.save(WidgetBooks(id: self.books, name: "Health", logsDirectly: true)))
        XCTAssertEqual(store.books.map(\.logsDirectly), [true])
        try store.remove(self.books)
        XCTAssertEqual(store.folders, [])
    }

    func testAFileNameInTheIndexCantLeaveTheFolder() throws {
        let store = WidgetStore(root: root)
        _ = try store.save(WidgetBooks(id: self.books, name: "Health", logsDirectly: false))
        try Data(#"{"report":"r","reportTitle":"R","title":"T","days":[]}"#.utf8).write(to: self.root.appending(path: "x.json"))
        let block = WidgetIndex.Block(id: "a", title: "T", kind: "bar", file: "../x.json", unavailable: nil)
        XCTAssertNil(store.block(block, of: self.books))
    }

    func testAnUnknownFigureDoesntSpoilTheRest() throws {
        let json = #"{"report":"r","reportTitle":"R","title":"T","days":[{"day":"2026-12-23","figures":[{"kind":"radar","title":"","alt":""}]}]}"#
        let block = try JSONDecoder().decode(WidgetBlock.self, from: Data(json.utf8))
        XCTAssertEqual(block.days[0].figures, [.unknown])
    }

    // MARK: The files Rust writes

    func testAnUnknownChangeIsNone() throws {
        let words = Data(#"["up","sideways"]"#.utf8)
        let read = try JSONDecoder().decode([Figure.Change.Direction].self, from: words)
        XCTAssertEqual(read, [.up, .none])
    }

    func testAccountsThatDifferByAnEmptyPartStayApart() {
        XCTAssertEqual(AccountNames.short(["a::b", "a:b"]).keys.sorted(), ["a::b", "a:b"])
    }

    private func fixtures() throws -> URL {
        try XCTUnwrap(Bundle(for: Self.self).resourceURL).appending(path: "widgets")
    }

    func testReadsEveryFileRustWrites() throws {
        let folder = try self.fixtures()
        let decoder = JSONDecoder()
        let index = try decoder.decode(WidgetIndex.self, from: Data(contentsOf: folder.appending(path: "index.json")))
        XCTAssertFalse(index.reports.flatMap(\.blocks).isEmpty)
        for block in index.reports.flatMap(\.blocks) { XCTAssertEqual(block.file == nil, block.unavailable != nil, block.title) }
        let trackers = try decoder.decode(WidgetTrackers.self, from: Data(contentsOf: folder.appending(path: "trackers.json")))
        XCTAssertEqual(trackers.days.count, 2)
        XCTAssertFalse(trackers.days[0].trackers.isEmpty)
        // What stops a second tap on a check from being a second entry.
        for day in trackers.days {
            for tracker in day.trackers {
                XCTAssertEqual(trackers.isDone(tracker.account, on: day.day), tracker.done)
            }
            XCTAssertFalse(trackers.isDone("no:such", on: day.day))
        }
        XCTAssertFalse(trackers.isDone(trackers.days[0].trackers[0].account, on: "1999-01-01"))
        let files = try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("block-") }
        XCTAssertGreaterThanOrEqual(files.count, 9, "one for each kind of figure")
        for file in files {
            let block = try decoder.decode(WidgetBlock.self, from: Data(contentsOf: file))
            XCTAssertEqual(block.days.count, 2, file.lastPathComponent)
            for day in block.days {
                XCTAssertFalse(day.figures.contains(.unknown), file.lastPathComponent)
                XCTAssertEqual(day.figures.isEmpty, day.problem != nil, file.lastPathComponent)
            }
        }
    }

    // MARK: What the switches mean

    func testBooksThatAskForFaceIDStayOutOfWidgetsUntilAllowed() throws {
        var entry = SavedBooks(id: books, name: "B", scope: .folder, mainFile: "m.journal", location: "")
        XCTAssertFalse(entry.allowsWidgets)
        XCTAssertFalse(entry.logsDirectly)
        entry.logWithoutUnlock = true
        XCTAssertFalse(entry.allowsWidgets)
        XCTAssertTrue(entry.logsDirectly)
        entry.requireUnlock = false
        XCTAssertTrue(entry.allowsWidgets)
        entry.allowInWidgets = false
        XCTAssertFalse(entry.allowsWidgets)
        let read = try JSONDecoder().decode(SavedBooks.self, from: JSONEncoder().encode(entry))
        XCTAssertEqual(read, entry)
    }
}
