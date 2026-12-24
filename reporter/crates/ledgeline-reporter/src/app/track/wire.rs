//! Track's wire shapes: a tracker with its Today card, and one entry.
//! Numbers travel as plain decimal strings (`"3.10"`), exact as the books
//! write them; the SPA divides for its rings and never rounds a value it
//! shows.

use std::collections::BTreeSet;
use std::path::Path;

use ledgeline_core::Dec;
use ledgeline_core::edit::render_dec;
use ledgeline_core::vault::{Vault, VaultPath};
use reporter_core::render::Better;
use reporter_core::track::summary::{Card, Entry};
use reporter_core::track::{Goals, Source, TagName, Tracker, Value};
use serde::Serialize;

use super::Places;

/// How many values a tag chip offers.
const CHIP_VALUES: usize = 8;

pub(super) fn plain(value: Dec) -> String {
    render_dec(value, '.')
}

/// A tracker as the Today list carries it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireTracker {
    journal: String,
    /// What to call that journal, when another tracks the same account.
    place: Option<String>,
    account: String,
    leaf: String,
    kind: &'static str,
    unit: Option<String>,
    /// `declared`, `inherited` or `inferred`.
    source: &'static str,
    /// `inherited from fitness`, `inferred from virtual postings`.
    source_note: Option<String>,
    better: Option<&'static str>,
    scale: Option<String>,
    from: Option<String>,
    /// The unit, when no `commodity` directive declares it.
    missing_commodity: Option<String>,
    chips: Vec<WireChip>,
    goals: Vec<WireGoal>,
    /// Said when goals of several periods stack.
    goal_warning: Option<String>,
    /// A level's `target:` and why hledger can't read it.
    target: Option<WireTarget>,
    card: Option<WireCard>,
    entries: usize,
}

/// Say which journal each tracker is in where another has the same account.
pub(super) fn name_places(trackers: &mut [WireTracker], places: &Places) {
    let accounts: Vec<String> = trackers.iter().map(|t| t.account.clone()).collect();
    for tracker in trackers {
        if accounts.iter().filter(|a| **a == tracker.account).count() > 1 {
            tracker.place = places.of(&tracker.journal).map(str::to_string);
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct WireChip {
    name: String,
    values: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireGoal {
    /// As written after `~`.
    period: String,
    /// Whether Reporter can change it (a period it writes).
    editable: bool,
    amount: String,
    unit: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WireTarget {
    value: String,
    note: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireCard {
    /// `day`, `week`, … ; none for a level.
    span: Option<&'static str>,
    /// `today`, `this week`, …
    label: Option<&'static str>,
    start: Option<String>,
    end: Option<String>,
    value: Option<String>,
    goal: Option<String>,
    goal_period: Option<String>,
    done: bool,
    today: Option<String>,
    last: Option<String>,
    streak: Option<WireStreak>,
    days: Vec<WireDay>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WireStreak {
    current: usize,
    best: usize,
    span: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct WireDay {
    date: String,
    value: Option<String>,
    done: bool,
    rest: bool,
}

fn wire_card(card: &Card) -> WireCard {
    WireCard {
        span: card.period.as_ref().map(|p| p.span.word()),
        label: card.period.as_ref().map(|p| p.span.current_label()),
        start: card.period.as_ref().map(|p| p.start.clone()),
        end: card.period.as_ref().map(|p| p.end.clone()),
        value: card.value.map(plain),
        goal: card.goal.map(plain),
        goal_period: card.goal_period.clone(),
        done: card.done,
        today: card.today.map(plain),
        last: card.last.clone(),
        streak: card.streak.map(|s| WireStreak {
            current: s.current,
            best: s.best,
            span: s.span.word(),
        }),
        days: card
            .days
            .iter()
            .map(|d| WireDay {
                date: d.date.clone(),
                value: d.value.map(plain),
                done: d.done,
                rest: d.rest,
            })
            .collect(),
    }
}

/// `tracker` with its card, goals, chips and whether its unit is declared.
pub(crate) fn wire_tracker(
    journal: &VaultPath,
    tracker: &Tracker,
    goals: &Goals,
    card: Option<&Card>,
    chips: &[TagName],
    declared: &BTreeSet<String>,
) -> WireTracker {
    let (source, source_note) = match &tracker.source {
        Source::Declared => ("declared", None),
        Source::Inherited { from } => ("inherited", Some(format!("inherited from {from}"))),
        Source::Inferred(evidence) => (
            "inferred",
            Some(format!("inferred from {}", evidence.phrase())),
        ),
    };
    WireTracker {
        place: None,
        journal: journal.to_string(),
        account: tracker.account.clone(),
        leaf: tracker.leaf().to_string(),
        kind: tracker.kind.name(),
        unit: tracker.unit.clone(),
        source,
        source_note,
        better: tracker.better.map(|b| match b {
            Better::Up => "up",
            Better::Down => "down",
        }),
        scale: tracker
            .scale
            .map(|s| format!("{}-{}", plain(s.min), plain(s.max))),
        from: tracker.from.clone(),
        missing_commodity: tracker
            .unit
            .as_ref()
            .filter(|u| !u.is_empty() && !declared.contains(*u))
            .cloned(),
        chips: chips
            .iter()
            .map(|chip| WireChip {
                name: chip.name.clone(),
                values: chip
                    .values
                    .iter()
                    .take(CHIP_VALUES)
                    .map(|v| v.value.clone())
                    .collect(),
            })
            .collect(),
        goals: goals
            .budgets
            .iter()
            .map(|g| WireGoal {
                period: g.period_text.clone(),
                editable: g.period.is_some(),
                amount: plain(g.amount),
                unit: g.unit.clone(),
            })
            .collect(),
        goal_warning: goals.warning.clone(),
        target: goals.target.as_ref().map(|t| WireTarget {
            value: plain(t.value),
            note: t.note,
        }),
        card: card.map(wire_card),
        entries: tracker.usage.postings,
    }
}

/// One entry: date, value, note, tags, where it is (root-relative file and
/// line) and, when it came from included CSV data, the rules that made it.
pub(crate) fn wire_entry(vault: &dyn Vault, entry: &Entry) -> serde_json::Value {
    let shown = |file: &Path| {
        vault
            .vault_path(file)
            .map(|p| p.to_string())
            .unwrap_or_else(|_| {
                file.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
    };
    serde_json::json!({
        "date": entry.date,
        "value": entry.value.map(plain),
        "unit": entry.unit,
        "note": entry.note,
        "tags": entry.tags.iter().map(|(n, v)| serde_json::json!({"name": n, "value": v})).collect::<Vec<_>>(),
        "file": shown(&entry.file),
        "line": entry.line,
        "rules": entry.rules.as_deref().map(shown),
    })
}

/// A quick-log value as words: `3.1 mi`, `done`, `09:00–10:30`.
pub(crate) fn wire_value(value: &Value, unit: Option<&str>) -> String {
    match value {
        Value::Check => "done".to_string(),
        Value::Number(n) => match unit.filter(|u| !u.is_empty()) {
            Some(unit) => format!("{} {unit}", plain(*n)),
            None => plain(*n),
        },
        Value::Span { start, end } => format!("{}–{}", clock(*start), clock(*end)),
    }
}

fn clock(seconds: u32) -> String {
    format!("{:02}:{:02}", seconds / 3600, seconds % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_words() {
        assert_eq!(wire_value(&Value::Check, Some("mi")), "done");
        assert_eq!(
            wire_value(&Value::Number(Dec::new(31, 1)), Some("mi")),
            "3.1 mi"
        );
        assert_eq!(wire_value(&Value::Number(Dec::new(4, 0)), None), "4");
        assert_eq!(
            wire_value(
                &Value::Span {
                    start: 9 * 3600,
                    end: 10 * 3600 + 1800
                },
                None
            ),
            "09:00–10:30"
        );
    }
}
