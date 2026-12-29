import AppIntents
import SwiftUI
import WidgetKit

// One tracker, several, and the Log control.

struct ChooseTracker: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Tracker"
    static let description = IntentDescription("Choose something you track.")

    @Parameter(title: "Tracker") var tracker: TrackerEntity?
}

struct ChooseTrackers: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Trackers"
    static let description = IntentDescription("Choose what to list. With none chosen, your favourites.")

    @Parameter(title: "Trackers", size: [.systemMedium: 3, .systemLarge: 7]) var trackers: [TrackerEntity]?
}

/// One tracker on one day.
struct TrackerShown: Identifiable {
    let address: TrackerAddress
    let name: String
    var tracker: WidgetTrackers.Tracker
    let logsDirectly: Bool
    /// The numbers are an earlier day's: a check done then isn't done today.
    var isStale = false

    var isDone: Bool { self.tracker.done && !self.isStale }

    var id: String { self.address.id }

    var sheet: URL {
        AppRequest.log(.account(self.address.account, from: nil, journal: self.address.journal)).widgetLink(self.address.books)
    }

    var value: String { self.tracker.isCheck ? (self.isDone ? "Done" : "Not yet") : (self.tracker.value ?? "–") }
}

struct TrackersEntry: TimelineEntry {
    let date: Date
    var trackers: [TrackerShown] = []
    var notice: String?
    var asOf: String?
    /// Why the last tap logged nothing.
    var failure: String?

    /// The first `most` of the trackers asked for, else of the favourites.
    static func read(_ ids: [String], at date: Date, orFavourites: Bool, most: Int) -> TrackersEntry {
        guard let store = WidgetStore(), !store.books.isEmpty else { return TrackersEntry(date: date, notice: WidgetWords.noBooks) }
        var entry = TrackersEntry(date: date)
        let today = WidgetDay.iso(date)
        var asOf: [UUID: String] = [:]
        let listed = store.listed { books, trackers in
            guard let day = WidgetDay.pick(trackers.days, on: today, day: \.day) else { return [] }
            asOf[books.id] = day.asOf
            return day.shown.trackers
        }
        let shown = { (one: ListedTracker) in
            TrackerShown(
                address: one.address, name: one.name, tracker: one.tracker, logsDirectly: one.books.logsDirectly,
                isStale: asOf[one.address.books] != nil
            )
        }
        if !ids.isEmpty {
            entry.trackers = ids.compactMap { TrackerAddress(id: $0)?.find(in: listed).map(shown) }
        } else if orFavourites {
            entry.trackers = listed.enumerated()
                .sorted { ($0.element.tracker.slot, $0.offset) < ($1.element.tracker.slot, $1.offset) }.map { shown($0.element) }
        }
        entry.trackers = Array(entry.trackers.prefix(most))
        // Only what the books it shows have to say.
        let books = entry.trackers.map(\.address.books)
        entry.asOf = books.lazy.compactMap { asOf[$0] }.first
        entry.failure = books.lazy.compactMap { store.failure($0, on: today) }.first
        if entry.trackers.isEmpty {
            entry.notice = ids.isEmpty && !orFavourites
                ? "Touch and hold to choose a tracker." : "Nothing to show. Touch and hold to choose a tracker."
        }
        return entry
    }

    /// With what Health has counted since the app last wrote the books, which
    /// iOS lets it do hourly at best.
    func withHealth() async -> TrackersEntry {
        // Numbers from another day are not to be added to.
        guard self.asOf == nil, let store = WidgetStore() else { return self }
        var entry = self
        entry.trackers = await HealthToday(store: store, now: self.date).brought(to: self.trackers)
        return entry
    }

    /// How soon to look again: Health's totals move all day.
    static func timeline(_ read: (Date) -> TrackersEntry) async -> Timeline<TrackersEntry> {
        let now = await read(.now).withHealth()
        let store = WidgetStore()
        let isHealth = now.trackers.contains { store?.health($0.address.books)?.totals[$0.address.account] != nil }
        return WidgetDays.timeline(now: now, again: isHealth ? 20 * 60 : WidgetDays.again, read)
    }

    static func example(_ date: Date) -> TrackersEntry {
        let tracker = { (label: String, kind: String, value: String?, share: Double?, done: Bool) in
            TrackerShown(
                address: TrackerAddress(books: UUID(), account: label, journal: nil), name: label,
                tracker: WidgetTrackers.Tracker(
                    journal: nil, place: nil, account: label, label: label, kind: kind, unit: nil, pinned: nil, value: value, period: "today",
                    goal: share.map { .init(text: "10,000", share: $0, met: false, words: nil, tone: .none) }, done: done,
                    last: nil, streak: .init(current: 4, best: 9, unit: "days"), dots: []
                ),
                logsDirectly: false
            )
        }
        return TrackersEntry(date: date, trackers: [
            tracker("Steps", "sum", "8,421", 0.84, false), tracker("Vitamins", "check", nil, nil, true),
            tracker("Run", "sum", "3.5 mi", 0.29, false),
        ])
    }
}

struct TrackerProvider: AppIntentTimelineProvider {
    func placeholder(in _: Context) -> TrackersEntry { .example(.now) }

    func snapshot(for choice: ChooseTracker, in context: Context) async -> TrackersEntry {
        let entry = await TrackersEntry.read(self.ids(choice), at: .now, orFavourites: context.isPreview, most: 1).withHealth()
        return context.isPreview && entry.notice != nil ? .example(.now) : entry
    }

    func timeline(for choice: ChooseTracker, in _: Context) async -> Timeline<TrackersEntry> {
        await TrackersEntry.timeline { TrackersEntry.read(self.ids(choice), at: $0, orFavourites: false, most: 1) }
    }

    private func ids(_ choice: ChooseTracker) -> [String] {
        choice.tracker.map { [$0.id] } ?? []
    }
}

struct TrackersProvider: AppIntentTimelineProvider {
    func placeholder(in _: Context) -> TrackersEntry { .example(.now) }

    /// What fits.
    private func most(_ context: Context) -> Int { context.family == .systemLarge ? 7 : 3 }

    func snapshot(for choice: ChooseTrackers, in context: Context) async -> TrackersEntry {
        let entry = await TrackersEntry.read(choice.trackers?.map(\.id) ?? [], at: .now, orFavourites: true, most: self.most(context))
            .withHealth()
        return context.isPreview && entry.notice != nil ? .example(.now) : entry
    }

    func timeline(for choice: ChooseTrackers, in context: Context) async -> Timeline<TrackersEntry> {
        let most = self.most(context)
        return await TrackersEntry.timeline { TrackersEntry.read(choice.trackers?.map(\.id) ?? [], at: $0, orFavourites: true, most: most) }
    }
}

struct TrackerWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(
            kind: "com.zmre.ledgeline.reporter.tracker", intent: ChooseTracker.self, provider: TrackerProvider()
        ) {
            TrackerWidgetView(entry: $0)
        }
        .configurationDisplayName("Tracker")
        .description("Today's value, your goal and your streak.")
        .supportedFamilies([.systemSmall, .accessoryCircular, .accessoryRectangular, .accessoryInline])
    }
}

struct TrackersWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(
            kind: "com.zmre.ledgeline.reporter.trackers", intent: ChooseTrackers.self, provider: TrackersProvider()
        ) {
            TrackersWidgetView(entry: $0)
        }
        .configurationDisplayName("Trackers")
        .description("Several trackers, with a button to log each.")
        .supportedFamilies([.systemMedium, .systemLarge])
    }
}

// MARK: Views

private struct Failure: View {
    let text: String

    var body: some View {
        Label(self.text, systemImage: "exclamationmark.triangle")
            .font(.caption2).lineLimit(2).minimumScaleFactor(0.7)
    }
}

/// Logs a check with one tap where the app can be made to do it, else opens
/// the sheet on this tracker.
private struct LogButton: View {
    let shown: TrackerShown
    var titled = false

    var body: some View {
        if self.shown.tracker.isCheck, self.shown.isDone {
            self.face("checkmark.circle.fill", "Done").foregroundStyle(.green).accessibilityLabel("\(self.shown.name) done")
        } else if #available(iOS 27.0, *), self.shown.tracker.isCheck, self.shown.logsDirectly {
            Button(intent: CheckOff(tracker: self.shown.address)) { self.face("circle", "Check Off") }
                .buttonStyle(.plain).accessibilityLabel("Check off \(self.shown.name)")
        } else {
            Link(destination: self.shown.sheet) {
                self.face(self.shown.tracker.isCheck ? "circle" : "plus.circle.fill", "Log")
            }
            .accessibilityLabel("Log \(self.shown.name)")
        }
    }

    @ViewBuilder private func face(_ symbol: String, _ title: String) -> some View {
        if self.titled {
            Label(title, systemImage: symbol).font(.caption.weight(.semibold)).lineLimit(1).fixedSize().widgetAccentable()
        } else {
            Image(systemName: symbol).font(.title2).frame(width: 34, height: 34).contentShape(.rect).widgetAccentable()
        }
    }
}

private struct TrackerWidgetView: View {
    let entry: TrackersEntry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        WidgetFrame(link: self.entry.trackers.first?.sheet) {
            if let shown = entry.trackers.first {
                switch self.family {
                case .accessoryInline: Text("\(shown.name) \(shown.value)")
                case .accessoryCircular: self.circle(shown)
                case .accessoryRectangular: self.rectangle(shown)
                default: self.small(shown)
                }
            } else if self.family == .accessoryCircular || self.family == .accessoryInline {
                Image(systemName: "square.and.pencil").accessibilityLabel(self.entry.notice ?? "Reporter")
            } else {
                WidgetNotice(text: self.entry.notice ?? "")
            }
        }
    }

    private func circle(_ shown: TrackerShown) -> some View {
        Group {
            if shown.tracker.isCheck {
                ZStack {
                    AccessoryWidgetBackground()
                    VStack(spacing: 0) {
                        Image(systemName: shown.isDone ? "checkmark" : "circle").font(.title3.weight(.semibold))
                        Text(shown.name).font(.system(size: 9)).lineLimit(1).minimumScaleFactor(0.7).padding(.horizontal, 6)
                    }
                }
            } else if let goal = shown.tracker.goal {
                Gauge(value: min(max(goal.share, 0), 1)) {} currentValueLabel: { self.number(shown) }
                    .gaugeStyle(.accessoryCircularCapacity)
            } else {
                ZStack {
                    AccessoryWidgetBackground()
                    self.number(shown).padding(.horizontal, 6)
                }
            }
        }
        .widgetAccentable()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(self.words(shown))
    }

    /// The number over its name. There is no room for the unit.
    private func number(_ shown: TrackerShown) -> some View {
        let unit = shown.tracker.unit.map { " \($0)" } ?? ""
        let bare = !unit.isEmpty && shown.value.hasSuffix(unit) ? String(shown.value.dropLast(unit.count)) : shown.value
        return VStack(spacing: 0) {
            Text(bare).font(.system(size: 17, weight: .semibold, design: .rounded)).minimumScaleFactor(0.5)
            Text(shown.name).font(.system(size: 9)).minimumScaleFactor(0.6)
        }
        .lineLimit(1).frame(maxWidth: 40)
    }

    private func rectangle(_ shown: TrackerShown) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(shown.name).font(.headline).lineLimit(1).widgetAccentable()
            Text([shown.value, shown.tracker.isCheck ? nil : shown.tracker.period].compactMap(\.self).joined(separator: " "))
                .lineLimit(1).minimumScaleFactor(0.7).invalidatableContent()
            if self.entry.asOf != nil {
                AsOf(day: self.entry.asOf, now: self.entry.date)
            } else if let goal = shown.tracker.goal {
                Meter(share: goal.share, tone: goal.tone)
            } else if let streak = shown.tracker.streak {
                Text(Self.streak(streak)).font(.caption).foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(self.words(shown))
    }

    private func small(_ shown: TrackerShown) -> some View {
        let tracker = shown.tracker
        return VStack(alignment: .leading, spacing: 4) {
            Text(shown.name).font(.caption.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1)
            Text(shown.value).font(.system(.title, design: .rounded, weight: .semibold))
                .lineLimit(1).minimumScaleFactor(0.45).invalidatableContent()
            if let line = tracker.isCheck ? tracker.progress : tracker.goal.map({ $0.words ?? $0.text }) ?? tracker.period {
                Text(line).font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
            }
            Spacer(minLength: 0)
            if let failure = entry.failure {
                Failure(text: failure)
            } else if let goal = tracker.goal, !tracker.isCheck {
                Meter(share: goal.share, tone: goal.tone)
            } else if !tracker.dots.isEmpty {
                Dots(states: tracker.dots.map(\.state), color: .accentColor)
            }
            HStack {
                if self.entry.asOf != nil {
                    AsOf(day: self.entry.asOf, now: self.entry.date)
                } else if let streak = tracker.streak, streak.current > 0 {
                    Text(Self.streak(streak)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
                }
                Spacer(minLength: 2)
                LogButton(shown: shown, titled: true)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    static func streak(_ streak: WidgetTrackers.Tracker.Streak) -> String {
        "\(streak.current) \(streak.unit)"
    }

    private func words(_ shown: TrackerShown) -> String {
        [shown.name, shown.value, shown.tracker.progress ?? shown.tracker.goal?.words, self.entry.asOf.map { WidgetDay.asOf($0, now: self.entry.date) }]
            .compactMap(\.self).joined(separator: ", ")
    }
}

private struct TrackersWidgetView: View {
    let entry: TrackersEntry

    var body: some View {
        WidgetFrame(link: self.entry.trackers.first.map { AppRequest.metrics.widgetLink($0.address.books) }) {
            if self.entry.trackers.isEmpty {
                WidgetNotice(text: self.entry.notice ?? "")
            } else {
                VStack(spacing: 0) {
                    ForEach(self.entry.trackers) { shown in
                        self.row(shown).frame(maxHeight: .infinity)
                    }
                    if let failure = entry.failure {
                        Failure(text: failure).frame(maxWidth: .infinity, alignment: .leading)
                    } else if self.entry.asOf != nil {
                        AsOf(day: self.entry.asOf, now: self.entry.date).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
    }

    private func row(_ shown: TrackerShown) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Text(shown.name).fontWeight(.medium).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(shown.value).monospacedDigit().foregroundStyle(.secondary).lineLimit(1).invalidatableContent()
                }
                .font(.subheadline)
                if let goal = shown.tracker.goal, !shown.tracker.isCheck {
                    Meter(share: goal.share, tone: goal.tone).frame(height: 5)
                } else if !shown.tracker.dots.isEmpty {
                    HStack {
                        Dots(states: shown.tracker.dots.map(\.state), color: .accentColor, side: 6)
                        if let progress = shown.tracker.progress {
                            Spacer(minLength: 4)
                            Text(progress).font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
                        }
                    }
                }
            }
            LogButton(shown: shown)
        }
    }
}

// MARK: The control

struct ChooseLogTracker: ControlConfigurationIntent {
    static let title: LocalizedStringResource = "Log"

    @Parameter(title: "Tracker") var tracker: TrackerEntity?
}

/// Control Center, the Lock Screen's corners and the Action button.
struct LogControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        AppIntentControlConfiguration(kind: "com.zmre.ledgeline.reporter.log", intent: ChooseLogTracker.self) { choice in
            ControlWidgetButton(action: LogInReporter(tracker: choice.tracker)) {
                Label(choice.tracker.map { "Log \($0.name)" } ?? "Log", systemImage: "square.and.pencil")
            }
        }
        .displayName("Log")
        .description("Opens Reporter's log sheet, for one tracker if you choose it.")
    }
}
