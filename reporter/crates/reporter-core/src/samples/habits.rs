//! The habits sample: a timedot file of daily checks and reading time, and
//! the journal that declares them and includes it. Half a year back from
//! today, with a streak running into today for most habits.

use std::fmt::Write as _;

use super::common::{Day, Rng, header};

const SALT: u64 = 0x4841_4249_5453; // "HABITS"

const DAYS: i64 = 26 * 7;

/// Habit, and how often it is done (percent of days).
const CHECKS: [(&str, u64); 4] = [
    ("meditate", 82),
    ("stretch", 70),
    ("floss", 88),
    ("journal", 55),
];

pub(crate) fn habits_journal(today: &str) -> String {
    let start = Day::of(today).minus(DAYS - 1);
    let mut out = header("Habits: what they are, and the goals.", today);
    let _ = write!(
        out,
        "\naccount habits:meditate   ; track: check\n\
         account habits:stretch    ; track: check\n\
         account habits:floss      ; track: check\n\
         account habits:journal    ; track: check\n\
         account habits:read       ; track: duration, file: habits.timedot\n\
         \n\
         ; Half an hour of reading a day.\n\
         ~ daily from {start}\n    (habits:read)  0.5\n\
         \n\
         include habits.timedot\n",
        start = start.iso()
    );
    out
}

pub(crate) fn habits_timedot(today: &str) -> String {
    let end = Day::of(today);
    let start = end.minus(DAYS - 1);
    let mut out = header(
        "Habits, one line per check (timedot: a number is hours, a dot a quarter hour).",
        today,
    );
    for day in start.through(end) {
        let mut rng = Rng::day(SALT, day.0);
        let recent = end.0 - day.0 < 9;
        let mut lines = String::new();
        for (name, percent) in CHECKS {
            // The last nine days are kept, so the sample opens on streaks
            // (journaling's lapses yesterday, to show a broken one).
            let done = if recent {
                !(name == "journal" && end.0 - day.0 == 1)
            } else {
                rng.chance(percent)
            };
            if done {
                let _ = writeln!(lines, "habits:{name:<9} 1");
            }
        }
        if rng.chance(75) || recent {
            let dots = rng.range(1, 4) as usize;
            let _ = writeln!(lines, "habits:read      {}", ".".repeat(dots));
        }
        if !lines.is_empty() {
            let _ = write!(out, "\n{}\n{lines}", day.iso());
        }
    }
    out
}
