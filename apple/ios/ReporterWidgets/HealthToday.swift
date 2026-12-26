import HealthKit

/// Today's totals read from Health by the widget itself. Only for accounts
/// the app fills from Health, and only what is missing from the books is added.
struct HealthToday {
    let store: WidgetStore
    let now: Date
    private let health = HKHealthStore()

    init(store: WidgetStore, now: Date) {
        self.store = store
        self.now = now
    }

    func brought(to trackers: [TrackerShown]) async -> [TrackerShown] {
        guard HKHealthStore.isHealthDataAvailable() else { return trackers }
        var all: [TrackerShown] = []
        for shown in trackers {
            all.append(await self.brought(to: shown))
        }
        return all
    }

    private func brought(to shown: TrackerShown) async -> TrackerShown {
        let (books, account) = (shown.address.books, shown.address.account)
        guard let recorded = store.health(books), let total = recorded.totals[account],
              let quantity = HealthType(rawValue: total.type)?.quantity(miles: recorded.miles), quantity.figure == .total
        else { return shown }
        let day = WidgetDay.iso(self.now)
        var seen = self.store.healthSeen(books).flatMap { $0.day == day ? $0 : nil } ?? HealthSeen(day: day, totals: [:])
        do {
            // Nothing yet today and no permission look the same: neither adds.
            seen.totals[account] = try await quantity.today(self.now, store: self.health) ?? 0
            self.store.save(seen, for: books)
        } catch {
            // Locked, most likely: what was read before that stands.
        }
        var brought = shown
        brought.tracker = shown.tracker.adding((seen.totals[account] ?? 0) - recorded.recorded(account, on: day))
        return brought
    }
}
