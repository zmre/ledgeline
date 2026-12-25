import SwiftUI
import WidgetKit

// Reporter's widgets. They read the small files the app writes (`WidgetStore`)
// and never the books: an extension can't open the app's folders, and has too
// little memory to read journals.

@main
struct ReporterWidgetBundle: WidgetBundle {
    var body: some Widget {
        BlockWidget()
        DashboardWidget()
        TrackerWidget()
        TrackersWidget()
        LogControl()
    }
}

/// Today's numbers, tomorrow's at midnight, and the day after an "as of".
///
/// Read again within the hour. iOS keeps what a widget drew, and only Reporter
/// can have it drawn anew: books removed or locked in Ledgeline would stay on
/// screen until Reporter runs. Hourly is well within what iOS grants a day.
enum WidgetDays {
    static let again: TimeInterval = 60 * 60

    static func timeline<Entry: TimelineEntry>(_ entry: (Date) -> Entry) -> Timeline<Entry> {
        self.timeline(now: entry(.now), again: self.again, entry)
    }

    static func timeline<Entry: TimelineEntry>(
        now: Entry, again: TimeInterval, _ entry: (Date) -> Entry
    ) -> Timeline<Entry> {
        let calendar = Calendar.current
        let today = calendar.startOfDay(for: .now)
        let later = [1, 2].compactMap { calendar.date(byAdding: .day, value: $0, to: today) }
        return Timeline(entries: [now] + later.map(entry), policy: .after(.now.addingTimeInterval(again)))
    }
}

/// What every widget has under it: the system background, and a link.
struct WidgetFrame<Content: View>: View {
    let link: URL?
    @ViewBuilder let content: Content

    var body: some View {
        self.content
            .widgetURL(self.link)
            .containerBackground(.background, for: .widget)
    }
}

extension AppRequest {
    func widgetLink(_ books: UUID) -> URL {
        self.link(scheme: ReporterLinks.scheme, books: books)
    }
}

extension FigureRoom {
    init(_ family: WidgetFamily) {
        self = switch family {
        case .systemMedium: .medium
        case .systemLarge: .large
        case .systemExtraLarge: .extraLarge
        default: .small
        }
    }
}

/// `as of Tuesday`, once the numbers are older than the day they are shown on.
struct AsOf: View {
    let day: String?
    let now: Date

    var body: some View {
        if let day {
            Label(WidgetDay.asOf(day, now: self.now), systemImage: "clock")
                .font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
        }
    }
}
