//! What setup writes besides the CSV: the journal with the accounts, their
//! trackers and goals, the rules, and a dashboard. All of it is the user's from
//! then on; nothing here is written over a file that is there.

use std::fmt::Write as _;

use super::data::{DATA, DataType, Units};
use super::{Feed, Setup};
use crate::render::Better;

/// The root of every account.
pub const ACCOUNT: &str = "health";
/// In the health folder.
pub const JOURNAL: &str = "health.journal";
pub const RULES: &str = "health.rules";
pub const DASHBOARD: &str = "health.md";
/// How the journal reads every year's CSV.
pub(super) const INCLUDE_CSV: &str = "include health-*.csv";

/// One year's data.
pub(super) fn csv(year: &str) -> String {
    format!("health-{year}.csv")
}

/// The rules hledger looks for beside it.
pub(super) fn csv_rules(year: &str) -> String {
    format!("health-{year}.csv.rules")
}

/// What is in that one.
pub(super) fn csv_rules_text() -> String {
    format!("include {RULES}\n")
}

/// Whether `name` is a file Reporter keeps writing: a year's data or its rules.
pub(super) fn is_csv_or_rules(name: &str) -> bool {
    is_csv(name.strip_suffix(".rules").unwrap_or(name))
}

/// Whether `name` is a year's data.
pub(super) fn is_csv(name: &str) -> bool {
    name.strip_prefix("health-")
        .and_then(|rest| rest.strip_suffix(".csv"))
        .is_some_and(|year| year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()))
}

fn chosen(data: &[&'static str]) -> impl Iterator<Item = &'static DataType> {
    DATA.iter().filter(move |d| data.contains(&d.id))
}

/// The `commodity` and `account` directives `data` needs.
pub(super) fn declarations(data: &[&'static str], units: Units) -> Vec<String> {
    let mut commodities: Vec<String> = Vec::new();
    let mut accounts: Vec<String> = Vec::new();
    for data in chosen(data) {
        for metric in data.metrics {
            let directive = metric.unit.directive(units);
            if !commodities.contains(&directive) {
                commodities.push(directive);
            }
        }
        for declared in data.trackers {
            let mut tags = match declared.kind {
                None => "track: none".to_string(),
                Some(kind) => format!("track: {kind}, unit: {}", declared.unit.symbol(units)),
            };
            match declared.better {
                Some(Better::Up) => tags.push_str(", better: up"),
                Some(Better::Down) => tags.push_str(", better: down"),
                None => {}
            }
            accounts.push(format!("account {ACCOUNT}:{}  ; {tags}", declared.account));
        }
    }
    commodities.extend(accounts);
    commodities
}

pub(super) fn journal(setup: &Setup, data: &[&'static str]) -> String {
    let mut out = String::from(
        "; Apple Health. Ledgeline Reporter on your iPhone keeps the CSV files beside this\n\
         ; one up to date; health.rules says how a row becomes an entry. This file is yours\n\
         ; to edit.\n\n\
         decimal-mark .\n\n",
    );
    let (accounts, commodities): (Vec<String>, Vec<String>) = declarations(data, setup.units)
        .into_iter()
        .partition(|line| line.starts_with("account "));
    for line in &commodities {
        out.push_str(line);
        out.push('\n');
    }
    let _ = write!(
        out,
        "\n; `track: none`: no cards in Metrics, except for the accounts that say otherwise.\n\
         account {ACCOUNT}  ; track: none\n"
    );
    for line in &accounts {
        out.push_str(line);
        out.push('\n');
    }
    let goals: Vec<(&str, u32, &str)> = [
        ("steps", setup.steps_goal, "steps"),
        ("exercise", setup.exercise_goal, "min"),
    ]
    .into_iter()
    .filter(|(id, _, _)| data.contains(id))
    .filter_map(|(id, goal, unit)| Some((id, goal.filter(|g| *g > 0)?, unit)))
    .collect();
    if !goals.is_empty() {
        out.push_str("\n; Goals.\n");
    }
    for (account, goal, unit) in goals {
        let _ = write!(out, "~ daily\n    ({ACCOUNT}:{account})  {goal} {unit}\n\n");
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    if setup.feed == Feed::Include {
        out.push_str(INCLUDE_CSV);
        out.push('\n');
    }
    out
}

/// The default rules: every choice's, so that ticking another needs no edit.
pub(super) fn rules(feed: Feed) -> String {
    let mut out = format!(
        "# How a row of the Apple Health CSV becomes an entry. Yours to edit: Ledgeline\n\
         # Reporter never writes over this file.\n\n\
         fields id, date, metric, value, unit, note\n\
         date-format %Y-%m-%d\n\
         decimal-mark .\n\
         {dedup}\n\
         description %metric\n\
         comment %note\n\
         account1 ({ACCOUNT}:%metric)\n\
         amount1 %value %unit\n\n\
         # Readings replace the one before them instead of adding up.\n\
         if\n",
        // A late row is older than the newest one imported.
        dedup = match feed {
            Feed::Include => "",
            Feed::Import => "dedup uid %id\n",
        }
    );
    for metric in DATA.iter().flat_map(|d| d.metrics).filter(|m| m.reading) {
        let _ = writeln!(out, "%metric ^{}$", metric.name.replace('*', "[^:]*"));
    }
    out.push_str(" amount1\n balance1 %value %unit\n");
    out
}

/// A block of the dashboard, and the choice it needs.
struct Panel {
    data: &'static str,
    /// Its place in the grid.
    area: &'static str,
    source: String,
    display: String,
}

/// The dashboard, on the journal called `journal` from its folder.
pub(super) fn dashboard(setup: &Setup, data: &[&'static str], journal: &str) -> String {
    let goal_line = |goal: Option<u32>| {
        goal.filter(|g| *g > 0)
            .map(|g| format!("\n  goal-line={g}"))
            .unwrap_or_default()
    };
    let goal = |goal: Option<u32>| {
        goal.filter(|g| *g > 0)
            .map(|g| format!("\n  goal={g}"))
            .unwrap_or_default()
    };
    let exercised = if setup.exercise_goal.is_some_and(|g| g > 0) {
        (" --budget", "\n  of=goal")
    } else {
        ("", "")
    };
    let panels = [
        Panel {
            data: "steps",
            area: "today",
            source: format!("bal {ACCOUNT}:steps -b today"),
            display: format!("Value\n  title=\"Steps today\"{}", goal(setup.steps_goal)),
        },
        Panel {
            data: "sleep",
            area: "asleep",
            source: format!("bal {ACCOUNT}:sleep --depth 2 -D -b \"30 days ago\""),
            display:
                "Average\n  title=\"Sleep, last 30 days\"\n  format=duration\n  skip-empty=yes"
                    .into(),
        },
        Panel {
            data: "exercise",
            area: "streak",
            source: format!(
                "bal {ACCOUNT}:exercise -D{} -b \"12 weeks ago\"",
                exercised.0
            ),
            display: format!(
                "Streak\n  title=\"Days exercised\"\n  show=both{}",
                exercised.1
            ),
        },
        Panel {
            data: "steps",
            area: "week",
            source: format!("bal {ACCOUNT}:steps -D -b \"6 days ago\""),
            display: format!(
                "Bar\n  title=\"Steps, last seven days\"{}",
                goal_line(setup.steps_goal)
            ),
        },
        Panel {
            data: "sleep",
            area: "nights",
            source: format!("bal {ACCOUNT}:sleep: -D -b \"13 days ago\""),
            display: "Bar\n  stacked\n  title=\"Nights, by stage\"\n  format=duration".into(),
        },
        Panel {
            data: "workouts",
            area: "workouts",
            source: format!("bal {ACCOUNT}:workout:.*:time -W -b \"12 weeks ago\""),
            display: "Bar\n  stacked\n  title=\"Workout minutes a week\"".into(),
        },
        Panel {
            data: "resting_hr",
            area: "heart",
            source: format!("bal {ACCOUNT}:resting_hr -D -H -b \"12 weeks ago\""),
            display: "Line\n  title=\"Resting heart rate\"".into(),
        },
    ];
    let shown: Vec<&Panel> = panels.iter().filter(|p| data.contains(&p.data)).collect();
    let (tiles, wide): (Vec<&Panel>, Vec<&Panel>) = shown
        .iter()
        .copied()
        .partition(|p| matches!(p.area, "today" | "asleep" | "streak"));
    let columns = tiles.len().max(1);
    let mut grid: Vec<String> = Vec::new();
    if !tiles.is_empty() {
        let row: Vec<&str> = tiles.iter().map(|p| p.area).collect();
        grid.push(format!("\"{}\"", row.join(" ")));
    }
    for panel in &wide {
        grid.push(format!("\"{}\"", vec![panel.area; columns].join(" ")));
    }
    let mut out = format!("---\ntype: report\ntitle: Health\njournal: {journal}\n");
    if !grid.is_empty() {
        let _ = writeln!(
            out,
            "grid-template: '{} / {}'",
            grid.join(" "),
            vec!["1fr"; columns].join(" ")
        );
    }
    out.push_str("---\n");
    if shown.is_empty() {
        out.push_str("\nThe figures you chose are in Metrics. Add blocks here for the ones you want to see.\n");
    }
    for (at, panel) in tiles.iter().chain(&wide).enumerate() {
        if at > 0 {
            out.push_str("\n---\n");
        }
        let _ = write!(
            out,
            "\n```ledgeline-report\n{}\n\n{}\n```\n",
            panel.source, panel.display
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_years_files_are_told_from_the_users() {
        for ours in ["health-2026.csv", "health-2026.csv.rules"] {
            assert!(is_csv_or_rules(ours), "{ours}");
        }
        for theirs in ["health.rules", "health-old.csv", "health-2026.csv.bak", "x"] {
            assert!(!is_csv_or_rules(theirs), "{theirs}");
        }
    }

    #[test]
    fn rules_hold_no_command() {
        let rules = rules(Feed::Include);
        assert!(!rules.contains("source") && !rules.contains('|'), "{rules}");
        assert!(rules.contains("%metric ^workout:[^:]*:hr_avg$\n"));
    }
}
