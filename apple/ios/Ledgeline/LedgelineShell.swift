import Foundation
import UIKit

// Ledgeline's half of the shared shell (plans/51-invoicer-ios.md, V4): its
// engine (the UniFFI `LedgelineApp`, crates/ledgeline-ffi), its sample, and
// its `ShellConfig`. Everything else is apple/ios/Shared.

/// `LedgelineApp` as the shell's `Engine`.
final class LedgelineEngine: Engine {
    let app: LedgelineApp

    init(app: LedgelineApp) {
        self.app = app
    }

    /// Opens a saved entry: a single file in place (`openFile`), else the
    /// folder and its main journal. `MobileError`s become the shell's
    /// `EngineOpenError`s.
    static func open(_ request: EngineOpenRequest) throws -> any Engine {
        do {
            let app: LedgelineApp = switch request.scope {
            case .file:
                try LedgelineApp.openFile(
                    path: request.root, configDir: request.configDir, coordinator: request.coordinator
                )
            case .folder, .sample:
                try LedgelineApp.open(
                    rootPath: request.root, mainFile: request.mainFile, cacheDir: request.cacheDir,
                    configDir: request.configDir, coordinator: request.coordinator
                )
            }
            let engine = LedgelineEngine(app: app)
            // The Invoicer opens whole folders only (its books sit beside
            // the journal), so a single file or Ledgeline's own sample gets
            // no offer.
            if request.scope == .folder {
                engine.offerInvoicer(booksID: request.booksID)
            }
            return engine
        } catch let error as MobileError {
            throw Self.openError(error)
        }
    }

    static func openError(_ error: MobileError) -> EngineOpenError {
        switch error {
        case let .NotDownloaded(paths): .notDownloaded(paths)
        case let .NeedsFolder(message): .needsFolder(message)
        case let .Open(message), let .Internal(message), let .InvalidRequest(message): .failed(message)
        }
    }

    func handle(method: String, url: String, headers: [Header], body: Data) async throws -> LedgelineResponse {
        try await self.app.handle(method: method, url: url, headers: headers, body: body)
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
            editable: summary.editable, durationMs: summary.durationMs
        )
    }

    func tokenInitScript(origin: String?) -> String {
        self.app.tokenInitScript(origin: origin)
    }

    /// The Invoices page's "Open Ledgeline Invoicer": once iOS says the
    /// Invoicer is installed, hand Rust the link that opens these books in
    /// it (the mirror of the Invoicer's Open in Ledgeline, V10). The page
    /// follows the link; the web view opens it outside the app.
    private func offerInvoicer(booksID: UUID) {
        let link = AppLink.url(scheme: LedgelineShell.invoicerLinkScheme, booksID: booksID)
        let app = self.app
        Task { @MainActor in
            guard UIApplication.shared.canOpenURL(link) else { return }
            do {
                try app.setInvoicerLink(link: link.absoluteString)
            } catch {
                Log.info("invoicer link refused: \(error)")
            }
        }
    }

    var openLogDetail: String {
        "(editable=\(self.app.isEditable()))"
    }
}

enum LedgelineShell {
    /// The scheme other apps open Ledgeline with (V10):
    /// `ledgeline-app://open?books=<id>`. Declared as a URL type in project.yml.
    static let appLinkScheme = "ledgeline-app"

    /// The Invoicer's (its project.yml URL type, our
    /// `LSApplicationQueriesSchemes`): `ledgeline-invoicer-app://open?books=<id>`.
    static let invoicerLinkScheme = "ledgeline-invoicer-app"

    @MainActor
    static let config = ShellConfig(
        displayName: "Ledgeline",
        // Rust's MOBILE_ORIGIN (crates/ledgeline-ffi): the token script
        // hands the bearer token to this origin only.
        scheme: "ledgeline",
        host: "localhost",
        startPath: "/",
        coverImage: "ledgeline.png",
        wording: ShellWording(
            listTitle: "Ledgers",
            itemName: "Ledger",
            emptyTitle: "No Ledgers",
            emptyMessage: "Open an hledger journal from Files or iCloud Drive.",
            listFooter: "Add a journal with +. Ledgeline reads and edits it where it is; nothing is copied. "
                + "Removing a ledger here never deletes its files.",
            renameMessage: "Only the name shown in Ledgeline changes; the journal keeps its file name."
        ),
        sectionSymbol: NativeSectionID.symbol(for:),
        scopes: [.folder, .file, .sample],
        sample: SampleBooks(
            name: "Sample ledger",
            rowDescription: "Example data, fresh and dated to this month each time it opens",
            location: "Ledgeline › Sample › sample.journal",
            mainFile: sampleFile,
            install: installSample(in:)
        ),
        appLinkScheme: appLinkScheme,
        legacyListKey: "ledgeline.ledgers.v1",
        legacyConfigFolder: AppPaths.ownConfigFolder,
        menuItems: { _ in [] },
        open: { try LedgelineEngine.open($0) }
    )

    static let sampleFile = "sample.journal"

    /// Writes the sample journal and its saved projection scenario into
    /// `folder`, every time the sample is opened: always the pristine sample,
    /// its dates moved (by the Rust core, in whole months) so the newest
    /// transaction is in this month and the default "last 90 days" view opens
    /// on data. Edits to the sample do not survive a reopen.
    @Sendable
    static func installSample(in folder: URL) async throws {
        try await Task.detached(priority: .userInitiated) {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for file in sampleFiles(todayIso: SampleBooks.localToday()) {
                let target = folder.appending(path: file.name)
                try Data(file.text.utf8).write(to: target, options: .atomic)
                Log.info("sample file written at \(target.path(percentEncoded: false))")
            }
        }.value
    }
}
