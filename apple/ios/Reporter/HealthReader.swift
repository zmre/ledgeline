import Foundation
import HealthKit

/// Why Health wasn't read.
enum HealthReadError: LocalizedError {
    /// Its data is encrypted while the device is locked.
    case locked

    var errorDescription: String? { "Health can't be read while this device is locked." }
}

/// Reads Health as the rows the books keep (`reporter_core::health`).
struct HealthReader: Sendable {
    let store: HKHealthStore
    let units: HealthUnits
    var calendar = Calendar.current

    private var miles: Bool { self.units == .us }

    /// Every one of `types`, from the day of `from` through today.
    func parts(_ types: [HealthType], from: Date, now: Date = .now) async throws -> [HealthPart] {
        let limits = await self.limits(types)
        var parts: [HealthPart] = []
        for type in types {
            try Task.checkCancellation()
            // Days that iOS shows only in part, or not at all, are left as
            // the books have them.
            let first = max(self.calendar.startOfDay(for: from), limits[type] ?? .distantPast)
            guard first <= now else { continue }
            parts.append(HealthPart(
                data: type.rawValue, from: self.iso(first), through: self.iso(now),
                rows: try await self.rows(type, from: first, now: now)
            ))
        }
        return parts
    }

    /// The first whole day iOS lets the app read, for those it limits.
    private func limits(_ types: [HealthType]) async -> [HealthType: Date] {
        guard #available(iOS 27.0, *) else { return [:] }
        let watched = Set<HKObjectType>(types.map(\.watched))
        guard let earliest = try? await self.store.earliestAuthorizedSampleDate(for: watched) else { return [:] }
        return types.reduce(into: [:]) { limits, type in
            guard let date = earliest[type.watched] else { return }
            // A night belongs to the day after it began: that one is cut, too.
            let days = type == .sleep || type == .wristTemperature || type == .breathingDisturbances ? 2 : 1
            limits[type] = self.calendar.date(byAdding: .day, value: days, to: self.calendar.startOfDay(for: date))
        }
    }

    private func rows(_ type: HealthType, from: Date, now: Date) async throws -> [HealthRow] {
        do {
            switch type {
            case .sleep: return try await self.sleep(from, now)
            case .workouts: return try await self.workouts(from, now)
            default:
                guard let quantity = type.quantity(miles: self.miles) else { return [] }
                return try await quantity.figure == .night
                    ? self.nightly(type.rawValue, quantity, from, now) : self.daily(type.rawValue, quantity, from, now)
            }
        } catch let error as HKError {
            switch error.code {
            // Not asked yet, on a device that took over: nothing to read.
            case .errorNoData, .errorAuthorizationNotDetermined: return []
            case .errorDatabaseInaccessible: throw HealthReadError.locked
            default: throw error
            }
        }
    }

    private func iso(_ day: Date) -> String { LogLine.iso(day, calendar: self.calendar) }

    private func row(_ metric: String, _ day: Date, _ value: Double, note: String = "") -> HealthRow {
        HealthRow(metric: metric, day: self.iso(day), start: nil, value: value, note: note)
    }

    private func daily(_ id: String, _ quantity: HealthQuantity, _ from: Date, _ now: Date) async throws -> [HealthRow] {
        var options: HKStatisticsOptions = quantity.figure == .total ? .cumulativeSum : .discreteAverage
        if quantity.figure == .averageAndRange { options.formUnion([.discreteMin, .discreteMax]) }
        // Samples that began before the first day count towards it, or its
        // total would change with the day the reading starts on.
        let query = HKStatisticsCollectionQueryDescriptor(
            predicate: .quantitySample(type: quantity.type, predicate: HKQuery.predicateForSamples(withStart: from, end: now)),
            options: options, anchorDate: from, intervalComponents: DateComponents(day: 1)
        )
        return try await query.result(for: self.store).statistics().flatMap { day -> [HealthRow] in
            guard day.startDate >= from, day.startDate <= now else { return [] }
            return [
                (id, quantity.figure == .total ? day.sumQuantity() : day.averageQuantity()),
                (id + "_min", day.minimumQuantity()), (id + "_max", day.maximumQuantity()),
            ].compactMap { name, value in value.map { self.row(name, day.startDate, quantity.value($0)) } }
        }
    }

    private func nightly(_ id: String, _ quantity: HealthQuantity, _ from: Date, _ now: Date) async throws -> [HealthRow] {
        let query = HKSampleQueryDescriptor(
            predicates: [.quantitySample(type: quantity.type, predicate: HKQuery.predicateForSamples(withStart: from, end: .now))],
            sortDescriptors: [SortDescriptor(\.endDate)]
        )
        let days = Dictionary(grouping: try await query.result(for: self.store)) { self.calendar.startOfDay(for: $0.endDate) }
        return days.filter { $0.key >= from && $0.key <= now }.map { day, samples in
            let values = samples.map { quantity.value($0.quantity) }
            return self.row(id, day, values.reduce(0, +) / Double(values.count))
        }
    }

    private func sleep(_ from: Date, _ now: Date) async throws -> [HealthRow] {
        // The night that ended on the first day began before it.
        let early = self.calendar.date(byAdding: .day, value: -1, to: from) ?? from
        let query = HKSampleQueryDescriptor(
            predicates: [.categorySample(
                type: HKCategoryType(.sleepAnalysis), predicate: HKQuery.predicateForSamples(withStart: early, end: .now)
            )],
            sortDescriptors: [SortDescriptor(\.startDate)]
        )
        let samples = try await query.result(for: self.store).compactMap { sample -> SleepSample? in
            let stage: SleepStage? = switch HKCategoryValueSleepAnalysis(rawValue: sample.value) {
            case .asleepCore: .core
            case .asleepDeep: .deep
            case .asleepREM: .rem
            case .asleepUnspecified: .unspecified
            case .awake: .awake
            // Lying in bed isn't sleep.
            default: nil
            }
            return stage.map { SleepSample(start: sample.startDate, end: sample.endDate, stage: $0) }
        }
        return HealthNights.days(samples, from: from, through: now, calendar: self.calendar).flatMap { night in
            let note = "\(self.clock(night.start)) to \(self.clock(night.end))"
            return night.hours.map { stage, hours in
                stage == .awake ? self.row("awake", night.day, hours) : self.row("sleep:\(stage.rawValue)", night.day, hours, note: note)
            } + (night.wakeups > 0 ? [self.row("wakeups", night.day, Double(night.wakeups))] : [])
        }
    }

    private func workouts(_ from: Date, _ now: Date) async throws -> [HealthRow] {
        let query = HKSampleQueryDescriptor(
            predicates: [.workout(HKQuery.predicateForSamples(withStart: from, end: now, options: .strictStartDate))],
            sortDescriptors: [SortDescriptor(\.startDate)]
        )
        return try await query.result(for: self.store).flatMap { workout -> [HealthRow] in
            let kind = HealthType.workoutKind(workout.workoutActivityType)
            let start = "\(self.iso(workout.startDate))T\(self.clock(workout.startDate, "%02d:%02d:%02d"))"
            let place = (workout.metadata?[HKMetadataKeyIndoorWorkout] as? Bool).map { $0 ? " indoor" : " outdoor" } ?? ""
            let distance = HealthType.workoutDistances.lazy.compactMap { workout.statistics(for: $0)?.sumQuantity() }.first
            let heart = workout.statistics(for: HKQuantityType(.heartRate))
            let figures: [(String, Double?)] = [
                ("time", workout.duration / 60),
                ("energy", workout.statistics(for: HKQuantityType(.activeEnergyBurned))?.sumQuantity()?.doubleValue(for: .kilocalorie())),
                ("distance", distance?.doubleValue(for: HealthType.distanceUnit(miles: self.miles))),
                ("hr_avg", heart?.averageQuantity()?.doubleValue(for: HealthType.perMinute)),
                ("hr_max", heart?.maximumQuantity()?.doubleValue(for: HealthType.perMinute)),
            ]
            return figures.compactMap { name, value in
                value.map {
                    HealthRow(
                        metric: "workout:\(kind):\(name)", day: self.iso(workout.startDate), start: start, value: $0,
                        note: self.clock(workout.startDate) + place
                    )
                }
            }
        }
    }

    /// `23.10`: a colon in a note would be a tag to hledger.
    private func clock(_ date: Date, _ format: String = "%02d.%02d") -> String {
        let time = self.calendar.dateComponents([.hour, .minute, .second], from: date)
        return String(format: format, time.hour ?? 0, time.minute ?? 0, time.second ?? 0)
    }
}
