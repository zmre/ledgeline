//! The health sample: runs tagged by `type:`, lifting per plan 59's model
//! (`fitness:lift:EXERCISE:{reps,volume,weight}`, the weight a level), and
//! a morning weigh-in (a level). Six months back from today.

use std::fmt::Write as _;

use super::common::{Day, Rng, header, postings, tenths};

const SALT: u64 = 0x4845_414c_5448; // "HEALTH"

/// How far back the sample starts.
const DAYS: i64 = 26 * 7;

/// Exercise, muscle tag, starting working weight (lb), sets × reps.
const EXERCISES: [(&str, &str, i64, i64, i64); 4] = [
    ("squat", "legs", 185, 3, 5),
    ("bench", "chest", 135, 3, 5),
    ("deadlift", "back", 225, 1, 5),
    ("press", "shoulders", 85, 3, 5),
];

/// Session A is squat and bench; B is squat, deadlift and press.
const SESSION_A: [usize; 2] = [0, 1];
const SESSION_B: [usize; 3] = [0, 2, 3];

pub(crate) fn health_journal(today: &str) -> String {
    let end = Day::of(today);
    let start = end.minus(DAYS - 1);
    let mut out = header("Health: runs, lifting and weight.", today);
    out.push_str(
        "\ncommodity 1.0 mi\ncommodity 1.0 lb\ncommodity 1. rep\n\n\
         account fitness:run                 ; track: sum, unit: mi, tags: type, better: up\n\
         account body:weight                 ; track: level, unit: lb, better: down, target: 172\n",
    );
    for (name, muscle, _, _, _) in EXERCISES {
        let _ = writeln!(
            out,
            "account fitness:lift:{name:<9}         ; muscle: {muscle}"
        );
        let _ = writeln!(
            out,
            "account fitness:lift:{name}:reps    ; track: sum, unit: rep"
        );
        let _ = writeln!(
            out,
            "account fitness:lift:{name}:volume  ; track: sum, unit: lb"
        );
        let _ = writeln!(
            out,
            "account fitness:lift:{name}:weight  ; track: level, unit: lb, better: up"
        );
    }
    let _ = write!(
        out,
        "\n; The goal: 15 miles a week (an hledger budget).\n\
         ~ weekly from {}\n    (fitness:run)  15.0 mi\n",
        start.iso()
    );

    // The last A and B sessions are the templates (plan 59 F4).
    let sessions: Vec<(Day, bool)> = start
        .through(end)
        .filter_map(|d| lift_day(d).map(|a| (d, a)))
        .collect();
    let last_a = sessions.iter().rev().find(|(_, a)| *a).map(|(d, _)| *d);
    let last_b = sessions.iter().rev().find(|(_, a)| !*a).map(|(d, _)| *d);

    // Body weight drifts from about 186 lb toward 176 lb, with daily noise.
    for day in start.through(end) {
        let mut rng = Rng::day(SALT, day.0);
        let age = day.0 - start.0;
        if day.weekday() != 3 && rng.chance(60) || day == end {
            let trend = 1860 - age * 100 / DAYS;
            let reading = trend + rng.range(-12, 12);
            let _ = write!(out, "\n{} Weigh-in\n", day.iso());
            postings(
                &mut out,
                &[("(body:weight)".into(), format!("= {} lb", tenths(reading)))],
            );
        }
        if let Some((kind, miles)) = run(day, &mut rng) {
            let _ = write!(out, "\n{} Run  ; type:{kind}\n", day.iso());
            postings(
                &mut out,
                &[("(fitness:run)".into(), format!("{} mi", tenths(miles)))],
            );
        }
        if let Some(a) = lift_day(day) {
            let template = match (a, Some(day) == last_a, Some(day) == last_b) {
                (true, true, _) => ", template:Lift A",
                (false, _, true) => ", template:Lift B",
                _ => "",
            };
            let label = if a { "A" } else { "B" };
            let _ = write!(out, "\n{} Lift  ; session:{label}{template}\n", day.iso());
            let picks: &[usize] = if a { &SESSION_A } else { &SESSION_B };
            let mut rows = Vec::new();
            for &i in picks {
                let (name, _, base, sets, reps) = EXERCISES[i];
                let weight = working_weight(base, age, &mut rng);
                let total = sets * reps;
                rows.push((
                    format!("(fitness:lift:{name}:reps)"),
                    format!("{total} rep  ; {sets}×{reps}"),
                ));
                rows.push((
                    format!("(fitness:lift:{name}:volume)"),
                    format!("{} lb", total * weight),
                ));
                rows.push((
                    format!("(fitness:lift:{name}:weight)"),
                    format!("= {weight} lb"),
                ));
            }
            postings(&mut out, &rows);
        }
    }
    out
}

/// A run on Tuesday, Thursday and Saturday (the long one), most weeks.
fn run(day: Day, rng: &mut Rng) -> Option<(&'static str, i64)> {
    match day.weekday() {
        2 | 4 if rng.chance(85) => {
            if rng.chance(30) {
                Some(("tempo", rng.range(40, 52)))
            } else {
                Some(("easy", rng.range(30, 45)))
            }
        }
        6 if rng.chance(80) => {
            if rng.chance(25) {
                Some(("trail", rng.range(55, 80)))
            } else {
                Some(("long", rng.range(65, 100)))
            }
        }
        _ => None,
    }
}

/// Lifting on Monday (A), Wednesday (B) and Friday (A): `Some(true)` for A.
/// The same answer for a day whatever else is drawn, so templates can be
/// found before the entries are written.
fn lift_day(day: Day) -> Option<bool> {
    let mut rng = Rng::day(SALT ^ 0x11F7, day.0);
    match day.weekday() {
        1 | 5 if rng.chance(85) => Some(true),
        3 if rng.chance(85) => Some(false),
        _ => None,
    }
}

/// A working weight: five pounds more every two weeks, with a deload week now
/// and then.
fn working_weight(base: i64, age: i64, rng: &mut Rng) -> i64 {
    let weight = base + age / 14 * 5;
    if rng.chance(8) { weight - 20 } else { weight }
}
