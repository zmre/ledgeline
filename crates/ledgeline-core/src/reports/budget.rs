//! Budget report — hledger `bal -M --budget`.
//!
//! This is NET-NEW logic (there is no TypeScript engine to port): budgets are
//! impossible via the hledger-web JSON API, so this is the native engine's
//! headline capability. The output is verified byte-for-byte against committed
//! hledger goldens (`fixtures/budget/*.budget.json`) in `tests/budget_golden.rs`.
//!
//! # hledger semantics reproduced here (inferred from the CLI + JSON oracle)
//!
//! Goals come from the journal's `~` periodic rules (fed in as
//! [`PeriodicTransaction`]s). The report is computed as two multi-period balance
//! reports that are then combined:
//!
//! - **Budgeted account set** — the union, over *all* periodic rules (regardless
//!   of `--budget=DESCPAT`) that fire in the report span, of every rule-posting
//!   account and its ancestors ([`budgeted_accounts`]). It controls how actual
//!   postings are re-homed and is *not* narrowed by `DESCPAT`.
//! - **Actuals** — a normal per-bucket balance of the real transactions, but with
//!   every posting's account remapped: an account that is itself budgeted stays;
//!   otherwise it moves to its nearest budgeted ancestor; failing that, to a
//!   single synthetic `<unbudgeted>` account. Displayed amounts are
//!   subaccount-INCLUSIVE (even in flat mode).
//! - **Goals** — generated only from the rules selected by `DESCPAT`
//!   (case-insensitive substring of the rule description; all rules when absent).
//!   Each selected rule contributes its posting amounts once per occurrence of
//!   *its own* interval within the report span, bucketed by the *report*
//!   interval; parent goals are the aggregate of their children's. A rule
//!   with no `from` is phased from hledger's goal start ([`goal_start`]), so
//!   beside a `~ monthly` rule a `~ weekly` goal falls on the 1st's weekday.
//! - **Rows shown** — every account with a non-zero OWN amount (remapped actual
//!   or goal) in some bucket. Boring pass-through parents (no own amount) are
//!   elided; a shown row still displays its inclusive total. A cell's goal is
//!   `Some` iff the account is part of the selected goal tree (else `None`, as
//!   for `<unbudgeted>`); a budgeted account with no goal this bucket shows an
//!   empty (`Some`) goal.
//! - **Totals** — the per-bucket sum of every remapped actual / every goal.
//!
//! All money math is exact (`Dec` via [`MixedAmount`]); every fallible step is
//! surfaced through [`ReportError`].

use super::ReportError;
use super::account_types::{AccountType, is_account_type, is_category, resolve_account_type};
use super::aggregate::roll_up;
use super::conversion::{
    CommodityTally, Conversion, Converted, Converter, ReportPrices, ShowIn, admit,
};
use super::mixed_amount::MixedAmount;
use super::periods::{
    Interval, add_days, add_months, bucket_key, bucket_span, bucket_start, clamped_date,
    compare_iso, days_between, last_n_buckets, months_between, parts, weekday_of,
};
use super::types::ReportMeta;
use crate::model::{
    Anchor, Journal, PeriodExpr, PeriodKind, PeriodSpec, PeriodicTransaction, Posting, Transaction,
};
use crate::report_options::ReportInterval;
use crate::scope::Entries;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The synthetic account collecting actuals with no budgeted ancestor. Matches
/// hledger's literal `<unbudgeted>` pseudo-account name.
pub const UNBUDGETED: &str = "<unbudgeted>";

/// One account × bucket budget cell: the actual balance and, when the account is
/// part of the selected goal tree, its goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetCell {
    /// Subaccount-inclusive actual for the bucket.
    pub actual: MixedAmount,
    /// Subaccount-inclusive goal, or `None` when the account has no goal
    /// (e.g. `<unbudgeted>`, or an account budgeted only by a non-selected rule).
    pub goal: Option<MixedAmount>,
}

/// One budget report row: an account and its per-bucket cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetRow {
    /// Full, colon-delimited account name (clamped to the report depth; the
    /// synthetic [`UNBUDGETED`] name for the catch-all row).
    pub account: String,
    /// Number of `:`-separated segments in `account`.
    pub depth: usize,
    /// One cell per bucket, oldest → newest.
    pub cells: Vec<BudgetCell>,
}

/// A budget report: bucket keys, rows (union of shown accounts, sorted), and a
/// grand-total row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetReport {
    /// Bucket keys, oldest → newest.
    pub buckets: Vec<String>,
    /// Rows, sorted by account name (`<unbudgeted>` sorts first).
    pub rows: Vec<BudgetRow>,
    /// One grand-total cell per bucket.
    pub totals: Vec<BudgetCell>,
    /// What a conversion could not convert, and the cost-implied prices it
    /// used ([`budget_report_converted`]). Empty as recorded.
    pub meta: ReportMeta,
}

/// Budget report parameters.
#[derive(Debug, Clone)]
pub struct BudgetOpts<'a> {
    /// Inclusive report end (hledger's `-e DATE` minus one day).
    pub end: &'a str,
    /// Report bucketing interval.
    pub interval: Interval,
    /// Number of buckets ending with the one containing `end`.
    pub count: usize,
    /// Account depth limit (deeper accounts aggregate into their depth-`depth`
    /// ancestor). Use a large value for "no limit".
    pub depth: usize,
    /// `--budget=DESCPAT`: keep only rules whose description contains this
    /// (case-insensitive) substring. `None` selects all rules.
    pub budget_desc: Option<&'a str>,
}

/// The goals a budget report measures against: every goal of the journal's `~`
/// rules, or those of the accounts a filter keeps ([`Self::only`]).
///
/// Which accounts have a goal at all is read off every rule either way: an
/// account under a goal the filter leaves out is still budgeted, by a goal that
/// isn't shown.
pub struct Goals<'a> {
    rules: &'a [PeriodicTransaction],
    keeps: Option<Keeps<'a>>,
}

/// Whether the account named is one whose goals are counted.
type Keeps<'a> = Box<dyn Fn(&str) -> bool + 'a>;

impl<'a> Goals<'a> {
    /// The goals of the accounts `keeps` accepts.
    #[must_use]
    pub fn only(rules: &'a [PeriodicTransaction], keeps: impl Fn(&str) -> bool + 'a) -> Self {
        Self {
            rules,
            keeps: Some(Box::new(keeps)),
        }
    }

    fn keeps(&self, posting: &Posting) -> bool {
        self.keeps
            .as_ref()
            .is_none_or(|keeps| keeps(&posting.account.0))
    }
}

impl<'a> From<&'a [PeriodicTransaction]> for Goals<'a> {
    fn from(rules: &'a [PeriodicTransaction]) -> Self {
        Self { rules, keeps: None }
    }
}

impl<'a> From<&'a Vec<PeriodicTransaction>> for Goals<'a> {
    fn from(rules: &'a Vec<PeriodicTransaction>) -> Self {
        rules.as_slice().into()
    }
}

impl<'a, const N: usize> From<&'a [PeriodicTransaction; N]> for Goals<'a> {
    fn from(rules: &'a [PeriodicTransaction; N]) -> Self {
        rules.as_slice().into()
    }
}

/// Map a rule's fixed-interval UNIT to the report [`Interval`] its occurrences
/// are phased against.
const fn period_interval(unit: PeriodExpr) -> Interval {
    match unit {
        PeriodExpr::Daily => Interval::Daily,
        PeriodExpr::Weekly => Interval::Weekly,
        PeriodExpr::Monthly => Interval::Monthly,
        PeriodExpr::Quarterly => Interval::Quarterly,
        PeriodExpr::Yearly => Interval::Yearly,
    }
}

/// Hard cap on how many times one rule may fire inside one report span.
///
/// The span itself already bounds the walk — every step advances at least a day,
/// and the loop stops past the report end — so this is a backstop, not the
/// control. It bounds the one combination the span does not: [`MAX_BUCKETS`] is
/// 1200, and 1200 *yearly* buckets is twelve centuries, over which a daily rule
/// fires some 438,000 times. The pre-existing bucket-stepping walk had the same
/// exposure; this puts a number on it.
///
/// [`MAX_BUCKETS`]: super::periods::MAX_BUCKETS
const MAX_OCCURRENCES: usize = 100_000;

/// `steps` units after `anchor`, counted from the anchor rather than walked.
///
/// Counting matters for the month family. `~ monthly from 2026-01-31` fires
/// 01-31, 02-28, **03-31** (verified against hledger 1.52): each occurrence is
/// `anchor + n months` with the day clamped for its own target month. Walking
/// month by month would clamp once and stick at the 28th forever.
///
/// `pub(crate)` for [`occurrences`]' reason: [`crate::projections`] steps an
/// asset row's GROWTH boundaries off an anchor, which is the same question over
/// a narrower unit set, and its own copy of this table drifting from this one is
/// how a `3%/yr` row anchored on the 31st stops bumping on the day the rule
/// beside it fires.
pub(crate) fn step_from(anchor: &str, unit: PeriodExpr, steps: i64) -> String {
    match unit {
        PeriodExpr::Daily => add_days(anchor, steps),
        PeriodExpr::Weekly => add_days(anchor, steps * 7),
        PeriodExpr::Monthly => add_months(anchor, steps),
        PeriodExpr::Quarterly => add_months(anchor, steps * 3),
        PeriodExpr::Yearly => add_months(anchor, steps * 12),
    }
}

/// The date a day-of-month rule fires on in `year`-`month`, clamped to the
/// month's last day.
fn day_in_month(year: i64, month: i64, day: u32) -> String {
    clamped_date(year, month, i64::from(day))
}

/// The dates `spec` fires on within the inclusive report span `[start, end]`.
///
/// # What each bound means
///
/// Both were established by driving `hledger 1.52 bal -M --budget` over scratch
/// journals, because neither is guessable from the manual:
///
/// - **`from` is a phase anchor, not a filter.** `~ monthly from 2026-01-15`
///   fires on the 15th of every month. With no `from`, the phase comes from the
///   report span instead — the start of the rule-unit period containing the
///   report start — which is what makes a bare `~ weekly` report on Mondays.
/// - **`to` is exclusive.** `~ monthly from 2026 to 2028` fires exactly 24
///   times, 2026-01 through 2027-12.
///
/// A partial leading period is NOT counted: for a weekly rule reported from a
/// non-Monday start, the ISO week that merely *contains* the start began before
/// it and does not fire. That is hledger's behaviour and the pre-existing one,
/// pinned by the `weekly.journal` golden.
///
/// [`PeriodKind::Unsupported`] fires never. It is the one place this engine
/// knowingly under-reports rather than guessing at a recurrence it cannot state,
/// and the rule is locked in the editor so the user is told.
///
/// # Why this is `pub(crate)` and not private
///
/// [`crate::projections`] walks a scenario line's occurrences forward over a
/// projected span, and that is the SAME question this answers — "when does this
/// `~` rule fire between these two dates". The answer is inferred from
/// hledger's CLI and pinned by `tests/budget_golden.rs`; a second walk in the
/// projections module would be a second inference of the same grammar, free to
/// drift on exactly the bounds (`from` as a phase anchor, `to` as exclusive)
/// that took a CLI session to establish. Sharing it is what keeps a projected
/// step change landing on the day the budget bars say it lands on.
///
/// The dates come back in ASCENDING order — every branch below builds them that
/// way — which is what lets a caller stepping growth walk them once.
pub(crate) fn occurrences(
    start: &str,
    end: &str,
    spec: &PeriodSpec,
) -> Result<Vec<String>, ReportError> {
    let dates = match spec.kind {
        PeriodKind::Every { unit, multiplier } => every_dates(start, end, spec, unit, multiplier)?,
        PeriodKind::Anchored { anchor, .. } => anchored_dates(start, end, spec, anchor),
        PeriodKind::Annual { month, day } => annual_dates(start, end, spec, month, day),
        // `~ 2027-03-01`, or `~ from D to D2` spanning one period: the `from`
        // date is the occurrence. With neither, the span's own start is.
        PeriodKind::Once => vec![spec.start.clone().unwrap_or_else(|| start.to_string())],
        PeriodKind::Unsupported => Vec::new(),
    };
    Ok(dates
        .into_iter()
        .filter(|date| {
            compare_iso(date, start) != Ordering::Less
                && compare_iso(date, end) != Ordering::Greater
                && spec
                    .end
                    .as_deref()
                    .is_none_or(|to| compare_iso(date, to) == Ordering::Less)
        })
        .collect())
}

/// The dates `spec` fires on under `hledger --forecast=<start>..`, or as
/// `hledger balance --budget`'s goals from `start`, within the inclusive span
/// `[start, end]`.
///
/// One difference from [`occurrences`], and it is hledger's: a fixed-interval
/// rule with NO `from` (`~ weekly`, `~ every 2 weeks`, `~ yearly`) is phased
/// from the span START itself, not from the start of the unit period that
/// contains it. With `--forecast=2026-10-01..` hledger 1.52 fires `~ weekly`
/// on Thursday 10-01, 10-08, … , `~ yearly` on 2026-10-01 and 2027-10-01 (not
/// January 1st), and, from 2026-10-05, `~ monthly` on the 5th of every month.
/// A budget's goals start where its longest rule's period does, so a lone
/// `~ weekly` there fires on Mondays, but next to a `~ monthly` from
/// 2026-01-01 on Thursdays (checked on hledger 2.0.99, 2026-12-21). Everything else
/// reads the same both ways and goes to [`occurrences`] unchanged: a rule with
/// `from` keeps its own phase, the anchored forms (`every 15th day of month`,
/// `every tuesday`) are a lower bound, and a dated one-off and the exclusive
/// `to` are as before. Verified by
/// driving `hledger print --forecast` with forecast starts on, and off, every
/// unit's boundary; pinned per rule by the parity tests in
/// `tests/projection_files.rs`.
pub(crate) fn forecast_occurrences(
    start: &str,
    end: &str,
    spec: &PeriodSpec,
) -> Result<Vec<String>, ReportError> {
    match (spec.kind, &spec.start) {
        (PeriodKind::Every { .. }, None) => occurrences(
            start,
            end,
            &PeriodSpec {
                start: Some(start.to_string()),
                ..spec.clone()
            },
        ),
        _ => occurrences(start, end, spec),
    }
}

/// A rule's interval, ordered as hledger orders them (its `Interval`'s
/// derived order: by kind, then by its fields), to pick the longest goal
/// rule.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RuleInterval {
    /// A rule that fires once.
    Once,
    Days(u32),
    Weeks(u32),
    Months(u32),
    Quarters(u32),
    Years(u32),
    /// `every 2nd monday`: the nth, then the ISO weekday.
    NthWeekdayOfMonth(u32, u32),
    /// `every 15th day of month`.
    MonthDay(u32),
    /// `every 12/25`.
    MonthAndDay(u32, u32),
    /// `every tuesday`, `every mon,thu`: the ISO weekdays, ascending.
    DaysOfWeek(Vec<u32>),
}

impl RuleInterval {
    /// `rule`'s. A period this engine doesn't read, which fires never,
    /// counts as firing once.
    fn of(rule: &PeriodicTransaction) -> Self {
        match rule.period.kind {
            PeriodKind::Every { unit, multiplier } => match unit {
                PeriodExpr::Daily => Self::Days(multiplier),
                PeriodExpr::Weekly => Self::Weeks(multiplier),
                PeriodExpr::Monthly => Self::Months(multiplier),
                PeriodExpr::Quarterly => Self::Quarters(multiplier),
                PeriodExpr::Yearly => Self::Years(multiplier),
            },
            PeriodKind::Anchored {
                anchor: Anchor::DayOfMonth(day),
                ..
            } => Self::MonthDay(day),
            PeriodKind::Anchored {
                anchor: Anchor::NthWeekday { nth, weekday },
                ..
            } => Self::NthWeekdayOfMonth(nth, weekday),
            PeriodKind::Anchored {
                anchor: Anchor::Weekday(weekday),
                ..
            } => Self::DaysOfWeek(vec![weekday]),
            PeriodKind::Anchored {
                anchor: Anchor::Weekdays(mask),
                ..
            } => Self::DaysOfWeek((1..=7).filter(|day| mask & (1 << (day - 1)) != 0).collect()),
            PeriodKind::Annual { month, day } => Self::MonthAndDay(month, day),
            PeriodKind::Once | PeriodKind::Unsupported => Self::Once,
        }
    }
}

/// The start of the period of `rule`'s interval holding `date` (hledger's
/// `intervalBoundaryBefore`: the first column's start of a one-day report
/// on `date`, as [`ReportInterval::first_boundary`] finds it): the Monday,
/// the 1st of the month, quarter or year, the latest such weekday or nth
/// weekday; `date` itself when that start falls after it (a day of the
/// month or of the year), for a day count, or for a rule that fires once.
fn boundary_before(rule: &PeriodicTransaction, date: &str) -> String {
    ReportInterval::of_kind(rule.period.kind)
        .map(|interval| interval.first_boundary(date, true))
        .filter(|start| start.as_str() <= date)
        .unwrap_or_else(|| date.to_string())
}

/// The rules of `rules` that fire in the report span `from` to `to`
/// (inclusive), each run over that span as hledger runs it: phased from
/// its start ([`forecast_occurrences`]), whatever the goals' own start.
fn firing_in<'r>(
    rules: &'r [PeriodicTransaction],
    from: &str,
    to: &str,
) -> Result<Vec<&'r PeriodicTransaction>, ReportError> {
    rules
        .iter()
        .filter_map(|rule| match forecast_occurrences(from, to, &rule.period) {
            Ok(dates) if dates.is_empty() => None,
            Ok(_) => Some(Ok(rule)),
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// hledger's budgeted accounts for a report from `from` to `to` (inclusive):
/// the accounts every rule (whatever `--budget=DESCPAT` selects) posts to in
/// the span, and their ancestors. A rule that has ended, or hasn't begun,
/// budgets nothing; a yearly rule budgets a one-month report even when its
/// goal falls in another month.
///
/// # Errors
/// [`ReportError`] on bucket math.
pub(crate) fn budgeted_accounts(
    rules: &[PeriodicTransaction],
    from: &str,
    to: &str,
) -> Result<BTreeSet<String>, ReportError> {
    Ok(firing_in(rules, from, to)?
        .into_iter()
        .flat_map(|rule| &rule.postings)
        .flat_map(|posting| posting.account.self_and_ancestors())
        .collect())
}

/// Where `hledger balance --budget` starts generating goals (its
/// `journalAddBudgetGoalTransactions`): `first`, the earlier of the
/// journal's first date and the report's start, moved back to the start of
/// the longest rule's period holding it (in hledger's order on intervals,
/// [`RuleInterval`], where a later rule wins a tie), but not before that
/// rule's own `from`, and never after `first`. So a `~ monthly` goal counts
/// in full for a month whose first transaction is on the 5th. Each rule with
/// no `from` is then phased from here ([`forecast_occurrences`]): beside a
/// `~ monthly` from 2026-01-01, a `~ weekly` goal falls on Thursdays.
/// Checked on hledger 2.0.99, 2026-12-21.
pub(crate) fn goal_start<'r>(
    first: &str,
    rules: impl IntoIterator<Item = &'r PeriodicTransaction>,
) -> String {
    let Some(longest) = rules
        .into_iter()
        .map(|rule| (RuleInterval::of(rule), rule))
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, rule)| rule)
    else {
        return first.to_string();
    };
    let boundary = boundary_before(longest, first);
    let floor = match &longest.period.start {
        Some(from) => boundary.max(from.clone()),
        None => boundary,
    };
    floor.min(first.to_string())
}

/// The transactions `hledger print --forecast=FROM..` generates from the
/// journal's own `~` rules within the inclusive span `[from, to]`, in
/// hledger's order (by date; rule order within a date).
///
/// Each occurrence's balance assignments are computed from the running
/// balance at its date — the real transactions first, then every earlier
/// occurrence — exactly as hledger 2 (and 1.52) computes them
/// ([`crate::assignments::resolve_occurrences`]). A rule without one
/// generates its balanced postings as they are.
///
/// # Errors
/// [`ReportError`] on bad period math, overflow, or an assignment hledger
/// refuses to forecast (a dated one, or one on an account an `=` rule posts
/// to).
pub fn forecast_rule_transactions(
    journal: &Journal,
    from: &str,
    to: &str,
) -> Result<Vec<Transaction>, ReportError> {
    let firings = journal
        .periodic_transactions
        .iter()
        .map(|rule| {
            Ok(forecast_occurrences(from, to, &rule.period)?
                .into_iter()
                .map(|date| (date, rule))
                .collect::<Vec<_>>())
        })
        .collect::<Result<Vec<_>, ReportError>>()?
        .concat();
    Ok(crate::assignments::resolve_occurrences(
        &journal.transactions,
        &crate::assignments::auto_posted_accounts(journal),
        &firings,
    )?)
}

/// `daily` … `yearly`, with or without a multiplier.
fn every_dates(
    start: &str,
    end: &str,
    spec: &PeriodSpec,
    unit: PeriodExpr,
    multiplier: u32,
) -> Result<Vec<String>, ReportError> {
    let anchor = match spec.start.clone() {
        Some(from) => from,
        None => bucket_start(&bucket_key(start, period_interval(unit)))?,
    };
    // `.max(1)`: the parser refuses `every 0 weeks`, so a zero can only arrive
    // from a hand-built spec — but it would divide by zero below, and a report
    // is not a place to learn that. A zero step reads as one.
    let step = i64::from(multiplier).max(1);
    // Skip forward to the span rather than walking to it: a `from 1900-01-01`
    // daily rule would otherwise take 45,000 steps to reach a report it may not
    // even touch. Floor division (and `max(0)`), so the index this lands on is
    // never PAST the first occurrence inside the span — the occurrence one
    // before it necessarily falls in an earlier day/month than `start`.
    let span = match unit {
        PeriodExpr::Daily => days_between(&anchor, start) / step,
        PeriodExpr::Weekly => days_between(&anchor, start) / (step * 7),
        PeriodExpr::Monthly => months_between(&anchor, start) / step,
        PeriodExpr::Quarterly => months_between(&anchor, start) / (step * 3),
        PeriodExpr::Yearly => months_between(&anchor, start) / (step * 12),
    };
    let mut out = Vec::new();
    for n in span.max(0).. {
        let date = step_from(&anchor, unit, n * step);
        if compare_iso(&date, end) == Ordering::Greater || out.len() >= MAX_OCCURRENCES {
            break;
        }
        out.push(date);
    }
    Ok(out)
}

/// `every 15th day of month`, `every 3rd tuesday of month`, `every tuesday`.
///
/// The two families treat `from` differently, and hledger is the reason rather
/// than this module:
///
/// - **Monthly-anchored** periods are calendar months whose occurrence sits on
///   the anchored day, so `from` is an ordinary lower bound.
///   `every 15th day of month from 2026-03-16` first fires 04-15, not 03-15.
///   An nth weekday follows hledger's own split ([`nth_weekday_dates`]).
/// - **Weekly-anchored** periods run from the anchored weekday to the next one,
///   so `from` snaps DOWN onto one and the first occurrence may precede it.
///   `every tuesday from 2026-03-02` (a Monday) first fires 2026-02-24.
///
/// Both verified. They are two code paths in hledger and so are two here.
fn anchored_dates(start: &str, end: &str, spec: &PeriodSpec, anchor: Anchor) -> Vec<String> {
    let base = spec.start.as_deref().unwrap_or(start);
    let day = match anchor {
        Anchor::Weekday(weekday) => {
            return weekday_dates(start, end, base, 1 << (weekday.clamp(1, 7) - 1));
        }
        Anchor::Weekdays(mask) => return weekday_dates(start, end, base, mask),
        Anchor::NthWeekday { nth, weekday } => {
            return nth_weekday_dates(start, end, spec, nth, weekday);
        }
        Anchor::DayOfMonth(day) => day,
    };
    // One candidate month per month of the span.
    let (year, month, _) = parts(base);
    let first = months_between(base, start).max(0);
    (first..=months_between(base, end).max(-1))
        .map(|n| day_in_month(year, month + n, day))
        // `from` is a plain lower bound for this family.
        .filter(|date| {
            spec.start
                .as_deref()
                .is_none_or(|from| compare_iso(date, from) != Ordering::Less)
        })
        .collect()
}

/// `every 2nd monday`, as hledger splits a span by it (the report
/// intervals' [`ReportInterval::NthWeekdayOfMonth`]): from the nth weekday
/// on or after `from`, or with none, the span's `start`, then each later
/// month's. A fifth weekday a month lacks falls in the next month, so
/// `every 5th monday from 2026-01` fires 2026-03-02, 05-04 and 06-01, and
/// `every 5th friday` forecast from 2026-01-01 first fires 01-30. Checked on
/// hledger 2.0.99, 2026-12-21. Returned up to `end`.
fn nth_weekday_dates(
    start: &str,
    end: &str,
    spec: &PeriodSpec,
    nth: u32,
    weekday: u32,
) -> Vec<String> {
    let interval = ReportInterval::NthWeekdayOfMonth { nth, weekday };
    // Never snapped back: hledger snaps a rule's start only when neither the
    // rule nor the span has one, and every span here has one.
    let first = interval.first_boundary(spec.start.as_deref().unwrap_or(start), false);
    // Skip the months before the span rather than walking them; one month
    // short, since a date can fall in the month after its own.
    let skip = (months_between(&first, start) - 1).max(0);
    (skip..)
        .map(|k| interval.boundary(&first, k))
        .take_while(|date| compare_iso(date, end) != Ordering::Greater)
        .take(MAX_OCCURRENCES)
        .collect()
}

/// The weekly family: every date whose ISO weekday is in `mask` (bit 0 =
/// Monday), on or after `start` and on or before `end`.
///
/// `base` snaps DOWN onto the set's EARLIEST weekday, so the first occurrence
/// may precede a `from`: `every weekday from 2027-01-09` (a Saturday) first
/// fires Monday 2027-01-04, and `every weekendday from` a Wednesday first fires
/// the Saturday before it. Verified against hledger 1.52; a single weekday
/// (`every tuesday`) is the one-bit case of the same rule.
fn weekday_dates(start: &str, end: &str, base: &str, mask: u8) -> Vec<String> {
    let mask = mask & 0b111_1111;
    // The parser never builds an empty set, but a hand-built one would never
    // match a day, and the walk below must still stop.
    let Some(lead) = (1..=7_i64).find(|day| mask & (1 << (day - 1)) != 0) else {
        return Vec::new();
    };
    let back = (weekday_of(base) - lead).rem_euclid(7);
    let first = add_days(base, -back);
    // Skip whole weeks up to the span rather than walking to it.
    let week = add_days(&first, (days_between(&first, start) / 7).max(0) * 7);
    (0..)
        .map(|n| add_days(&week, n))
        .take_while(|date| compare_iso(date, end) != Ordering::Greater)
        .filter(|date| mask & (1 << (weekday_of(date) - 1)) != 0)
        .take(MAX_OCCURRENCES)
        .collect()
}

/// `every 12/25`, `every 1st apr` — once a year on a fixed month/day.
///
/// hledger's reading, verified against 1.52 in both `print --forecast` and
/// `bal --budget`: the first occurrence on or after `base` is computed with the
/// day OVERFLOWING the month, and each later one steps whole years from it.
fn annual_dates(start: &str, end: &str, spec: &PeriodSpec, month: u32, day: u32) -> Vec<String> {
    let base = spec.start.as_deref().unwrap_or(start);
    let (base_year, _, _) = parts(base);
    let (last_year, _, _) = parts(end);
    // A day past the month's end OVERFLOWS into the next month for the first
    // occurrence: `every 2/29` from 2027 first fires 2027-03-01, and
    // `every 31st apr` fires May 1st.
    let overflowed = |year| add_days(&clamped_date(year, i64::from(month), 1), i64::from(day) - 1);
    let Some(first) = [base_year, base_year + 1]
        .into_iter()
        .map(overflowed)
        .find(|date| compare_iso(date, base) != Ordering::Less)
    else {
        return Vec::new();
    };
    // Every later one is that first date plus whole years, its day CLAMPED
    // per year: `every 2/29 from 2028` fires 2028-02-29 and then 2029-02-28,
    // while `every 2/29` from 2027 stays on March 1st. Both verified.
    let (first_year, first_month, first_day) = parts(&first);
    (first_year..=last_year)
        .map(|year| clamped_date(year, first_month, first_day))
        .collect()
}

/// Clamp a full account name to at most `depth` segments (`min` 1). Deeper
/// accounts collapse onto their depth-`depth` ancestor.
///
/// Returns a borrowed prefix: the clamped name is always a byte-prefix of the
/// input, so no allocation is needed to find it.
fn clip(account: &str, depth: usize) -> &str {
    match account.match_indices(':').nth(depth.max(1) - 1) {
        Some((cut, _)) => &account[..cut],
        None => account,
    }
}

/// Re-home an actual account under the budget tree: keep it if budgeted, else
/// move it to its nearest budgeted ancestor, else to [`UNBUDGETED`].
///
/// Walks the ancestry by slicing at each `:` from the right — nearest ancestor
/// first — rather than materializing every ancestor up front. The old version
/// `join(":")`ed all of them on every call, which is `O(S²)` bytes allocated per
/// account for an `S`-segment name (PERF-5), and it was called once per account
/// PER BUCKET.
///
/// The result always borrows from `account` (or is the `'static` [`UNBUDGETED`]),
/// which is what lets the caller memoize it without cloning.
fn remap_account<'a>(account: &'a str, budgeted: &BTreeSet<String>) -> &'a str {
    if budgeted.contains(account) {
        return account;
    }
    let mut name = account;
    while let Some(cut) = name.rfind(':') {
        name = &name[..cut];
        if budgeted.contains(name) {
            return name;
        }
    }
    UNBUDGETED
}

/// Add every commodity of `src` into `dst` (in place), preserving zeros for a
/// later single prune.
fn accumulate_into(dst: &mut MixedAmount, src: &MixedAmount) -> Result<(), ReportError> {
    for (commodity, qty) in src.iter() {
        dst.accumulate(commodity, *qty)?;
    }
    Ok(())
}

/// Every firing of the `selected` goal rules inside the inclusive span
/// `[start, end]`, each rule with no `from` phased from `start` (the goal
/// start, [`goal_start`]): `(date, rule)`, rule by rule, each rule's dates
/// ascending. The one occurrence walk behind both [`budget_report`]'s goal
/// buckets and [`range_goals`].
fn goal_firings<'r>(
    selected: &[&'r PeriodicTransaction],
    start: &str,
    end: &str,
) -> Result<Vec<(String, &'r PeriodicTransaction)>, ReportError> {
    selected
        .iter()
        .map(|rule| {
            Ok(forecast_occurrences(start, end, &rule.period)?
                .into_iter()
                .map(|date| (date, *rule))
                .collect::<Vec<_>>())
        })
        .collect::<Result<Vec<_>, ReportError>>()
        .map(|firings| firings.into_iter().flatten().collect())
}

/// One goal firing: its date and the postings it budgets.
type GoalEntry<'r> = (String, Cow<'r, [Posting]>);

/// Every goal firing inside `[start, end]` with the postings it budgets: the
/// rule's own, or — for a rule holding a balance assignment — the ones that
/// occurrence resolves to.
///
/// hledger generates the goals from its goal start ([`goal_start`], from
/// the journal's first date when that is before `start`), so a rule with no
/// `from` takes its phase from there, and an assignment, which hledger
/// computes from the goal transactions ALONE (no actuals), also sees the
/// goals that fall before the report. `history_start` is that first date.
/// Verified against hledger 2.0 and 1.52 `bal --budget`, 2026-12-04, and the
/// phase on hledger 2.0.99, 2026-12-21.
fn goal_entries<'r>(
    selected: &[&'r PeriodicTransaction],
    start: &str,
    end: &str,
    history_start: Option<&str>,
) -> Result<Vec<GoalEntry<'r>>, ReportError> {
    let first = match history_start {
        Some(first) if compare_iso(first, start) == Ordering::Less => first,
        _ => start,
    };
    let firings = goal_firings(selected, &goal_start(first, selected.iter().copied()), end)?;
    let entries: Vec<GoalEntry<'r>> = if selected.iter().any(|rule| rule.has_balance_assignments())
    {
        // hledger refuses an assignment to an auto-posted account when it
        // reads the journal; a budget sees the rules alone and cannot tell.
        crate::assignments::resolve_occurrences(&[], &BTreeSet::new(), &firings)?
            .into_iter()
            .map(|transaction| (transaction.date, Cow::Owned(transaction.postings)))
            .collect()
    } else {
        firings
            .into_iter()
            .map(|(date, rule)| (date, Cow::Borrowed(&rule.postings[..])))
            .collect()
    };
    Ok(entries
        .into_iter()
        .filter(|(date, _)| compare_iso(date, start) != Ordering::Less)
        .collect())
}

/// The earliest transaction or posting date in `txns` (hledger's
/// `journalStartDate`): where hledger's budget span starts when the report
/// starts later ([`goal_entries`]).
#[must_use]
pub fn first_date(txns: &[Transaction]) -> Option<&str> {
    txns.iter()
        .flat_map(|txn| {
            std::iter::once(txn.date.as_str()).chain(
                txn.postings
                    .iter()
                    .filter_map(|posting| posting.date.as_deref()),
            )
        })
        .min()
}

/// Add one firing's `postings` into `goals`: each posting's amounts on its
/// account, clipped to `depth` segments. With a converter, each posting is
/// filtered and valued at the firing's date first, as hledger's
/// `bal --budget --value=then,X` values a goal on the day its rule fires.
fn accumulate_goal<'p>(
    goals: &mut BTreeMap<String, MixedAmount>,
    postings: impl IntoIterator<Item = &'p Posting>,
    depth: usize,
    mut valued_at: Option<(&mut Converter<'_>, &str)>,
) -> Result<(), ReportError> {
    for posting in postings {
        let entry = goals
            .entry(clip(&posting.account.0, depth).to_string())
            .or_default();
        match valued_at.as_mut() {
            None => {
                for amount in &posting.amounts {
                    entry.accumulate(&amount.commodity, amount.quantity)?;
                }
            }
            Some((converter, date)) => {
                let mut written = MixedAmount::new();
                for amount in &posting.amounts {
                    written.accumulate(&amount.commodity, amount.quantity)?;
                }
                accumulate_into(entry, &converter.goal(&written, date)?)?;
            }
        }
    }
    Ok(())
}

/// Each goal account's OWN goal firings over a span, each with the date its
/// rule fired ([`range_goals`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RangeGoals {
    firings: BTreeMap<String, Vec<(String, MixedAmount)>>,
    /// The accounts [`RangeGoals::only`] took goals away from.
    left_out: BTreeSet<String>,
}

impl RangeGoals {
    /// Goals already summed, each as one firing on `date`.
    #[must_use]
    pub fn summed(goals: BTreeMap<String, MixedAmount>, date: &str) -> Self {
        Self {
            firings: goals
                .into_iter()
                .map(|(account, goal)| (account, vec![(date.to_string(), goal)]))
                .collect(),
            left_out: BTreeSet::new(),
        }
    }

    /// The goals of the accounts `keeps` accepts.
    #[must_use]
    pub fn only(self, keeps: impl Fn(&str) -> bool) -> Self {
        let mut left_out = self.left_out;
        let firings = self
            .firings
            .into_iter()
            .filter_map(|(account, firings)| {
                if keeps(&account) {
                    return Some((account, firings));
                }
                left_out.insert(account);
                None
            })
            .collect();
        Self { firings, left_out }
    }

    /// Every account with a goal, those [`Self::only`] left out included:
    /// what the unfiltered report's groups are named over.
    pub(crate) fn every_account(&self) -> impl Iterator<Item = &String> {
        self.firings.keys().chain(&self.left_out)
    }

    /// Each account's goal as its rules sum it, as written. Accounts whose
    /// goal nets to zero are kept, so a budgeted account still reads as
    /// budgeted.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub fn written(&self) -> Result<BTreeMap<String, MixedAmount>, ReportError> {
        self.firings
            .iter()
            .map(|(account, firings)| {
                let mut goal = MixedAmount::new();
                for (_, amount) in firings {
                    accumulate_into(&mut goal, amount)?;
                }
                Ok((account.clone(), goal))
            })
            .collect()
    }

    /// Each account's goal with every firing passed through `value` at the
    /// date it fired, as hledger's `--value=then` values the goal transactions
    /// it generates, summed into one firing on `date`. What nets to zero is
    /// dropped, as valuing the sum would drop it.
    ///
    /// # Errors
    /// Whatever `value` returns; [`ReportError`] on decimal overflow.
    pub fn valued(
        &self,
        date: &str,
        mut value: impl FnMut(&MixedAmount, &str) -> Result<MixedAmount, ReportError>,
    ) -> Result<Self, ReportError> {
        let goals = self
            .firings
            .iter()
            .map(|(account, firings)| {
                let mut goal = MixedAmount::new();
                for (fired, amount) in firings {
                    accumulate_into(&mut goal, &value(amount, fired)?)?;
                }
                goal.drop_zeros();
                Ok((account.clone(), goal))
            })
            .collect::<Result<_, ReportError>>()?;
        Ok(Self {
            left_out: self.left_out.clone(),
            ..Self::summed(goals, date)
        })
    }
}

/// Each goal account's OWN goal over the inclusive span `[from, to]`, every
/// firing of every rule with its date (recognition rules excluded, as in
/// [`budget_report`]): what one `hledger bal --budget -b FROM -e TO+1` column
/// would budget, before parents aggregate their children.
///
/// The P&L's Budget column is built from this, so the goals and
/// the periodic-rule semantics are exactly the Budget page's. `history_start`
/// is the journal's first transaction date, which a rule's balance assignment
/// reads goals from ([`goal_entries`]).
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad period math.
pub fn range_goals(
    rules: &[PeriodicTransaction],
    history_start: Option<&str>,
    from: &str,
    to: &str,
) -> Result<RangeGoals, ReportError> {
    let rules = crate::accrual::without_recognition_rules(rules);
    let selected: Vec<&PeriodicTransaction> = rules.iter().collect();
    let mut firings: BTreeMap<String, Vec<(String, MixedAmount)>> = BTreeMap::new();
    for (date, postings) in goal_entries(&selected, from, to, history_start)? {
        for posting in postings.iter() {
            let mut amount = MixedAmount::new();
            for written in &posting.amounts {
                amount.accumulate(&written.commodity, written.quantity)?;
            }
            firings
                .entry(posting.account.0.clone())
                .or_default()
                .push((date.clone(), amount));
        }
    }
    Ok(RangeGoals {
        firings,
        left_out: BTreeSet::new(),
    })
}

/// Compute the budget report for `txns`/`rules` under `opts`, every amount as
/// recorded: hledger's `bal --budget`.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or unrecognized bucket math.
pub fn budget_report(
    txns: &[Transaction],
    rules: &[PeriodicTransaction],
    opts: &BudgetOpts,
) -> Result<BudgetReport, ReportError> {
    let prices = ReportPrices::none();
    let conversion = Conversion::default();
    let mut converter = Converter::new(&conversion, &prices);
    Ok(budget_with(txns.into(), &rules.into(), opts, &mut converter, None)?.report)
}

/// [`budget_report`] with its amounts filtered and shown as `conversion`
/// says, through `prices`, and the commodities block over what it reads.
///
/// - **Actuals** are flows: each kept posting is valued at its own date,
///   hledger's `bal --budget --value=then,X`, so a month's figure never moves
///   when a later price arrives.
/// - **Goals** are written in their own commodity and valued on the day their
///   rule fires ([`Converter::goal`]), as hledger's `--value=then,X` values
///   the goal transactions it generates: a `~ monthly` goal on each month's
///   first day. The filter applies to them as it does to the actuals.
///
/// Amounts nothing converts stay as their own commodity in the cell, as
/// `hledger -X` keeps them, and are named in [`BudgetReport::meta`].
///
/// Over a filter's [`Entries`], the actuals are the postings it picks, each on
/// the budgeted account it always counted towards, and `goals` should be the
/// ones it keeps ([`Goals::only`]).
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing in
/// the report converts into; [`ReportError`] on decimal overflow or bucket
/// math.
pub fn budget_report_converted<'a>(
    txns: impl Into<Entries<'a>>,
    goals: impl Into<Goals<'a>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &BudgetOpts,
) -> Result<Converted<BudgetReport>, ReportError> {
    let mut converter = Converter::new(conversion, prices);
    let mut tally = CommodityTally::default();
    let built = budget_with(
        txns.into(),
        &goals.into(),
        opts,
        &mut converter,
        Some(&mut tally),
    )?;
    let dates: Vec<&str> = built.ends.iter().map(String::as_str).collect();
    admit(&tally, conversion, prices, &dates)?;
    Ok(Converted {
        report: BudgetReport {
            meta: converter.meta(),
            ..built.report
        },
        commodities: tally.commodities(prices, &dates)?,
    })
}

/// A built budget report and each bucket's inclusive end (the last one
/// clipped to the report end): the dates its commodities block is offered
/// at.
struct BuiltBudget {
    report: BudgetReport,
    ends: Vec<String>,
}

/// The one budget pass behind [`budget_report`] and
/// [`budget_report_converted`]: actuals through `converter.flow`, goals
/// through `converter.goal` at each firing's date (skipped when nothing is
/// filtered or converted,
/// so a goal netting to zero keeps its zero), and every amount read counted
/// into `tally` when there is one.
fn budget_with(
    txns: Entries<'_>,
    goals: &Goals<'_>,
    opts: &BudgetOpts,
    converter: &mut Converter<'_>,
    mut tally: Option<&mut CommodityTally>,
) -> Result<BuiltBudget, ReportError> {
    let conversion = converter.conversion();
    // A `recognition:` rule is a schedule, never a goal,
    // even in a recognition file included by mistake.
    let rules = &*crate::accrual::without_recognition_rules(goals.rules);
    let buckets = last_n_buckets(opts.end, opts.interval, opts.count)?;

    // `last_n_buckets` documents an empty vec for `count == 0`. With no buckets
    // there is no report span to anchor the goal walk on, and `buckets[0]`
    // below would panic. Every per-bucket vec would be empty anyway, so the
    // empty report IS the correct answer for a zero-bucket span — return it
    // rather than indexing. All three fields stay present as empty arrays,
    // which is what the SPA's `decodeBudgetReport` requires.
    if buckets.is_empty() {
        return Ok(BuiltBudget {
            report: BudgetReport {
                buckets,
                rows: Vec::new(),
                totals: Vec::new(),
                meta: ReportMeta::default(),
            },
            ends: Vec::new(),
        });
    }

    let budgeted = budgeted_accounts(rules, &bucket_start(&buckets[0])?, opts.end)?;

    // Rules selected for goals by `--budget=DESCPAT` (all when absent/empty).
    let pattern = opts.budget_desc.map(str::to_lowercase);
    let selected: Vec<&PeriodicTransaction> = rules
        .iter()
        .filter(|rule| match &pattern {
            Some(pat) => rule.header().2.to_lowercase().contains(pat.as_str()),
            None => true,
        })
        .collect();

    // Accounts that make up the selected goal tree — controls goal `Some`/`None`.
    let goal_accts: BTreeSet<String> = selected
        .iter()
        .flat_map(|rule| &rule.postings)
        .filter(|posting| goals.keeps(posting))
        .flat_map(|posting| posting.account.self_and_ancestors())
        .collect();

    // --- Actuals: per bucket, remap + clip own totals, then roll up. ---
    //
    // Each bucket's inclusive `[start, to]` range, with the last one truncated
    // at `opts.end`. `last_n_buckets` yields CONTIGUOUS, non-overlapping buckets
    // oldest → newest, so the `to` bounds ascend strictly and every posting
    // falls in at most one of them — which is what lets the binary search below
    // replace one `account_totals` re-scan per bucket (PERF-5).
    let ranges: Vec<(String, String)> = buckets
        .iter()
        .map(|key| bucket_span(key, opts.end))
        .collect::<Result<_, ReportError>>()?;

    // ONE pass over every posting, summing per FULL account name into its own
    // bucket — i.e. exactly what `account_totals(from, to)` produced per bucket,
    // in the same transaction order. The remap+clip is deliberately NOT folded
    // into this pass: it merges several accounts onto one name, and merging
    // pruned per-account totals (as below) is not the same as merging their raw
    // postings, because a commodity that nets to zero within one account is
    // dropped before the merge and so cannot widen the merged scale.
    let mut per_bucket_direct: Vec<BTreeMap<&str, MixedAmount>> =
        vec![BTreeMap::new(); ranges.len()];
    for entry in txns {
        for posting in entry.postings() {
            let date = posting.date.as_deref().unwrap_or(&entry.txn.date);
            let index = ranges.partition_point(|(_, to)| to.as_str() < date);
            let Some((start, _)) = ranges.get(index) else {
                continue; // after the last bucket
            };
            if date < start.as_str() {
                continue; // before the report span
            }
            if let Some(tally) = tally.as_deref_mut() {
                tally.note(posting, conversion)?;
            }
            if !converter.keeps(posting) {
                continue;
            }
            let entry = per_bucket_direct[index]
                .entry(posting.account.0.as_str())
                .or_default();
            converter.flow(posting, date, entry)?;
        }
    }

    // The remap+clip depends only on the account name and the (bucket-
    // independent) budgeted set, so it is resolved once per DISTINCT name
    // instead of once per account per bucket (PERF-5).
    let mut remapped: HashMap<&str, &str> = HashMap::new();
    let mut actual_own: Vec<BTreeMap<String, MixedAmount>> = Vec::with_capacity(buckets.len());
    let mut actual_incl: Vec<BTreeMap<String, MixedAmount>> = Vec::with_capacity(buckets.len());
    for direct in &per_bucket_direct {
        let mut own: BTreeMap<String, MixedAmount> = BTreeMap::new();
        for (account, ma) in direct {
            // `account_totals` prunes zero commodities in one final sweep,
            // BEFORE the remap merges accounts together.
            let mut pruned = ma.clone();
            pruned.drop_zeros();
            let name = *remapped
                .entry(account)
                .or_insert_with(|| clip(remap_account(account, &budgeted), opts.depth));
            accumulate_into(own.entry(name.to_string()).or_default(), &pruned)?;
        }
        for ma in own.values_mut() {
            ma.drop_zeros();
        }
        actual_incl.push(roll_up(&own)?);
        actual_own.push(own);
    }

    // --- Goals: per bucket, sum selected-rule occurrences, then roll up. ---
    let report_start = bucket_start(&buckets[0])?;
    let bucket_index: BTreeMap<&str, usize> = buckets
        .iter()
        .enumerate()
        .map(|(index, key)| (key.as_str(), index))
        .collect();
    let mut goal_own: Vec<BTreeMap<String, MixedAmount>> =
        (0..buckets.len()).map(|_| BTreeMap::new()).collect();
    // As written, a goal is left exactly as its rules sum it, zeros and all.
    let converting = !conversion.filter.is_all() || conversion.show_in != ShowIn::AsRecorded;
    for (date, postings) in
        goal_entries(&selected, &report_start, opts.end, first_date(txns.books()))?
    {
        let Some(&index) = bucket_index.get(bucket_key(&date, opts.interval).as_str()) else {
            continue;
        };
        let postings = || postings.iter().filter(|posting| goals.keeps(posting));
        if let Some(tally) = tally.as_deref_mut() {
            for posting in postings() {
                tally.note(posting, conversion)?;
            }
        }
        let valued_at = converting.then_some((&mut *converter, date.as_str()));
        accumulate_goal(&mut goal_own[index], postings(), opts.depth, valued_at)?;
    }
    // A converted goal is a sum of valued firings: drop what nets to zero, as
    // valuing the sum would.
    if converting {
        for goal in goal_own.iter_mut().flat_map(BTreeMap::values_mut) {
            goal.drop_zeros();
        }
    }
    let goal_incl: Vec<BTreeMap<String, MixedAmount>> =
        goal_own.iter().map(roll_up).collect::<Result<_, _>>()?;

    // --- Rows: accounts with any non-zero OWN amount (actual or goal). ---
    let row_accounts: BTreeSet<String> = actual_own
        .iter()
        .chain(&goal_own)
        .flat_map(|own| own.iter())
        .filter(|(_, ma)| !ma.is_zero())
        .map(|(account, _)| account.clone())
        .collect();

    let rows = row_accounts
        .into_iter()
        .map(|account| {
            let in_goal_tree = goal_accts.contains(&account);
            let cells = (0..buckets.len())
                .map(|bucket| BudgetCell {
                    actual: actual_incl[bucket]
                        .get(&account)
                        .cloned()
                        .unwrap_or_default(),
                    goal: in_goal_tree
                        .then(|| goal_incl[bucket].get(&account).cloned().unwrap_or_default()),
                })
                .collect();
            BudgetRow {
                depth: account.split(':').count(),
                account,
                cells,
            }
        })
        .collect();

    // --- Totals: per-bucket sum of every remapped actual / every goal. ---
    let has_goals = !goal_accts.is_empty();
    let totals = (0..buckets.len())
        .map(|bucket| {
            let mut actual = MixedAmount::new();
            for ma in actual_own[bucket].values() {
                actual = actual.ma_add(ma)?;
            }
            let goal = if has_goals {
                let mut sum = MixedAmount::new();
                for ma in goal_own[bucket].values() {
                    sum = sum.ma_add(ma)?;
                }
                Some(sum)
            } else {
                None
            };
            Ok(BudgetCell { actual, goal })
        })
        .collect::<Result<_, ReportError>>()?;

    Ok(BuiltBudget {
        report: BudgetReport {
            buckets,
            rows,
            totals,
            meta: ReportMeta::default(),
        },
        ends: ranges.into_iter().map(|(_, end)| end).collect(),
    })
}

// ===========================================================================
// Budget gaps — the income and expense no goal measures
// ===========================================================================

/// One unbudgeted category: an account with activity that no rule budgets,
/// clipped to the report depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapRow {
    /// Full, colon-delimited account name, clamped to the report depth.
    pub account: String,
    /// Number of `:`-separated segments in `account`.
    pub depth: usize,
    /// Own total over the report span, subtree-inclusive by virtue of the clip.
    pub total: MixedAmount,
}

/// What a budget does NOT cover, split by resolved account type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetGaps {
    /// Unbudgeted revenue categories, largest magnitude first.
    pub revenue: Vec<GapRow>,
    /// Unbudgeted expense categories, largest magnitude first.
    pub expense: Vec<GapRow>,
    /// Inclusive span start — the first day of the oldest bucket, echoed so the
    /// UI cannot label these figures with a range they do not cover.
    pub from: String,
    /// Inclusive span end (`opts.end`).
    pub to: String,
    /// What a conversion could not convert, and the cost-implied prices it
    /// used ([`budget_gaps_converted`]). Empty as recorded.
    pub meta: ReportMeta,
}

/// The accounts a goal actually measures: every account a rule firing in the
/// span posts to ([`budgeted_accounts`]' rules), WITHOUT the ancestor
/// expansion [`budget_report`] applies.
///
/// This is the one deliberate divergence from `budget_report`'s `budgeted` set,
/// and the whole feature turns on it. `budget_report` adds every ancestor so
/// that an unbudgeted sibling re-homes onto the nearest budgeted parent and the
/// report's totals still add up. That makes `expenses` itself "budgeted" the
/// moment ANY `expenses:*` goal exists — so with a single clothing goal,
/// `expenses:insurance` remaps to `expenses` rather than to [`UNBUDGETED`], and
/// a gaps list built on that set would be empty for every real budget.
///
/// Worse, that money is not visible anywhere else either:
/// [`budget_leaves`](super::budget_summary::budget_leaves) hides an aggregate
/// parent when a deeper budgeted row exists, so the `expenses` row carrying the insurance never reaches a bar. Measuring
/// against the rule accounts themselves asks the question the user asked — "what
/// does my budget not mention" — and an account remaps to a rule account exactly
/// when some goal's bar already includes it.
fn goal_accounts(rules: &[&PeriodicTransaction]) -> BTreeSet<String> {
    rules
        .iter()
        .flat_map(|rule| &rule.postings)
        .map(|posting| posting.account.0.clone())
        .collect()
}

/// Order one section's rows: descending by the magnitude of the primary
/// (lexically first) commodity, ties broken by account name.
///
/// Sorting on a magnitude rather than on the signed value is what lets the two
/// sections read the same way up: revenue is credit-normal, so its totals are
/// negative, and a signed descending sort would put the smallest earner first.
/// The account-name tiebreak makes the order TOTAL, so the golden bytes are
/// stable for a journal with two categories of equal size.
///
/// The keys are computed before the sort, not inside the comparator: `Dec::abs`
/// is fallible (only `i128::MIN`), and a comparator has nowhere to put an error.
fn gap_rows(totals: BTreeMap<String, MixedAmount>) -> Result<Vec<GapRow>, ReportError> {
    let mut keyed = Vec::with_capacity(totals.len());
    for (account, mut total) in totals {
        total.drop_zeros();
        if total.is_zero() {
            continue;
        }
        let magnitude = match total.iter().next() {
            Some((_, qty)) => qty.abs()?,
            None => crate::decimal::Dec::zero(),
        };
        keyed.push((
            magnitude,
            GapRow {
                depth: account.split(':').count(),
                account,
                total,
            },
        ));
    }
    keyed.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.account.cmp(&b.1.account)));
    Ok(keyed.into_iter().map(|(_, row)| row).collect())
}

/// `account` clipped to `depth`, unless that ancestor resolves to a type
/// outside `category`; then the shallowest deeper ancestor that does not,
/// falling back to `account` itself.
///
/// The clipped name is not only a label: [`crate::projections::seed_scenario`]
/// books a projection line to it. `expenses:ga ; type: A` over
/// `expenses:ga:rent ; type: X`, clipped to `expenses:ga`, turned a year of
/// rent into a monthly line on an ASSET account, which the projected balance
/// sheet then accumulated and the income statement never showed. An ancestor
/// that resolves to no type at all (an untyped parent of mixed-type children)
/// still clips, so such a name can still appear in both sections, as
/// [`budget_gaps`] documents.
fn clip_within_category<'a>(
    account: &'a str,
    depth: usize,
    declared: &BTreeMap<String, AccountType>,
    category: AccountType,
) -> &'a str {
    let segments = account.split(':').count();
    (depth.max(1)..segments)
        .map(|at| clip(account, at))
        .find(|name| {
            resolve_account_type(name, declared)
                .is_none_or(|resolved| is_category(Some(resolved), category))
        })
        .unwrap_or(account)
}

/// The revenue and expense categories `rules` do not budget, over the same span
/// [`budget_report`] would report for `opts`.
///
/// Mechanics, in order:
///
/// 1. Build the goal-account set (see [`goal_accounts`]).
/// 2. One pass over every posting dated inside the span, summed per FULL account
///    name. An account that [`remap_account`] does not send to [`UNBUDGETED`] is
///    already measured by some bar and is dropped.
/// 3. Keep only the accounts whose EFFECTIVE type is Revenue or Expense, decided
///    by [`is_account_type`] — never by the account's name. This is the step that
///    removes the cash and liability legs of every unbudgeted transaction, which
///    is what makes the single `<unbudgeted>` row of the report itself useless
///    (it nets those legs against the spending and answers nothing).
/// 4. Clip to `opts.depth` and accumulate, dropping zeros as `budget_report`
///    does — per account BEFORE the clip merges several onto one name, because
///    merging pruned totals is not the same as merging raw postings. The clip
///    stops short of an ancestor typed outside the row's section
///    ([`clip_within_category`]).
///
/// Rows are not rolled up: each is a distinct subtree clipped to the same depth,
/// so a section's rows sum to its total without double counting. A clipped name
/// whose descendants resolve to DIFFERENT types appears in both sections, each
/// holding only its own type's postings — which is the honest reading, since
/// neither figure is wrong and neither subtree is the other's.
///
/// `budget_desc` is deliberately ignored: the question is "does my budget mention
/// this", not "is it in the filtered view".
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or unrecognized bucket math.
pub fn budget_gaps(
    txns: &[Transaction],
    rules: &[PeriodicTransaction],
    declared: &BTreeMap<String, AccountType>,
    opts: &BudgetOpts,
) -> Result<BudgetGaps, ReportError> {
    let prices = ReportPrices::none();
    let conversion = Conversion::default();
    budget_gaps_with(
        txns.into(),
        rules,
        declared,
        opts,
        &mut Converter::new(&conversion, &prices),
    )
}

/// [`budget_gaps`] with its amounts filtered and shown as `conversion` says,
/// through `prices`: each posting valued at its own date, as
/// [`budget_report_converted`] values its actuals, so the section under the
/// bars reads in the bars' commodity. What nothing converts stays as its own
/// commodity on the row and is named in [`BudgetGaps::meta`].
///
/// No admission test: the budget report beside it already refused a target
/// nothing converts into, and a gap list holding only what the target cannot
/// reach is still worth showing, unconverted.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or unrecognized bucket math.
pub fn budget_gaps_converted<'a>(
    txns: impl Into<Entries<'a>>,
    rules: &[PeriodicTransaction],
    declared: &BTreeMap<String, AccountType>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &BudgetOpts,
) -> Result<BudgetGaps, ReportError> {
    let mut converter = Converter::new(conversion, prices);
    let gaps = budget_gaps_with(txns.into(), rules, declared, opts, &mut converter)?;
    Ok(BudgetGaps {
        meta: converter.meta(),
        ..gaps
    })
}

/// The one gaps pass behind [`budget_gaps`] and [`budget_gaps_converted`].
fn budget_gaps_with(
    txns: Entries<'_>,
    rules: &[PeriodicTransaction],
    declared: &BTreeMap<String, AccountType>,
    opts: &BudgetOpts,
    converter: &mut Converter<'_>,
) -> Result<BudgetGaps, ReportError> {
    // A `recognition:` rule is a schedule, never a goal,
    // even in a recognition file included by mistake.
    let rules = &*crate::accrual::without_recognition_rules(rules);
    let buckets = last_n_buckets(opts.end, opts.interval, opts.count)?;
    // No buckets is no span (`budget_report` returns the empty report here for
    // the same reason). The dates still have to be well-formed, so the empty
    // span is the zero-length one ending where the request asked.
    let Some(first) = buckets.first() else {
        return Ok(BudgetGaps {
            revenue: Vec::new(),
            expense: Vec::new(),
            from: opts.end.to_string(),
            to: opts.end.to_string(),
            meta: ReportMeta::default(),
        });
    };
    let from = bucket_start(first)?;
    let to = opts.end.to_string();

    let budgeted = goal_accounts(&firing_in(rules, &from, &to)?);

    // Per FULL account name, exactly as `budget_report`'s first pass does, so the
    // two agree about what a posting's date and amount mean.
    let mut direct: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    for entry in txns {
        for posting in entry.postings() {
            let date = posting.date.as_deref().unwrap_or(&entry.txn.date);
            if compare_iso(date, &from) == Ordering::Less
                || compare_iso(date, &to) == Ordering::Greater
            {
                continue;
            }
            if !converter.keeps(posting) {
                continue;
            }
            let entry = direct.entry(posting.account.0.as_str()).or_default();
            converter.flow(posting, date, entry)?;
        }
    }

    let mut revenue: BTreeMap<String, MixedAmount> = BTreeMap::new();
    let mut expense: BTreeMap<String, MixedAmount> = BTreeMap::new();
    for (&account, ma) in &direct {
        if remap_account(account, &budgeted) != UNBUDGETED {
            continue;
        }
        // `is_account_type`, not `resolve_account_type`: it folds the subtypes
        // into their parents, so a declared `type: G` (gain) account counts as
        // revenue instead of vanishing from both sections.
        let (section, category) = if is_account_type(account, declared, AccountType::Revenue) {
            (&mut revenue, AccountType::Revenue)
        } else if is_account_type(account, declared, AccountType::Expense) {
            (&mut expense, AccountType::Expense)
        } else {
            continue;
        };
        let mut pruned = ma.clone();
        pruned.drop_zeros();
        let name = clip_within_category(account, opts.depth, declared, category).to_string();
        accumulate_into(section.entry(name).or_default(), &pruned)?;
    }

    Ok(BudgetGaps {
        revenue: gap_rows(revenue)?,
        expense: gap_rows(expense)?,
        from,
        to,
        meta: ReportMeta::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{txn, usd};
    use super::*;
    use crate::decimal::Dec;
    use crate::model::{
        AccountName, Amount, AmountStyle, Commodity, CommoditySide, PeriodExpr, Posting,
        PostingType, SourcePos, Status,
    };
    use std::path::PathBuf;

    /// A `MixedAmount` of `cents` USD (2 places).
    fn usd_ma(cents: i128) -> MixedAmount {
        MixedAmount::single(Commodity("$".into()), Dec::new(cents, 2))
    }

    /// A whole-dollar unbalanced-virtual (`(account)`) posting, mirroring how
    /// budget goals are written.
    fn goal_posting(account: &str, dollars: i128) -> Posting {
        Posting {
            account_as_written: None,
            status: Status::Unmarked,
            ptype: PostingType::Virtual,
            account: AccountName(account.to_string()),
            amounts: vec![Amount {
                commodity_as_written: None,
                commodity: Commodity("$".into()),
                quantity: Dec::new(dollars, 0),
                style: AmountStyle {
                    side: CommoditySide::Left,
                    spaced: false,
                    decimal_mark: Some('.'),
                    digit_groups: None,
                    precision: 0,
                },
                cost: None,
                lot: None,
            }],
            balance_assertion: None,
            date: None,
            date2: None,
            comment: String::new(),
            tags: Vec::new(),
            generated: None,
            elided: false,
            lot: None,
            lot_marks: crate::model::LotMarks::default(),
        }
    }

    /// A bare fixed-interval rule — `~ monthly`, `~ weekly`. The shape every
    /// fixture in this repo used before period expressions grew a grammar, kept
    /// as the default so those tests go on asserting what they always did.
    fn rule(period: PeriodExpr, description: &str, postings: Vec<Posting>) -> PeriodicTransaction {
        spec_rule(
            PeriodSpec {
                raw: crate::periodic::period_word(period).to_string(),
                kind: PeriodKind::Every {
                    unit: period,
                    multiplier: 1,
                },
                start: None,
                end: None,
            },
            description,
            postings,
        )
    }

    /// A rule with an arbitrary period spec.
    fn spec_rule(
        period: PeriodSpec,
        description: &str,
        postings: Vec<Posting>,
    ) -> PeriodicTransaction {
        PeriodicTransaction {
            elided: None,
            period,
            description: description.to_string(),
            comment: String::new(),
            tags: Vec::new(),
            postings,
            // The report never reads a rule's position; only the editor does.
            source_span: (
                SourcePos { line: 1, column: 1 },
                SourcePos { line: 2, column: 1 },
            ),
            source_file: PathBuf::from("budget.journal"),
        }
    }

    fn row<'a>(report: &'a BudgetReport, account: &str) -> &'a BudgetRow {
        report
            .rows
            .iter()
            .find(|r| r.account == account)
            .unwrap_or_else(|| panic!("row {account} exists"))
    }

    fn opts<'a>(end: &'a str, count: usize, budget_desc: Option<&'a str>) -> BudgetOpts<'a> {
        BudgetOpts {
            end,
            interval: Interval::Monthly,
            count,
            depth: 99,
            budget_desc,
        }
    }

    /// A monthly food+bus goal with an unbudgeted cash leg: goals, an inclusive
    /// (subaccount-rolled) actual, and the `<unbudgeted>` catch-all.
    #[test]
    fn basic_goal_actual_and_unbudgeted() {
        let rules = vec![rule(
            PeriodExpr::Monthly,
            "household budget",
            vec![
                goal_posting("expenses:food", 400),
                goal_posting("expenses:bus", 20),
            ],
        )];
        let txns = vec![
            txn(
                1,
                "2026-01-05",
                vec![
                    ("expenses:food", vec![usd(35_200)]),
                    ("assets:checking", vec![usd(-35_200)]),
                ],
            ),
            txn(
                2,
                "2026-01-12",
                vec![
                    ("expenses:bus", vec![usd(2300)]),
                    ("assets:checking", vec![usd(-2300)]),
                ],
            ),
            // A subaccount without its own goal rolls into expenses:food.
            txn(
                3,
                "2026-01-20",
                vec![
                    ("expenses:food:dining", vec![usd(8000)]),
                    ("assets:checking", vec![usd(-8000)]),
                ],
            ),
        ];

        let report = budget_report(&txns, &rules, &opts("2026-01-31", 1, None)).unwrap();
        assert_eq!(report.buckets, ["2026-01"]);
        assert_eq!(
            report
                .rows
                .iter()
                .map(|r| r.account.as_str())
                .collect::<Vec<_>>(),
            ["<unbudgeted>", "expenses:bus", "expenses:food"]
        );

        // food actual is subaccount-inclusive ($352 + $80 dining) with a $400 goal.
        let food = &row(&report, "expenses:food").cells[0];
        assert_eq!(food.actual, usd_ma(43_200));
        assert_eq!(food.goal, Some(usd_ma(40_000)));

        let bus = &row(&report, "expenses:bus").cells[0];
        assert_eq!(bus.actual, usd_ma(2300));
        assert_eq!(bus.goal, Some(usd_ma(2000)));

        // <unbudgeted> = all cash, no goal.
        let unbudgeted = &row(&report, "<unbudgeted>").cells[0];
        assert_eq!(unbudgeted.actual, usd_ma(-45_500));
        assert_eq!(unbudgeted.goal, None);

        // Totals net to zero; goal is the sum of the goals.
        assert_eq!(report.totals[0].actual, MixedAmount::new());
        assert_eq!(report.totals[0].goal, Some(usd_ma(42_000)));
    }

    /// Goals on leaf accounts aggregate onto the parent row, whose inclusive
    /// actual includes an unbudgeted sibling remapped onto it.
    #[test]
    fn parent_goal_is_aggregated_from_children() {
        let rules = vec![rule(
            PeriodExpr::Monthly,
            "category goals",
            vec![
                goal_posting("expenses:food:groceries", 300),
                goal_posting("expenses:food:dining", 150),
            ],
        )];
        let txns = vec![
            txn(
                1,
                "2026-01-03",
                vec![
                    ("expenses:food:groceries", vec![usd(28_000)]),
                    ("assets:checking", vec![usd(-28_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-09",
                vec![
                    ("expenses:food:dining", vec![usd(12_000)]),
                    ("assets:checking", vec![usd(-12_000)]),
                ],
            ),
            // Unbudgeted sibling: remaps onto expenses:food, keeping it visible.
            txn(
                3,
                "2026-01-14",
                vec![
                    ("expenses:food:snacks", vec![usd(2500)]),
                    ("assets:checking", vec![usd(-2500)]),
                ],
            ),
        ];

        let report = budget_report(&txns, &rules, &opts("2026-01-31", 1, None)).unwrap();
        // The parent row aggregates the children's goals ($300 + $150) and shows
        // the inclusive actual ($280 + $120 + $25 snacks).
        let food = &row(&report, "expenses:food").cells[0];
        assert_eq!(food.goal, Some(usd_ma(45_000)));
        assert_eq!(food.actual, usd_ma(42_500));
        // The bare `expenses` parent has no own amount → elided.
        assert!(report.rows.iter().all(|r| r.account != "expenses"));
    }

    /// `--budget=DESCPAT` narrows which rules supply goals; accounts budgeted
    /// only by a non-selected rule still show, but with a `None` goal.
    #[test]
    fn budget_descpat_selects_goals_only() {
        let rules = vec![
            rule(
                PeriodExpr::Monthly,
                "groceries and transit",
                vec![
                    goal_posting("expenses:food", 400),
                    goal_posting("expenses:bus", 30),
                ],
            ),
            rule(
                PeriodExpr::Monthly,
                "housing costs",
                vec![goal_posting("expenses:rent", 1500)],
            ),
        ];
        let txns = vec![
            txn(
                1,
                "2026-01-06",
                vec![
                    ("expenses:food", vec![usd(35_200)]),
                    ("assets:checking", vec![usd(-35_200)]),
                ],
            ),
            txn(
                2,
                "2026-01-15",
                vec![
                    ("expenses:rent", vec![usd(150_000)]),
                    ("assets:checking", vec![usd(-150_000)]),
                ],
            ),
        ];

        let report = budget_report(&txns, &rules, &opts("2026-01-31", 1, Some("housing"))).unwrap();
        // rent has a goal from the selected rule…
        assert_eq!(
            row(&report, "expenses:rent").cells[0].goal,
            Some(usd_ma(150_000))
        );
        // …food is still a row (budgeted by the other rule) but has no goal.
        let food = &row(&report, "expenses:food").cells[0];
        assert_eq!(food.actual, usd_ma(35_200));
        assert_eq!(food.goal, None);
        // Case-insensitive substring: "GROCER" matches "groceries and transit".
        let grocer = budget_report(&txns, &rules, &opts("2026-01-31", 1, Some("GROCER"))).unwrap();
        assert_eq!(
            row(&grocer, "expenses:food").cells[0].goal,
            Some(usd_ma(40_000))
        );
        assert_eq!(row(&grocer, "expenses:rent").cells[0].goal, None);
    }

    /// SEC-2: `count == 0` gives `last_n_buckets` an empty vec, and
    /// `bucket_start(&buckets[0])` panicked with `index out of bounds`. It must
    /// return the well-formed empty report instead — all three fields present
    /// and empty, which is what the SPA's `decodeBudgetReport` requires.
    #[test]
    fn zero_count_yields_an_empty_report_not_a_panic() {
        let rules = vec![rule(
            PeriodExpr::Monthly,
            "household budget",
            vec![goal_posting("expenses:food", 400)],
        )];
        let txns = vec![txn(
            1,
            "2026-01-05",
            vec![
                ("expenses:food", vec![usd(35_200)]),
                ("assets:checking", vec![usd(-35_200)]),
            ],
        )];

        let report = budget_report(&txns, &rules, &opts("2026-01-31", 0, None)).unwrap();
        assert!(report.buckets.is_empty());
        assert!(report.rows.is_empty());
        assert!(report.totals.is_empty());
    }

    /// The empty-bucket guard must not disturb the ordinary path: one bucket
    /// still reports normally with the very same inputs.
    #[test]
    fn one_count_still_reports_normally() {
        let rules = vec![rule(
            PeriodExpr::Monthly,
            "household budget",
            vec![goal_posting("expenses:food", 400)],
        )];
        let txns = vec![txn(
            1,
            "2026-01-05",
            vec![
                ("expenses:food", vec![usd(35_200)]),
                ("assets:checking", vec![usd(-35_200)]),
            ],
        )];

        let report = budget_report(&txns, &rules, &opts("2026-01-31", 1, None)).unwrap();
        assert_eq!(report.buckets, ["2026-01"]);
        assert_eq!(report.totals.len(), 1);
        assert_eq!(
            row(&report, "expenses:food").cells[0].actual,
            usd_ma(35_200)
        );
    }

    /// A weekly rule contributes once per occurrence within a monthly bucket.
    #[test]
    fn weekly_rule_sums_occurrences_into_monthly_bucket() {
        let rules = vec![rule(
            PeriodExpr::Weekly,
            "",
            vec![goal_posting("expenses:food", 100)],
        )];
        let report = budget_report(&[], &rules, &opts("2026-02-28", 2, None)).unwrap();
        // Jan and Feb 2026 each have 4 Monday occurrences (5/12/19/26 and
        // 2/9/16/23); hledger does NOT clip a partial first week, so both months
        // are 4 × $100 = $400 (verified against the weekly.journal golden).
        assert_eq!(report.buckets, ["2026-01", "2026-02"]);
        let food = row(&report, "expenses:food");
        assert_eq!(food.cells[0].goal, Some(usd_ma(40_000)));
        assert_eq!(food.cells[1].goal, Some(usd_ma(40_000)));
    }

    /// `range_goals` over a span is the sum of `budget_report`'s monthly goal
    /// cells over the same span: one occurrence walk, two shapes.
    /// It keeps each account's OWN goal; parents aggregate only in the report.
    /// The weekly goal falls on Thursdays from 2026-01-01, beside the monthly
    /// rule: nine of them, as `hledger bal --budget` (2.0.99) counts.
    #[test]
    fn range_goals_sum_the_budget_reports_own_goals() {
        let rules = vec![
            rule(
                PeriodExpr::Weekly,
                "",
                vec![goal_posting("expenses:food", 100)],
            ),
            rule(
                PeriodExpr::Monthly,
                "",
                vec![
                    goal_posting("expenses:food:groceries", 50),
                    goal_posting("income:salary", -3000),
                ],
            ),
        ];
        let goals = range_goals(&rules, None, "2026-01-01", "2026-02-28")
            .and_then(|goals| goals.written())
            .unwrap();
        assert_eq!(
            goals,
            BTreeMap::from([
                ("expenses:food".to_string(), usd_ma(90_000)),
                ("expenses:food:groceries".to_string(), usd_ma(10_000)),
                ("income:salary".to_string(), usd_ma(-600_000)),
            ])
        );
        let report = budget_report(&[], &rules, &opts("2026-02-28", 2, None)).unwrap();
        let summed = |account: &str| {
            row(&report, account)
                .cells
                .iter()
                .filter_map(|cell| cell.goal.clone())
                .try_fold(MixedAmount::new(), |acc, goal| acc.ma_add(&goal))
                .unwrap()
        };
        assert_eq!(summed("expenses:food:groceries"), usd_ma(10_000));
        // The report's parent row is inclusive: its own goal plus the child's.
        assert_eq!(summed("expenses:food"), usd_ma(100_000));
    }

    /// The longest rule moves the goal start, and a rule with no `from` is
    /// phased from there: `every mon,thu` starts the goals on Monday 01-05
    /// (before the journal's first date), so the monthly goal falls on the
    /// 5th, in the week of February 2nd rather than the week before. As
    /// `hledger bal --budget -W -b 2026-01-26 -e 2026-02-09` (2.0.99) has it.
    #[test]
    fn the_longest_rule_phases_the_others_from_the_goal_start() {
        let journal = crate::parse::parse_journal(
            "~ monthly\n    (expenses:food)   $300\n\n\
             ~ every mon,thu\n    (expenses:lunch)   $12\n\n\
             2026-01-07 lunch\n    expenses:lunch   $11\n    assets:cash\n\n\
             2026-02-03 groceries\n    expenses:food   $280\n    assets:cash\n",
            "t.journal",
        )
        .unwrap();
        let report = budget_report(
            &journal.transactions,
            &journal.periodic_transactions,
            &BudgetOpts {
                end: "2026-02-08",
                interval: Interval::Weekly,
                count: 2,
                depth: usize::MAX,
                budget_desc: None,
            },
        )
        .unwrap();
        let goals = |account: &str| -> Vec<Option<MixedAmount>> {
            row(&report, account)
                .cells
                .iter()
                .map(|cell| cell.goal.clone())
                .collect()
        };
        assert_eq!(
            goals("expenses:food"),
            [Some(MixedAmount::new()), Some(usd_ma(30_000))]
        );
        assert_eq!(
            goals("expenses:lunch"),
            [Some(usd_ma(2_400)), Some(usd_ma(2_400))]
        );
    }

    // -----------------------------------------------------------------------
    // Period grammar: every expectation below was read off `hledger 1.52
    // bal -M --budget` before it was written down.
    // -----------------------------------------------------------------------

    /// A spec built the way the parser builds one, for a test that cares about
    /// the shape rather than the spelling.
    fn spec(kind: PeriodKind, start: Option<&str>, end: Option<&str>) -> PeriodSpec {
        PeriodSpec {
            raw: "(test)".to_string(),
            kind,
            start: start.map(str::to_string),
            end: end.map(str::to_string),
        }
    }

    /// The goal in each bucket of a one-rule report over Jan–Jun 2026, in whole
    /// dollars, so a test reads as the row hledger prints.
    fn monthly_goals(period: PeriodSpec) -> Vec<i128> {
        let rules = vec![spec_rule(period, "", vec![goal_posting("expenses:x", 10)])];
        let report = budget_report(&[], &rules, &opts("2026-06-30", 6, None)).unwrap();
        match report.rows.iter().find(|r| r.account == "expenses:x") {
            Some(row) => row
                .cells
                .iter()
                .map(|cell| {
                    // Whole dollars, whatever scale the accumulation settled on.
                    cell.goal.as_ref().map_or(0, |goal| {
                        goal.iter()
                            .next()
                            .map_or(0, |(_, dec)| dec.mantissa / 10_i128.pow(dec.places))
                    })
                })
                .collect(),
            // No row at all is the honest answer for a rule that never fires.
            None => vec![0; 6],
        }
    }

    /// `from` is a phase ANCHOR, not a lower bound: a mid-month `from` moves
    /// every occurrence to that day of the month. `to` is EXCLUSIVE.
    #[test]
    fn from_anchors_the_phase_and_to_is_exclusive() {
        let monthly = PeriodKind::Every {
            unit: PeriodExpr::Monthly,
            multiplier: 1,
        };
        // Unbounded: every month.
        assert_eq!(monthly_goals(spec(monthly, None, None)), [10; 6]);
        // `from` in the middle of the span: March onward.
        assert_eq!(
            monthly_goals(spec(monthly, Some("2026-03-01"), None)),
            [0, 0, 10, 10, 10, 10]
        );
        // `to 2026-05-01` is exclusive, so May does NOT fire.
        assert_eq!(
            monthly_goals(spec(monthly, Some("2026-03-01"), Some("2026-05-01"))),
            [0, 0, 10, 10, 0, 0]
        );
        // `to 2026-05-15` DOES admit the May 1 occurrence — the bound is
        // compared against the occurrence date, with no snapping.
        assert_eq!(
            monthly_goals(spec(monthly, Some("2026-03-01"), Some("2026-05-15"))),
            [0, 0, 10, 10, 10, 0]
        );
        // A mid-month anchor fires on the 15th, so `to 2026-05-15` now excludes
        // May: the occurrence falls exactly on the exclusive bound.
        assert_eq!(
            monthly_goals(spec(monthly, Some("2026-03-15"), Some("2026-05-15"))),
            [0, 0, 10, 10, 0, 0]
        );
    }

    /// A multiplier steps N units at a time, phased from `from` when there is
    /// one and from the report span otherwise.
    #[test]
    fn multiplier_steps_and_takes_its_phase_from_the_bound() {
        let every_2_months = PeriodKind::Every {
            unit: PeriodExpr::Monthly,
            multiplier: 2,
        };
        // No bound: phase comes from the span start (January).
        assert_eq!(
            monthly_goals(spec(every_2_months, None, None)),
            [10, 0, 10, 0, 10, 0]
        );
        // `from` February shifts the whole sequence.
        assert_eq!(
            monthly_goals(spec(every_2_months, Some("2026-02-01"), None)),
            [0, 10, 0, 10, 0, 10]
        );
        // A `from` BEFORE the span still sets the phase.
        assert_eq!(
            monthly_goals(spec(every_2_months, Some("2025-12-01"), None)),
            [0, 10, 0, 10, 0, 10]
        );
    }

    /// `~ 2026-04-15` contributes to exactly one bucket, and nothing outside the
    /// span contributes at all.
    #[test]
    fn once_fires_in_a_single_bucket() {
        assert_eq!(
            monthly_goals(spec(PeriodKind::Once, Some("2026-04-15"), None)),
            [0, 0, 0, 10, 0, 0]
        );
        assert_eq!(
            monthly_goals(spec(PeriodKind::Once, Some("2027-04-15"), None)),
            [0; 6]
        );
    }

    /// `every 12/25` fires once a year, so a Jan–Jun report sees it never.
    #[test]
    fn annual_fires_on_its_month_and_day() {
        let christmas = PeriodKind::Annual { month: 12, day: 25 };
        assert_eq!(monthly_goals(spec(christmas, None, None)), [0; 6]);
        let june = PeriodKind::Annual { month: 6, day: 30 };
        assert_eq!(monthly_goals(spec(june, None, None)), [0, 0, 0, 0, 0, 10]);
    }

    /// An anchored rule fires once per month regardless of which day it names,
    /// so a monthly report cannot tell it from `~ monthly` — which is exactly
    /// what hledger shows.
    #[test]
    fn monthly_anchored_fires_once_per_month() {
        for anchor in [
            Anchor::DayOfMonth(15),
            Anchor::NthWeekday { nth: 3, weekday: 2 },
        ] {
            let kind = PeriodKind::Anchored {
                unit: PeriodExpr::Monthly,
                anchor,
            };
            assert_eq!(monthly_goals(spec(kind, None, None)), [10; 6], "{anchor:?}");
        }
        // A `from` past the anchored day skips that month: hledger's
        // `every 15th day of month from 2026-03-16` first fires 04-15.
        let fifteenth = PeriodKind::Anchored {
            unit: PeriodExpr::Monthly,
            anchor: Anchor::DayOfMonth(15),
        };
        assert_eq!(
            monthly_goals(spec(fifteenth, Some("2026-03-16"), None)),
            [0, 0, 0, 10, 10, 10]
        );
    }

    /// A weekday-anchored rule fires 4 or 5 times a month. 2026 Tuesdays:
    /// Jan 4, Feb 4, Mar 5, Apr 4, May 4, Jun 5 — verified against hledger.
    #[test]
    fn weekly_anchored_counts_its_weekday_per_month() {
        let tuesdays = PeriodKind::Anchored {
            unit: PeriodExpr::Weekly,
            anchor: Anchor::Weekday(2),
        };
        assert_eq!(
            monthly_goals(spec(tuesdays, None, None)),
            [40, 40, 50, 40, 40, 50]
        );
    }

    /// A fifth weekday a month lacks falls in the next month, from the first
    /// one on or after the span's start (or the rule's `from`): hledger
    /// 2.0.99's dates, checked 2026-12-21.
    #[test]
    fn a_missing_fifth_weekday_falls_in_the_next_month() {
        let dates = |expr: &str| {
            occurrences(
                "2026-01-01",
                "2026-06-30",
                &crate::parse::parse_period_spec(expr),
            )
            .unwrap()
        };
        assert_eq!(
            dates("every 5th friday"),
            [
                "2026-01-30",
                "2026-03-06",
                "2026-04-03",
                "2026-05-01",
                "2026-05-29"
            ]
        );
        assert_eq!(
            dates("every 5th monday from 2026-01"),
            ["2026-03-02", "2026-05-04", "2026-06-01", "2026-06-29"]
        );
    }

    /// A rule whose period this engine cannot state contributes no goals. It is
    /// deliberate under-reporting rather than a guess — and the editor locks the
    /// rule, so the user is told rather than left to wonder.
    #[test]
    fn unsupported_period_contributes_nothing() {
        assert_eq!(
            monthly_goals(spec(PeriodKind::Unsupported, None, None)),
            [0; 6]
        );
    }

    /// `hledger print --forecast=<start>..` (1.52), transcribed: a rule with no
    /// `from` is phased from the forecast start itself; a rule with `from`, an
    /// anchored rule and a dated one-off are read exactly as the budget reads
    /// them.
    #[test]
    fn a_forecast_phases_a_bare_interval_from_its_own_start() {
        let every = |unit, multiplier, from: Option<&str>| {
            spec(PeriodKind::Every { unit, multiplier }, from, None)
        };
        let first = |start: &str, spec: &PeriodSpec, n: usize| -> Vec<String> {
            forecast_occurrences(start, "2028-12-31", spec)
                .unwrap()
                .into_iter()
                .take(n)
                .collect()
        };
        // 2026-10-01 is a Thursday: no snapping back to Monday.
        let weekly = every(PeriodExpr::Weekly, 1, None);
        assert_eq!(
            first("2026-10-01", &weekly, 3),
            ["2026-10-01", "2026-10-08", "2026-10-15"]
        );
        assert_eq!(
            first("2026-10-01", &every(PeriodExpr::Weekly, 2, None), 3),
            ["2026-10-01", "2026-10-15", "2026-10-29"]
        );
        // Not January 1st, and not the 1st of the month either.
        assert_eq!(
            first("2026-10-01", &every(PeriodExpr::Yearly, 1, None), 2),
            ["2026-10-01", "2027-10-01"]
        );
        assert_eq!(
            first("2026-10-05", &every(PeriodExpr::Monthly, 1, None), 3),
            ["2026-10-05", "2026-11-05", "2026-12-05"]
        );
        assert_eq!(
            first("2026-10-17", &every(PeriodExpr::Quarterly, 1, None), 2),
            ["2026-10-17", "2027-01-17"]
        );
        // `from` is the rule's own phase, in both readings.
        let from = every(PeriodExpr::Weekly, 2, Some("2026-09-03"));
        assert_eq!(first("2026-10-05", &from, 2), ["2026-10-15", "2026-10-29"]);
        let monthly_from = every(PeriodExpr::Monthly, 1, Some("2026-01-15"));
        assert_eq!(
            first("2026-10-17", &monthly_from, 2),
            ["2026-11-15", "2026-12-15"]
        );
        // Anchored forms are a lower bound, unchanged.
        let fifteenth = spec(
            PeriodKind::Anchored {
                unit: PeriodExpr::Monthly,
                anchor: Anchor::DayOfMonth(15),
            },
            None,
            None,
        );
        assert_eq!(
            first("2026-10-17", &fifteenth, 2),
            occurrences("2026-10-17", "2028-12-31", &fifteenth).unwrap()[..2]
        );
        // And the budget reading itself does not move.
        assert_eq!(
            occurrences("2026-10-01", "2026-10-31", &weekly).unwrap(),
            ["2026-10-05", "2026-10-12", "2026-10-19", "2026-10-26"]
        );
    }

    /// The regression that matters most: a bare fixed interval must produce the
    /// dates the pre-grammar bucket walk produced, or every committed golden
    /// moves. Asserted directly on `occurrences` for all five units.
    #[test]
    fn bare_intervals_still_walk_bucket_starts() {
        let bare = |unit| {
            spec(
                PeriodKind::Every {
                    unit,
                    multiplier: 1,
                },
                None,
                None,
            )
        };
        // Monthly/quarterly/yearly from a bucket-aligned start.
        assert_eq!(
            occurrences("2026-01-01", "2026-06-30", &bare(PeriodExpr::Monthly)).unwrap(),
            [
                "2026-01-01",
                "2026-02-01",
                "2026-03-01",
                "2026-04-01",
                "2026-05-01",
                "2026-06-01"
            ]
        );
        assert_eq!(
            occurrences("2026-01-01", "2026-12-31", &bare(PeriodExpr::Quarterly)).unwrap(),
            ["2026-01-01", "2026-04-01", "2026-07-01", "2026-10-01"]
        );
        assert_eq!(
            occurrences("2026-01-01", "2027-12-31", &bare(PeriodExpr::Yearly)).unwrap(),
            ["2026-01-01", "2027-01-01"]
        );
        // Weekly phases on ISO Mondays and drops the partial leading week —
        // 2026-01-01 is a Thursday, and its week began 2025-12-29.
        assert_eq!(
            occurrences("2026-01-01", "2026-01-31", &bare(PeriodExpr::Weekly)).unwrap(),
            ["2026-01-05", "2026-01-12", "2026-01-19", "2026-01-26"]
        );
        assert_eq!(
            occurrences("2026-01-01", "2026-01-04", &bare(PeriodExpr::Daily))
                .unwrap()
                .len(),
            4
        );
    }

    /// The books every budgeted-account test below reads: a gym plan that
    /// ended in 2025, a food goal, and insurance that starts in June 2026,
    /// with January 2026 spending on all three.
    const ENDED_AND_LATER: &str = "~ monthly from 2025-01-01 to 2025-07-01  old plan\n    \
        (expenses:gym)   $40\n\n~ monthly  food\n    (expenses:food)   $300\n\n\
        ~ yearly from 2026-06-01  insurance\n    (expenses:insurance)   $1200\n\n\
        2026-01-05 gym\n    expenses:gym   $35\n    assets:cash\n\n\
        2026-01-10 groceries\n    expenses:food   $280\n    assets:cash\n\n\
        2026-01-20 insurance\n    expenses:insurance   $100\n    assets:cash\n";

    /// Only a rule that fires in the report's span budgets an account, as
    /// hledger 2.0.99 has it (`bal --budget -M -b 2026-01 -e 2026-02`): the
    /// gym plan has ended and insurance hasn't begun, so their spending is
    /// re-homed onto the budgeted `expenses` parent.
    #[test]
    fn only_rules_firing_in_the_span_budget_an_account() {
        let journal = crate::parse::parse_journal(ENDED_AND_LATER, "t.journal").unwrap();
        let report = budget_report(
            &journal.transactions,
            &journal.periodic_transactions,
            &opts("2026-01-31", 1, None),
        )
        .unwrap();
        let rows: Vec<&str> = report.rows.iter().map(|r| r.account.as_str()).collect();
        assert_eq!(rows, ["<unbudgeted>", "expenses", "expenses:food"]);
        let cell = |account: &str| row(&report, account).cells[0].clone();
        assert_eq!(cell("expenses").actual, usd_ma(41_500));
        assert_eq!(cell("expenses").goal, Some(usd_ma(30_000)));
        assert_eq!(cell("expenses:food").actual, usd_ma(28_000));
        assert_eq!(cell("<unbudgeted>").actual, usd_ma(-41_500));
        assert_eq!(cell("<unbudgeted>").goal, None);
    }

    /// The span runs each rule from the report's start, not from the goals':
    /// a `~ yearly` rule whose goal falls in January still budgets a
    /// February-only report (hledger 2.0.99 keeps `expenses:car` its own row).
    #[test]
    fn a_yearly_rule_budgets_a_month_its_goal_falls_outside() {
        let journal = crate::parse::parse_journal(
            "~ yearly  car\n    (expenses:car)   $600\n\n\
             ~ monthly  food\n    (expenses:food)   $300\n\n\
             2026-01-05 groceries\n    expenses:food   $280\n    assets:cash\n\n\
             2026-02-10 tyres\n    expenses:car   $90\n    assets:cash\n",
            "t.journal",
        )
        .unwrap();
        let report = budget_report(
            &journal.transactions,
            &journal.periodic_transactions,
            &opts("2026-02-28", 1, None),
        )
        .unwrap();
        let rows: Vec<&str> = report.rows.iter().map(|r| r.account.as_str()).collect();
        assert_eq!(rows, ["<unbudgeted>", "expenses:car", "expenses:food"]);
        assert_eq!(row(&report, "expenses:car").cells[0].actual, usd_ma(9000));
        assert_eq!(row(&report, "<unbudgeted>").cells[0].actual, usd_ma(-9000));
    }

    // -----------------------------------------------------------------------
    // budget_gaps
    // -----------------------------------------------------------------------

    /// The declared types a gaps test needs, as the `declared_types` map the
    /// engine takes.
    fn declared(pairs: &[(&str, AccountType)]) -> BTreeMap<String, AccountType> {
        pairs
            .iter()
            .map(|(name, ty)| ((*name).to_string(), *ty))
            .collect()
    }

    /// The gaps window: one January, at the depth the Budget tab opens on.
    /// Separate from [`opts`] because that one uses depth 99 (no clip), and the
    /// clip is half of what these tests are about.
    fn gap_opts(end: &str, count: usize, depth: usize) -> BudgetOpts<'_> {
        BudgetOpts {
            end,
            interval: Interval::Monthly,
            count,
            depth,
            budget_desc: None,
        }
    }

    /// The three transactions every gaps test below shares: a budgeted category,
    /// an unbudgeted one, and some income — each with a cash leg.
    fn gap_txns() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2026-01-05",
                vec![
                    ("expenses:food:groceries", vec![usd(35_200)]),
                    ("assets:checking", vec![usd(-35_200)]),
                ],
            ),
            txn(
                2,
                "2026-01-12",
                vec![
                    ("expenses:insurance:auto", vec![usd(14_000)]),
                    ("liabilities:cc:visa", vec![usd(-14_000)]),
                ],
            ),
            txn(
                3,
                "2026-01-25",
                vec![
                    ("income:consulting", vec![usd(-90_000)]),
                    ("assets:checking", vec![usd(90_000)]),
                ],
            ),
        ]
    }

    fn accounts(rows: &[GapRow]) -> Vec<&str> {
        rows.iter().map(|row| row.account.as_str()).collect()
    }

    /// With nothing budgeted, every revenue and expense subtree is a gap — and
    /// the cash and card legs, which dominate the report's own `<unbudgeted>`
    /// row and net it to nonsense, are not.
    #[test]
    fn gaps_list_income_and_expense_and_never_the_funding_legs() {
        let gaps = budget_gaps(
            &gap_txns(),
            &[],
            &BTreeMap::new(),
            &gap_opts("2026-01-31", 1, 2),
        )
        .unwrap();

        assert_eq!(accounts(&gaps.revenue), ["income:consulting"]);
        assert_eq!(gaps.revenue[0].total, usd_ma(-90_000));
        // Ordered by magnitude, so the biggest thing the budget misses is first.
        assert_eq!(
            accounts(&gaps.expense),
            ["expenses:food", "expenses:insurance"]
        );
        assert_eq!(gaps.expense[0].total, usd_ma(35_200));
        assert_eq!(gaps.expense[0].depth, 2);
        // The span the figures cover, echoed for the UI to label them with.
        assert_eq!(
            (gaps.from.as_str(), gaps.to.as_str()),
            ("2026-01-01", "2026-01-31")
        );
    }

    /// A budgeted subtree is covered and drops out; its unbudgeted SIBLING does
    /// not.
    ///
    /// This is the regression that decides whether the feature says anything at
    /// all. `budget_report`'s own `budgeted` set contains every ANCESTOR of a
    /// goal account, so one `expenses:food` goal makes bare `expenses` budgeted
    /// and `remap_account` sends insurance there instead of to `<unbudgeted>` —
    /// an empty gaps list for every journal that has a budget. See
    /// `goal_accounts`.
    #[test]
    fn a_budgeted_subtree_is_covered_but_its_sibling_is_still_a_gap() {
        let rules = vec![rule(
            PeriodExpr::Monthly,
            "household budget",
            vec![goal_posting("expenses:food", 400)],
        )];
        let gaps = budget_gaps(
            &gap_txns(),
            &rules,
            &BTreeMap::new(),
            &gap_opts("2026-01-31", 1, 2),
        )
        .unwrap();

        assert_eq!(accounts(&gaps.expense), ["expenses:insurance"]);
        assert_eq!(accounts(&gaps.revenue), ["income:consulting"]);
    }

    /// A rule that has ended, or hasn't begun, covers nothing: the gym plan
    /// over in 2025 and the insurance from June leave both a gap in January.
    #[test]
    fn a_rule_outside_the_span_leaves_its_category_a_gap() {
        let journal = crate::parse::parse_journal(ENDED_AND_LATER, "t.journal").unwrap();
        let gaps = budget_gaps(
            &journal.transactions,
            &journal.periodic_transactions,
            &BTreeMap::new(),
            &gap_opts("2026-01-31", 1, 2),
        )
        .unwrap();
        assert_eq!(
            accounts(&gaps.expense),
            ["expenses:insurance", "expenses:gym"]
        );
    }

    /// Depth clips exactly as the bars do, so the two halves of the screen name
    /// categories the same way.
    #[test]
    fn gaps_clip_to_the_report_depth() {
        let deep = budget_gaps(
            &gap_txns(),
            &[],
            &BTreeMap::new(),
            &gap_opts("2026-01-31", 1, 99),
        )
        .unwrap();
        assert_eq!(
            accounts(&deep.expense),
            ["expenses:food:groceries", "expenses:insurance:auto"],
            "an unclipped gap keeps the account's own full name"
        );

        let rolled = budget_gaps(
            &gap_txns(),
            &[],
            &BTreeMap::new(),
            &gap_opts("2026-01-31", 1, 1),
        )
        .unwrap();
        assert_eq!(accounts(&rolled.expense), ["expenses"]);
        // $352 groceries + $140 insurance, merged onto one row rather than
        // double-counted into a row and its parent.
        assert_eq!(rolled.expense[0].total, usd_ma(49_200));
        assert_eq!(rolled.expense[0].depth, 1);
    }

    /// The clip never lands on an ancestor typed as something else. A parent
    /// declared `type: A` (a typo for `X`) over expense-typed children keeps
    /// the children as their own rows, because the seed books a projection line
    /// to the row's name, and a line on `expenses:ga` would be an asset.
    #[test]
    fn gaps_never_clip_onto_an_ancestor_of_another_type() {
        let txns = vec![
            txn(
                1,
                "2026-01-03",
                vec![
                    ("expenses:ga:rent", vec![usd(300_000)]),
                    ("assets:checking", vec![usd(-300_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-05",
                vec![
                    ("expenses:ga:software", vec![usd(120_000)]),
                    ("assets:checking", vec![usd(-120_000)]),
                ],
            ),
            txn(
                3,
                "2026-01-09",
                vec![
                    ("expenses:food", vec![usd(10_000)]),
                    ("assets:checking", vec![usd(-10_000)]),
                ],
            ),
        ];
        let types = declared(&[
            ("expenses:ga", AccountType::Asset),
            ("expenses:ga:rent", AccountType::Expense),
            ("expenses:ga:software", AccountType::Expense),
        ]);

        let gaps = budget_gaps(&txns, &[], &types, &gap_opts("2026-01-31", 1, 2)).unwrap();
        assert_eq!(
            accounts(&gaps.expense),
            ["expenses:ga:rent", "expenses:ga:software", "expenses:food"]
        );
        assert_eq!(gaps.expense[0].depth, 3);

        // Correctly typed, the same journal clips to the parent as before.
        let types = declared(&[("expenses:ga", AccountType::Expense)]);
        let gaps = budget_gaps(&txns, &[], &types, &gap_opts("2026-01-31", 1, 2)).unwrap();
        assert_eq!(accounts(&gaps.expense), ["expenses:ga", "expenses:food"]);
        assert_eq!(gaps.expense[0].total, usd_ma(420_000));
    }

    /// Membership is decided by the DECLARED type, never by the name — the
    /// `cogs:`/`ingresos:` chart of accounts that a name filter silently reports
    /// as zero. A declared `type: G` gain counts as revenue, since hledger's own
    /// `type:R` query matches it.
    #[test]
    fn gaps_classify_by_declared_type_including_the_subtypes() {
        let txns = vec![
            txn(
                1,
                "2026-01-05",
                vec![
                    ("cogs:infraestructura", vec![usd(60_000)]),
                    ("pasivo:tarjeta", vec![usd(-60_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-25",
                vec![
                    ("ingresos:consultoria", vec![usd(-400_000)]),
                    ("activo:banco", vec![usd(400_000)]),
                ],
            ),
            txn(
                3,
                "2026-01-28",
                vec![
                    ("plusvalia:acciones", vec![usd(-5_000)]),
                    ("activo:banco", vec![usd(5_000)]),
                ],
            ),
        ];
        let types = declared(&[
            ("cogs:infraestructura", AccountType::Expense),
            ("pasivo:tarjeta", AccountType::Liability),
            ("ingresos:consultoria", AccountType::Revenue),
            ("activo:banco", AccountType::Asset),
            ("plusvalia:acciones", AccountType::Gain),
        ]);

        let gaps = budget_gaps(&txns, &[], &types, &gap_opts("2026-01-31", 1, 2)).unwrap();
        assert_eq!(accounts(&gaps.expense), ["cogs:infraestructura"]);
        assert_eq!(
            accounts(&gaps.revenue),
            ["ingresos:consultoria", "plusvalia:acciones"]
        );
    }

    /// A category whose postings net to zero over the span is not a gap: there
    /// is nothing there to budget.
    #[test]
    fn a_category_that_nets_to_zero_is_dropped() {
        let txns = vec![
            txn(
                1,
                "2026-01-05",
                vec![
                    ("expenses:refunded", vec![usd(5_000)]),
                    ("assets:checking", vec![usd(-5_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-09",
                vec![
                    ("expenses:refunded", vec![usd(-5_000)]),
                    ("assets:checking", vec![usd(5_000)]),
                ],
            ),
        ];
        let gaps =
            budget_gaps(&txns, &[], &BTreeMap::new(), &gap_opts("2026-01-31", 1, 2)).unwrap();
        assert!(gaps.expense.is_empty());
    }

    /// `count == 0` has no span, and must answer with an empty one rather than
    /// panicking on `buckets[0]` — the SEC-2 guard `budget_report` carries.
    #[test]
    fn zero_count_yields_empty_gaps_not_a_panic() {
        let gaps = budget_gaps(
            &gap_txns(),
            &[],
            &BTreeMap::new(),
            &gap_opts("2026-01-31", 0, 2),
        )
        .unwrap();
        assert!(gaps.revenue.is_empty());
        assert!(gaps.expense.is_empty());
        assert_eq!(
            (gaps.from.as_str(), gaps.to.as_str()),
            ("2026-01-31", "2026-01-31")
        );
    }

    /// The later period forms, as `hledger 1.52 print --forecast=<start>..<end>`
    /// printed them on 2026-10-27 — including its quirks: a yearly day past the
    /// month's end overflows on the first occurrence and then steps whole years,
    /// and a weekday set snaps a `from` back onto the set's earliest weekday.
    #[test]
    fn a_forecast_fires_plan_30_forms_on_hledger_s_dates() {
        // `(forecast start, inclusive end, expression, first dates)`.
        let cases: &[(&str, &str, &str, &[&str])] = &[
            ("2027-01-01", "2027-12-31", "every 1st Apr", &["2027-04-01"]),
            (
                "2027-01-01",
                "2027-12-31",
                "every 1st July from 2027",
                &["2027-07-01"],
            ),
            (
                "2026-10-01",
                "2027-12-31",
                "every 15th Nov from 2026 to 2026-12-31",
                &["2026-11-15"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "every 30th feb",
                &["2027-03-02"],
            ),
            (
                "2027-01-01",
                "2030-12-31",
                "every 2/29",
                &["2027-03-01", "2028-03-01", "2029-03-01", "2030-03-01"],
            ),
            (
                "2027-01-01",
                "2030-12-31",
                "every 2/29 from 2028",
                &["2028-02-29", "2029-02-28", "2030-02-28"],
            ),
            (
                "2027-01-01",
                "2030-12-31",
                "every 2/29 from 2027-03-02",
                &["2028-02-29", "2029-02-28", "2030-02-28"],
            ),
            (
                "2027-01-01",
                "2029-12-31",
                "every 31st apr",
                &["2027-05-01", "2028-05-01", "2029-05-01"],
            ),
            (
                "2027-01-01",
                "2029-12-31",
                "every 31st apr from 2027-05-02",
                &["2028-05-01", "2029-05-01"],
            ),
            (
                "2027-01-01",
                "2029-12-31",
                "every 12/25 from 2027-12-26",
                &["2028-12-25", "2029-12-25"],
            ),
            (
                "2026-12-01",
                "2027-01-31",
                "every mon,wed,fri from 2027-01-07",
                &["2027-01-04", "2027-01-06", "2027-01-08", "2027-01-11"],
            ),
            (
                "2026-12-01",
                "2027-01-31",
                "every weekendday from 2027-01-06",
                &["2027-01-02", "2027-01-03", "2027-01-09"],
            ),
            (
                "2026-12-01",
                "2027-01-31",
                "every tue,thu from 2027-01-06",
                &["2027-01-05", "2027-01-07", "2027-01-12"],
            ),
            (
                "2026-12-01",
                "2027-01-31",
                "every weekday from 2027-01-09",
                &["2027-01-04", "2027-01-05", "2027-01-06"],
            ),
            (
                "2026-12-01",
                "2027-01-31",
                "every fri,mon from 2027-01-06",
                &["2027-01-04", "2027-01-08", "2027-01-11"],
            ),
            (
                "2026-12-01",
                "2027-01-31",
                "every weekday",
                &[
                    "2026-12-01",
                    "2026-12-02",
                    "2026-12-03",
                    "2026-12-04",
                    "2026-12-07",
                ],
            ),
            (
                "2027-01-06",
                "2027-01-31",
                "every mon,wed,fri",
                &["2027-01-06", "2027-01-08", "2027-01-11"],
            ),
            (
                "2027-01-06",
                "2027-01-31",
                "every sun",
                &["2027-01-10", "2027-01-17"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "monthly in 2027q2",
                &["2027-04-01", "2027-05-01", "2027-06-01"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "monthly 2027-03",
                &["2027-03-01"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "monthly 20270301",
                &["2027-03-01"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "monthly 2027-02-15..2027-05",
                &["2027-02-15", "2027-03-15", "2027-04-15"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "every 2 weeks in 2027-03",
                &["2027-03-01", "2027-03-15", "2027-03-29"],
            ),
            (
                "2027-01-01",
                "2027-12-31",
                "monthly until 2027-04",
                &["2027-01-01", "2027-02-01", "2027-03-01"],
            ),
            (
                "2027-01-01",
                "2027-04-30",
                "every 3rd tue from 2027-02",
                &["2027-02-16", "2027-03-16", "2027-04-20"],
            ),
            (
                "2027-01-01",
                "2027-04-30",
                "every 15th day from 2027-03",
                &["2027-03-15", "2027-04-15"],
            ),
            (
                "2027-01-01",
                "2027-03-31",
                "every 3rd mon",
                &["2027-01-18", "2027-02-15", "2027-03-15"],
            ),
            ("2027-01-01", "2027-12-31", "2027q2", &["2027-04-01"]),
        ];
        for (start, end, expr, want) in cases {
            let spec = crate::parse::parse_period_spec(expr);
            let got = forecast_occurrences(start, end, &spec).unwrap();
            let got: Vec<&str> = got.iter().map(String::as_str).take(want.len()).collect();
            assert_eq!(got, *want, "`{expr}` forecast from {start}");
        }
        // The cases that must stop at their bound fire no more than listed.
        for (start, end, expr, count) in [
            ("2027-01-01", "2027-12-31", "monthly in 2027q2", 3),
            ("2027-01-01", "2027-12-31", "monthly 2027-03", 1),
            ("2027-01-01", "2027-12-31", "monthly until 2027-04", 3),
            (
                "2026-10-01",
                "2027-12-31",
                "every 15th Nov from 2026 to 2026-12-31",
                1,
            ),
        ] {
            let spec = crate::parse::parse_period_spec(expr);
            assert_eq!(
                forecast_occurrences(start, end, &spec).unwrap().len(),
                count,
                "`{expr}` occurrences"
            );
        }
    }

    /// `bal --budget` agrees with the forecast on these quirks: hledger
    /// 1.52 put the `every 2/29` goal in March 2027 and `every 31st apr` in May,
    /// and counts a weekday set's days per month.
    #[test]
    fn a_budget_reads_plan_30_forms_as_hledger_does() {
        let months = |expr: &str| -> Vec<usize> {
            let spec = crate::parse::parse_period_spec(expr);
            let dates = occurrences("2027-01-01", "2027-06-30", &spec).unwrap();
            (1..=6)
                .map(|month| {
                    let prefix = format!("2027-{month:02}");
                    dates
                        .iter()
                        .filter(|date| date.starts_with(&prefix))
                        .count()
                })
                .collect()
        };
        assert_eq!(months("every 2/29"), [0, 0, 1, 0, 0, 0]);
        assert_eq!(months("every 31st apr"), [0, 0, 0, 0, 1, 0]);
        assert_eq!(months("every weekday"), [21, 20, 23, 22, 21, 22]);
        assert_eq!(months("monthly 2027-03"), [0, 0, 1, 0, 0, 0]);
        assert_eq!(months("monthly in 2027q2"), [0, 0, 0, 1, 1, 1]);
    }

    /// Every period form this engine reads, and every one it refuses, put to
    /// the real `hledger print --forecast` — so the dates above are checked
    /// against hledger itself rather than against a transcription of it.
    ///
    /// Opt-in like the projection parity suite (`just hledger-checks` sets
    /// `LEDGELINE_HLEDGER_PROJECTION_CHECK`); without it the test returns at
    /// once, so `cargo test` stays hermetic.
    #[test]
    fn every_period_form_fires_on_hledger_s_dates() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        if std::env::var("LEDGELINE_HLEDGER_PROJECTION_CHECK").is_err() {
            return;
        }
        // hledger's `--forecast` end is exclusive; ours is the last day.
        let (start, end_exclusive, end) = ("2026-12-01", "2029-01-01", "2028-12-31");
        let hledger_dates = |expr: &str| -> Option<Vec<String>> {
            let mut child = Command::new("hledger")
                .args([
                    "-f",
                    "-",
                    "print",
                    &format!("--forecast={start}..{end_exclusive}"),
                    "--today=2026-11-01",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("hledger runs");
            let journal = format!("~ {expr}  x\n    a  1\n    b\n");
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(journal.as_bytes())
                .expect("write");
            let output = child.wait_with_output().expect("hledger exits");
            output.status.success().then(|| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter(|line| line.starts_with(|c: char| c.is_ascii_digit()))
                    .filter_map(|line| line.split_whitespace().next())
                    .map(|date| date.replace('/', "-"))
                    .collect()
            })
        };
        let accepted = [
            // The original forms.
            "daily from 2028-12-01",
            "weekly",
            "monthly",
            "quarterly",
            "yearly",
            "every 2 weeks",
            "biweekly",
            "bimonthly",
            "every 10 days from 2027-01-01",
            "every 15th day of month",
            "every 31st day of month",
            "every 3rd tuesday of month",
            "every tuesday",
            "every 2nd day of week",
            "every 12/25",
            "quarterly from 2027",
            "monthly from 2027-01-31",
            "monthly from 2027 to 2028",
            "2027-03-01",
            "from 2027-03-01 to 2027-04-01",
            // The later ones.
            "every 1st Apr from 2027",
            "every 15th Nov from 2026 to 2026-12-31",
            "every 1st July from 2027",
            "every Nov 15th",
            "every 15th Nov of year",
            "every 11/15 of year",
            "every 01st april",
            "every 30th feb",
            "every 31st apr",
            "every 2/29",
            "every 2/29 from 2028",
            "every 2/29 from 2027-03-02",
            "every 12/25 from 2027-12-26",
            "every 2nd day",
            "every 15th day from 2027-03",
            "every 3rd mon",
            "every 2nd Monday",
            "every 3rd tue from 2027-02",
            "every 5th friday",
            "every 5th mon from 2027-01",
            "every weekday from 2028-11-01",
            "every weekendday",
            "every mon,wed,fri from 2027-01-07",
            "every tue,thu from 2027-01-06",
            "every fri,mon",
            "every weekday from 2028-11-11",
            "monthly in 2027",
            "monthly 2027",
            "monthly 2027-03",
            "monthly 20270301",
            "monthly from 202703",
            "monthly in 2027q2",
            "monthly from 2027q2",
            "monthly from 2027 to 2027q3",
            "monthly since 2027-03",
            "monthly until 2027-04",
            "monthly since 2027-03 to 2027-06",
            "monthly since 2027-03..2027-06",
            "monthly 2027-03 to 2027-06",
            "monthly 2027-03 .. 2027-06",
            "monthly .. 2027-06",
            "monthly - 2027-06",
            "monthly 2027-01..2027-04",
            "monthly from 2027-01 - 2027-04",
            "monthly from 2027-01-2027-04",
            "monthly 2027-02-15..2027-05",
            "every 2 weeks in 2027-03",
            "every 1st apr in 2027",
            "2027q2",
            "in 2027-03",
            "2027-03..2027-06",
            "until 2027-03",
        ];
        let mut compared = 0;
        let mut silent = Vec::new();
        for expr in accepted {
            let spec = crate::parse::parse_period_spec(expr);
            assert_ne!(spec.kind, PeriodKind::Unsupported, "`{expr}` reads");
            let ours = forecast_occurrences(start, end, &spec).unwrap();
            let theirs = hledger_dates(expr).unwrap_or_else(|| panic!("hledger reads `{expr}`"));
            assert_eq!(ours, theirs, "`{expr}`");
            compared += theirs.len();
            if theirs.is_empty() {
                silent.push(expr);
            }
        }
        // Not a vacuous pass: real dates were compared, and only the one rule
        // whose whole life precedes the window fires nothing in it.
        assert!(compared > 2_000, "only {compared} dates compared");
        assert_eq!(silent, ["every 15th Nov from 2026 to 2026-12-31"]);
        // hledger refuses these, and so does this engine.
        for expr in [
            "every nov 15",
            "every 15 nov",
            "every 1 apr",
            "every 2nd quarter",
            "every 2 weekly",
            "every 2/30",
            "every 4/31",
            "every 32nd day",
            "every last day of month",
            "monthly 2027-01 2027-04",
            "monthly since 2027-03 until 2027-06",
            "monthly 2027-03 until 2027-06",
            "monthly in 2027-03..2027-06",
            "monthly in from 2027-03",
        ] {
            assert_eq!(
                crate::parse::parse_period_spec(expr).kind,
                PeriodKind::Unsupported,
                "`{expr}` is refused here"
            );
            assert_eq!(hledger_dates(expr), None, "hledger refuses `{expr}`");
        }
    }
}
