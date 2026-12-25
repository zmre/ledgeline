//! What can be read from Apple Health: each choice in setup ([`DataType`]),
//! the figures it writes ([`Metric`]) and the trackers it declares.
//!
//! The iOS app maps the same ids to HealthKit's types
//! (`apple/ios/Reporter/HealthTypes.swift`); a test here reads that file, so an
//! id added on one side only fails.

use crate::render::Better;
use crate::track::Kind;

/// Which units distances and temperatures are written in. Fixed at setup: a
/// change of region must not split miles from kilometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Units {
    /// Kilometres and Celsius.
    Metric,
    /// Miles and Fahrenheit.
    Us,
}

impl Units {
    /// The word in `ledgeline.toml`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Metric => "metric",
            Self::Us => "us",
        }
    }

    /// The units called `name`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Metric, Self::Us]
            .into_iter()
            .find(|units| units.name() == name)
    }
}

/// What a figure counts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    Steps,
    Distance,
    Kcal,
    Minutes,
    Hours,
    Flights,
    Bpm,
    Milliseconds,
    Breaths,
    Percent,
    Vo2Max,
    Disturbances,
    Temperature,
    Wakeups,
}

impl Unit {
    /// Its commodity. None has a digit in it: hledger wants quotes round those.
    #[must_use]
    pub const fn symbol(self, units: Units) -> &'static str {
        match (self, units) {
            (Self::Steps, _) => "steps",
            (Self::Distance, Units::Metric) => "km",
            (Self::Distance, Units::Us) => "mi",
            (Self::Kcal, _) => "kcal",
            (Self::Minutes, _) => "min",
            (Self::Hours, _) => "h",
            (Self::Flights, _) => "flights",
            (Self::Bpm, _) => "bpm",
            (Self::Milliseconds, _) => "ms",
            (Self::Breaths, _) => "brpm",
            (Self::Percent, _) => "pct",
            (Self::Vo2Max, _) => "vomax",
            (Self::Disturbances, _) => "disturbances",
            (Self::Temperature, Units::Metric) => "degC",
            (Self::Temperature, Units::Us) => "degF",
            (Self::Wakeups, _) => "wakeups",
        }
    }

    /// How many decimals are kept.
    #[must_use]
    pub const fn decimals(self) -> usize {
        match self {
            Self::Steps | Self::Flights | Self::Wakeups => 0,
            Self::Kcal | Self::Minutes | Self::Bpm | Self::Milliseconds => 1,
            Self::Breaths | Self::Percent | Self::Vo2Max => 1,
            Self::Distance | Self::Disturbances | Self::Temperature => 2,
            // Of an hour: under four seconds.
            Self::Hours => 3,
        }
    }

    /// The `commodity` directive that gives it its look.
    #[must_use]
    pub fn directive(self, units: Units) -> String {
        let thousand = match units {
            Units::Metric => "1000.",
            Units::Us => "1,000.",
        };
        let zeros = "0".repeat(match self {
            Self::Hours => 2,
            _ => self.decimals(),
        });
        format!("commodity {thousand}{zeros} {}", self.symbol(units))
    }
}

/// One figure: a row's `metric`, and the account under `health:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metric {
    /// `steps`, `sleep:deep`; one `*` stands for a workout's kind.
    pub name: &'static str,
    pub unit: Unit,
    /// A reading replaces the one before it (`= 56 bpm`); anything else adds up.
    pub reading: bool,
}

const fn sum(name: &'static str, unit: Unit) -> Metric {
    Metric {
        name,
        unit,
        reading: false,
    }
}

const fn reading(name: &'static str, unit: Unit) -> Metric {
    Metric {
        name,
        unit,
        reading: true,
    }
}

impl Metric {
    /// Whether a row's `name` is this figure.
    #[must_use]
    pub fn matches(&self, name: &str) -> bool {
        match self.name.split_once('*') {
            None => self.name == name,
            Some((before, after)) => name
                .strip_prefix(before)
                .and_then(|rest| rest.strip_suffix(after))
                .is_some_and(is_word),
        }
    }
}

/// Whether `text` can be one part of an account name as the app spells them.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A tracker setup declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Declared {
    /// Under `health:`.
    pub account: &'static str,
    /// `None`: not a tracker, though its parent is.
    pub kind: Option<Kind>,
    pub unit: Unit,
    pub better: Option<Better>,
}

const fn tracker(
    account: &'static str,
    kind: Kind,
    unit: Unit,
    better: Option<Better>,
) -> Declared {
    Declared {
        account,
        kind: Some(kind),
        unit,
        better,
    }
}

const fn untracked(account: &'static str) -> Declared {
    Declared {
        account,
        kind: None,
        unit: Unit::Hours,
        better: None,
    }
}

/// One choice in setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataType {
    pub id: &'static str,
    pub title: &'static str,
    pub group: &'static str,
    /// Ticked when setup opens.
    pub suggested: bool,
    pub metrics: &'static [Metric],
    pub trackers: &'static [Declared],
}

const UP: Option<Better> = Some(Better::Up);
const DOWN: Option<Better> = Some(Better::Down);

const ACTIVITY: &str = "Activity";
const SLEEP: &str = "Sleep";
const HEART: &str = "Heart";
const BODY: &str = "Body";

/// Every choice, in setup's order.
pub static DATA: &[DataType] = &[
    DataType {
        id: "steps",
        title: "Steps",
        group: ACTIVITY,
        suggested: true,
        metrics: &[sum("steps", Unit::Steps)],
        trackers: &[tracker("steps", Kind::Sum, Unit::Steps, UP)],
    },
    DataType {
        id: "exercise",
        title: "Exercise minutes",
        group: ACTIVITY,
        suggested: true,
        metrics: &[sum("exercise", Unit::Minutes)],
        trackers: &[tracker("exercise", Kind::Sum, Unit::Minutes, UP)],
    },
    DataType {
        id: "active_energy",
        title: "Active energy",
        group: ACTIVITY,
        suggested: true,
        metrics: &[sum("active_energy", Unit::Kcal)],
        trackers: &[tracker("active_energy", Kind::Sum, Unit::Kcal, UP)],
    },
    DataType {
        id: "workouts",
        title: "Workouts",
        group: ACTIVITY,
        suggested: true,
        metrics: &[
            sum("workout:*:time", Unit::Minutes),
            sum("workout:*:energy", Unit::Kcal),
            sum("workout:*:distance", Unit::Distance),
            reading("workout:*:hr_avg", Unit::Bpm),
            reading("workout:*:hr_max", Unit::Bpm),
        ],
        // Five figures for each kind of workout: reports, not cards.
        trackers: &[],
    },
    DataType {
        id: "distance",
        title: "Walking and running distance",
        group: ACTIVITY,
        suggested: false,
        metrics: &[sum("distance", Unit::Distance)],
        trackers: &[tracker("distance", Kind::Sum, Unit::Distance, UP)],
    },
    DataType {
        id: "flights",
        title: "Flights climbed",
        group: ACTIVITY,
        suggested: false,
        metrics: &[sum("flights", Unit::Flights)],
        trackers: &[tracker("flights", Kind::Sum, Unit::Flights, UP)],
    },
    DataType {
        id: "resting_energy",
        title: "Resting energy",
        group: ACTIVITY,
        suggested: false,
        metrics: &[sum("resting_energy", Unit::Kcal)],
        trackers: &[tracker("resting_energy", Kind::Sum, Unit::Kcal, None)],
    },
    DataType {
        id: "daylight",
        title: "Time in daylight",
        group: ACTIVITY,
        suggested: false,
        metrics: &[sum("daylight", Unit::Minutes)],
        trackers: &[tracker("daylight", Kind::Sum, Unit::Minutes, UP)],
    },
    DataType {
        id: "sleep",
        title: "Sleep",
        group: SLEEP,
        suggested: true,
        // The stages add up to the time asleep, so waking is beside them.
        metrics: &[
            sum("sleep:core", Unit::Hours),
            sum("sleep:deep", Unit::Hours),
            sum("sleep:rem", Unit::Hours),
            sum("sleep:unspecified", Unit::Hours),
            sum("awake", Unit::Hours),
            sum("wakeups", Unit::Wakeups),
        ],
        trackers: &[
            tracker("sleep", Kind::Duration, Unit::Hours, UP),
            untracked("sleep:core"),
            untracked("sleep:deep"),
            untracked("sleep:rem"),
            untracked("sleep:unspecified"),
        ],
    },
    DataType {
        id: "breathing_disturbances",
        title: "Breathing disturbances",
        group: SLEEP,
        suggested: false,
        metrics: &[reading("breathing_disturbances", Unit::Disturbances)],
        trackers: &[tracker(
            "breathing_disturbances",
            Kind::Level,
            Unit::Disturbances,
            DOWN,
        )],
    },
    DataType {
        id: "wrist_temp",
        title: "Wrist temperature",
        group: SLEEP,
        suggested: false,
        metrics: &[reading("wrist_temp", Unit::Temperature)],
        trackers: &[tracker("wrist_temp", Kind::Level, Unit::Temperature, None)],
    },
    DataType {
        id: "resting_hr",
        title: "Resting heart rate",
        group: HEART,
        suggested: true,
        metrics: &[reading("resting_hr", Unit::Bpm)],
        trackers: &[tracker("resting_hr", Kind::Level, Unit::Bpm, DOWN)],
    },
    DataType {
        id: "heart_rate",
        title: "Heart rate",
        group: HEART,
        suggested: false,
        metrics: &[
            reading("heart_rate", Unit::Bpm),
            reading("heart_rate_min", Unit::Bpm),
            reading("heart_rate_max", Unit::Bpm),
        ],
        trackers: &[tracker("heart_rate", Kind::Level, Unit::Bpm, None)],
    },
    DataType {
        id: "walking_hr",
        title: "Walking heart rate",
        group: HEART,
        suggested: false,
        metrics: &[reading("walking_hr", Unit::Bpm)],
        trackers: &[tracker("walking_hr", Kind::Level, Unit::Bpm, DOWN)],
    },
    DataType {
        id: "hrv",
        title: "Heart rate variability",
        group: HEART,
        suggested: false,
        metrics: &[reading("hrv", Unit::Milliseconds)],
        trackers: &[tracker("hrv", Kind::Level, Unit::Milliseconds, UP)],
    },
    DataType {
        id: "vo2max",
        title: "Cardio fitness (VO₂ max)",
        group: HEART,
        suggested: false,
        metrics: &[reading("vo2max", Unit::Vo2Max)],
        trackers: &[tracker("vo2max", Kind::Level, Unit::Vo2Max, UP)],
    },
    DataType {
        id: "respiratory_rate",
        title: "Respiratory rate",
        group: BODY,
        suggested: false,
        metrics: &[reading("respiratory_rate", Unit::Breaths)],
        trackers: &[tracker(
            "respiratory_rate",
            Kind::Level,
            Unit::Breaths,
            None,
        )],
    },
    DataType {
        id: "blood_oxygen",
        title: "Blood oxygen",
        group: BODY,
        suggested: false,
        metrics: &[reading("blood_oxygen", Unit::Percent)],
        trackers: &[tracker("blood_oxygen", Kind::Level, Unit::Percent, UP)],
    },
];

/// The choice called `id`.
#[must_use]
pub fn data_type(id: &str) -> Option<&'static DataType> {
    DATA.iter().find(|data| data.id == id)
}

/// The figure a row's `metric` is, and the choice it belongs to.
#[must_use]
pub fn metric(name: &str) -> Option<(&'static DataType, &'static Metric)> {
    DATA.iter().find_map(|data| {
        data.metrics
            .iter()
            .find(|metric| metric.matches(name))
            .map(|metric| (data, metric))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn a_metric_belongs_to_one_choice() {
        assert_eq!(metric("steps").map(|(d, _)| d.id), Some("steps"));
        assert_eq!(
            metric("workout:step_training:hr_avg").map(|(d, m)| (d.id, m.reading)),
            Some(("workouts", true))
        );
        assert_eq!(metric("sleep:deep").map(|(d, _)| d.id), Some("sleep"));
        for bad in [
            "",
            "workout::time",
            "workout:a:b:time",
            "workout:Run:time",
            "workout:a b:time",
            "steps:x",
        ] {
            assert_eq!(metric(bad), None, "{bad}");
        }
    }

    #[test]
    fn commodities_need_no_quotes() {
        for units in [Units::Metric, Units::Us] {
            for metric in DATA.iter().flat_map(|d| d.metrics) {
                let symbol = metric.unit.symbol(units);
                assert!(symbol.bytes().all(|b| b.is_ascii_alphabetic()), "{symbol}");
            }
        }
    }

    /// The Swift side spells every id out; both lists change together.
    #[test]
    fn the_app_reads_exactly_these_from_healthkit() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../apple/ios/Reporter/HealthTypes.swift"
        );
        let Ok(swift) = std::fs::read_to_string(path) else {
            eprintln!("skipped: no iOS sources beside this crate");
            return;
        };
        let theirs: BTreeSet<&str> = swift
            .lines()
            .filter_map(|line| line.trim().strip_prefix("case ")?.split_once(" = \""))
            .filter_map(|(_, rest)| rest.strip_suffix('"'))
            .collect();
        let ours: BTreeSet<&str> = DATA.iter().map(|d| d.id).collect();
        assert_eq!(theirs, ours);
    }
}
