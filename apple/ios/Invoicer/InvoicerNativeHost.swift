import QuickLook
import UIKit
import UniformTypeIdentifiers

/// What the invoicer's API asks of the phone (plans/51-invoicer-ios.md, V9):
/// the desktop's `Native` (invoicer/crates/ledgeline-invoicer/src/app/native.rs)
/// as the UniFFI `InvoicerHost` callback interface. Rust calls it from its
/// own runtime threads, never the main thread; everything that touches UIKit
/// hops to the main actor.
final class InvoicerNativeHost: InvoicerHost, @unchecked Sendable {
    /// The saved entry these books are (V10's `ledgeline-app://open?books=`).
    private let booksID: UUID
    /// Set once by `attach`, right after the engine opens; weak because the
    /// engine's Rust object holds this host.
    private weak var engine: InvoicerEngine?
    private var booksRoot: URL?
    /// Whether Ledgeline's app is installed, as of the last check (on the
    /// main thread; `capabilities()` is called off it).
    private let ledgelineInstalled = LockedFlag()
    /// Outside-the-books files picked for a contract: their security scope is
    /// kept for the session so the path stays readable (V9).
    private var scoped: [URL] = []

    init(booksID: UUID) {
        self.booksID = booksID
        let flag = self.ledgelineInstalled
        Task { @MainActor in
            let probe = URL(string: "\(InvoicerShell.ledgelineLinkScheme)://open")!
            flag.set(UIApplication.shared.canOpenURL(probe))
        }
    }

    deinit {
        for url in self.scoped {
            url.stopAccessingSecurityScopedResource()
        }
    }

    func attach(engine: InvoicerEngine, booksRoot: URL) {
        self.engine = engine
        self.booksRoot = booksRoot.standardizedFileURL
    }

    // MARK: InvoicerHost

    func capabilities() -> HostCapabilities {
        HostCapabilities(
            pdf: true, share: true, copyFile: true, openUrl: true, openFile: true, pickFile: true,
            openLedgeline: self.ledgelineInstalled.get()
        )
    }

    func printPdf(request: PrintRequest) async throws -> PrintResult {
        guard let engine else { throw HostError.Failed(message: "the books are closing") }
        do {
            return try await PdfPrinter.print(request, engine: engine)
        } catch let error as HostError {
            throw error
        } catch {
            throw HostError.Failed(message: error.localizedDescription)
        }
    }

    func share(path: String, anchor: ShareAnchor?) async throws {
        try await MainActor.run {
            guard let top = Presenter.topViewController(), let view = top.view else {
                throw HostError.Failed(message: "nothing to share from")
            }
            let sheet = UIActivityViewController(activityItems: [URL(filePath: path)], applicationActivities: nil)
            if let popover = sheet.popoverPresentationController {
                popover.sourceView = view
                // The anchor is in the page's CSS pixels; the page starts
                // under the bar (its safe-area top).
                popover.sourceRect = anchor.map {
                    CGRect(x: $0.x, y: $0.y + view.safeAreaInsets.top, width: $0.width, height: $0.height)
                } ?? CGRect(x: view.bounds.maxX - 40, y: max(view.safeAreaInsets.top - 8, 0), width: 1, height: 1)
            }
            top.present(sheet, animated: true)
        }
    }

    func copyFile(path: String) async throws {
        let url = URL(filePath: path)
        guard let provider = NSItemProvider(contentsOf: url) else {
            throw HostError.Failed(message: "could not read \(url.lastPathComponent)")
        }
        await MainActor.run { UIPasteboard.general.itemProviders = [provider] }
    }

    func openUrl(url: String) throws {
        guard let target = URL(string: url) else { throw HostError.Failed(message: "not a URL: \(url)") }
        Task { @MainActor in await UIApplication.shared.open(target) }
    }

    func openFile(path: String) throws {
        let url = URL(filePath: path)
        Task { @MainActor in QuickLookPresenter.show(url) }
    }

    func pickFile(start: String, title _: String) async throws -> String? {
        let picked: URL? = await withCheckedContinuation { done in
            Task { @MainActor in
                FilePicker.pick(start: URL(filePath: start, directoryHint: .isDirectory)) { done.resume(returning: $0) }
            }
        }
        guard let picked else { return nil }
        // Inside the books folder the folder's own access covers it; outside,
        // keep the file's scope for the session.
        let inside = self.booksRoot.map { picked.standardizedFileURL.path().hasPrefix($0.path()) } ?? false
        if !inside, picked.startAccessingSecurityScopedResource() {
            self.scoped.append(picked)
        }
        return picked.path(percentEncoded: false)
    }

    func openInLedgeline(journal _: String) async throws {
        let url = AppLink.url(scheme: InvoicerShell.ledgelineLinkScheme, booksID: self.booksID)
        let opened = await UIApplication.shared.open(url)
        if !opened { throw HostError.Failed(message: "Ledgeline isn't installed on this device.") }
    }
}

/// A Bool shared across threads.
final class LockedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false

    func get() -> Bool {
        self.lock.withLock { self.value }
    }

    func set(_ new: Bool) {
        self.lock.withLock { self.value = new }
    }
}

/// Quick Look for an exported PDF or a document in the books folder.
@MainActor
enum QuickLookPresenter {
    private final class Source: NSObject, QLPreviewControllerDataSource {
        let url: URL
        init(url: URL) { self.url = url }
        func numberOfPreviewItems(in _: QLPreviewController) -> Int { 1 }
        func previewController(_: QLPreviewController, previewItemAt _: Int) -> QLPreviewItem { self.url as NSURL }
    }

    /// Held while the preview is up (the data source is weak).
    private static var source: Source?

    static func show(_ url: URL) {
        guard let top = Presenter.topViewController() else { return }
        let source = Source(url: url)
        self.source = source
        let preview = QLPreviewController()
        preview.dataSource = source
        top.present(preview, animated: true)
    }
}

/// The contract picker (V9): any file, starting in the books folder.
@MainActor
enum FilePicker {
    private final class Delegate: NSObject, UIDocumentPickerDelegate {
        let done: (URL?) -> Void
        init(done: @escaping (URL?) -> Void) { self.done = done }

        func documentPicker(_: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
            self.done(urls.first)
            FilePicker.delegate = nil
        }

        func documentPickerWasCancelled(_: UIDocumentPickerViewController) {
            self.done(nil)
            FilePicker.delegate = nil
        }
    }

    private static var delegate: Delegate?

    static func pick(start: URL, done: @escaping (URL?) -> Void) {
        guard let top = Presenter.topViewController() else {
            done(nil)
            return
        }
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: false)
        picker.directoryURL = start
        picker.allowsMultipleSelection = false
        let delegate = Delegate(done: done)
        self.delegate = delegate
        picker.delegate = delegate
        top.present(picker, animated: true)
    }
}
