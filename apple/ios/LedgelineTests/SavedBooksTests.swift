import Foundation
import XCTest

/// The shared saved-books list (plan 51, V2/V3): reading Ledgeline's
/// pre-App-Group JSON, merging it into the group's list once, and the
/// `ledgeline-app://open?books=<id>` link.
final class SavedBooksTests: XCTestCase {
    private let ledgeline = "com.zmre.ledgeline.ios"
    private let invoicer = "com.zmre.ledgeline.invoicer.ios"
    private let folderID = UUID(uuidString: "11111111-1111-1111-1111-111111111111")!
    private let fileID = UUID(uuidString: "22222222-2222-2222-2222-222222222222")!
    private let sampleID = UUID(uuidString: "33333333-3333-3333-3333-333333333333")!

    /// What plan 42's `LedgerStore` saved: one `bookmark`, no `bookmarks`,
    /// `requireUnlock` sometimes absent, the sample with no bookmark.
    private var oldFormat: Data {
        let bookmark = Data("folder-bookmark".utf8).base64EncodedString()
        let file = Data("file-bookmark".utf8).base64EncodedString()
        return Data("""
        [
          {"id": "\(sampleID)", "name": "Sample ledger", "scope": "sample", "mainFile": "sample.journal",
           "location": "Ledgeline › Sample › sample.journal"},
          {"id": "\(folderID)", "name": "Books", "scope": "folder", "mainFile": "ledger/main.journal",
           "bookmark": "\(bookmark)", "location": "/private/var/mobile/Books/ledger/main.journal",
           "requireUnlock": false},
          {"id": "\(fileID)", "name": "2026", "scope": "file", "mainFile": "2026.journal",
           "bookmark": "\(file)", "location": "/var/mobile/Docs/2026.journal"}
        ]
        """.utf8)
    }

    private func legacy() throws -> [SavedBooks] {
        try XCTUnwrap(BooksMigration.decode(self.oldFormat))
    }

    // MARK: Coding

    func testOldFormatDecodes() throws {
        let list = try legacy()
        XCTAssertEqual(list.map(\.scope), [.sample, .folder, .file])
        XCTAssertEqual(list[1].legacyBookmark, Data("folder-bookmark".utf8))
        XCTAssertEqual(list[1].bookmarks, [:])
        XCTAssertFalse(list[1].requiresUnlock)
        // Absent means on (plan 42).
        XCTAssertTrue(list[2].requiresUnlock)
        XCTAssertNil(list[0].legacyBookmark)
    }

    func testAdoptingFilesTheOldBookmarkUnderTheReadingApp() throws {
        let adopted = try legacy().map { $0.adopted(by: self.ledgeline) }
        XCTAssertEqual(adopted[1].bookmarks, [self.ledgeline: Data("folder-bookmark".utf8)])
        XCTAssertNil(adopted[1].legacyBookmark)
        // The sample becomes this app's, with no bookmark.
        XCTAssertEqual(adopted[0].owner, self.ledgeline)
        XCTAssertTrue(adopted[0].bookmarks.isEmpty)
    }

    func testNewFormatRoundTripsWithoutTheLegacyKey() throws {
        let adopted = try legacy().map { $0.adopted(by: self.ledgeline) }
        let data = try JSONEncoder().encode(adopted)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        XCTAssertNil(json[1]["bookmark"])
        XCTAssertNotNil(json[1]["bookmarks"])
        XCTAssertEqual(try XCTUnwrap(BooksMigration.decode(data)), adopted)
    }

    func testUnreadableAndAbsentLists() {
        XCTAssertNil(BooksMigration.decode(Data("not json".utf8)))
        XCTAssertEqual(BooksMigration.decode(nil), [])
    }

    // MARK: Merge

    func testMergeIntoAnEmptyGroupKeepsTheOldOrder() throws {
        let merged = try BooksMigration.merge(legacy: self.legacy(), into: [], bundleID: self.ledgeline)
        XCTAssertEqual(merged.map(\.id), [self.sampleID, self.folderID, self.fileID])
        XCTAssertEqual(merged[2].bookmarks[self.ledgeline], Data("file-bookmark".utf8))
    }

    func testMergeIsIdempotent() throws {
        let once = try BooksMigration.merge(legacy: self.legacy(), into: [], bundleID: self.ledgeline)
        let twice = try BooksMigration.merge(legacy: self.legacy(), into: once, bundleID: self.ledgeline)
        XCTAssertEqual(once, twice)
    }

    func testMergeNeverOverwritesTheGroupsEntry() throws {
        // The invoicer saved the same folder first, renamed it, locked it,
        // and has its own bookmark.
        let theirs = SavedBooks(
            id: folderID, name: "Renamed", scope: .folder, mainFile: "ledger/main.journal",
            bookmarks: [invoicer: Data("theirs".utf8)], location: "/moved/ledger/main.journal",
            requireUnlock: true
        )
        let merged = try BooksMigration.merge(legacy: self.legacy(), into: [theirs], bundleID: self.ledgeline)
        let entry = try XCTUnwrap(merged.first { $0.id == self.folderID })
        XCTAssertEqual(entry.name, "Renamed")
        XCTAssertEqual(entry.location, "/moved/ledger/main.journal")
        XCTAssertEqual(entry.requireUnlock, true)
        // …gaining only Ledgeline's bookmark, which it lacked.
        XCTAssertEqual(entry.bookmarks, [
            self.invoicer: Data("theirs".utf8), self.ledgeline: Data("folder-bookmark".utf8),
        ])
        XCTAssertEqual(merged.first?.id, self.folderID, "the group's entries stay first")
        XCTAssertEqual(merged.count, 3)
    }

    func testMergeKeepsANewerOwnBookmark() throws {
        let newer = SavedBooks(
            id: fileID, name: "2026", scope: .file, mainFile: "2026.journal",
            bookmarks: [ledgeline: Data("newer".utf8)], location: "/var/mobile/Docs/2026.journal"
        )
        let merged = try BooksMigration.merge(legacy: self.legacy(), into: [newer], bundleID: self.ledgeline)
        XCTAssertEqual(merged.first { $0.id == self.fileID }?.bookmarks[self.ledgeline], Data("newer".utf8))
    }

    func testAnOwnedSampleInTheGroupWins() throws {
        let sample = SavedBooks(
            id: UUID(), name: "Sample ledger", scope: .sample, mainFile: "sample.journal",
            location: "", owner: ledgeline
        )
        let merged = try BooksMigration.merge(legacy: self.legacy(), into: [sample], bundleID: self.ledgeline)
        XCTAssertEqual(merged.filter { $0.scope == .sample }.map(\.id), [sample.id])
    }

    // MARK: Visibility and access

    func testAnotherAppsSampleIsHidden() throws {
        let adopted = try legacy().map { $0.adopted(by: self.ledgeline) }
        XCTAssertTrue(adopted[0].isVisible(to: self.ledgeline))
        XCTAssertFalse(adopted[0].isVisible(to: self.invoicer))
        XCTAssertTrue(adopted[1].isVisible(to: self.invoicer))
    }

    func testBookmarksArePerApp() throws {
        let entry = try legacy()[1].adopted(by: self.ledgeline)
        XCTAssertTrue(entry.hasBookmark(for: self.ledgeline))
        XCTAssertFalse(entry.hasBookmark(for: self.invoicer))
        XCTAssertEqual(entry.otherBookmarks(than: self.invoicer).map(\.app), [self.ledgeline])
        XCTAssertTrue(entry.otherBookmarks(than: self.ledgeline).isEmpty)
    }

    func testSavedFolderIsWhereThePickerStarts() throws {
        let list = try legacy()
        XCTAssertEqual(list[1].savedFolder?.path(percentEncoded: false), "/private/var/mobile/Books/")
        XCTAssertEqual(list[2].savedFolder?.path(percentEncoded: false), "/var/mobile/Docs/")
        XCTAssertNil(list[0].savedFolder)
    }

    // MARK: Config folder

    func testCopyMissingNeverOverwrites() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "copy-missing-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let old = root.appending(path: "old")
        let new = root.appending(path: "new")
        try FileManager.default.createDirectory(at: old, withIntermediateDirectories: true)
        try Data("theme = \"old\"".utf8).write(to: old.appending(path: "ui-prefs.toml"))
        try Data("x".utf8).write(to: old.appending(path: "other.toml"))

        XCTAssertEqual(try BooksMigration.copyMissing(from: old, to: new), ["other.toml", "ui-prefs.toml"])
        // The group's file changes; a second run leaves it, and the old one, alone.
        try Data("theme = \"new\"".utf8).write(to: new.appending(path: "ui-prefs.toml"))
        XCTAssertEqual(try BooksMigration.copyMissing(from: old, to: new), [])
        XCTAssertEqual(try String(contentsOf: new.appending(path: "ui-prefs.toml"), encoding: .utf8), "theme = \"new\"")
        XCTAssertTrue(FileManager.default.fileExists(atPath: old.appending(path: "ui-prefs.toml").path))
    }

    func testCopyMissingFromNowhereCopiesNothing() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "copy-none-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        XCTAssertEqual(try BooksMigration.copyMissing(from: root.appending(path: "absent"), to: root), [])
    }

    // MARK: Located includes

    /// Entries saved before Locate… existed decode with no picks, and an
    /// entry without picks encodes exactly as before (no `located` key).
    func testEntriesWithoutPicksKeepTheirShape() throws {
        let adopted = try legacy().map { $0.adopted(by: self.ledgeline) }
        XCTAssertTrue(adopted.allSatisfy(\.located.isEmpty))
        let json = try XCTUnwrap(
            JSONSerialization.jsonObject(with: JSONEncoder().encode(adopted)) as? [[String: Any]]
        )
        XCTAssertTrue(json.allSatisfy { $0["located"] == nil })
    }

    /// Picks round-trip per in-folder name and per app, and an older app
    /// that knows nothing of them still reads the entry (unknown keys are
    /// ignored by its decoder too).
    func testPicksRoundTripPerNameAndApp() throws {
        var entry = try legacy()[1].adopted(by: self.ledgeline)
        entry.setLocated("shared.journal", bookmark: Data("mine".utf8), for: self.ledgeline, replacing: true)
        entry.setLocated("shared.journal", bookmark: Data("theirs".utf8), for: self.invoicer, replacing: false)
        entry.setLocated("archive", bookmark: Data("folder".utf8), for: self.ledgeline, replacing: true)
        let data = try JSONEncoder().encode([entry])
        let decoded = try XCTUnwrap(BooksMigration.decode(data))
        XCTAssertEqual(decoded, [entry])
        XCTAssertEqual(decoded[0].locatedPaths, ["archive", "shared.journal"])
        XCTAssertEqual(
            decoded[0].located["shared.journal"],
            [self.ledgeline: Data("mine".utf8), self.invoicer: Data("theirs".utf8)]
        )
    }

    /// This app's own pick is tried first, then the other app's; a new pick
    /// replaces every app's old one (they were of the old place); forgetting
    /// removes the name for both apps.
    func testPicksAreTriedOwnFirstAndReplacedOrForgottenWhole() throws {
        var entry = try legacy()[1].adopted(by: self.ledgeline)
        entry.setLocated("shared.journal", bookmark: Data("theirs".utf8), for: self.invoicer, replacing: true)
        entry.setLocated("shared.journal", bookmark: Data("mine".utf8), for: self.ledgeline, replacing: false)
        XCTAssertEqual(
            entry.locatedBookmarks("shared.journal", for: self.ledgeline).map(\.app),
            [self.ledgeline, self.invoicer]
        )
        XCTAssertEqual(entry.locatedBookmarks("shared.journal", for: self.invoicer).map(\.app).first, self.invoicer)
        XCTAssertTrue(entry.locatedBookmarks("other.journal", for: self.ledgeline).isEmpty)

        entry.setLocated("shared.journal", bookmark: Data("moved".utf8), for: self.ledgeline, replacing: true)
        XCTAssertEqual(entry.located["shared.journal"], [self.ledgeline: Data("moved".utf8)])

        entry.removeLocated("shared.journal")
        XCTAssertTrue(entry.located.isEmpty)
    }

    /// The migration keeps the group's picks: merging an older list in never
    /// drops them.
    func testMergeKeepsTheGroupsPicks() throws {
        var shared = try legacy().map { $0.adopted(by: self.invoicer) }
        shared[1].setLocated("shared.journal", bookmark: Data("theirs".utf8), for: self.invoicer, replacing: true)
        let merged = try BooksMigration.merge(legacy: self.legacy(), into: shared, bundleID: self.ledgeline)
        XCTAssertEqual(merged[1].located["shared.journal"], [self.invoicer: Data("theirs".utf8)])
    }

    // MARK: Links

    func testOpenLinks() {
        let id = UUID()
        let url = AppLink.url(scheme: "ledgeline-app", booksID: id)
        XCTAssertEqual(url.absoluteString, "ledgeline-app://open?books=\(id.uuidString)")
        XCTAssertEqual(AppLink.booksID(in: url, scheme: "ledgeline-app"), id)
        XCTAssertEqual(AppLink.booksID(in: URL(string: "LEDGELINE-APP://open?books=\(id.uuidString.lowercased())")!,
                                       scheme: "ledgeline-app"), id)
        XCTAssertNil(AppLink.booksID(in: URL(string: "ledgeline-app://open?books=nope")!, scheme: "ledgeline-app"))
        XCTAssertNil(AppLink.booksID(in: URL(string: "ledgeline-app://close?books=\(id)")!, scheme: "ledgeline-app"))
        XCTAssertNil(AppLink.booksID(in: URL(string: "ledgeline-app://open")!, scheme: "ledgeline-app"))
        XCTAssertNil(AppLink.booksID(in: URL(filePath: "/tmp/x.journal"), scheme: "ledgeline-app"))
        XCTAssertTrue(AppLink.isAppLink(URL(string: "ledgeline-app://whatever")!, scheme: "ledgeline-app"))
        XCTAssertFalse(AppLink.isAppLink(URL(filePath: "/tmp/x.journal"), scheme: "ledgeline-app"))
    }
}
