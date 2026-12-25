import Charts
import SwiftUI
import WidgetKit

// One display of a report, drawn for a widget. SwiftUI, Swift Charts and
// WidgetKit only, so a Mac widget can use the same views. Text is ink, marks
// carry the series colour, and a tone always has its words beside it: at night
// StandBy tints everything red, and a tinted home screen drops the hues.

extension EnvironmentValues {
    /// How much a figure may show.
    @Entry var figureRoom = FigureRoom.small
}

enum FigureRoom: Int, Comparable {
    case small, medium, large, extraLarge

    static func < (a: Self, b: Self) -> Bool { a.rawValue < b.rawValue }

    /// Rows of a list of goals, streaks or ranks.
    var rows: Int {
        switch self {
        case .small: 2
        case .medium: 3
        case .large, .extraLarge: 7
        }
    }
}

/// A mark's paint: its own colour, or a step of ink where the system draws
/// widgets in one colour.
struct MarkPaint {
    let scheme: ColorScheme
    let mode: WidgetRenderingMode

    func color(_ pair: PairedColor, step: Int = 0) -> Color {
        guard self.mode == .fullColor else { return .primary.opacity([1, 0.6, 0.35, 0.2][min(step, 3)]) }
        return Color(hex: self.scheme == .dark ? pair.dark : pair.light)
    }

    /// `none` is the series' own colour.
    func color(_ tone: Tone, else pair: PairedColor) -> Color {
        guard self.mode == .fullColor else { return .primary }
        return switch tone {
        case .good: .green
        case .warn: .orange
        case .bad: .red
        case .info: .blue
        case .none: self.color(pair)
        }
    }

    static let ink = PairedColor(light: "#422ad5", dark: "#615dff")
}

extension Color {
    /// `#rrggbb`; clear ink for anything else.
    init(hex: String) {
        guard hex.count == 7, let value = UInt32(hex.dropFirst(), radix: 16) else {
            self = .secondary
            return
        }
        self.init(
            .sRGB, red: Double(value >> 16 & 0xFF) / 255, green: Double(value >> 8 & 0xFF) / 255,
            blue: Double(value & 0xFF) / 255
        )
    }
}

struct FigureView: View {
    let figure: Figure
    /// Shown when the figure has no title of its own.
    var fallbackTitle = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let title = self.heading {
                Text(title).font(.caption.weight(.semibold)).lineLimit(1).foregroundStyle(.secondary)
            }
            self.content
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(self.figure.words.alt)
    }

    /// A tile's label is its heading already.
    private var heading: String? {
        switch self.figure {
        case .value, .change, .average, .unknown: return nil
        default:
            let title = self.figure.words.title.isEmpty ? self.fallbackTitle : self.figure.words.title
            return title.isEmpty ? nil : title
        }
    }

    @ViewBuilder private var content: some View {
        switch self.figure {
        case let .value(f): ValueFigure(figure: f)
        case let .change(f): ChangeFigure(figure: f)
        case let .average(f): AverageFigure(figure: f)
        case let .top(f): TopFigure(figure: f)
        case let .bar(f): PlotFigure(figure: f, bars: true)
        case let .line(f): PlotFigure(figure: f, bars: false)
        case let .goal(f): GoalFigure(figure: f)
        case let .streak(f): StreakFigure(figure: f)
        case let .calendar(f): CalendarFigure(figure: f)
        case .unknown: WidgetNotice(text: "Update Reporter to see this.")
        }
    }
}

/// Words where a figure would be.
struct WidgetNotice: View {
    let text: String

    var body: some View {
        Text(self.text)
            .font(.caption).foregroundStyle(.secondary).minimumScaleFactor(0.8)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }
}

// MARK: Tiles

/// The label, the number, and whatever goes under them.
private struct Tile<Under: View>: View {
    let label: String
    let value: String
    let period: String?
    let spark: [Double]
    let color: PairedColor
    @ViewBuilder let under: Under
    @Environment(\.figureRoom) private var room

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(self.label).font(.caption.weight(.semibold)).foregroundStyle(.secondary).lineLimit(2)
            Text(self.value)
                .font(.system(self.room == .small ? .title : .largeTitle, design: .rounded, weight: .semibold))
                .lineLimit(1).minimumScaleFactor(0.45)
                .invalidatableContent()
            if let period { Text(period).font(.caption2).foregroundStyle(.secondary).lineLimit(1) }
            Spacer(minLength: 0)
            if self.spark.count > 2 {
                Sparkline(values: self.spark, color: self.color)
                    .frame(maxHeight: self.room == .small ? 28 : .infinity)
            }
            self.under
        }
    }
}

private struct Sparkline: View {
    let values: [Double]
    let color: PairedColor
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        let paint = MarkPaint(scheme: self.scheme, mode: self.mode)
        Chart(Array(self.values.enumerated()), id: \.offset) { at, value in
            LineMark(x: .value("Period", at), y: .value("Value", value))
                // `.secondary` alone is a step of the tint in a chart.
                .foregroundStyle(Color.secondary)
                .lineStyle(StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
            if at == self.values.count - 1 {
                PointMark(x: .value("Period", at), y: .value("Value", value))
                    .foregroundStyle(paint.color(self.color)).symbolSize(36)
            }
        }
        .chartXAxis(.hidden).chartYAxis(.hidden)
        .chartYScale(domain: .automatic(includesZero: false))
        .widgetAccentable()
    }
}

private struct ValueFigure: View {
    let figure: Figure.Value

    var body: some View {
        Tile(
            label: self.figure.label, value: self.figure.value, period: self.figure.period, spark: self.figure.spark,
            color: self.figure.color
        ) {
            if let goal = figure.goal {
                Meter(share: goal.share, tone: goal.tone, color: self.figure.color)
                Text([goal.text, goal.state].compactMap(\.self).joined(separator: " · "))
                    .font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
            }
        }
    }
}

private struct ChangeFigure: View {
    let figure: Figure.Change
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        Tile(
            label: self.figure.label, value: self.figure.value, period: self.figure.period, spark: self.figure.spark,
            color: self.figure.color
        ) {
            if let delta = figure.delta {
                HStack(spacing: 4) {
                    if let symbol { Image(systemName: symbol).foregroundStyle(self.tint).fontWeight(.bold) }
                    Text(delta).fontWeight(.semibold)
                    if let compared = figure.compared { Text(compared).foregroundStyle(.secondary) }
                }
                .font(.caption2).lineLimit(1).minimumScaleFactor(0.7)
            }
        }
    }

    private var symbol: String? {
        switch self.figure.direction {
        case .up: "arrow.up"
        case .down: "arrow.down"
        case .flat: "arrow.right"
        case .none: nil
        }
    }

    private var tint: Color {
        self.figure.tone == .none
            ? .secondary : MarkPaint(scheme: self.scheme, mode: self.mode).color(self.figure.tone, else: self.figure.color)
    }
}

private struct AverageFigure: View {
    let figure: Figure.Average
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        Tile(
            label: self.figure.label, value: self.figure.value, period: self.figure.period, spark: self.figure.spark,
            color: self.figure.color
        ) {
            if let low = figure.low, let high = figure.high {
                GeometryReader { box in
                    Capsule().fill(.quaternary)
                    Circle().fill(MarkPaint(scheme: self.scheme, mode: self.mode).color(self.figure.color))
                        .frame(width: 8, height: 8)
                        .offset(x: (box.size.width - 8) * min(max(self.figure.position, 0), 1), y: -1)
                        .widgetAccentable()
                }
                .frame(height: 6)
                HStack {
                    Text(low.text)
                    Spacer()
                    Text(high.text)
                }
                .font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
            }
        }
    }
}

/// How far along, with an optional mark on the way.
struct Meter: View {
    let share: Double
    let tone: Tone
    var color = MarkPaint.ink
    var marker: Double?
    var pace: Double?
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        GeometryReader { box in
            let width = box.size.width
            let at = { (position: Double) in width * min(max(position, 0), 1) }
            ZStack(alignment: .leading) {
                Capsule().fill(.quaternary)
                Capsule()
                    .fill(MarkPaint(scheme: self.scheme, mode: self.mode).color(self.tone, else: self.color))
                    .frame(width: self.share > 0 ? max(at(self.share), box.size.height) : 0)
                    .widgetAccentable()
                if let pace { Rectangle().fill(.secondary).frame(width: 1).offset(x: at(pace)) }
                if let marker {
                    RoundedRectangle(cornerRadius: 1).fill(.primary)
                        .frame(width: 2, height: box.size.height + 4).offset(x: min(at(marker), width - 2))
                }
            }
        }
        .frame(height: 7)
    }
}

// MARK: Lists

private struct TopFigure: View {
    let figure: Figure.Top
    @Environment(\.figureRoom) private var room

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(self.figure.rows.prefix(self.room.rows + 1).enumerated()), id: \.offset) { _, row in
                VStack(alignment: .leading, spacing: 2) {
                    HStack {
                        Text(row.label).lineLimit(1)
                        Spacer(minLength: 4)
                        Text(row.value).monospacedDigit().lineLimit(1).layoutPriority(1)
                    }
                    .font(.caption2)
                    Meter(share: row.share, tone: .none, color: row.color).frame(height: 5)
                }
            }
        }
    }
}

private struct GoalFigure: View {
    let figure: Figure.Goals
    @Environment(\.figureRoom) private var room

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(self.figure.rows.prefix(self.room.rows).enumerated()), id: \.offset) { _, row in
                VStack(alignment: .leading, spacing: 3) {
                    HStack {
                        Text(row.label).fontWeight(.medium).lineLimit(1)
                        Spacer(minLength: 4)
                        if self.room > .small { Text("\(row.actual) of \(row.goal)").monospacedDigit().lineLimit(1) }
                    }
                    .font(.caption)
                    Meter(share: row.share, tone: row.tone, marker: row.marker, pace: row.pace)
                    Text(row.words).font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
                }
            }
            if self.room > .medium, let period = figure.period {
                Text(period).font(.caption2).foregroundStyle(.secondary)
            }
        }
    }
}

private struct StreakFigure: View {
    let figure: Figure.Streaks
    @Environment(\.figureRoom) private var room
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(self.figure.rows.prefix(self.room.rows).enumerated()), id: \.offset) { _, row in
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 4) {
                        Text("\(row.count)").font(.system(.title3, design: .rounded, weight: .semibold)).monospacedDigit()
                        Text(row.unit).font(.caption2).foregroundStyle(.secondary)
                        Spacer(minLength: 4)
                        Text(row.label).font(.caption).lineLimit(1)
                    }
                    Dots(
                        states: row.dots, color: MarkPaint(scheme: self.scheme, mode: self.mode).color(row.color)
                    )
                }
            }
        }
    }
}

/// The latest periods, as many as fit, the newest at the right: filled when
/// done, a ring when missed, a dash for a rest day, a dotted ring for not yet.
struct Dots: View {
    let states: [DotState]
    let color: Color
    var side: CGFloat = 8

    var body: some View {
        GeometryReader { box in
            let fits = max(Int((box.size.width + 4) / (self.side + 4)), 1)
            HStack(spacing: 4) {
                ForEach(Array(self.states.suffix(fits).enumerated()), id: \.offset) { _, state in
                    self.dot(state).frame(width: self.side, height: self.side)
                }
            }
            .widgetAccentable()
        }
        .frame(height: self.side)
        .accessibilityHidden(true)
    }

    @ViewBuilder private func dot(_ state: DotState) -> some View {
        switch state {
        case .done: Circle().fill(self.color)
        case .missed: Circle().strokeBorder(.secondary, lineWidth: 1)
        case .rest: Capsule().fill(.tertiary).frame(height: 2)
        case .notYet: Circle().strokeBorder(self.color, style: StrokeStyle(lineWidth: 1, dash: [2, 2]))
        }
    }
}

// MARK: Charts

private struct PlotFigure: View {
    let figure: Figure.Plot
    let bars: Bool
    @Environment(\.figureRoom) private var room
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            self.chart
            if self.figure.series.count > 1 { self.legend }
        }
    }

    /// The newest periods that can be told apart at this size.
    private var first: Int {
        let most = switch self.room {
        case .small: 12
        case .medium, .large: 31
        case .extraLarge: 62
        }
        return self.bars ? max(self.figure.points.count - most, 0) : 0
    }

    private var paint: MarkPaint {
        MarkPaint(scheme: self.scheme, mode: self.mode)
    }

    private var chart: some View {
        let points = self.figure.points
        let ticks = self.figure.ticks
        let sideways = self.figure.horizontal == true
        return Chart {
            ForEach(Array(self.figure.series.enumerated()), id: \.offset) { at, series in
                ForEach(self.first ..< points.count, id: \.self) { i in
                    if i < series.values.count, let value = series.values[i] {
                        self.mark(at: i, value: value, series: series, step: at, sideways: sideways)
                    }
                }
            }
            if let goal = figure.goalLine {
                if sideways {
                    RuleMark(x: .value("Goal", goal.value)).lineStyle(StrokeStyle(lineWidth: 1, dash: [4, 3]))
                        .foregroundStyle(Color.secondary)
                } else {
                    RuleMark(y: .value("Goal", goal.value)).lineStyle(StrokeStyle(lineWidth: 1, dash: [4, 3]))
                        .foregroundStyle(Color.secondary)
                }
            }
        }
        .modifier(PlotAxes(points: points, ticks: ticks, first: self.first, sideways: sideways, bars: self.bars, room: self.room))
        .widgetAccentable()
    }

    @ChartContentBuilder
    private func mark(at i: Int, value: Double, series: Figure.Plot.Series, step: Int, sideways: Bool) -> some ChartContent {
        let key = self.figure.points[i].key
        let color = self.paint.color(series.color, step: step)
        let stacking: MarkStackingMethod = self.figure.stacked == true ? .standard : .unstacked
        if self.bars {
            let bar = sideways
                ? BarMark(x: .value("Value", value), y: .value("Period", key), stacking: stacking)
                : BarMark(x: .value("Period", key), y: .value("Value", value), stacking: stacking)
            bar.foregroundStyle(color).cornerRadius(self.figure.stacked == true ? 0 : 2)
                .position(
                    by: .value("Series", self.figure.stacked == true ? "" : series.name), axis: sideways ? .vertical : .horizontal
                )
        } else {
            if self.figure.area == true {
                AreaMark(
                    x: .value("Period", i), y: .value("Value", value), series: .value("Series", series.name),
                    stacking: stacking
                )
                .foregroundStyle(color.opacity(0.12))
            }
            LineMark(x: .value("Period", i), y: .value("Value", value), series: .value("Series", series.name))
                .foregroundStyle(color)
                .lineStyle(StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
        }
    }

    private var legend: some View {
        let most = switch self.room {
        case .small: 2
        case .medium: 4
        case .large, .extraLarge: 6
        }
        return HStack(spacing: 8) {
            ForEach(Array(self.figure.series.prefix(most).enumerated()), id: \.offset) { at, series in
                HStack(spacing: 4) {
                    Circle().fill(self.paint.color(series.color, step: at)).frame(width: 7, height: 7).widgetAccentable()
                    Text(series.label).lineLimit(1)
                }
            }
            if self.figure.series.count > most { Text("+\(self.figure.series.count - most)") }
        }
        .font(.caption2).foregroundStyle(.secondary)
    }
}

/// The renderer's own ticks and labels, thinned to the room there is.
private struct PlotAxes: ViewModifier {
    let points: [Figure.Plot.Point]
    let ticks: [Figure.Plot.Tick]
    let first: Int
    let sideways: Bool
    let bars: Bool
    let room: FigureRoom

    func body(content: Content) -> some View {
        if self.sideways {
            content.chartXAxis { self.values }.chartYAxis { self.periods }.chartXScale(domain: self.reach)
                .chartYScale(domain: self.shownKeys)
        } else {
            content.chartYAxis { self.values }.chartYScale(domain: self.reach).modifier(PeriodAxis(axes: self))
        }
    }

    /// First tick to last, as the report draws it: left alone, Swift Charts
    /// starts at zero and squeezes a weight into the top of the chart.
    private var reach: ClosedRange<Double> {
        let values = self.ticks.map(\.value)
        guard let low = values.min(), let high = values.max(), low < high else { return 0 ... max(values.max() ?? 1, 1) }
        return low ... high
    }

    /// A line's periods are places along the axis: a label only as wide as its
    /// own day of a half year would wrap down the chart. Bars name theirs.
    private struct PeriodAxis: ViewModifier {
        let axes: PlotAxes

        func body(content: Content) -> some View {
            if self.axes.bars {
                content.chartXAxis { self.axes.periods }.chartXScale(domain: self.axes.shownKeys)
            } else {
                content.chartXAxis { self.axes.places }
                    .chartXScale(domain: 0 ... max(self.axes.points.count - 1, 1))
            }
        }
    }

    private var places: some AxisContent {
        let named = self.named
        return AxisMarks(values: named.map(\.offset)) { mark in
            if mark.index < named.count {
                let place = named[mark.index].offset
                // The first and last labels stay inside the chart.
                let anchor: UnitPoint = place == self.points.count - 1 ? .topTrailing : (place == 0 ? .topLeading : .top)
                AxisValueLabel(anchor: anchor, collisionResolution: .greedy(priority: Double(place))) {
                    Text(named[mark.index].point.tick).font(.system(size: 9)).lineLimit(1).fixedSize()
                }
            }
        }
    }

    private var values: some AxisContent {
        let every = self.room == .small ? max(self.ticks.count - 1, 1) : (self.room == .medium ? 2 : 1)
        let shown = self.ticks.enumerated().filter { $0.offset.isMultiple(of: every) }.map(\.element)
        return AxisMarks(position: self.sideways ? .bottom : .leading, values: shown.map(\.value)) { mark in
            AxisGridLine().foregroundStyle(Color.secondary.opacity(0.25))
            if mark.index < shown.count {
                AxisValueLabel { Text(shown[mark.index].text).font(.system(size: 9)).monospacedDigit() }
            }
        }
    }

    /// The periods with a label, counted back from the newest, so the current
    /// one is always named.
    private var named: [(offset: Int, point: Figure.Plot.Point)] {
        let most = switch self.room {
        case .small: 2
        case .medium, .large: 6
        case .extraLarge: 10
        }
        let count = self.points.count - self.first
        let every = max(Int((Double(count) / Double(most)).rounded(.up)), 1)
        return self.points.enumerated().dropFirst(self.first)
            .filter { (self.points.count - 1 - $0.offset).isMultiple(of: every) }.map { ($0.offset, $0.element) }
    }

    /// The bars drawn, in order. Spelled out, or Swift Charts puts the labels
    /// under the first bars instead of their own.
    private var shownKeys: [String] {
        self.points.dropFirst(self.first).map(\.key)
    }

    private var periods: some AxisContent {
        let named = self.named
        // Beside a sideways bar, Swift Charts hangs a label from the top of the
        // bar's band: thick bands (few bars) need it lower than thin ones.
        let beside = UnitPoint(x: 1, y: self.shownKeys.count > 5 ? 0.25 : 0)
        return AxisMarks(
            preset: self.sideways ? .aligned : .automatic, position: self.sideways ? .leading : .bottom,
            values: named.map(\.point.key)
        ) { mark in
            if let key = mark.as(String.self), let place = named.first(where: { $0.point.key == key }) {
                AxisValueLabel(anchor: self.sideways ? beside : nil) { Text(place.point.tick).font(.system(size: 9)).lineLimit(1) }
            }
        }
    }
}

private struct CalendarFigure: View {
    let figure: Figure.Days
    @Environment(\.colorScheme) private var scheme
    @Environment(\.widgetRenderingMode) private var mode

    var body: some View {
        let levels = Dictionary(self.figure.days.map { ($0.day, $0.level) }, uniquingKeysWith: { _, last in last })
        let color = MarkPaint(scheme: self.scheme, mode: self.mode).color(self.figure.color)
        Canvas { context, size in
            guard let last = figure.days.last.flatMap({ WidgetDay.date($0.day, calendar: Self.calendar) }) else { return }
            let gap: CGFloat = 2.5
            let side = (size.height - gap * 6) / 7
            let columns = Int((size.width + gap) / (side + gap))
            let sunday = self.figure.weekStart == "sunday"
            let weekday = Self.calendar.component(.weekday, from: last) // 1 is Sunday
            let row = sunday ? weekday - 1 : (weekday + 5) % 7
            let left = size.width - CGFloat(columns) * (side + gap) + gap
            for back in 0 ..< max(columns * 7 - (6 - row), 0) {
                guard let day = Self.calendar.date(byAdding: .day, value: -back, to: last) else { continue }
                let at = (columns - 1) * 7 + row - back
                guard at >= 0, let level = levels[WidgetDay.iso(day, calendar: Self.calendar)] else { continue }
                let box = CGRect(
                    x: left + CGFloat(at / 7) * (side + gap), y: CGFloat(at % 7) * (side + gap), width: side, height: side
                )
                let shape = Path(roundedRect: box, cornerRadius: min(side / 4, 3))
                if level <= 0 {
                    context.fill(shape, with: .style(.quaternary))
                } else {
                    context.fill(shape, with: .color(color.opacity([0.3, 0.5, 0.75, 1][min(level, 4) - 1])))
                }
            }
        }
        .widgetAccentable()
    }

    /// Days are days, wherever the phone is: no hour is ever skipped in UTC.
    private static let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        return calendar
    }()
}
