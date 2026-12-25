import HealthKit

// What can be read from Apple Health, as HealthKit names it. In the widget
// extension too, which reads today's totals itself.

/// The ids are Rust's (`reporter_core::health::DATA`), spelled out because a
/// test there reads this list.
enum HealthType: String, CaseIterable, Sendable {
    case steps = "steps"
    case exercise = "exercise"
    case activeEnergy = "active_energy"
    case workouts = "workouts"
    case distance = "distance"
    case flights = "flights"
    case restingEnergy = "resting_energy"
    case daylight = "daylight"
    case sleep = "sleep"
    case breathingDisturbances = "breathing_disturbances"
    case wristTemperature = "wrist_temp"
    case restingHeartRate = "resting_hr"
    case heartRate = "heart_rate"
    case walkingHeartRate = "walking_hr"
    case heartRateVariability = "hrv"
    case vo2Max = "vo2max"
    case respiratoryRate = "respiratory_rate"
    case bloodOxygen = "blood_oxygen"
}

/// One of Health's quantities as the books write it.
struct HealthQuantity: Sendable {
    enum Figure: Sendable {
        /// A day's total. Health counts what the iPhone and the Watch both
        /// saw once.
        case total
        case average
        /// The average, and `<id>_min` and `<id>_max`.
        case averageAndRange
        /// The average of a night's samples, on the day it ended.
        case night
    }

    let type: HKQuantityType
    let unit: HKUnit
    let figure: Figure
    var scale = 1.0

    func value(_ quantity: HKQuantity) -> Double {
        quantity.doubleValue(for: self.unit) * self.scale
    }
}

extension HealthType {
    static let perMinute = HKUnit.count().unitDivided(by: .minute())

    static func distanceUnit(miles: Bool) -> HKUnit {
        miles ? .mile() : .meterUnit(with: .kilo)
    }

    /// `nil` for sleep and workouts, which are read their own way.
    func quantity(miles: Bool) -> HealthQuantity? {
        let make = { (id: HKQuantityTypeIdentifier, unit: HKUnit, figure: HealthQuantity.Figure) in
            HealthQuantity(type: HKQuantityType(id), unit: unit, figure: figure)
        }
        return switch self {
        case .steps: make(.stepCount, .count(), .total)
        case .exercise: make(.appleExerciseTime, .minute(), .total)
        case .activeEnergy: make(.activeEnergyBurned, .kilocalorie(), .total)
        case .distance: make(.distanceWalkingRunning, Self.distanceUnit(miles: miles), .total)
        case .flights: make(.flightsClimbed, .count(), .total)
        case .restingEnergy: make(.basalEnergyBurned, .kilocalorie(), .total)
        case .daylight: make(.timeInDaylight, .minute(), .total)
        case .breathingDisturbances: make(.appleSleepingBreathingDisturbances, .count(), .night)
        case .wristTemperature: make(.appleSleepingWristTemperature, miles ? .degreeFahrenheit() : .degreeCelsius(), .night)
        case .restingHeartRate: make(.restingHeartRate, Self.perMinute, .average)
        case .heartRate: make(.heartRate, Self.perMinute, .averageAndRange)
        case .walkingHeartRate: make(.walkingHeartRateAverage, Self.perMinute, .average)
        case .heartRateVariability: make(.heartRateVariabilitySDNN, .secondUnit(with: .milli), .average)
        case .vo2Max:
            make(.vo2Max, .literUnit(with: .milli).unitDivided(by: .gramUnit(with: .kilo).unitMultiplied(by: .minute())), .average)
        case .respiratoryRate: make(.respiratoryRate, Self.perMinute, .average)
        case .bloodOxygen: HealthQuantity(type: HKQuantityType(.oxygenSaturation), unit: .percent(), figure: .average, scale: 100)
        case .sleep, .workouts: nil
        }
    }

    static let workoutDistances: [HKQuantityType] = [
        .distanceWalkingRunning, .distanceCycling, .distanceSwimming, .distanceWheelchair, .distanceDownhillSnowSports,
    ].map { HKQuantityType($0) }

    /// The type that says there is something new.
    var watched: HKSampleType {
        switch self {
        case .sleep: HKCategoryType(.sleepAnalysis)
        case .workouts: HKObjectType.workoutType()
        default: self.quantity(miles: false)!.type
        }
    }

    /// Everything iOS has to allow. A workout's energy, distance and heart
    /// rate are types of their own.
    var asked: Set<HKObjectType> {
        guard self == .workouts else { return [self.watched] }
        return Set<HKObjectType>([self.watched, HKQuantityType(.activeEnergyBurned), HKQuantityType(.heartRate)])
            .union(Self.workoutDistances)
    }

    /// `workout:<kind>:…`; a kind that isn't here is named by its number.
    static func workoutKind(_ type: HKWorkoutActivityType) -> String {
        self.workoutKinds[type] ?? "type_\(type.rawValue)"
    }

    private static let workoutKinds: [HKWorkoutActivityType: String] = [
        .walking: "walking", .running: "running", .cycling: "cycling", .hiking: "hiking",
        .swimming: "swimming", .rowing: "rowing", .elliptical: "elliptical",
        .stairClimbing: "stair_climbing", .stairs: "stairs", .stepTraining: "step_training",
        .traditionalStrengthTraining: "traditional_strength_training",
        .functionalStrengthTraining: "functional_strength_training",
        .coreTraining: "core_training", .crossTraining: "cross_training",
        .highIntensityIntervalTraining: "high_intensity_interval_training",
        .mixedCardio: "mixed_cardio", .jumpRope: "jump_rope", .kickboxing: "kickboxing",
        .boxing: "boxing", .martialArts: "martial_arts", .yoga: "yoga", .pilates: "pilates",
        .barre: "barre", .flexibility: "flexibility", .cooldown: "cooldown",
        .mindAndBody: "mind_and_body", .taiChi: "tai_chi", .cardioDance: "cardio_dance",
        .socialDance: "social_dance", .climbing: "climbing", .golf: "golf", .tennis: "tennis",
        .pickleball: "pickleball", .badminton: "badminton", .squash: "squash",
        .basketball: "basketball", .soccer: "soccer", .volleyball: "volleyball",
        .baseball: "baseball", .hockey: "hockey", .downhillSkiing: "downhill_skiing",
        .crossCountrySkiing: "cross_country_skiing", .snowboarding: "snowboarding",
        .skatingSports: "skating_sports", .paddleSports: "paddle_sports",
        .surfingSports: "surfing_sports", .other: "other",
    ]
}

extension HealthQuantity {
    /// What the day of `now` adds up to so far; `nil` with nothing in it.
    func today(_ now: Date, calendar: Calendar = .current, store: HKHealthStore) async throws -> Double? {
        let query = HKStatisticsQueryDescriptor(
            predicate: .quantitySample(
                type: self.type, predicate: HKQuery.predicateForSamples(withStart: calendar.startOfDay(for: now), end: now)
            ),
            options: .cumulativeSum
        )
        return try await query.result(for: store)?.sumQuantity().map(self.value)
    }
}
