import AppIntents
import SwiftUI

/// Ledgeline Reporter for iOS and iPadOS. Named so as not to clash with the
/// Rust core's `ReporterApp`. The shell is apple/ios/Shared;
/// `ReporterShell.config` makes it Reporter.
@main
struct ReporterMobileApp: App {
    @UIApplicationDelegateAdaptor(ReporterAppDelegate.self) private var delegate
    @State private var model: AppModel

    init() {
        let model = AppModel(config: ReporterShell.config)
        self._model = State(initialValue: model)
        ReporterAppDelegate.perform = { ReporterRouter.perform($0, in: $1, model: model, desk: ReporterRouter.desk) }
        // Before any scene: an intent or a widget's button can start the app
        // in the background.
        let outside = ReporterOutside.shared(for: model)
        ReporterActionHost.current = outside
        ReporterRouter.desk.onWrite = outside.booksChanged
        outside.started()
        // iOS forgets the names in the phrases when the app is updated.
        ReporterPhrases.updateAppShortcutParameters()
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(self.model)
                .environment(self.model.store)
                .onOpenURL { url in
                    if let request = AppRequest(link: url, scheme: ReporterShell.appLinkScheme) {
                        ReporterAppDelegate.perform(request, AppRequest.books(in: url))
                    } else {
                        self.model.openURL(url)
                    }
                }
        }
        .backgroundTask(.appRefresh(ReporterOutside.refreshTask)) {
            await ReporterOutside.shared(for: self.model).refreshInBackground()
        }
    }
}
