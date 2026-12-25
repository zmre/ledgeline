import SwiftUI

// Reporter's half of the shared shell: its engine (the UniFFI `ReporterApp`,
// reporter/crates/reporter-ffi), its native side (`ReporterNativeHost`) and
// its `ShellConfig`. Everything else is apple/ios/Shared.

extension ReporterSectionID: NativeSections {}

/// `ReporterApp` as the shell's `Engine`.
final class ReporterEngine: Engine {
    let app: ReporterApp
    /// The bearer token, read once: every request without one gets it.
    private let token: String

    init(app: ReporterApp) {
        self.app = app
        self.token = app.accessToken()
    }

    /// Opens a saved books folder. The host is created first (Rust holds it
    /// for the engine's lifetime) and pointed at the engine once it exists:
    /// its PDF export loads pages through the same scheme handler.
    static func open(_ request: EngineOpenRequest) throws -> any Engine {
        let host = ReporterNativeHost(booksID: request.booksID, offersLedgeline: request.scope != .sample)
        do {
            let app = try ReporterApp.open(
                rootPath: request.root, mainFile: request.mainFile.isEmpty ? nil : request.mainFile,
                cacheDir: request.cacheDir, configDir: request.configDir, coordinator: request.coordinator,
                host: host, located: request.located
            )
            let engine = ReporterEngine(app: app)
            host.attach(engine: engine)
            return engine
        } catch let error as MobileError {
            throw EngineOpenError(error)
        }
    }

    /// WebKit keeps no cookies a custom-scheme response sets, so a report's
    /// frame could never show the session cookie its pages want. Only this
    /// app's own web views reach this handler, so it adds the bearer token
    /// the gate also accepts. A request that already carries one (the SPA's
    /// API calls) is passed as is.
    func handle(method: String, url: String, headers: [Header], body: Data) async throws -> LedgelineResponse {
        let authorized = headers.contains { $0.name.caseInsensitiveCompare("Authorization") == .orderedSame }
        let sent = authorized ? headers : headers + [Header(name: "Authorization", value: "Bearer \(self.token)")]
        return try await self.app.handle(method: method, url: url, headers: sent, body: body)
    }

    func refresh() async throws -> EngineRefresh {
        let summary = try await app.refresh()
        return EngineRefresh(
            outcome: .init(summary.outcome), notDownloaded: summary.notDownloaded.count, message: summary.message,
            editable: true, durationMs: summary.durationMs
        )
    }

    /// Always for the app's own origin: reports share it, so the script
    /// itself hands the token to the SPA's pages only.
    func tokenInitScript(origin _: String?) -> String {
        self.app.tokenInitScript()
    }

    var openLogDetail: String {
        "(notDownloaded=\(self.pendingDownloads))"
    }

    var pendingDownloads: Int {
        self.app.notDownloaded().count
    }
}

enum ReporterShell {
    /// Ledgeline's app-link scheme, declared in its project.yml URL types and
    /// listed in ours as `LSApplicationQueriesSchemes`.
    static let ledgelineLinkScheme = "ledgeline-app"

    /// The scheme other apps open Reporter with:
    /// `ledgeline-reporter-app://open?books=<id>`. Declared as a URL type in
    /// project.yml. Not `ledgeline-reporter`: that is our web view's own.
    static let appLinkScheme = ReporterLinks.scheme

    /// The web view's scheme: reporter-ffi's `ORIGIN`.
    static let webScheme = "ledgeline-reporter"

    @MainActor
    static let config = ShellConfig(
        displayName: "Reporter",
        // The SPA lives under /app, the reports' pages at the root.
        scheme: webScheme,
        host: "localhost",
        startPath: "/app/",
        coverImage: "ledgeline-reporter.png",
        wording: ShellWording(
            listTitle: "Books",
            itemName: "Books",
            emptyTitle: "No Books",
            emptyMessage: "Open the folder that holds your journals and reports.",
            listFooter: "Add a books folder with +. The same list as Ledgeline's. Reporter reads and edits "
                + "the files where they are; removing books here never deletes them.",
            renameMessage: "Only the name shown here (and in Ledgeline) changes; no file is renamed."
        ),
        sectionSymbol: ReporterSectionID.symbol(for:),
        // Reports sit beside the journal: only a whole folder will do.
        scopes: [.folder, .sample],
        sample: SampleBooks(
            name: "Sample reports",
            rowDescription: "Runs, lifting and weight, fresh and dated to today each time they open",
            location: "Reporter › Sample › \(sampleFile)",
            mainFile: sampleFile,
            install: installSample(in:)
        ),
        appLinkScheme: appLinkScheme,
        legacyListKey: nil,
        legacyConfigFolder: nil,
        menuItems: { _ in [] },
        open: { try ReporterEngine.open($0) },
        pageAppliesRefresh: true,
        reopensLastBooks: true,
        onMessage: { message, session in receive(message, from: session) },
        overlay: { AnyView(ReporterDeskView(model: $0, desk: ReporterRouter.desk, outside: .shared(for: $0))) },
        logs: true
    )

    /// The page's own messages (`{type: "app", name, …}`,
    /// reporter/web/src/lib/native/app.ts): the + button, which report is on
    /// screen, and Settings' Apple Health.
    @MainActor
    private static func receive(_ message: [String: Any], from session: BooksSession) {
        switch message["name"] as? String {
        case "log":
            ReporterAppDelegate.perform(.log((message["slot"] as? Int).map(LogTarget.slot)), session.ledgerID)
        case "report":
            guard let path = message["path"] as? String, let title = message["title"] as? String else { return }
            ReporterShortcuts.remember(report: path, title: title, books: session.ledgerID)
        case "health":
            ReporterOutside.healthDesk?.show()
        default:
            Log.info("bridge: ignored an app message")
        }
    }

    /// The sample: it has both dashboards and trackers.
    static let sampleID = "health"
    static let sampleFile = "health.journal"

    /// Writes the sample into `folder`, every time it is opened, every date
    /// moved so it ends today. Edits to it do not survive a reopen. Rust
    /// refuses a folder that holds anything but an earlier sample.
    @Sendable
    static func installSample(in folder: URL) async throws {
        try await Task.detached(priority: .userInitiated) {
            let path = folder.path(percentEncoded: false)
            let report = try writeSampleReports(folder: path, id: sampleID, todayIso: SampleBooks.localToday())
            Log.info("sample reports written at \(path) (\(report))")
        }.value
    }
}
