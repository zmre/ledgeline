import AppKit
import ServiceManagement

/// Where this copy of the Timer lives, and the two things that depend on it:
/// the Invoicer it belongs to, and whether it may touch Start at login.
@MainActor
enum Places {
    static let invoicerBundleID = "com.zmre.ledgeline.invoicer"

    /// The Invoicer this Timer is nested in (`<Invoicer>.app/Contents/Library/
    /// LoginItems/Ledgeline Timer.app`): the nearest enclosing `.app`. Nil for
    /// a development build outside any bundle.
    static var parentApp: URL? {
        var url = Bundle.main.bundleURL.deletingLastPathComponent()
        while url.path != "/" {
            if url.pathExtension == "app" { return url }
            url.deleteLastPathComponent()
        }
        return nil
    }

    /// The Invoicer to open: our parent, by path (Launch Services may not
    /// know a nested app's parent by id), else whichever one Launch Services
    /// knows (a development build).
    static var invoicerApp: URL? {
        parentApp ?? NSWorkspace.shared.urlForApplication(withBundleIdentifier: invoicerBundleID)
    }

    /// Start at login is offered only for an installed copy: its parent sits in
    /// /Applications or /Applications/Nix Apps. Reading SMAppService's status
    /// from any other copy (a development build) re-points macOS's login item
    /// record at that copy, so nothing calls it unless this is true.
    static var isInstalled: Bool {
        guard let parent = parentApp else { return false }
        let folder = parent.deletingLastPathComponent().standardizedFileURL.path
        return folder == "/Applications" || folder == "/Applications/Nix Apps"
    }

    /// Opens the Invoicer, on `books` when given (the Invoicer opens a journal
    /// handed to it). `failed` is told why it didn't open.
    static func openInvoicer(books: String?, failed: @escaping @MainActor (String) -> Void) {
        guard let app = invoicerApp else {
            Log.app.error("Open Invoicer: no Ledgeline Invoicer found")
            failed("Ledgeline Invoicer wasn't found on this Mac")
            return
        }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        let report: @Sendable (NSRunningApplication?, (any Error)?) -> Void = { _, error in
            if let error {
                let reason = error.localizedDescription
                Log.app.error("Open Invoicer failed: \(reason, privacy: .public)")
                Task { @MainActor in failed("Couldn't open Ledgeline Invoicer: \(reason)") }
            }
        }
        if let books, FileManager.default.fileExists(atPath: books) {
            NSWorkspace.shared.open([URL(fileURLWithPath: books)], withApplicationAt: app, configuration: configuration, completionHandler: report)
        } else {
            NSWorkspace.shared.openApplication(at: app, configuration: configuration, completionHandler: report)
        }
    }
}

/// Start at login: macOS's own login item record is the truth, read each time
/// it is shown, so switching it off in System Settings never drifts from us.
@MainActor
enum LoginItem {
    enum State: Equatable {
        /// Not an installed copy: never asked (see `Places.isInstalled`).
        case unavailable
        case off
        case on
        case needsApproval
    }

    static var state: State {
        guard Places.isInstalled else { return .unavailable }
        return switch SMAppService.mainApp.status {
        case .enabled: .on
        case .requiresApproval: .needsApproval
        // `.notFound` is what an app that never registered reads.
        case .notRegistered, .notFound: .off
        @unknown default: .off
        }
    }

    static func set(_ on: Bool) throws {
        guard Places.isInstalled else { return }
        let service = SMAppService.mainApp
        if on {
            try service.register()
        } else {
            try service.unregister()
        }
        Log.app.info("start at login \(on ? "registered" : "unregistered", privacy: .public); now \(String(describing: service.status), privacy: .public)")
    }

    static func openSystemSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }

    /// The line beside the checkbox.
    static var explanation: String {
        switch state {
        case .unavailable:
            "Available when Ledgeline Invoicer is in Applications."
        case .off, .on:
            ""
        case .needsApproval:
            "Waiting for your approval in System Settings → General → Login Items."
        }
    }
}
