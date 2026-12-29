//! A tracker at a glance: its Today card ([`super::summary`]) as words and
//! positions, for a native widget to draw. Nothing is worked out here that
//! the card has already decided (its period, whether it is done, its streak);
//! this only says it.
//!
//! **Amounts** read `3.5 mi`, `$12.50`, `1h 30m`; a check due every day reads
//! `done`.
//!
//! **Toward the goal.** The share is what the Today card's ring shows: full
//! while a limit (`better: down`) is kept, less the further past it, and for
//! any other goal how much of it is there. A level's `target:` is reached from
//! the side `better:` says; with no direction, the share is how close it is.

use ledgeline_core::Dec;
use ledgeline_core::edit::render_dec;
use ledgeline_core::model::{AmountStyle, Journal};
use serde::Serialize;

use super::model::{Kind, Tracker};
use super::summary::{Card, DayDot, Span};
use crate::render::Better;
use crate::render::data::{abs, duration, px, quantity_text, sub, toward};
use crate::render::figure::{Dot, Tone, share};
use crate::render::meter_state;

/// A tracker as a widget shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Glance {
    /// The journal it is in, relative to the folder.
    pub journal: String,
    /// What to call that journal, when another tracks the same account.
    pub place: Option<String>,
    /// The account.
    pub account: String,
    /// Its last segment.
    pub label: String,
    /// `sum`, `level`, `check`, `duration`, `score` or `money`.
    pub kind: &'static str,
    /// What it counts in.
    pub unit: Option<String>,
    /// The favourite slot it is pinned to.
    pub pinned: Option<usize>,
    /// A money tracker's other account.
    pub from: Option<String>,
    /// The period's value (a level: its latest reading). None when nothing
    /// was logged.
    pub value: Option<String>,
    /// The same as a bare number.
    pub plain: Option<String>,
    /// `today`, `this week`, …; none for a level.
    pub period: Option<&'static str>,
    /// Its goal for the period, or a level's target.
    pub goal: Option<Toward>,
    /// Whether the period is done (never for a level). A check's is today,
    /// whatever its goal's period: that is what its button logs. Whether a
    /// weekly goal is met is [`Toward::met`].
    pub done: bool,
    /// What was logged today.
    pub today: Option<String>,
    /// The date of the latest entry.
    pub last: Option<String>,
    /// None for a level.
    pub streak: Option<Run>,
    /// The last seven days, oldest first.
    pub dots: Vec<DayGlance>,
}

/// How a tracker stands against its goal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Toward {
    /// The goal (`12 mi`).
    pub text: String,
    /// The same as a bare number.
    pub plain: String,
    /// The filled part of a ring, 0–1.
    pub share: f64,
    /// Whether it is met.
    pub met: bool,
    /// Where it stands (`8.5 mi to go`).
    pub words: String,
    /// The colour that goes with the words.
    pub tone: Tone,
}

/// A streak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Run {
    /// Back from now.
    pub current: usize,
    /// The longest.
    pub best: usize,
    /// `day`, `weeks`: agrees with [`Self::current`].
    pub unit: &'static str,
}

/// One of the last seven days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DayGlance {
    /// ISO date.
    pub day: String,
    /// Whether it counts. Only a daily goal judges a day; for anything else
    /// a day with an entry is done, and `missed` says nothing was logged.
    pub state: Dot,
    /// The day's value, or in words why there is none.
    pub text: String,
}

/// How a tracker's amounts are written.
struct Words<'a> {
    kind: Kind,
    unit: &'a str,
    style: Option<&'a AmountStyle>,
}

impl Words<'_> {
    fn amount(&self, value: Dec) -> String {
        // Hours have no unit (timedot) or `h` (timeclock).
        if self.kind == Kind::Duration && matches!(self.unit, "" | "h") {
            return duration(value);
        }
        quantity_text(value, self.unit, self.style)
    }

    /// One day's value: a check is done, however many times.
    fn day(&self, value: Dec) -> String {
        if self.kind == Kind::Check && !value.is_zero() {
            "done".to_string()
        } else {
            self.amount(value)
        }
    }
}

/// `tracker` (of `journal`, whose path is `path`) with its `card`, as a
/// widget shows it. Its place and its slot take the folder's other journals to
/// know: they are the caller's to fill in.
#[must_use]
pub fn glance(path: &str, journal: &Journal, tracker: &Tracker, card: &Card) -> Glance {
    let unit = tracker.unit.as_deref().unwrap_or("");
    let words = Words {
        kind: tracker.kind,
        unit,
        style: journal
            .commodity_styles
            .iter()
            .find(|(commodity, _)| commodity.0 == unit)
            .map(|(_, style)| style),
    };
    let span = card.period.as_ref().map(|p| p.span);
    let in_period = |value: Dec| {
        if span == Some(Span::Day) {
            words.day(value)
        } else {
            words.amount(value)
        }
    };
    Glance {
        journal: path.to_string(),
        place: None,
        account: tracker.account.clone(),
        label: tracker.leaf().to_string(),
        kind: tracker.kind.name(),
        unit: tracker.unit.clone(),
        pinned: None,
        from: tracker.from.clone(),
        value: card.value.map(in_period),
        plain: card.value.map(|v| render_dec(v, '.')),
        period: span.map(Span::current_label),
        goal: card.goal.map(|goal| match span {
            Some(span) => toward_goal(tracker, card, goal, span, &words),
            None => toward_target(tracker.better, card.value, goal, &words),
        }),
        done: if tracker.kind == Kind::Check {
            card.done_today()
        } else {
            card.done
        },
        today: card.today.map(|v| words.day(v)),
        last: card.last.clone(),
        streak: card.streak.map(|s| Run {
            current: s.current,
            best: s.best,
            unit: s.span.counted(s.current),
        }),
        dots: dots(&card.days, &words),
    }
}

/// A period's goal.
fn toward_goal(tracker: &Tracker, card: &Card, goal: Dec, span: Span, words: &Words<'_>) -> Toward {
    let up = |v: Dec| toward(v, goal);
    let logged = card.value.map(up);
    let (value, size) = (logged.unwrap_or_else(Dec::zero), up(goal));
    let better = tracker.better.unwrap_or(Better::Up);
    let met = card.done;
    let (filled, said) = match better {
        Better::Down => {
            let said = match value.cmp(&size) {
                std::cmp::Ordering::Less => {
                    format!("{} left", words.amount(sub(size, value)))
                }
                std::cmp::Ordering::Equal => "at the limit".to_string(),
                std::cmp::Ordering::Greater => {
                    format!("{} over", words.amount(sub(value, size)))
                }
            };
            let filled = match logged {
                None => 0.0,
                Some(v) if v <= size => 1.0,
                Some(v) => share(px(size), px(v)).unwrap_or(0.0),
            };
            (filled, said)
        }
        Better::Up => {
            let said = match (met, tracker.kind, span) {
                (true, Kind::Check, Span::Day) => "done".to_string(),
                (true, ..) => "goal met".to_string(),
                (false, Kind::Check, Span::Day) if value.is_zero() => "not yet".to_string(),
                (false, ..) => format!("{} to go", words.amount(sub(size, value))),
            };
            (share(px(value), px(size)).unwrap_or(1.0), said)
        }
    };
    // Saturday, for an `every weekday` goal.
    let resting = !met && span == Span::Day && card.days.last().is_some_and(|d| d.rest);
    let tone = match logged {
        None => Tone::None,
        Some(_) if resting => Tone::None,
        // A limit of nothing, kept.
        Some(_) if met && size.is_zero() => Tone::Good,
        Some(v) if v < Dec::zero() => Tone::None,
        Some(v) => Tone::of(meter_state(v, size, better).0),
    };
    Toward {
        text: words.amount(goal),
        plain: render_dec(goal, '.'),
        share: filled,
        met,
        words: if resting {
            "rest day".to_string()
        } else {
            said
        },
        tone,
    }
}

/// A level's target.
fn toward_target(
    better: Option<Better>,
    reading: Option<Dec>,
    target: Dec,
    words: &Words<'_>,
) -> Toward {
    let (text, plain) = (words.amount(target), render_dec(target, '.'));
    let Some(reading) = reading else {
        return Toward {
            text,
            plain,
            share: 0.0,
            met: false,
            words: "no reading yet".to_string(),
            tone: Tone::None,
        };
    };
    let met = match better {
        Some(Better::Up) => reading >= target,
        Some(Better::Down) => reading <= target,
        None => reading == target,
    };
    let (low, high) = if reading < target {
        (reading, target)
    } else {
        (target, reading)
    };
    let apart = words.amount(abs(sub(reading, target)));
    let said = match (met, better) {
        (true, _) => "target met".to_string(),
        (false, Some(_)) => format!("{apart} to go"),
        (false, None) if reading > target => format!("{apart} above target"),
        (false, None) => format!("{apart} below target"),
    };
    Toward {
        text,
        plain,
        share: if met {
            1.0
        } else {
            share(px(low), px(high)).unwrap_or(0.0)
        },
        met,
        words: said,
        tone: if met { Tone::Good } else { Tone::None },
    }
}

fn dots(days: &[DayDot], words: &Words<'_>) -> Vec<DayGlance> {
    let today = days.len().saturating_sub(1);
    days.iter()
        .enumerate()
        .map(|(at, day)| DayGlance {
            day: day.date.clone(),
            state: match day {
                DayDot { done: true, .. } => Dot::Done,
                DayDot { rest: true, .. } => Dot::Rest,
                _ if at == today => Dot::NotYet,
                _ => Dot::Missed,
            },
            text: match day.value {
                Some(value) => words.day(value),
                None if day.rest => "rest day".to_string(),
                None => "nothing logged".to_string(),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ledgeline_core::parse::parse_journal_in;
    use ledgeline_core::vault::{MemVault, VaultPath};
    use serde_json::json;

    use super::super::goals::goals;
    use super::super::model::Trackers;
    use super::super::summary::cards;
    use super::*;

    /// `account`'s glance in `text` as of each of `days`.
    fn on(text: &str, account: &str, days: &[&str]) -> Vec<Glance> {
        let vault = Arc::new(MemVault::new().with_file("main.journal", text));
        let journal = parse_journal_in(
            &*vault,
            &VaultPath::new("main.journal").unwrap(),
            &Default::default(),
        )
        .unwrap()
        .journal;
        let trackers = Trackers::read(&journal);
        let tracker = trackers.get(account).expect("a tracker");
        cards(&journal, tracker, &goals(&journal, tracker), days)
            .into_iter()
            .map(|card| glance("main.journal", &journal, tracker, &card.expect("a card")))
            .collect()
    }

    fn one(text: &str, account: &str, day: &str) -> Glance {
        on(text, account, &[day]).remove(0)
    }

    const RUNS: &str = "\
account fitness:run  ; track: sum, unit: mi

~ weekly
    (fitness:run)  12 mi

2026-12-15 run
    (fitness:run)  12 mi
2026-12-22 run
    (fitness:run)  3.5 mi
";

    #[test]
    fn a_weekly_goal_says_how_far_there_is_to_go() {
        // Wednesday.
        let run = one(RUNS, "fitness:run", "2026-12-23");
        let json = serde_json::to_value(&run).expect("JSON");
        assert_eq!(json["label"], "run");
        assert_eq!(
            (&json["value"], &json["plain"], &json["period"]),
            (&json!("3.5 mi"), &json!("3.5"), &json!("this week"))
        );
        assert_eq!(
            json["goal"],
            json!({"text": "12 mi", "plain": "12", "share": 0.2917, "met": false,
                   "words": "8.5 mi to go", "tone": "none"})
        );
        assert_eq!(
            json["streak"],
            json!({"current": 1, "best": 1, "unit": "week"})
        );
        assert_eq!(json["today"], json!(null));
        assert_eq!(json["last"], "2026-12-22");
        assert_eq!(
            json["dots"][5],
            json!({"day": "2026-12-22", "state": "done", "text": "3.5 mi"})
        );
        assert_eq!(
            json["dots"][6],
            json!({"day": "2026-12-23", "state": "notYet", "text": "nothing logged"})
        );
    }

    const READING: &str = "\
account habits:read  ; track: check

2026-12-30 read
    (habits:read)  1
2026-12-31 read
    (habits:read)  1
";

    #[test]
    fn a_check_done_today_is_not_yet_done_tomorrow() {
        let [today, tomorrow] = &on(READING, "habits:read", &["2026-12-31", "2027-01-01"])[..]
        else {
            panic!("two days");
        };
        assert!(today.done);
        assert_eq!(today.value.as_deref(), Some("done"));
        assert_eq!(today.streak.map(|s| (s.current, s.unit)), Some((2, "days")));
        assert_eq!(today.dots.last().map(|d| d.state), Some(Dot::Done));
        assert!(!tomorrow.done);
        assert_eq!((&tomorrow.value, &tomorrow.today), (&None, &None));
        assert_eq!(tomorrow.period, Some("today"));
        assert_eq!(tomorrow.streak.map(|s| s.current), Some(2));
        assert_eq!(tomorrow.dots.last().map(|d| d.state), Some(Dot::NotYet));
        assert_eq!(tomorrow.dots[5].state, Dot::Done);
    }

    #[test]
    fn a_weekly_check_is_done_by_the_day() {
        // Four days of a week whose goal is met; the next Monday starts over.
        let books = "\
account habits:vitamins  ; track: check

~ weekly
    (habits:vitamins)  3

2026-12-23
    (habits:vitamins)  1
2026-12-24
    (habits:vitamins)  1
2026-12-25
    (habits:vitamins)  1
2026-12-26
    (habits:vitamins)  1
2026-12-28
    (habits:vitamins)  1
";
        let days = ["2026-12-26", "2026-12-27", "2026-12-28", "2026-12-29"];
        let got: Vec<_> = on(books, "habits:vitamins", &days)
            .iter()
            .map(|g| {
                let today = g.dots.last().expect("today").state;
                (g.done, today, g.goal.as_ref().expect("a goal").met)
            })
            .collect();
        assert_eq!(
            got,
            [
                (true, Dot::Done, true),
                (false, Dot::NotYet, true),
                (true, Dot::Done, false),
                (false, Dot::NotYet, false),
            ]
        );
    }

    #[test]
    fn a_check_wanted_twice_a_day_is_done_after_the_second() {
        let books = |times: usize| {
            format!(
                "account habits:floss  ; track: check\n\n~ daily\n    (habits:floss)  2\n\n{}",
                "2026-12-28\n    (habits:floss)  1\n".repeat(times)
            )
        };
        assert!(!one(&books(1), "habits:floss", "2026-12-28").done);
        assert!(one(&books(2), "habits:floss", "2026-12-28").done);
    }

    #[test]
    fn a_limit_counts_down_and_then_over() {
        let books = |kcal: u32| {
            format!(
                "account food  ; track: sum, unit: kcal, better: down\n\n\
                 ~ daily\n    (food)  2000 kcal\n\n\
                 2026-12-23 lunch\n    (food)  {kcal} kcal\n"
            )
        };
        let goal = |kcal| {
            one(&books(kcal), "food", "2026-12-23")
                .goal
                .expect("a goal")
        };
        let under = goal(500);
        assert_eq!((under.words.as_str(), under.share), ("1500 kcal left", 1.0));
        assert_eq!((under.met, under.tone), (true, Tone::None));
        assert_eq!(goal(1600).tone, Tone::Warn);
        assert_eq!(goal(2000).words, "at the limit");
        let over = goal(2500);
        assert_eq!((over.words.as_str(), over.share), ("500 kcal over", 0.8));
        assert_eq!((over.met, over.tone), (false, Tone::Bad));
        // Nothing eaten yet.
        let none = one(&books(500), "food", "2026-12-24");
        assert_eq!(none.value, None);
        let goal = none.goal.expect("a goal");
        assert_eq!((goal.words.as_str(), goal.share), ("2000 kcal left", 0.0));
    }

    #[test]
    fn a_zero_limit_is_kept_or_broken() {
        let books = |count: u32| {
            format!(
                "account smoke  ; track: sum, better: down\n\n~ daily\n    (smoke)  0\n\n\
                 2026-12-23 x\n    (smoke)  {count}\n"
            )
        };
        let goal = |n| one(&books(n), "smoke", "2026-12-23").goal.expect("a goal");
        assert_eq!((goal(0).tone, goal(0).share), (Tone::Good, 1.0));
        assert_eq!((goal(3).tone, goal(3).share), (Tone::Bad, 0.0));
        assert_eq!(goal(3).words, "3 over");
    }

    #[test]
    fn income_goals_read_the_other_way_up() {
        let books = "\
account income:pay  ; track: money, from: assets:bank

~ monthly
    income:pay  $-4000
    assets:bank

2026-12-01 pay
    income:pay  $-1000.50
    assets:bank
";
        let pay = one(books, "income:pay", "2026-12-23");
        let goal = pay.goal.expect("a goal");
        assert_eq!(pay.value.as_deref(), Some("$-1000.50"));
        assert_eq!(goal.words, "$2999.50 to go");
        assert_eq!(goal.share, 0.2501);
        assert!(!goal.met);
    }

    #[test]
    fn a_weekday_goal_rests_at_the_weekend() {
        let books = "\
account habits:stretch  ; track: check

~ every weekday
    (habits:stretch)  1

2026-12-18 x
    (habits:stretch)  1
";
        // 2026-12-19 is a Saturday.
        let rest = one(books, "habits:stretch", "2026-12-19");
        let goal = rest.goal.expect("a goal");
        assert_eq!((goal.words.as_str(), goal.tone), ("rest day", Tone::None));
        assert_eq!(rest.streak.map(|s| s.current), Some(1));
        let last = rest.dots.last().expect("today");
        assert_eq!((last.state, last.text.as_str()), (Dot::Rest, "rest day"));
        let monday = one(books, "habits:stretch", "2026-12-21");
        assert_eq!(monday.goal.expect("a goal").words, "not yet");
    }

    #[test]
    fn a_level_goes_toward_its_target_from_its_side() {
        let books = |better: &str| {
            format!(
                "account body:weight  ; track: level, unit: lb, target: 172{better}\n\n\
                 2026-12-20 x\n    (body:weight)  0 = 180.5 lb\n"
            )
        };
        let level = one(&books(", better: down"), "body:weight", "2026-12-23");
        assert_eq!(level.value.as_deref(), Some("180.5 lb"));
        assert_eq!((level.period, level.streak), (None, None));
        assert_eq!(level.last.as_deref(), Some("2026-12-20"));
        let goal = level.goal.expect("a target");
        assert_eq!((goal.words.as_str(), goal.share), ("8.5 lb to go", 0.9529));
        assert!(!goal.met);
        let up = one(&books(", better: up"), "body:weight", "2026-12-23");
        let goal = up.goal.expect("a target");
        assert_eq!((goal.words.as_str(), goal.met), ("target met", true));
        assert_eq!(goal.tone, Tone::Good);
        let plain = one(&books(""), "body:weight", "2026-12-23");
        assert_eq!(plain.goal.expect("a target").words, "8.5 lb above target");
        let before = one(&books(""), "body:weight", "2026-12-01");
        assert_eq!(before.value, None);
        assert_eq!(before.goal.expect("a target").words, "no reading yet");
    }

    #[test]
    fn hours_read_as_hours() {
        let books = "\
account work  ; track: duration, unit: h

2026-12-23 x
    (work)  1.5 h
";
        let work = one(books, "work", "2026-12-23");
        assert_eq!(work.value.as_deref(), Some("1h 30m"));
        assert_eq!(work.plain.as_deref(), Some("1.5"));
        assert!(work.goal.is_none());
    }

    #[test]
    fn a_tracker_with_no_entries_has_no_value() {
        let mood = one(
            "account mood  ; track: score, unit: pts\n",
            "mood",
            "2026-12-31",
        );
        assert_eq!((mood.value, mood.last), (None, None));
        assert_eq!(mood.streak.map(|s| (s.current, s.best)), Some((0, 0)));
        assert_eq!(mood.dots.len(), 7);
    }
}
