import Foundation

// The invoicer's half of the native bridge contract (plans/51-invoicer-ios.md,
// "The native bridge contract"): the section ids its SPA reports in
// `page.sections` and accepts in `window.ledgelineNative.navigate(id)`. The
// rest of the contract (message handler, message types, the API methods) is
// shared with Ledgeline's app. Every id is spelled out as a literal: a vitest
// on the SPA side (invoicer/web/src/lib/native/contract.test.ts) reads this
// file and checks each one the SPA can publish, so a rename on either side
// fails a test instead of silently emptying the menu.
// swiftformat:disable redundantRawValues

/// `sections[].id` the invoicer's page may report, in menu order. `to-bill`
/// and `time` come only once time tracking is set up (as the sidebar shows them).
enum InvoicerSectionID: String, CaseIterable {
    case home = "home"
    case invoices = "invoices"
    case toBill = "to-bill"
    case time = "time"
    case customers = "customers"
    case catalog = "catalog"
    case snippets = "snippets"
    case templates = "templates"
    case timeAccounts = "time-accounts"
    case settings = "settings"

    /// The menu's icon for a section.
    var symbol: String {
        switch self {
        case .home: "house"
        case .invoices: "doc.text"
        case .toBill: "clock.badge.checkmark"
        case .time: "timer"
        case .customers: "person.2"
        case .catalog: "shippingbox"
        case .snippets: "text.quote"
        case .templates: "doc.richtext"
        case .timeAccounts: "list.bullet.indent"
        case .settings: "gearshape"
        }
    }
}

// swiftformat:enable redundantRawValues
