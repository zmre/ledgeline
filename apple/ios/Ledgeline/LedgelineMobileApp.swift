import SwiftUI

/// Ledgeline for iOS and iPadOS (plans/42-mobile-app.md). Named so as not to
/// clash with the Rust core's `LedgelineApp`. The shell is apple/ios/Shared;
/// `LedgelineShell.config` makes it Ledgeline.
@main
struct LedgelineMobileApp: App {
    @State private var model = AppModel(config: LedgelineShell.config)

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(self.model)
                .environment(self.model.store)
                // A journal from Files, or `ledgeline-app://open?books=<id>`.
                .onOpenURL { self.model.openURL($0) }
        }
    }
}
