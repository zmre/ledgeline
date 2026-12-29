//! What the Track area's Today cards show: a tracker's value
//! for its period against its goal, its streak, the last seven days, and its
//! recent entries. Read from the parsed journal, no hledger and no clock
//! (today is the caller's), so the same numbers come out on iOS.
//!
//! | Kind | A day's or period's value |
//! | --- | --- |
//! | sum, duration, money | the entries' total |
//! | check | the entries' total (1 a day when done) |
//! | score | the entries' mean |
//! | level | the latest reading (a balance assertion or assignment, else the running total) |
//!
//! **The card's period** is its goal's (the first `~` goal Reporter can
//! read that applies today, when the rule has `from` or `to` dates; goals of
//! other periods stack in hledger and the card says so through
//! [`Goals::warning`]). With no goal: a check is daily; sum, duration, money
//! and score are weekly (Monday first); a level has no period, only its
//! latest reading.
//!
//! **Done.** With a goal, a period is done when its value reaches the goal
//! (at most the goal, with something logged, when `better: down`). A negative
//! goal (income or a liability, written the way hledger's budgets write it)
//! is reached by going further below zero. With none,
//! when anything was logged (a correction that nets to 0 isn't; a score of 0
//! is). `every weekday` goals make Saturday and Sunday
//! rest days: neither counted nor breaking a streak.
//!
//! **Streaks** count done periods back from the current one. The current
//! period counts when it is done and doesn't break the streak when it isn't
//! yet (the renderer's Streak rule). The best streak is the longest run since
//! the first entry. Each past period (and each past day's dot) is judged by
//! the goal it had, as `hledger bal --budget` gives it, so raising a goal with
//! `from` and `to` dates keeps the streak earned under the old one. One with
//! no goal of the card's length is done when anything was logged.
//!
//! Entries and goals in a commodity other than the tracker's unit are left
//! out; bare numbers always count. A time file holds hours, so a duration
//! tracker in minutes reads its entries there as minutes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ledgeline_core::Dec;
use ledgeline_core::model::{Journal, PeriodExpr, Posting, Transaction};

use super::entry::hours_in_unit;
use super::goals::{Goal, GoalPeriod, Goals};
use super::model::{Kind, Tracker, posting_date};
use crate::render::Better;
use crate::render::data::meets;
use crate::render::dates::{Day, days_in_month};

/// How many days the dots show.
pub const DOTS: usize = 7;

/// The most periods a best streak looks back over (about 27 years of days):
/// a bound, not a rule anyone meets.
const MAX_PERIODS: usize = 10_000;

/// The length of a card's period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    /// A day.
    Day,
    /// A week, Monday first.
    Week,
    /// A calendar month.
    Month,
    /// A calendar quarter.
    Quarter,
    /// A calendar year.
    Year,
}

impl Span {
    /// `day`, `week`, …
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Quarter => "quarter",
            Self::Year => "year",
        }
    }

    /// `count` of them: `day` for one, else `days`.
    #[must_use]
    pub fn counted(self, count: usize) -> &'static str {
        match (self, count) {
            (one, 1) => one.word(),
            (Self::Day, _) => "days",
            (Self::Week, _) => "weeks",
            (Self::Month, _) => "months",
            (Self::Quarter, _) => "quarters",
            (Self::Year, _) => "years",
        }
    }

    /// `today`, `this week`, …
    #[must_use]
    pub fn current_label(self) -> &'static str {
        match self {
            Self::Day => "today",
            Self::Week => "this week",
            Self::Month => "this month",
            Self::Quarter => "this quarter",
            Self::Year => "this year",
        }
    }

    fn of(period: GoalPeriod) -> Self {
        match period {
            GoalPeriod::Every(PeriodExpr::Daily) | GoalPeriod::Weekdays => Self::Day,
            GoalPeriod::Every(PeriodExpr::Weekly) => Self::Week,
            GoalPeriod::Every(PeriodExpr::Monthly) => Self::Month,
            GoalPeriod::Every(PeriodExpr::Quarterly) => Self::Quarter,
            GoalPeriod::Every(PeriodExpr::Yearly) => Self::Year,
        }
    }

    /// The first day of the period holding `day`.
    fn start(self, day: Day) -> Day {
        let (y, m, _) = day.ymd();
        match self {
            Self::Day => day,
            Self::Week => day.plus(-i64::from(day.weekday())),
            Self::Month => Day::from_ymd(y, m, 1),
            Self::Quarter => Day::from_ymd(y, (m - 1) / 3 * 3 + 1, 1),
            Self::Year => Day::from_ymd(y, 1, 1),
        }
    }

    /// The first day of the period after the one starting at `start`.
    fn next(self, start: Day) -> Day {
        match self {
            Self::Day => start.plus(1),
            Self::Week => start.plus(7),
            Self::Month => start.next_month(),
            Self::Quarter => start.next_month().next_month().next_month(),
            Self::Year => {
                let (y, _, _) = start.ymd();
                Day::from_ymd(y + 1, 1, 1)
            }
        }
    }

    /// The first day of the period before the one starting at `start`.
    fn previous(self, start: Day) -> Day {
        self.start(start.plus(-1))
    }

    /// The day in the period starting at `start` that `day` is in its own:
    /// the same weekday, or the same day of the same month in the quarter or
    /// year (a shorter month's last).
    fn same_day(self, day: Day, start: Day) -> Day {
        if matches!(self, Self::Day | Self::Week) {
            return start.plus(day.0 - self.start(day).0);
        }
        let (_, month, date) = day.ymd();
        let (_, first_month, _) = self.start(day).ymd();
        let (year, start_month, _) = start.ymd();
        let month = start_month + month - first_month;
        Day::from_ymd(year, month, date.min(days_in_month(year, month)))
    }
}

/// A card's period: `[start, end)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    /// Its length.
    pub span: Span,
    /// The first day, ISO.
    pub start: String,
    /// The day after the last, ISO.
    pub end: String,
}

/// One of the last seven days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayDot {
    /// ISO date.
    pub date: String,
    /// That day's value; `None` when nothing was logged (a level: no reading).
    pub value: Option<Dec>,
    /// Whether the day counts as done (see the [module docs](self)).
    pub done: bool,
    /// A rest day (`every weekday` goals: Saturday and Sunday).
    pub rest: bool,
}

/// Consecutive done periods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Streak {
    /// Back from the current period (which counts only when done).
    pub current: usize,
    /// The longest run since the first entry.
    pub best: usize,
    /// What a step is.
    pub span: Span,
}

/// What a Today card shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// The current period; `None` for a level.
    pub period: Option<Period>,
    /// The period's value (a level: its latest reading); `None` when nothing
    /// was logged in it.
    pub value: Option<Dec>,
    /// The goal for the period (a level: its `target:`).
    pub goal: Option<Dec>,
    /// The goal's period as written (`weekly`, `every weekday`).
    pub goal_period: Option<String>,
    /// Whether the period is done.
    pub done: bool,
    /// Today's value.
    pub today: Option<Dec>,
    /// The latest reading's date (a level), else the latest entry's.
    pub last: Option<String>,
    /// `None` for a level.
    pub streak: Option<Streak>,
    /// The last [`DOTS`] days, oldest first, today last.
    pub days: Vec<DayDot>,
}

/// One logged entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// ISO date.
    pub date: String,
    /// The amount (a level: the reading).
    pub value: Option<Dec>,
    /// Its commodity (empty for a bare number).
    pub unit: String,
    /// The transaction's description (a timedot line's comment).
    pub note: String,
    /// The posting's own tags, then the transaction's.
    pub tags: Vec<(String, String)>,
    /// The file it is in (the parser's key).
    pub file: PathBuf,
    /// Its first line in that file, 1-based.
    pub line: u32,
    /// For an entry made from included CSV data, the rules file that made it.
    /// It is read-only.
    pub rules: Option<PathBuf>,
}

/// What one day's entries add up to.
#[derive(Debug, Clone, Copy)]
struct Tally {
    sum: Dec,
    count: u32,
    /// A level's reading at the end of the day (`sum` is then unused).
    reading: Option<Dec>,
}

/// Every day the tracker has entries on, from its postings (the account and
/// its subaccounts; generated postings left out).
struct Days {
    kind: Kind,
    by_day: BTreeMap<Day, Tally>,
}

fn counts(tracker: &Tracker, posting: &Posting) -> bool {
    let account = posting.account.0.as_str();
    posting.generated.is_none()
        && account
            .strip_prefix(tracker.account.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// One of a tracker's postings.
struct Posted<'a> {
    txn: &'a Transaction,
    posting: &'a Posting,
    day: Day,
    /// A time file's hours in the tracker's unit of time.
    time: Option<Dec>,
}

/// The entries in `journal` that belong to `tracker`, in date order (file
/// order within a date).
fn postings<'a>(journal: &'a Journal, tracker: &'a Tracker) -> Vec<Posted<'a>> {
    let written = journal.transactions.iter().map(|txn| (txn, false));
    let timed = journal.time_transactions.iter().map(|txn| (txn, true));
    let mut out: Vec<Posted<'_>> = written
        .chain(timed)
        .flat_map(|(txn, timed)| {
            txn.postings
                .iter()
                .filter(|p| counts(tracker, p))
                .filter_map(move |posting| {
                    let hours = posting.amounts.first().filter(|_| timed);
                    Some(Posted {
                        txn,
                        posting,
                        day: Day::parse(posting_date(txn, posting))?,
                        time: hours.and_then(|h| hours_in_unit(tracker, h.quantity)),
                    })
                })
        })
        .collect();
    out.sort_by_key(|posted| posted.day);
    out
}

/// The quantity a posting adds, in the tracker's unit (bare numbers always).
fn quantity(tracker: &Tracker, posting: &Posting) -> Option<Dec> {
    posting
        .amounts
        .iter()
        .filter(|a| tracker.counts_in(&a.commodity.0))
        .try_fold(None::<Dec>, |acc, a| {
            Some(Some(acc.unwrap_or(Dec::zero()).add(a.quantity).ok()?))
        })
        .flatten()
}

/// What a posting records: the quantity it adds, or a level's reading after
/// it, with `running` the reading before it. `None` when none of it is in
/// the tracker's unit.
fn recorded(tracker: &Tracker, posted: &Posted<'_>, running: &mut Dec) -> Option<Dec> {
    let posting = posted.posting;
    let amount = posted.time.or_else(|| quantity(tracker, posting));
    if tracker.kind != Kind::Level {
        return amount;
    }
    *running = match &posting.balance_assertion {
        Some(assertion) => tracker
            .counts_in(&assertion.amount.commodity.0)
            .then_some(assertion.amount.quantity)?,
        None => running.add(amount?).unwrap_or(*running),
    };
    Some(*running)
}

impl Days {
    fn read(journal: &Journal, tracker: &Tracker) -> Self {
        let mut by_day: BTreeMap<Day, Tally> = BTreeMap::new();
        let mut running = Dec::zero();
        for posted in postings(journal, tracker) {
            let Some(value) = recorded(tracker, &posted, &mut running) else {
                continue;
            };
            let tally = by_day.entry(posted.day).or_insert(Tally {
                sum: Dec::zero(),
                count: 0,
                reading: None,
            });
            if tracker.kind == Kind::Level {
                tally.reading = Some(value);
            } else {
                tally.sum = tally.sum.add(value).unwrap_or(tally.sum);
            }
            tally.count += 1;
        }
        Self {
            kind: tracker.kind,
            by_day,
        }
    }

    /// The value over `[start, end)`: total, mean (score) or the last
    /// reading (level). `None` when nothing was logged.
    fn value(&self, start: Day, end: Day) -> Option<Dec> {
        let range = self.by_day.range(start..end);
        match self.kind {
            Kind::Level => range.filter_map(|(_, t)| t.reading).next_back(),
            Kind::Score => {
                let (sum, count) = range.fold((Dec::zero(), 0u32), |(sum, count), (_, t)| {
                    (sum.add(t.sum).unwrap_or(sum), count + t.count)
                });
                (count > 0).then(|| {
                    sum.div(Dec::new(i128::from(count), 0), 2)
                        .map_or(sum, |(mean, _)| mean.normalized())
                })
            }
            _ => {
                let mut any = false;
                let total = range.fold(Dec::zero(), |acc, (_, t)| {
                    any = true;
                    acc.add(t.sum).unwrap_or(acc)
                });
                any.then_some(total)
            }
        }
    }

    fn first(&self) -> Option<Day> {
        self.by_day.keys().next().copied()
    }

    /// The last day with an entry, up to `today`.
    fn last(&self, today: Day) -> Option<Day> {
        self.by_day.range(..=today).next_back().map(|(day, _)| *day)
    }
}

/// What makes a period done.
#[derive(Clone, Copy)]
struct Rule {
    goal: Option<Dec>,
    better: Option<Better>,
    weekdays: bool,
    /// Any entry is done, even a 0 (a score's lowest).
    any_entry: bool,
}

impl Rule {
    fn done(&self, value: Option<Dec>) -> bool {
        match (value, self.goal) {
            (None, _) => false,
            (Some(value), None) => self.any_entry || !value.is_zero(),
            (Some(value), Some(goal)) => meets(value, goal, self.better),
        }
    }

    /// The rule for the past `span` starting at `start`: the goal it had.
    fn of_past(tracker: &Tracker, goals: &Goals, span: Span, start: Day) -> Self {
        let goal = first_goal(tracker, goals, |goal, period| {
            Span::of(period) == span && falls_in(goal, span, start)
        });
        Self {
            goal: goal.map(|(.., amount)| amount),
            better: tracker.better,
            weekdays: goal.is_some_and(|(period, ..)| period == GoalPeriod::Weekdays),
            any_entry: tracker.kind == Kind::Score,
        }
    }

    fn rest(&self, span: Span, day: Day) -> bool {
        self.weekdays && span == Span::Day && day.weekday() >= 5
    }
}

/// Whether `goal`, which recurs every `span`, falls in the period starting at
/// `start`. hledger places a goal on the day its `from` is in each period
/// (the first day, with no `from`), up to its `to`.
fn falls_in(goal: &Goal, span: Span, start: Day) -> bool {
    let date = |text: &Option<String>| text.as_deref().and_then(Day::parse);
    let from = date(&goal.from);
    let day = from.map_or(start, |from| span.same_day(from, start));
    from.is_none_or(|from| from <= day) && date(&goal.to).is_none_or(|to| day < to)
}

/// The goal in force on `today`: the first of `goals` that applies then, is
/// in the tracker's unit and recurs every period `wanted` takes, with its
/// amount and those of the others of its period, which hledger adds.
pub(super) fn goal_in_force<'a>(
    tracker: &Tracker,
    goals: &'a Goals,
    today: Day,
    wanted: impl Fn(GoalPeriod) -> bool,
) -> Option<(GoalPeriod, &'a Goal, Dec)> {
    let (day, tomorrow) = (today.iso(), today.plus(1).iso());
    first_goal(tracker, goals, |goal, period| {
        goal.applies(&day, &tomorrow) && wanted(period)
    })
}

/// The first of `goals` in the tracker's unit that `wanted` takes, with its
/// amount and those of the others it takes of its period.
fn first_goal<'a>(
    tracker: &Tracker,
    goals: &'a Goals,
    wanted: impl Fn(&Goal, GoalPeriod) -> bool,
) -> Option<(GoalPeriod, &'a Goal, Dec)> {
    let current: Vec<(GoalPeriod, &Goal)> = goals
        .budgets
        .iter()
        .filter(|g| tracker.counts_in(g.unit.as_deref().unwrap_or("")))
        .filter_map(|g| Some((g.recurring.filter(|p| wanted(g, *p))?, g)))
        .collect();
    let &(period, goal) = current.first()?;
    let amount = current
        .iter()
        .filter(|(p, _)| *p == period)
        .fold(Dec::zero(), |acc, (_, g)| acc.add(g.amount).unwrap_or(acc));
    Some((period, goal, amount))
}

/// The card's period and goal: the goal in force, else the kind's default
/// (see the [module docs](self)).
fn plan(
    tracker: &Tracker,
    goals: &Goals,
    today: Day,
) -> (Option<Span>, Option<Dec>, Option<String>, bool) {
    if let Some((period, goal, amount)) = goal_in_force(tracker, goals, today, |_| true) {
        // The dates of a dated goal aren't part of how often it recurs.
        let words = match goal.period {
            Some(_) => goal.period_text.clone(),
            None => period.words().to_string(),
        };
        return (
            Some(Span::of(period)),
            Some(amount),
            Some(words),
            period == GoalPeriod::Weekdays,
        );
    }
    let span = match tracker.kind {
        Kind::Level => None,
        Kind::Check => Some(Span::Day),
        Kind::Sum | Kind::Duration | Kind::Money | Kind::Score => Some(Span::Week),
    };
    (span, None, None, false)
}

/// `tracker`'s card in `journal` as of `today` (ISO). `None` when `today`
/// isn't a date.
#[must_use]
pub fn card(journal: &Journal, tracker: &Tracker, goals: &Goals, today: &str) -> Option<Card> {
    cards(journal, tracker, goals, &[today]).pop().flatten()
}

impl Card {
    /// Whether today's dot is filled. [`Self::done`] is the whole period's:
    /// with a weekly goal, that is the week.
    #[must_use]
    pub fn done_today(&self) -> bool {
        self.days.last().is_some_and(|day| day.done)
    }
}

/// [`card`] as of each of `days`, reading the postings once.
#[must_use]
pub fn cards(
    journal: &Journal,
    tracker: &Tracker,
    goals: &Goals,
    days: &[&str],
) -> Vec<Option<Card>> {
    let entries = Days::read(journal, tracker);
    days.iter()
        .map(|day| card_on(&entries, tracker, goals, Day::parse(day)?))
        .collect()
}

fn card_on(days: &Days, tracker: &Tracker, goals: &Goals, today: Day) -> Option<Card> {
    let (span, goal, goal_period, weekdays) = plan(tracker, goals, today);
    let rule = Rule {
        goal,
        better: tracker.better,
        weekdays,
        any_entry: tracker.kind == Kind::Score,
    };
    let dots = (0..DOTS)
        .rev()
        .map(|back| {
            let day = today.plus(-i64::try_from(back).unwrap_or(0));
            let value = days.value(day, day.plus(1));
            // A daily goal judges the dots; a longer one doesn't.
            let rule = match span {
                Some(Span::Day) if day == today => rule,
                Some(Span::Day) => Rule::of_past(tracker, goals, Span::Day, day),
                _ => Rule { goal: None, ..rule },
            };
            DayDot {
                date: day.iso(),
                value,
                done: rule.done(value) || (tracker.kind == Kind::Level && value.is_some()),
                rest: rule.rest(Span::Day, day),
            }
        })
        .collect();
    let today_value = days.value(today, today.plus(1));
    let Some(span) = span else {
        // A level: its latest reading, against its target.
        return Some(Card {
            period: None,
            value: days.value(Day(i64::MIN / 2), today.plus(1)),
            goal: tracker.target,
            goal_period: None,
            done: false,
            today: today_value,
            last: days.last(today).map(Day::iso),
            streak: None,
            days: dots,
        });
    };
    let start = span.start(today);
    let end = span.next(start);
    let value = days.value(start, end);
    Some(Card {
        period: Some(Period {
            span,
            start: start.iso(),
            end: end.iso(),
        }),
        value,
        goal,
        goal_period,
        done: rule.done(value),
        today: today_value,
        last: days.last(today).map(Day::iso),
        streak: Some(streak(days, span, start, |period| {
            if period == start {
                rule
            } else {
                Rule::of_past(tracker, goals, span, period)
            }
        })),
        days: dots,
    })
}

/// Done periods back from the one starting at `current`, and the best run,
/// each judged by `rule_of` its start.
fn streak(days: &Days, span: Span, current: Day, rule_of: impl Fn(Day) -> Rule) -> Streak {
    let Some(first) = days.first().map(|d| span.start(d)) else {
        return Streak {
            current: 0,
            best: 0,
            span,
        };
    };
    // Oldest to newest: each period done, rest, or missed.
    let mut periods: Vec<(bool, bool)> = Vec::new();
    let mut start = current;
    while start >= first && periods.len() < MAX_PERIODS {
        let end = span.next(start);
        let rule = rule_of(start);
        periods.push((rule.done(days.value(start, end)), rule.rest(span, start)));
        start = span.previous(start);
    }
    periods.reverse();
    let last = periods.len().saturating_sub(1);
    let mut run = 0;
    let mut best = 0;
    for (at, (done, rest)) in periods.iter().enumerate() {
        if *done {
            run += 1;
            best = best.max(run);
        } else if !*rest && at != last {
            run = 0;
        }
    }
    Streak {
        current: run,
        best,
        span,
    }
}

/// `tracker`'s latest `limit` entries in `journal`, newest first.
#[must_use]
pub fn recent(journal: &Journal, tracker: &Tracker, limit: usize) -> Vec<Entry> {
    let mut running = Dec::zero();
    let all: Vec<Entry> = postings(journal, tracker)
        .into_iter()
        .map(|posted| {
            let value = recorded(tracker, &posted, &mut running);
            let Posted {
                txn,
                posting,
                day,
                time,
            } = posted;
            let unit = time
                .and(tracker.unit.clone())
                .or_else(|| posting.amounts.first().map(|a| a.commodity.0.clone()))
                .or_else(|| {
                    posting
                        .balance_assertion
                        .as_ref()
                        .map(|b| b.amount.commodity.0.clone())
                })
                .unwrap_or_default();
            let mut tags: Vec<(String, String)> = Vec::new();
            for (name, tag_value) in posting.tags.iter().chain(&txn.tags) {
                if !name.starts_with('_') && !tags.iter().any(|(n, v)| n == name && v == tag_value)
                {
                    tags.push((name.clone(), tag_value.clone()));
                }
            }
            Entry {
                date: day.iso(),
                value,
                unit,
                note: txn.description.clone(),
                tags,
                file: txn.source_file.clone(),
                line: txn.source_span.0.line,
                rules: journal
                    .csv_data(&txn.source_file)
                    .and_then(|data| data.rules.clone()),
            }
        })
        .collect();
    all.into_iter().rev().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ledgeline_core::parse::parse_journal_in;
    use ledgeline_core::vault::{MemVault, VaultPath};

    use super::*;
    use crate::track::Trackers;
    use crate::track::goals::goals;

    fn books(text: &str) -> Journal {
        let vault = Arc::new(MemVault::new().with_file("main.journal", text));
        parse_journal_in(
            &*vault,
            &VaultPath::new("main.journal").unwrap(),
            &Default::default(),
        )
        .unwrap()
        .journal
    }

    fn card_of(text: &str, account: &str, today: &str) -> Card {
        let journal = books(text);
        let trackers = Trackers::read(&journal);
        let tracker = trackers.get(account).expect("a tracker");
        card(&journal, tracker, &goals(&journal, tracker), today).expect("a card")
    }

    const RUNS: &str = "\
commodity 1.0 mi
account fitness:run  ; track: sum, unit: mi

~ weekly
    (fitness:run)  10 mi

2026-11-24 run
    (fitness:run)  6 mi
2026-11-26 run
    (fitness:run)  5 mi
2026-12-01 run
    (fitness:run)  4 mi
2026-12-03 run
    (fitness:run)  3.5 mi
";

    #[test]
    fn a_weekly_goal_sets_the_period_and_the_streak() {
        // Thursday 2026-12-03: this week (from Monday 30 Nov) has 7.5 of 10.
        let card = card_of(RUNS, "fitness:run", "2026-12-03");
        let period = card.period.clone().expect("a period");
        assert_eq!(
            (period.span, period.start.as_str(), period.end.as_str()),
            (Span::Week, "2026-11-30", "2026-12-07")
        );
        assert_eq!(card.value, Some(Dec::new(75, 1)));
        assert_eq!(card.goal, Some(Dec::new(10, 0)));
        assert_eq!(card.goal_period.as_deref(), Some("weekly"));
        assert!(!card.done);
        // Last week was done (11 mi); this one isn't yet and doesn't break it.
        assert_eq!(card.streak.map(|s| (s.current, s.best)), Some((1, 1)));
        assert_eq!(card.today, Some(Dec::new(35, 1)));
        assert_eq!(card.days.len(), DOTS);
        assert_eq!(
            card.days.last().map(|d| d.date.as_str()),
            Some("2026-12-03")
        );
        // A weekly goal doesn't judge days: any entry is a done dot.
        let done: Vec<bool> = card.days.iter().map(|d| d.done).collect();
        assert_eq!(done, [false, false, false, false, true, false, true]);
    }

    #[test]
    fn a_goal_with_dates_is_read_while_it_applies() {
        let text = "\
account fitness:run  ; track: sum

~ weekly from 2026-06-01 to 2026-11-30
    (fitness:run)  5

~ weekly from 2026-11-30
    (fitness:run)  10

2026-11-24 run
    (fitness:run)  6
2026-12-01 run
    (fitness:run)  4
";
        let goal = |today| {
            let card = card_of(text, "fitness:run", today);
            (card.goal, card.goal_period)
        };
        let weekly = Some("weekly".to_string());
        assert_eq!(
            goal("2026-12-03"),
            (Some(Dec::new(10, 0)), weekly.clone()),
            "the goal in force, not both added"
        );
        assert_eq!(goal("2026-11-26"), (Some(Dec::new(5, 0)), weekly));
        assert_eq!(goal("2026-05-20"), (None, None), "before either starts");
    }

    /// `text`'s streak for `fitness:run` on Sunday 2026-12-27.
    fn run_streak(text: &str) -> (usize, usize) {
        let card = card_of(text, "fitness:run", "2026-12-27");
        card.streak.map(|s| (s.current, s.best)).expect("a streak")
    }

    /// Weeks of 6, 6, 6, 11, 11 and 11, the last one this week.
    const SIX_WEEKS: &str = "
2026-11-17 run
    (fitness:run)  6
2026-11-24 run
    (fitness:run)  6
2026-12-01 run
    (fitness:run)  6
2026-12-08 run
    (fitness:run)  11
2026-12-15 run
    (fitness:run)  11
2026-12-22 run
    (fitness:run)  11
";

    #[test]
    fn a_streak_judges_each_week_by_the_goal_it_had() {
        let with = |goals: &str| {
            run_streak(&format!(
                "account fitness:run  ; track: sum\n\n{goals}\n{SIX_WEEKS}"
            ))
        };
        let raised = "~ weekly from 2026-06-01 to 2026-12-07\n    (fitness:run)  5\n\n\
                      ~ weekly from 2026-12-07\n    (fitness:run)  10\n";
        assert_eq!(with(raised), (6, 6), "every week met its own goal");
        let missed = raised.replace("  5\n", "  7\n");
        assert_eq!(with(&missed), (3, 3), "the first three missed theirs");
        // One goal with no dates is every week's.
        assert_eq!(with("~ weekly\n    (fitness:run)  10\n"), (3, 3));
        // Before the first goal, and between two, anything logged counts.
        let later = "~ weekly from 2026-12-07\n    (fitness:run)  10\n";
        assert_eq!(with(later), (6, 6));
        let ended = "~ weekly from 2026-06-01 to 2026-11-23\n    (fitness:run)  7\n\n\
                     ~ weekly from 2026-12-14\n    (fitness:run)  10\n";
        assert_eq!(with(ended), (5, 5));
        // A goal that has ended still judges the weeks it was for.
        let over = "~ weekly from 2026-06-01 to 2026-11-30\n    (fitness:run)  7\n";
        assert_eq!(with(over), (4, 4));
        // hledger adds both goals in the week they meet: 5 + 10, not reached.
        let midweek = "~ weekly from 2026-06-01 to 2026-12-09\n    (fitness:run)  5\n\n\
                       ~ weekly from 2026-12-09\n    (fitness:run)  10\n";
        assert_eq!(with(midweek), (2, 3));
    }

    #[test]
    fn a_goal_falls_on_its_first_days_place_in_each_period() {
        // As `hledger bal --budget` places them (hledger 2.0.99).
        let goal = |from: &str, to: Option<&str>| Goal {
            period_text: String::new(),
            period: None,
            recurring: None,
            from: Some(from.to_string()),
            to: to.map(str::to_string),
            description: String::new(),
            amount: Dec::new(1, 0),
            unit: None,
            source_file: PathBuf::new(),
        };
        let months = |goal: &Goal, span: Span, starts: &[&str]| -> Vec<bool> {
            starts
                .iter()
                .map(|start| falls_in(goal, span, Day::parse(start).expect("a date")))
                .collect()
        };
        assert_eq!(
            months(
                &goal("2026-09-15", Some("2026-12-10")),
                Span::Month,
                &["2026-08-01", "2026-09-01", "2026-11-01", "2026-12-01"]
            ),
            [false, true, true, false]
        );
        // The 31st is the last day of a shorter month.
        assert_eq!(
            months(
                &goal("2026-01-31", Some("2026-04-30")),
                Span::Month,
                &["2026-02-01", "2026-03-01", "2026-04-01"]
            ),
            [true, true, false]
        );
        assert_eq!(
            months(
                &goal("2026-02-15", Some("2026-08-15")),
                Span::Quarter,
                &["2026-01-01", "2026-04-01", "2026-07-01"]
            ),
            [true, true, false]
        );
        assert_eq!(
            months(
                &goal("2024-02-29", Some("2027-02-28")),
                Span::Year,
                &["2023-01-01", "2024-01-01", "2026-01-01", "2027-01-01"]
            ),
            [false, true, true, false]
        );
    }

    #[test]
    fn a_days_dot_is_judged_by_that_days_goal() {
        let text = "\
account reading:pages  ; track: sum
~ daily from 2026-06-01 to 2026-12-03
    (reading:pages)  10
~ daily from 2026-12-03
    (reading:pages)  20
2026-12-01
    (reading:pages)  12
2026-12-02
    (reading:pages)  9
2026-12-03
    (reading:pages)  12
2026-12-04
    (reading:pages)  20
";
        let card = card_of(text, "reading:pages", "2026-12-04");
        let done: Vec<bool> = card.days.iter().map(|d| d.done).collect();
        assert_eq!(done, [false, false, false, true, false, false, true]);
        assert_eq!(card.streak.map(|s| (s.current, s.best)), Some((1, 1)));

        // Weekends rest only from the day the goal is for weekdays.
        let text = "\
account habits:floss  ; track: check
~ daily from 2026-06-01 to 2026-12-07
    (habits:floss)  1
~ every weekday from 2026-12-07
    (habits:floss)  1
";
        let card = card_of(text, "habits:floss", "2026-12-14");
        let rest: Vec<bool> = card.days.iter().map(|d| d.rest).collect();
        assert_eq!(rest, [false, false, false, false, true, true, false]);
        let card = card_of(text, "habits:floss", "2026-12-08");
        assert!(card.days.iter().all(|d| !d.rest), "{:?}", card.days);
    }

    #[test]
    fn a_weekday_goal_with_a_start_rests_at_the_weekend() {
        let text = "\
account habits:floss  ; track: check

~ every weekday from 2026-06-01
    (habits:floss)  1

2026-12-04
    (habits:floss)  1
";
        // Monday 7 Dec, not done yet: Friday's run holds over the weekend.
        let card = card_of(text, "habits:floss", "2026-12-07");
        assert_eq!(card.goal, Some(Dec::new(1, 0)));
        assert_eq!(card.goal_period.as_deref(), Some("every weekday"));
        assert_eq!(card.streak.map(|s| s.current), Some(1));
    }

    #[test]
    fn a_negative_goal_is_reached_below_zero() {
        // Income: entries and the goal are negative, as hledger writes them.
        let text = "\
account income:freelance  ; track: money

~ weekly
    (income:freelance)  $-1000

2026-11-24 invoice paid
    (income:freelance)  $-1200
2026-12-01 invoice paid
    (income:freelance)  $-400
";
        let card = card_of(text, "income:freelance", "2026-12-03");
        assert_eq!(card.goal, Some(Dec::new(-1000, 0)));
        assert_eq!(card.value, Some(Dec::new(-400, 0)));
        assert!(!card.done, "$400 of $1000 isn't there yet");
        assert_eq!(
            card.streak.map(|s| (s.current, s.best)),
            Some((1, 1)),
            "last week's $1200 reached it"
        );
    }

    #[test]
    fn checks_are_daily_and_streaks_skip_today_until_it_is_done() {
        let text = "\
account habits:floss  ; track: check
2026-12-01
    (habits:floss)  1
2026-12-02
    (habits:floss)  1
2026-12-03
    (habits:floss)  1
";
        let card = card_of(text, "habits:floss", "2026-12-04");
        assert_eq!(card.period.as_ref().map(|p| p.span), Some(Span::Day));
        assert!(!card.done);
        assert_eq!(card.streak.map(|s| s.current), Some(3));
        let card = card_of(text, "habits:floss", "2026-12-05");
        assert_eq!(card.streak.map(|s| (s.current, s.best)), Some((0, 3)));
    }

    #[test]
    fn weekday_goals_rest_at_the_weekend() {
        // Friday 4 Dec and Monday 7 Dec done; the weekend is rest.
        let text = "\
account habits:stretch  ; track: check
~ every weekday
    (habits:stretch)  1
2026-12-04
    (habits:stretch)  1
2026-12-07
    (habits:stretch)  1
";
        let card = card_of(text, "habits:stretch", "2026-12-07");
        assert!(card.done);
        assert_eq!(card.streak.map(|s| s.current), Some(2));
        let rest: Vec<bool> = card.days.iter().map(|d| d.rest).collect();
        assert_eq!(rest, [false, false, false, false, true, true, false]);
    }

    #[test]
    fn levels_read_their_latest_reading_against_the_target() {
        let text = "\
commodity 1.0 lb
account body:weight  ; track: level, unit: lb, better: down, target: 175
2026-12-01
    (body:weight)  = 181.0 lb
2026-12-04
    (body:weight)  = 180.5 lb
";
        let card = card_of(text, "body:weight", "2026-12-05");
        assert_eq!(card.period, None);
        assert_eq!(card.value, Some(Dec::new(1805, 1)));
        assert_eq!(card.goal, Some(Dec::new(175, 0)));
        assert_eq!(card.streak, None);
        assert_eq!(card.last.as_deref(), Some("2026-12-04"));
        assert!(card.days.iter().any(|d| d.date == "2026-12-04" && d.done));
    }

    #[test]
    fn scores_average_and_down_goals_need_an_entry() {
        let text = "\
account mood  ; track: score, unit: pts, scale: 1-5
2026-12-01
    (mood)  4 pts
2026-12-02
    (mood)  3 pts
";
        let card = card_of(text, "mood", "2026-12-02");
        assert_eq!(card.value, Some(Dec::new(35, 1)));
        let down = Rule {
            goal: Some(Dec::new(2000, 0)),
            better: Some(Better::Down),
            weekdays: false,
            any_entry: true,
        };
        assert!(!down.done(None));
        assert!(down.done(Some(Dec::new(1800, 0))));
        assert!(!down.done(Some(Dec::new(2100, 0))));
    }

    #[test]
    fn recent_entries_are_newest_first_with_notes_and_tags() {
        let text = "\
account fitness:run  ; track: sum, unit: mi
2026-12-01 hill loop
    (fitness:run)  3.1 mi  ; type:trail
2026-12-03
    (fitness:run)  2 mi
";
        let journal = books(text);
        let trackers = Trackers::read(&journal);
        let entries = recent(&journal, trackers.get("fitness:run").unwrap(), 10);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].date, "2026-12-03");
        assert_eq!(entries[1].note, "hill loop");
        assert_eq!(
            entries[1].tags,
            vec![("type".to_string(), "trail".to_string())]
        );
        assert_eq!(entries[1].unit, "mi");
        assert_eq!(entries[1].line, 2);
        assert_eq!(entries[1].rules, None);
        assert_eq!(
            recent(&journal, trackers.get("fitness:run").unwrap(), 1).len(),
            1
        );
    }

    #[test]
    fn other_commodities_are_left_out() {
        let text = "\
account bike  ; track: sum, unit: km
2026-12-01
    (bike)  10 km
2026-12-01
    (bike)  3 mi
";
        let card = card_of(text, "bike", "2026-12-01");
        assert_eq!(card.today, Some(Dec::new(10, 0)));
    }

    #[test]
    fn an_entry_in_another_commodity_is_not_an_entry() {
        // A limit in ounces isn't met by a cup.
        let text = "\
account drinks:soda  ; track: sum, unit: oz, better: down
~ daily
    (drinks:soda)  8 oz
2026-12-01
    (drinks:soda)  1 cup
";
        let card = card_of(text, "drinks:soda", "2026-12-01");
        assert_eq!((card.value, card.done), (None, false));
        assert_eq!(card.streak.map(|s| s.best), Some(0));
        assert_eq!(card.last, None);

        let text = "\
account mood  ; track: score, unit: pts, scale: 1-5
2026-12-01
    (mood)  4 pts
2026-12-01
    (mood)  3 stars
";
        let card = card_of(text, "mood", "2026-12-01");
        assert_eq!(card.value, Some(Dec::new(4, 0)), "the mean of the pts");

        let text = "\
account body:weight  ; track: level, unit: lb
2026-12-01
    (body:weight)  = 181 lb
2026-12-03
    (body:weight)  = 82 kg
";
        let card = card_of(text, "body:weight", "2026-12-04");
        assert_eq!(card.value, Some(Dec::new(181, 0)));
        let journal = books(text);
        let trackers = Trackers::read(&journal);
        let entries = recent(&journal, trackers.get("body:weight").unwrap(), 10);
        let values: Vec<_> = entries.iter().map(|e| (e.value, e.unit.as_str())).collect();
        assert_eq!(
            values,
            [(None, "kg"), (Some(Dec::new(181, 0)), "lb")],
            "listed, but not as a reading in lb"
        );
    }

    #[test]
    fn a_goal_in_another_commodity_is_not_the_cards() {
        let text = "\
account bike  ; track: sum, unit: km
~ weekly
    (bike)  10 mi
~ monthly
    (bike)  50 km
2026-12-01
    (bike)  12 km
";
        let card = card_of(text, "bike", "2026-12-01");
        assert_eq!(card.goal, Some(Dec::new(50, 0)));
        assert_eq!(card.goal_period.as_deref(), Some("monthly"));
    }

    #[test]
    fn a_score_of_zero_is_an_entry_and_tomorrows_is_not_the_last() {
        let text = "\
account pain  ; track: score, scale: 0-10
2026-12-01
    (pain)  0
2026-12-08
    (pain)  2
";
        let card = card_of(text, "pain", "2026-12-02");
        assert!(card.done);
        assert_eq!(card.streak.map(|s| s.current), Some(1));
        assert_eq!(card.last.as_deref(), Some("2026-12-01"));
    }

    #[test]
    fn spans_step_by_calendar_periods() {
        let day = Day::parse("2026-11-18").unwrap();
        assert_eq!(Span::Quarter.start(day).iso(), "2026-10-01");
        assert_eq!(
            Span::Quarter.next(Span::Quarter.start(day)).iso(),
            "2027-01-01"
        );
        assert_eq!(
            Span::Year.previous(Span::Year.start(day)).iso(),
            "2025-01-01"
        );
        assert_eq!(Span::Week.start(day).iso(), "2026-11-16");
        assert_eq!(
            Span::Month
                .previous(Day::parse("2026-03-01").unwrap())
                .iso(),
            "2026-02-01"
        );
    }
}
