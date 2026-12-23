import UIKit

/// What Reporter's API asks of the phone: the UniFFI `ReporterHost` callback
/// interface (reporter/crates/reporter-ffi/src/host.rs). Rust calls it from
/// its own runtime threads, never the main thread; everything that touches
/// UIKit hops to the main actor.
final class ReporterNativeHost: ReporterHost, @unchecked Sendable {
    /// The saved entry these books are (`ledgeline-app://open?books=`).
    private let booksID: UUID
    /// Set once by `attach`, right after the engine opens; weak because the
    /// engine's Rust object holds this host.
    private weak var engine: ReporterEngine?
    /// Whether Ledgeline's app is installed and lists these books, as of the
    /// open (checked on the main thread; `capabilities()` is called off it).
    private let ledgelineInstalled = LockedFlag()

    /// `offersLedgeline`: false for the sample, which only Reporter's own
    /// list has.
    init(booksID: UUID, offersLedgeline: Bool) {
        self.booksID = booksID
        guard offersLedgeline else { return }
        let flag = self.ledgelineInstalled
        Task { @MainActor in
            let probe = URL(string: "\(ReporterShell.ledgelineLinkScheme)://open")!
            flag.set(UIApplication.shared.canOpenURL(probe))
        }
    }

    func attach(engine: ReporterEngine) {
        self.engine = engine
    }

    // MARK: ReporterHost

    func capabilities() -> ReporterCapabilities {
        ReporterCapabilities(pdf: true, share: true, openLedgeline: self.ledgelineInstalled.get())
    }

    func printPdf(request: PrintRequest) async throws -> PrintResult {
        guard let engine else { throw HostError.Failed(message: "the books are closing") }
        do {
            return try await PdfPrinter.print(request, engine: engine, scheme: ReporterShell.webScheme)
        } catch let error as HostError {
            throw error
        } catch {
            throw HostError.Failed(message: error.localizedDescription)
        }
    }

    func share(path: String) async throws {
        let shown = await MainActor.run { ShareSheet.show(URL(filePath: path)) }
        if !shown { throw HostError.Failed(message: "nothing to share from") }
    }

    func openInLedgeline(journal _: String) async throws {
        let url = AppLink.url(scheme: ReporterShell.ledgelineLinkScheme, booksID: self.booksID)
        let opened = await UIApplication.shared.open(url)
        if !opened { throw HostError.Failed(message: "Ledgeline isn't installed on this device.") }
    }
}
