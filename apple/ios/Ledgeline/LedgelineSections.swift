// Ledgeline's section ids in the native bridge contract (plans/42-mobile-app.md):
// the `sections[].id` values the SPA reports, spelled out as string literals
// so web/src/lib/native/contract.test.ts can read them. The shared shell takes
// the icons through `ShellConfig.sectionSymbol` (`LedgelineShell.config`).
// swiftformat:disable redundantRawValues

/// `sections[].id` the page may report. Imports is hidden in native mode.
enum NativeSectionID: String, CaseIterable {
    case journal = "journal"
    case holdings = "holdings"
    case budget = "budget"
    case projections = "projections"
    case reports = "reports"
    case assistant = "assistant"
    case settings = "settings"

    /// The menu's icon for a section.
    var symbol: String {
        switch self {
        case .journal: "list.bullet.rectangle"
        case .holdings: "chart.pie"
        case .budget: "dollarsign.gauge.chart.leftthird.topthird.rightthird"
        case .projections: "chart.line.uptrend.xyaxis"
        case .reports: "tablecells"
        case .assistant: "sparkles"
        case .settings: "gearshape"
        }
    }
}

// swiftformat:enable redundantRawValues

extension NativeSectionID: NativeSections {}
