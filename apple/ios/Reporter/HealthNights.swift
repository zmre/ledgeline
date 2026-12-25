import Foundation

// Health's sleep samples as nights. Foundation only: LedgelineTests compiles
// this file directly.

enum SleepStage: String, CaseIterable {
    case core, deep, rem, unspecified, awake

    var isStaged: Bool { self == .core || self == .deep || self == .rem }
}

struct SleepSample {
    let start: Date
    let end: Date
    let stage: SleepStage
}

/// What the nights that ended on one day add up to.
struct SleepDay: Equatable {
    /// The day of waking up, at midnight.
    let day: Date
    /// Hours of each stage there was.
    var hours: [SleepStage: Double]
    /// How often awake in between.
    var wakeups: Int
    /// The longest one's.
    var start: Date
    var end: Date
}

enum HealthNights {
    /// A longer gap is another night, or a nap.
    static let gap: TimeInterval = 3 * 60 * 60

    /// The days of waking up from `first` through the day of `last`. `samples`
    /// have to go on past it: a night cut off at midnight would count for the
    /// day it began.
    static func days(_ samples: [SleepSample], from first: Date, through last: Date, calendar: Calendar) -> [SleepDay] {
        self.days(samples, calendar: calendar).filter { $0.day >= first && $0.day <= last }
    }

    /// `samples` as days, oldest first. Hours are time that passed, so a night
    /// the clocks change in is as long as it was.
    static func days(_ samples: [SleepSample], calendar: Calendar) -> [SleepDay] {
        var nights: [[SleepSample]] = []
        var last = Date.distantPast
        for sample in samples.sorted(by: { ($0.start, $0.end) < ($1.start, $1.end) }) where sample.end > sample.start {
            if sample.start.timeIntervalSince(last) > self.gap { nights.append([]) }
            nights[nights.count - 1].append(sample)
            last = max(last, sample.end)
        }
        var days: [Date: (total: SleepDay, longest: Double)] = [:]
        for night in nights {
            guard let (one, asleep) = self.night(night, calendar: calendar) else { continue }
            guard var (total, longest) = days[one.day] else {
                days[one.day] = (one, asleep)
                continue
            }
            total.hours.merge(one.hours, uniquingKeysWith: +)
            total.wakeups += one.wakeups
            if asleep > longest { (total.start, total.end, longest) = (one.start, one.end, asleep) }
            days[one.day] = (total, longest)
        }
        return days.values.map(\.total).sorted { $0.day < $1.day }
    }

    /// `nil` for one with no sleep in it.
    private static func night(_ all: [SleepSample], calendar: Calendar) -> (SleepDay, asleep: Double)? {
        // The iPhone's plain "asleep" covers the Watch's stages: they say more.
        let samples = all.contains(where: \.stage.isStaged) ? all.filter { $0.stage != .unspecified } : all
        var hours: [SleepStage: Double] = [:]
        var wakeups = 0
        var covered = Date.distantPast
        for sample in samples {
            // Two devices, one sleeper: a minute counts once.
            let start = max(sample.start, covered)
            guard sample.end > start else { continue }
            hours[sample.stage, default: 0] += sample.end.timeIntervalSince(start) / 3600
            if sample.stage == .awake { wakeups += 1 }
            covered = sample.end
        }
        let asleep = hours.filter { $0.key != .awake }.values.reduce(0, +)
        guard asleep > 0, let first = samples.first else { return nil }
        return (
            SleepDay(day: calendar.startOfDay(for: covered), hours: hours, wakeups: wakeups, start: first.start, end: covered),
            asleep
        )
    }
}
