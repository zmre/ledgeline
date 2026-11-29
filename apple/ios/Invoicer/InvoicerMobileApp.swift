import SwiftUI

/// Ledgeline Invoicer for iOS and iPadOS (plans/51-invoicer-ios.md). Named so
/// as not to clash with the Rust core's `InvoicerApp`. The shell is
/// apple/ios/Shared; `InvoicerShell.config` makes it the invoicer.
@main
struct InvoicerMobileApp: App {
    @State private var model = AppModel(config: InvoicerShell.config)

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(self.model)
                .environment(self.model.store)
                .onOpenURL { self.model.openURL($0) }
        }
    }
}
