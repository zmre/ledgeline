import Foundation

// The invoicer's half of the shared shell (plans/51-invoicer-ios.md, V4): its
// engine (the UniFFI `InvoicerApp`, invoicer/crates/invoicer-ffi), its native
// side (`InvoicerNativeHost`) and its `ShellConfig`. Everything else is
// apple/ios/Shared.

extension InvoicerSectionID: NativeSections {}

/// `InvoicerApp` as the shell's `Engine`.
final class InvoicerEngine: Engine {
    let app: InvoicerApp
    /// The bearer token, read once: every request without one gets it (V7).
    private let token: String

    init(app: InvoicerApp) {
        self.app = app
        self.token = app.accessToken()
    }

    /// Opens a saved books folder. The host is created first (Rust holds it
    /// for the engine's lifetime) and pointed at the engine once it exists:
    /// its PDF export loads pages through the same scheme handler.
    static func open(_ request: EngineOpenRequest) throws -> any Engine {
        let host = InvoicerNativeHost(booksID: request.booksID)
        do {
            let app = try InvoicerApp.open(
                rootPath: request.root, mainFile: request.mainFile, cacheDir: request.cacheDir,
                configDir: request.configDir, coordinator: request.coordinator, host: host,
                located: request.located
            )
            let engine = InvoicerEngine(app: app)
            host.attach(engine: engine, booksRoot: URL(filePath: request.root, directoryHint: .isDirectory))
            return engine
        } catch let error as MobileError {
            throw LedgelineErrors.openError(error)
        }
    }

    /// V7: WebKit keeps no cookies a custom-scheme response sets, so MBR's
    /// frames (and the PDF export's page) could never show the session
    /// cookie MBR's gate wants. Only this app's own web views reach this
    /// handler, so it adds the bearer token the gate also accepts. A request
    /// that already carries one (the SPA's API calls) is passed as is.
    func handle(method: String, url: String, headers: [Header], body: Data) async throws -> LedgelineResponse {
        let authorized = headers.contains { $0.name.caseInsensitiveCompare("Authorization") == .orderedSame }
        let sent = authorized ? headers : headers + [Header(name: "Authorization", value: "Bearer \(self.token)")]
        return try await self.app.handle(method: method, url: url, headers: sent, body: body)
    }

    func refresh() async throws -> EngineRefresh {
        let summary = try await app.refresh()
        let outcome: EngineRefresh.Outcome = switch summary.outcome {
        case .unchanged: .unchanged
        case .reloaded: .reloaded
        case .pending: .pending
        case .failed: .failed
        }
        return EngineRefresh(
            outcome: outcome, notDownloaded: summary.notDownloaded.count, message: summary.message,
            editable: true, durationMs: summary.durationMs
        )
    }

    func tokenInitScript(origin: String?) -> String {
        self.app.tokenInitScript(origin: origin)
    }

    var openLogDetail: String {
        "(\(self.app.booksName()) notDownloaded=\(self.app.notDownloaded().count))"
    }

    var pendingDownloads: Int {
        self.app.notDownloaded().count
    }
}

/// `MobileError` (ledgeline-ffi's, shared by both FFI crates) in the shell's
/// terms.
enum LedgelineErrors {
    static func openError(_ error: MobileError) -> EngineOpenError {
        switch error {
        case let .NotDownloaded(paths): .notDownloaded(paths)
        case let .NeedsFolder(message): .needsFolder(message)
        case let .NeedsLocate(items, message): .needsLocate(items, message)
        case let .Open(message), let .Internal(message), let .InvalidRequest(message): .failed(message)
        }
    }
}

enum InvoicerShell {
    /// Ledgeline's app-link scheme (V10), declared in its project.yml URL
    /// types and listed in ours as `LSApplicationQueriesSchemes`.
    static let ledgelineLinkScheme = "ledgeline-app"

    /// The scheme Ledgeline's Invoices page opens us with:
    /// `ledgeline-invoicer-app://open?books=<id>`. Declared as a URL type in
    /// project.yml. Not `ledgeline-invoicer`: that is our web view's own
    /// scheme.
    static let appLinkScheme = "ledgeline-invoicer-app"

    @MainActor
    static let config = ShellConfig(
        displayName: "Invoicer",
        // invoicer-ffi's default origin: the token script hands the bearer
        // token to this origin only. The SPA lives under /app (V6), MBR at
        // the root.
        scheme: "ledgeline-invoicer",
        host: "localhost",
        startPath: "/app/",
        coverImage: "ledgeline-invoicer.png",
        wording: ShellWording(
            listTitle: "Books",
            itemName: "Books",
            emptyTitle: "No Books",
            emptyMessage: "Open the folder that holds your books: the journal, invoices/ and customers/.",
            listFooter: "Add a books folder with +. The same list as Ledgeline's. The invoicer reads and "
                + "edits the files where they are; removing books here never deletes them.",
            renameMessage: "Only the name shown here (and in Ledgeline) changes; no file is renamed."
        ),
        sectionSymbol: InvoicerSectionID.symbol(for:),
        // Invoices, customers and templates sit beside the journal: only a
        // whole folder will do (the sample is one, in the app's Documents).
        scopes: [.folder, .sample],
        sample: SampleBooks(
            name: "Sample books",
            rowDescription: "Example invoices and customers, fresh and dated to today each time they open",
            location: "Invoicer › Sample › \(sampleFile)",
            mainFile: sampleFile,
            install: installSample(in:)
        ),
        appLinkScheme: appLinkScheme,
        legacyListKey: nil,
        legacyConfigFolder: nil,
        menuItems: { _ in [] },
        open: { try InvoicerEngine.open($0) }
    )

    /// The sample's main journal, relative to its folder (what
    /// `writeSampleBooks` returns).
    static let sampleFile = "books.journal"

    /// Writes the sample books into `folder`, every time the sample is
    /// opened: the same books Ledgeline's sample ledger opens
    /// (`ledgeline_core::sample_books`), Ledgeline's sample household with
    /// the invoices, customers, catalog and time of a small side business,
    /// every date moved into this month. Edits to the sample do not survive
    /// a reopen. Rust removes only what an earlier sample wrote.
    @Sendable
    static func installSample(in folder: URL) async throws {
        try await Task.detached(priority: .userInitiated) {
            let main = try writeSampleBooks(
                folder: folder.path(percentEncoded: false), todayIso: SampleBooks.localToday()
            )
            Log.info("sample books written at \(folder.path(percentEncoded: false)) (\(main))")
        }.value
    }
}
