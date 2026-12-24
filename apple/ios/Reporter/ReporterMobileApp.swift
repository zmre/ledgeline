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
        ReporterAppDelegate.perform = { ReporterRouter.perform($0, model: model, desk: ReporterRouter.desk) }
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(self.model)
                .environment(self.model.store)
                .onOpenURL { url in
                    if let request = AppRequest(link: url, scheme: ReporterShell.appLinkScheme) {
                        ReporterAppDelegate.perform(request)
                    } else {
                        self.model.openURL(url)
                    }
                }
        }
    }
}
