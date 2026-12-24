import SwiftUI

// What each app supplies to the shared shell:
// an `Engine` (its in-process Rust server, opened on one saved books entry)
// and a `ShellConfig` (scheme, start page, names, icons, menu items). The
// shared code never names `LedgelineApp` or `InvoicerApp`; each app's folder
// (apple/ios/Ledgeline, apple/ios/Invoicer) adapts its own UniFFI object.
//
// `LedgelineResponse`, `Header`, `FileCoordinator`, `CoordinatorError` and
// `LocateItem` are the transport's UniFFI types (crates/ledgeline-ffi): both apps' bindings
// carry them (the invoicer's through its `transport` dependency).

/// One app's in-process server for one open books entry. Everything the
/// shell needs once the entry is open: serve the web view's requests, pick up
/// outside changes, hand the page its token.
protocol Engine: AnyObject, Sendable {
    /// One request from the web view (`EngineSchemeHandler`). HTTP-level
    /// failures (401, 409, 503 …) are responses, not errors.
    func handle(method: String, url: String, headers: [Header], body: Data) async throws -> LedgelineResponse

    /// Re-reads files changed outside the app (foreground, the menu's
    /// Refresh, a download landing). Cheap when nothing changed.
    func refresh() async throws -> EngineRefresh

    /// The document-start script that hands the page its bearer token.
    /// `origin: nil` is the engine's own default origin.
    func tokenInitScript(origin: String?) -> String

    /// Extra words for the "open: … in Nms" log line, e.g. "(editable=true)".
    var openLogDetail: String { get }

    /// How many files the entry opened without because they are not on the
    /// device yet (their downloads requested): non-zero means refresh
    /// shortly, as after a `.pending` refresh. The invoicer opens without a
    /// note or template that is still in the cloud; Ledgeline
    /// never opens without a file, so 0.
    var pendingDownloads: Int { get }
}

extension Engine {
    var openLogDetail: String {
        ""
    }

    var pendingDownloads: Int {
        0
    }
}

/// `Engine.refresh()`'s result, in the shell's own terms (each app maps its
/// FFI summary onto it).
struct EngineRefresh: Sendable, Equatable {
    enum Outcome: String, Sendable {
        /// Every file still holds the bytes last read.
        case unchanged
        /// Re-read: reload the page.
        case reloaded
        /// Files are still downloading: refresh again shortly.
        case pending
        /// The files no longer load; the last good snapshot is still served.
        case failed
    }

    var outcome: Outcome
    /// How many files were found not downloaded (their downloads requested).
    var notDownloaded: Int
    /// Why, for `.failed`.
    var message: String?
    var editable: Bool
    var durationMs: UInt64
    /// For `.failed`: includes outside the folder the journal now needs (a
    /// new link out, a located file that is gone). Opening again asks for
    /// them. Always empty for an engine that does not report them.
    var needsLocate: [LocateItem] = []
}

/// What opening an entry needs. Built by `BooksSession.open`; the app's
/// `ShellConfig.open` turns it into its engine. Paths are plain file paths.
struct EngineOpenRequest: Sendable {
    /// The saved entry's id in the shared list (the invoicer's Open in
    /// Ledgeline names the books by it).
    let booksID: UUID
    let scope: SavedBooks.Scope
    /// The granted folder, or the journal itself for `.file`.
    let root: String
    /// Relative to `root` (`.folder`, `.sample`), or the file's name (`.file`).
    let mainFile: String
    /// Per entry, per app (`AppPaths.cacheFolder`).
    let cacheDir: String
    /// Shared by every entry, and by both apps when the App Group is there
    /// (`SharedStorage.configFolder`): `ui-prefs.toml` and friends.
    let configDir: String
    /// `nil` for the sample: it lives in the app's own container, where plain
    /// writes are right.
    let coordinator: FileCoordinatorBridge?
    /// Includes the user located outside the folder (`SavedBooks.located`),
    /// resolved: in-folder name → the pick's path, accessed for as long as
    /// the session lives. Empty for none (and for a file or the sample).
    var located: [String: String] = [:]
}

/// Why an entry did not open, in the shell's terms (each app maps its FFI
/// error onto it, so the shell never names one app's error type).
enum EngineOpenError: LocalizedError {
    /// Files are listed but not on the device; their downloads were
    /// requested. Opening again once they land works.
    case notDownloaded([String])
    /// A single file whose journal includes others: the folder is needed.
    case needsFolder(String)
    /// The folder's journal includes files outside it this device cannot
    /// read (a link out, a broken link, a file that did not sync): the user
    /// locates each `LocateItem` (by its in-folder name), then it opens.
    case needsLocate([LocateItem], String)
    /// Anything else, already worded for the user.
    case failed(String)

    var errorDescription: String? {
        switch self {
        case let .notDownloaded(paths): "Not downloaded yet: \(paths.joined(separator: ", "))"
        case let .needsFolder(message): message
        case let .needsLocate(_, message): message
        case let .failed(message): message
        }
    }
}

/// A section-id enum the page reports in `page.sections` (the bridge
/// contract): Ledgeline's `NativeSectionID`, the invoicer's
/// `InvoicerSectionID`. Conform in an extension so the enum's own
/// declaration stays as the contract tests read it.
protocol NativeSections: RawRepresentable, CaseIterable where RawValue == String {
    /// The menu's SF Symbol for the section.
    var symbol: String { get }
}

extension NativeSections {
    /// The symbol for a reported id; `nil` for an id this app does not know.
    static func symbol(for id: String) -> String? {
        Self(rawValue: id)?.symbol
    }
}

/// An app's own item in the hamburger's last section, after Refresh and
/// before Switch (e.g. the invoicer's Open in Ledgeline).
struct NativeMenuItem: Identifiable {
    let id: String
    let label: String
    let systemImage: String
    let action: @MainActor () -> Void
}

/// The words that differ between the apps ("Ledgers" vs "Books").
struct ShellWording {
    /// The home screen list's heading (the bar shows the app's name and
    /// icon), and the privacy cover's way back to the list.
    var listTitle: String
    /// One entry, capitalized: "Rename Ledger", "Add Ledger", "Switch Ledger".
    var itemName: String
    /// The home screen with nothing saved.
    var emptyTitle: String
    var emptyMessage: String
    /// Under the list.
    var listFooter: String
    /// The rename alert's message.
    var renameMessage: String

    /// "ledger", for the middle of a sentence.
    var itemNameLower: String {
        self.itemName.lowercased()
    }
}

/// An app's sample entry: written fresh into the app's own Documents on every
/// open. Per app: the shared list shows a sample only in the app that owns it
/// (`SavedBooks.owner`).
struct SampleBooks: Sendable {
    /// Its name when added to the list.
    let name: String
    /// The list's second line.
    let rowDescription: String
    /// Where it shows in Files, for `SavedBooks.location`.
    let location: String
    /// The journal, relative to `AppPaths.sampleFolder`.
    let mainFile: String
    /// Writes the pristine sample into the folder (off the main thread).
    let install: @Sendable (URL) async throws -> Void

    /// Today on this device as `YYYY-MM-DD` (Gregorian, local time zone):
    /// the day each app's Rust core dates its sample to.
    static func localToday(_ now: Date = .now) -> String {
        let parts = Calendar(identifier: .gregorian).dateComponents(in: .current, from: now)
        return String(format: "%04d-%02d-%02d", parts.year ?? 1970, parts.month ?? 1, parts.day ?? 1)
    }
}

/// Everything about one app the shared shell needs.
struct ShellConfig {
    /// "Ledgeline": the home screen's title, the privacy cover, prompts,
    /// error text.
    let displayName: String
    /// The web view's custom scheme (`ledgeline`, `ledgeline-invoicer`) and
    /// host: the only origin the page may load from and the bridge listens to.
    let scheme: String
    let host: String
    /// Where the SPA starts, under the origin ("/" or "/app/").
    let startPath: String
    /// The app's icon as a PNG resource (the .icon has no UIImage form): the
    /// privacy cover's image and the home screen title's icon.
    let coverImage: String
    let wording: ShellWording
    /// The menu icon for a reported section id (`NativeSections.symbol(for:)`).
    let sectionSymbol: (String) -> String?
    /// Which kinds of entries this app lists and offers to add. The invoicer
    /// needs whole folders: it leaves out `.file`.
    let scopes: Set<SavedBooks.Scope>
    /// The app's sample, if it has one.
    let sample: SampleBooks?
    /// The URL scheme other apps open this one with (`ledgeline-app://open?
    /// books=<id>`), or `nil`.
    let appLinkScheme: String?
    /// This app's list key in the standard defaults before the App Group
    /// (migrated once), and its config folder then. `nil` for an app that
    /// never had them.
    let legacyListKey: String?
    let legacyConfigFolder: URL?
    /// The app's own native menu items for the open session.
    let menuItems: @MainActor (BooksSession) -> [NativeMenuItem]
    /// Opens an engine. Runs off the main thread; may block on file reads.
    let open: @Sendable (EngineOpenRequest) throws -> any Engine
    /// The page hears of a refresh's changes itself (Reporter's live
    /// updates) and redraws what changed; otherwise it is reloaded.
    var pageAppliesRefresh = false
    /// Opens the last books again at launch, instead of the list.
    var reopensLastBooks = false
    /// The page's own messages for this app (`{type: "app", …}`).
    var onMessage: @MainActor ([String: Any], BooksSession) -> Void = { _, _ in }
    /// The app's own layer over every screen, under the privacy cover.
    var overlay: (@MainActor (AppModel) -> AnyView)?
    /// The app can log into books without showing them: its list offers "Log
    /// Without Unlocking" (`SavedBooks.logWithoutUnlock`).
    var logs = false

    /// `scheme://host/`.
    var origin: URL {
        URL(string: "\(self.scheme)://\(self.host)/")!
    }

    /// The SPA's first page.
    var startURL: URL {
        URL(string: self.startPath, relativeTo: self.origin)?.absoluteURL ?? self.origin
    }
}
