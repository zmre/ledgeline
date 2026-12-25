import AppIntents
import SwiftUI
import WidgetKit

// A block of a dashboard, and a whole dashboard.

/// A block of a report, as the picker lists it.
struct BlockEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Graph"
    static let defaultQuery = BlockQuery()

    let id: String
    let title: String
    let detail: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(self.title)", subtitle: "\(self.detail)")
    }
}

struct BlockQuery: EntityStringQuery {
    /// One that was edited since is found by its name; it keeps the id the
    /// widget knows it by.
    func entities(for identifiers: [String]) async throws -> [BlockEntity] {
        guard let store = WidgetStore() else { return [] }
        return identifiers.compactMap { id in
            guard let address = BlockAddress(id: id), let index = store.index(address.books) else { return nil }
            let report = index.reports.first { $0.path == address.report }?.title ?? address.report
            return BlockEntity(id: id, title: index.block(address)?.title ?? address.title, detail: report)
        }
    }

    func entities(matching string: String) async throws -> IntentItemCollection<BlockEntity> {
        Self.sections { $0.localizedCaseInsensitiveContains(string) }
    }

    func suggestedEntities() async throws -> IntentItemCollection<BlockEntity> {
        Self.sections { _ in true }
    }

    func defaultResult() async -> BlockEntity? {
        Self.sections { _ in true }.sections.first?.items.first.map(\.value)
    }

    /// A section per report. Blocks a widget can't draw are left out: iOS has
    /// no way to show a choice that can't be made.
    private static func sections(_ wanted: (String) -> Bool) -> IntentItemCollection<BlockEntity> {
        guard let store = WidgetStore() else { return IntentItemCollection(sections: []) }
        let books = store.books
        let sections = books.flatMap { entry in
            (store.index(entry.id)?.reports ?? []).compactMap { report -> IntentItemSection<BlockEntity>? in
                let items = report.blocks.filter { $0.file != nil && (wanted($0.title) || wanted(report.title)) }.map {
                    BlockEntity(
                        id: BlockAddress(books: entry.id, report: report.path, block: $0.id, title: $0.title).id,
                        title: $0.title, detail: report.title
                    )
                }
                guard !items.isEmpty else { return nil }
                let name = books.count > 1 ? "\(report.title), \(entry.name)" : report.title
                return IntentItemSection("\(name)", items: items.map { IntentItem($0, title: "\($0.title)") })
            }
        }
        return IntentItemCollection(sections: sections)
    }
}

struct ChooseBlock: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Graph"
    static let description = IntentDescription("Choose a graph from one of your dashboards.")

    @Parameter(title: "Graph") var block: BlockEntity?
}

struct BlockEntry: TimelineEntry {
    enum Shown {
        case figures([Figure], title: String)
        case notice(String)
    }

    let date: Date
    let shown: Shown
    var asOf: String?
    var link: URL?

    static func read(_ id: String?, at date: Date) -> BlockEntry {
        guard let store = WidgetStore(), !store.books.isEmpty else {
            return BlockEntry(date: date, shown: .notice(WidgetWords.noBooks))
        }
        guard let address = id.flatMap(BlockAddress.init(id:)) else {
            return BlockEntry(date: date, shown: .notice("Touch and hold to choose a graph."))
        }
        let link = AppRequest.report(path: address.report).widgetLink(address.books)
        guard let index = store.index(address.books) else {
            return BlockEntry(date: date, shown: .notice(WidgetWords.noBooks))
        }
        guard let block = index.block(address) else {
            return BlockEntry(
                date: date, shown: .notice("“\(address.title)” changed. Touch and hold to choose it again."), link: link
            )
        }
        guard let file = store.block(block, of: address.books),
              let day = WidgetDay.pick(file.days, on: WidgetDay.iso(date), day: \.day)
        else {
            return BlockEntry(date: date, shown: .notice(block.unavailable ?? "Open Reporter to update this."), link: link)
        }
        let shown: Shown = day.shown.figures.isEmpty
            ? .notice(day.shown.problem ?? "There is nothing to show.") : .figures(day.shown.figures, title: file.title)
        return BlockEntry(date: date, shown: shown, asOf: day.asOf, link: link)
    }
}

enum WidgetWords {
    static let noBooks = "Open Reporter, touch and hold your books, and turn on Allow in Widgets."
}

struct BlockProvider: AppIntentTimelineProvider {
    func placeholder(in _: Context) -> BlockEntry {
        BlockEntry(date: .now, shown: .figures([.placeholder], title: "Steps"))
    }

    func snapshot(for choice: ChooseBlock, in context: Context) async -> BlockEntry {
        // The gallery: something of theirs, else the example.
        let entry = BlockEntry.read(choice.block?.id, at: .now)
        if context.isPreview, case .notice = entry.shown { return self.placeholder(in: context) }
        return entry
    }

    func timeline(for choice: ChooseBlock, in _: Context) async -> Timeline<BlockEntry> {
        WidgetDays.timeline { BlockEntry.read(choice.block?.id, at: $0) }
    }
}

struct BlockWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "com.zmre.ledgeline.reporter.block", intent: ChooseBlock.self, provider: BlockProvider()) {
            BlockWidgetView(entry: $0)
        }
        .configurationDisplayName("Graph")
        .description("One graph or number from a dashboard.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

private struct BlockWidgetView: View {
    let entry: BlockEntry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        WidgetFrame(link: self.entry.link) {
            VStack(alignment: .leading, spacing: 4) {
                switch self.entry.shown {
                case let .notice(text): WidgetNotice(text: text)
                case let .figures(figures, title):
                    // A block can draw several things; a big widget has room for two.
                    ForEach(Array(figures.prefix(self.family == .systemLarge ? 2 : 1).enumerated()), id: \.offset) { _, figure in
                        FigureView(figure: figure, fallbackTitle: title)
                    }
                }
                AsOf(day: self.entry.asOf, now: self.entry.date)
            }
            .environment(\.figureRoom, FigureRoom(self.family))
        }
    }
}

extension Figure {
    /// What the gallery shows before there are any books.
    static let placeholder = Figure.value(Value(
        title: "Steps", alt: "Steps: 8,421", label: "Steps", value: "8,421", period: "Today",
        goal: .init(text: "84% of 10,000 goal", share: 0.84, state: nil, tone: .none),
        spark: [6100, 7400, 9100, 5200, 8800, 10200, 8421], color: MarkPaint.ink
    ))
}

// MARK: A whole dashboard

struct ChooseDashboard: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Dashboard"
    static let description = IntentDescription("Choose a dashboard.")

    @Parameter(title: "Dashboard") var report: ReportEntity?
}

struct DashboardEntry: TimelineEntry {
    let date: Date
    var title = ""
    var figures: [(figure: Figure, title: String)] = []
    var notice: String?
    var asOf: String?
    var link: URL?

    static func read(_ id: String?, at date: Date) -> DashboardEntry {
        guard let store = WidgetStore(), !store.books.isEmpty else { return DashboardEntry(date: date, notice: WidgetWords.noBooks) }
        guard let address = id.flatMap(NameAddress.init(id:)) else {
            return DashboardEntry(date: date, notice: "Touch and hold to choose a dashboard.")
        }
        guard let report = store.index(address.books)?.reports.first(where: { $0.path == address.name }) else {
            return DashboardEntry(date: date, notice: "This dashboard is gone. Touch and hold to choose another.")
        }
        var entry = DashboardEntry(date: date, title: report.title)
        entry.link = AppRequest.report(path: report.path).widgetLink(address.books)
        for block in report.blocks where entry.figures.count < 6 {
            guard let file = store.block(block, of: address.books),
                  let day = WidgetDay.pick(file.days, on: WidgetDay.iso(date), day: \.day)
            else { continue }
            entry.asOf = entry.asOf ?? day.asOf
            entry.figures += day.shown.figures.prefix(1).map { ($0, file.title) }
        }
        if entry.figures.isEmpty { entry.notice = "Nothing on this dashboard can be shown in a widget." }
        return entry
    }
}

struct DashboardProvider: AppIntentTimelineProvider {
    func placeholder(in _: Context) -> DashboardEntry {
        DashboardEntry(date: .now, title: "Fitness", figures: Array(repeating: (.placeholder, "Steps"), count: 4))
    }

    func snapshot(for choice: ChooseDashboard, in context: Context) async -> DashboardEntry {
        let entry = DashboardEntry.read(choice.report?.id, at: .now)
        return context.isPreview && entry.notice != nil ? self.placeholder(in: context) : entry
    }

    func timeline(for choice: ChooseDashboard, in _: Context) async -> Timeline<DashboardEntry> {
        WidgetDays.timeline { DashboardEntry.read(choice.report?.id, at: $0) }
    }
}

struct DashboardWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(
            kind: "com.zmre.ledgeline.reporter.dashboard", intent: ChooseDashboard.self, provider: DashboardProvider()
        ) {
            DashboardWidgetView(entry: $0)
        }
        .configurationDisplayName("Dashboard")
        .description("The first graphs of a dashboard.")
        .supportedFamilies([.systemLarge, .systemExtraLarge])
    }
}

private struct DashboardWidgetView: View {
    let entry: DashboardEntry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        WidgetFrame(link: self.entry.link) {
            if let notice = entry.notice {
                WidgetNotice(text: notice)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text(self.entry.title).font(.headline).lineLimit(1)
                        Spacer()
                        AsOf(day: self.entry.asOf, now: self.entry.date)
                    }
                    self.grid
                }
                .environment(\.figureRoom, .small)
            }
        }
    }

    private var grid: some View {
        // Four make a square, not a row of three and one over.
        let columns = self.family == .systemExtraLarge && self.entry.figures.count != 4 ? 3 : 2
        let shown = Array(self.entry.figures.prefix(columns * 2))
        return Grid(horizontalSpacing: 14, verticalSpacing: 12) {
            ForEach(Array(stride(from: 0, to: shown.count, by: columns)), id: \.self) { start in
                GridRow {
                    ForEach(start ..< min(start + columns, shown.count), id: \.self) { i in
                        FigureView(figure: shown[i].figure, fallbackTitle: shown[i].title)
                    }
                }
            }
        }
    }
}
