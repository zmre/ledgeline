import UIKit
import WebKit

/// PDF export on the phone: the
/// iOS half of MBR's `pdf_export::ExportSession`, which the desktop runs on
/// its tao loop.
///
/// 1. A hidden `WKWebView` (UIKit's: only it has a print formatter) loads the
///    one-time export link through the app's own scheme handler, with MBR's
///    export flag (`window.__MBR_EXPORT__`) set before any page script, and
///    `window.ipc.postMessage` (what MBR's export-ready script posts to,
///    wry's name) routed to a message handler here.
/// 2. It waits for `mbr:export-ready:{json}` (or `mbr:export-failed:…`); on
///    `readyOnLoad` the init script posts it itself on load plus fonts, as
///    MBR's `load_ready_script` does. After `timeoutMs` it prints anyway,
///    with a warning.
/// 3. `UIPrintPageRenderer` paginates the view onto the paper: the page's
///    own `@page { size }` (reported in the ready message) wins over the
///    books' `[pdf] paper`, which wins over the region's default. As on
///    macOS, the sheet has no native margins: export-ready writes the margin
///    into the page's `@page` rule.
/// 4. The PDF is written beside the target and renamed into place once it
///    starts `%PDF-` (MBR's `PendingOutput` rule: print systems' success
///    flags are not to be trusted).
@MainActor
enum PdfPrinter {
    static let ipcHandler = "mbrExport"
    static let readyPrefix = "mbr:export-ready:"
    static let failedPrefix = "mbr:export-failed:"

    /// `scheme`: the app's web scheme, which `engine` answers.
    static func print(_ request: PrintRequest, engine: any Engine, scheme: String) async throws -> PrintResult {
        let start = ContinuousClock.now
        let paper = self.paperInches(request)
        let job = ExportJob(request: request, engine: engine, scheme: scheme, paper: paper)
        defer { job.tearDown() }
        let ready = try await job.loadAndWait()
        let sheet = ready.pageSize ?? paper
        let data = job.render(sheet: sheet)
        try self.write(data, to: URL(filePath: request.outputPath))
        Log.info("pdf: \(data.count)B, \(sheet.width)×\(sheet.height)in in \(millis(since: start))ms")
        return PrintResult(bytes: UInt64(data.count), warnings: ready.warnings)
    }

    /// The sheet, inches, orientation applied.
    static func paperInches(_ request: PrintRequest) -> CGSize {
        let portrait: CGSize = if let paper = request.paper {
            CGSize(width: paper.widthIn, height: paper.heightIn)
        } else if ["US", "CA"].contains(Locale.current.region?.identifier ?? "") {
            CGSize(width: 8.5, height: 11)
        } else {
            CGSize(width: 8.2677, height: 11.6929)
        }
        return request.landscape ? CGSize(width: portrait.height, height: portrait.width) : portrait
    }

    /// MBR's export flag (`PdfOptions::export_flag_json`), as the page reads it.
    static func exportFlag(_ request: PrintRequest, paper: CGSize) -> String {
        let flag: [String: Any] = [
            "links": "strip",
            "paperWidthIn": (paper.width * 10000).rounded() / 10000,
            "paperHeightIn": (paper.height * 10000).rounded() / 10000,
            "margin": request.margin,
            "ready": request.readyOnLoad ? "load" : "page",
        ]
        let data = (try? JSONSerialization.data(withJSONObject: flag, options: [.sortedKeys])) ?? Data("{}".utf8)
        return String(decoding: data, as: UTF8.self)
    }

    /// Document-start script: the IPC shim, the flag, and on `readyOnLoad`
    /// the load-plus-fonts ready signal.
    static func initScript(_ request: PrintRequest, paper: CGSize) -> String {
        var script = """
        window.ipc = {postMessage: function (m) { window.webkit.messageHandlers.\(ipcHandler).postMessage(String(m)); }};
        window.__MBR_EXPORT__ = \(exportFlag(request, paper: paper));
        """
        if request.readyOnLoad {
            script += """

            (function () {
              var sent = false;
              function post() { if (sent) return; sent = true; window.ipc.postMessage("\(readyPrefix){\\"warnings\\":[]}"); }
              window.addEventListener('load', function () {
                var fonts = document.fonts;
                (fonts && fonts.ready ? fonts.ready : Promise.resolve()).then(post, post);
              }, {once: true});
            })();
            """
        }
        return script
    }

    /// Writes `data` beside `target`, checks it, renames it into place.
    static func write(_ data: Data, to target: URL) throws {
        guard data.starts(with: Data("%PDF-".utf8)) else {
            throw HostError.Failed(message: "the print produced no PDF")
        }
        let pending = target.deletingLastPathComponent().appending(path: ".\(target.lastPathComponent).\(UUID().uuidString).tmp")
        try data.write(to: pending)
        do {
            if FileManager.default.fileExists(atPath: target.path(percentEncoded: false)) {
                _ = try FileManager.default.replaceItemAt(target, withItemAt: pending)
            } else {
                try FileManager.default.moveItem(at: pending, to: target)
            }
        } catch {
            try? FileManager.default.removeItem(at: pending)
            throw error
        }
    }
}

/// What the page's ready message said.
struct ExportReady {
    var warnings: [String]
    /// The page's own `@page { size }`, inches.
    var pageSize: CGSize?

    /// Parses the JSON after `mbr:export-ready:` (`{"warnings": [...],
    /// "page": {"widthIn": …, "heightIn": …}}`).
    static func parse(_ json: String) -> ExportReady {
        guard let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any] else {
            return ExportReady(warnings: ["the page sent a malformed ready message"], pageSize: nil)
        }
        let warnings = (object["warnings"] as? [Any])?.compactMap { $0 as? String } ?? []
        var size: CGSize?
        if let page = object["page"] as? [String: Any],
           let width = page["widthIn"] as? Double, let height = page["heightIn"] as? Double,
           (1 ... 100).contains(width), (1 ... 100).contains(height)
        {
            size = CGSize(width: width, height: height)
        }
        return ExportReady(warnings: Array(warnings.prefix(20)), pageSize: size)
    }
}

/// One export: the hidden view and its wait.
@MainActor
private final class ExportJob: NSObject, WKScriptMessageHandler {
    let request: PrintRequest
    let webView: WKWebView
    private var waiter: CheckedContinuation<ExportReady, any Error>?
    private var outcome: Result<ExportReady, any Error>?

    init(request: PrintRequest, engine: any Engine, scheme: String, paper: CGSize) {
        self.request = request
        let configuration = WKWebViewConfiguration()
        configuration.setURLSchemeHandler(EngineTaskHandler(engine: engine), forURLScheme: scheme)
        configuration.websiteDataStore = .nonPersistent()
        let controller = WKUserContentController()
        controller.addUserScript(WKUserScript(
            source: PdfPrinter.initScript(request, paper: paper), injectionTime: .atDocumentStart, forMainFrameOnly: true
        ))
        configuration.userContentController = controller
        // Laid out at the paper's width, so the print matches the page.
        let frame = CGRect(x: 0, y: 0, width: paper.width * 72, height: paper.height * 72)
        self.webView = WKWebView(frame: frame, configuration: configuration)
        super.init()
        controller.add(WeakMessageHandler(self), name: PdfPrinter.ipcHandler)
        self.webView.overrideUserInterfaceStyle = .light
        self.webView.isUserInteractionEnabled = false
        self.webView.alpha = 0
        // In a window, or WebKit may never lay it out; invisible and behind.
        if let window = Presenter.topViewController()?.view.window {
            window.insertSubview(self.webView, at: 0)
        }
    }

    func loadAndWait() async throws -> ExportReady {
        guard let url = URL(string: self.request.url) else {
            throw HostError.Failed(message: "bad export link")
        }
        self.webView.load(URLRequest(url: url))
        let timeout = Duration.milliseconds(Int64(max(self.request.timeoutMs, 1000)))
        let timer = Task { [weak self] in
            try? await Task.sleep(for: timeout)
            self?.finish(.success(ExportReady(
                warnings: ["the page was not ready after \(timeout); exported anyway"], pageSize: nil
            )))
        }
        defer { timer.cancel() }
        return try await withCheckedThrowingContinuation { continuation in
            if let outcome = self.outcome {
                continuation.resume(with: outcome)
            } else {
                self.waiter = continuation
            }
        }
    }

    func userContentController(_: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? String else { return }
        if body.hasPrefix(PdfPrinter.readyPrefix) {
            self.finish(.success(ExportReady.parse(String(body.dropFirst(PdfPrinter.readyPrefix.count)))))
        } else if body.hasPrefix(PdfPrinter.failedPrefix) {
            let why = String(body.dropFirst(PdfPrinter.failedPrefix.count).prefix(300))
            self.finish(.failure(HostError.Failed(message: "the page could not be exported: \(why)")))
        }
    }

    private func finish(_ result: Result<ExportReady, any Error>) {
        guard self.outcome == nil else { return }
        self.outcome = result
        self.waiter?.resume(with: result)
        self.waiter = nil
    }

    /// Paginates the view onto `sheet` (inches), no native margins.
    func render(sheet: CGSize) -> Data {
        let paper = CGRect(x: 0, y: 0, width: sheet.width * 72, height: sheet.height * 72)
        let renderer = UIPrintPageRenderer()
        renderer.addPrintFormatter(self.webView.viewPrintFormatter(), startingAtPageAt: 0)
        renderer.setValue(NSValue(cgRect: paper), forKey: "paperRect")
        renderer.setValue(NSValue(cgRect: paper), forKey: "printableRect")
        let data = NSMutableData()
        UIGraphicsBeginPDFContextToData(data, paper, nil)
        renderer.prepare(forDrawingPages: NSRange(location: 0, length: renderer.numberOfPages))
        for page in 0 ..< renderer.numberOfPages {
            UIGraphicsBeginPDFPage()
            renderer.drawPage(at: page, in: UIGraphicsGetPDFContextBounds())
        }
        UIGraphicsEndPDFContext()
        return data as Data
    }

    func tearDown() {
        self.webView.stopLoading()
        self.webView.configuration.userContentController.removeAllScriptMessageHandlers()
        self.webView.removeFromSuperview()
    }
}

/// `WKUserContentController` retains its handlers; this breaks the cycle.
private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: (any WKScriptMessageHandler)?
    init(_ target: any WKScriptMessageHandler) { self.target = target }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        self.target?.userContentController(controller, didReceive: message)
    }
}

/// The shared `EngineReply` (Shared/Web/EngineSchemeHandler.swift) as a
/// UIKit `WKURLSchemeHandler`, for the export's `WKWebView`.
private final class EngineTaskHandler: NSObject, WKURLSchemeHandler {
    let engine: any Engine
    private var running: [ObjectIdentifier: Task<Void, Never>] = [:]

    init(engine: any Engine) {
        self.engine = engine
    }

    func webView(_: WKWebView, start task: any WKURLSchemeTask) {
        let id = ObjectIdentifier(task)
        let reply = EngineReply(request: task.request, engine: self.engine)
        self.running[id] = Task { @MainActor [weak self] in
            do {
                for try await part in reply {
                    guard self?.running[id] != nil else { return }
                    switch part {
                    case let .response(head): task.didReceive(head)
                    case let .data(chunk): task.didReceive(chunk)
                    @unknown default: break
                    }
                }
                guard self?.running[id] != nil else { return }
                task.didFinish()
            } catch {
                guard self?.running[id] != nil else { return }
                task.didFailWithError(error)
            }
            self?.running[id] = nil
        }
    }

    func webView(_: WKWebView, stop task: any WKURLSchemeTask) {
        self.running.removeValue(forKey: ObjectIdentifier(task))?.cancel()
    }
}
