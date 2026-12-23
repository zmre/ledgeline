import Foundation

// Reporter's half of the native bridge contract: the section ids its SPA
// reports in `page.sections` and accepts in
// `window.ledgelineNative.navigate(id)`. The rest of the contract is shared
// with the other apps. Every id is spelled out as a literal: a vitest on the
// SPA side (reporter/web/src/lib/native/contract.test.ts) reads this file and
// checks each one the SPA can publish, so a rename on either side fails a
// test instead of silently emptying the menu.
// swiftformat:disable redundantRawValues

/// `sections[].id` Reporter's page may report, in menu order.
enum ReporterSectionID: String, CaseIterable {
    case reports = "reports"
    case metrics = "metrics"
    case settings = "settings"

    /// The menu's icon for a section.
    var symbol: String {
        switch self {
        case .reports: "chart.bar.doc.horizontal"
        case .metrics: "gauge.with.dots.needle.67percent"
        case .settings: "gearshape"
        }
    }
}

// swiftformat:enable redundantRawValues
