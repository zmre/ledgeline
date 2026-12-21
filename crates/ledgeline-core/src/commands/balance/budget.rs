//! `hledger balance --budget`: each account's actual change beside the goals
//! the journal's `~` periodic rules set, as hledger 2.0.99 computes it (its
//! `budgetReport`). Checked on hledger 2.0.99, 2026-12-20, on the invented
//! journals in `budget_tests.rs`.
//!
//! hledger computes two balance reports, one of the actual postings and one
//! of goal postings, and merges them:
//!
//! - **The goal rules** are the `~` rules whose description contains
//!   `--budget=DESCPAT` (case-insensitive; every rule for a bare
//!   `--budget`). Each generates goal transactions on its own dates from the
//!   *goal start* to the end of the report. The goal start is the earlier of
//!   the journal's first date and the report's start, moved back to the start
//!   of the longest goal rule's interval (in hledger's order on intervals,
//!   where a later rule wins a tie, and `every 12/25` counts as longer than
//!   `yearly`) but not before that rule's own `from`. So a `~ monthly` goal
//!   counts in full for a month whose first transaction is on the 5th. A rule
//!   with no `from` is phased from the goal start itself: next to a
//!   `~ monthly` from 2026-01-01, a `~ weekly` goal falls on Thursdays, and
//!   next to an `every mon,thu` from Monday 01-05, a `~ monthly` one on the
//!   5th. A fifth weekday a month lacks falls in the next month. A rule
//!   posting's `date:` dates every goal it makes, and a rule's balance
//!   assertions are checked over the goal transactions alone.
//! - **Account names.** An account some rule (any rule, whatever DESCPAT
//!   says) posts to in the report's span, or an ancestor of one, is
//!   *budgeted*. An actual posting to an account that isn't moves to its
//!   nearest budgeted ancestor, or to `<unbudgeted>` when it has none. With
//!   `-E` an account under a budgeted one keeps its name, and one with no
//!   budgeted ancestor is shown as `<unbudgeted>:ACCOUNT`. With `--pivot`
//!   the actual postings are pivoted first; the goal postings never are.
//! - **Postings.** Each side reads the postings dated in the report's span
//!   (from the start of time with `-H`). Actual postings answer the whole
//!   query, `-C`/`-P`/`-U` and `-R`; an account or `type:` term matches an
//!   actual posting's new name or its own account. Goal postings answer only
//!   the query's account, `type:` and `cur:` terms: the others describe
//!   actual transactions.
//! - **Periods.** Each side splits its postings over its own columns: the
//!   report's columns over that side's journal (the actual transactions, or
//!   the goal transactions). The report's dates are the actual side's when
//!   there is no interval; with one, both sides' periods together when they
//!   run on with no gap, else one period with no dates. An account's cells
//!   are its sides' periods, in date order: with no interval a row can hold
//!   a goal period and an actual period beside one date span.
//! - **Each side is a balance report** ([`super::tree`]) in the command
//!   line's list or tree mode, with its `-E`, `--depth`, `--invert`,
//!   `-H`/`--cumulative` and `--declared`.
//! - **Merging.** The rows are the accounts of either side; an account is
//!   hidden only when both sides hide it. Whatever the mode, rows follow the
//!   account tree (declaration order, or with `-S` the actual amounts, largest
//!   first) and show amounts including subaccounts. A cell is `[actual, goal]`:
//!   a period with an actual change and no goal has no goal (`null`), one with
//!   a goal and no actual change has an actual change of zero (`[]`). When no
//!   goal posting is selected at all, no cell has a goal.
//! - **Row totals** add a row's cells; the goal total adds only the cells
//!   with a goal, and is zero (not `null`) when there are none. With `-H` or
//!   `--cumulative` the total is the last cell. **Averages** divide each sum
//!   by how many cells it added: the actual average by every cell, the goal
//!   average by the cells with a goal. The totals row is the root account's.
//! - **`-%`** changes nothing; `-T`, `-A`, `-N`, `--transpose` and
//!   `--summary-only` only change how hledger lays out text.
//! - **Styles:** each commodity in the journal's style. A commodity only the
//!   rules use takes the goal transactions' style, but each amount keeps its
//!   own number of decimal places (a sum the largest of its parts'): with
//!   `5 ZZZ` and `2.50 ZZZ` goals, the parent's goal is `7.50 ZZZ` and the
//!   first child's `5 ZZZ`. One deviation nobody sees: hledger leaves such a
//!   commodity, written once with no decimal mark, with no decimal mark in
//!   its JSON, where this engine says `.`; its amounts have no decimals.
//!
//! Refused: a rule whose period this engine doesn't read.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::hledger::json;
use crate::lots::config::{Config, self_and_ancestors};
use crate::model::{
    Anchor, Journal, PeriodExpr, PeriodKind, PeriodicTransaction, Posting, PostingType, Status,
    Transaction,
};
use crate::report_options::{
    Accumulation, DataRange, DateSpan, JournalDates, Layout, ReportInterval, ReportOptions,
};
use crate::reports::budget::{UNBUDGETED, forecast_occurrences};
use crate::reports::mixed_amount::MixedAmount;
use crate::reports::periods::add_days;

use super::super::value::Valuer;
use super::super::{Answer, CommandError};
use super::amounts::{self, Precisions, Styles};
use super::tree::{Balances, Node, Shape};
use super::{clip, declared_accounts, posting_date};

/// The one period of a side with no columns (hledger's `nulldate`): an empty
/// report still has a cell, dated before any other.
const NO_PERIOD: &str = "0000-01-01";

/// `hledger balance --budget[=pattern]` over `files` (one per `-f`, in
/// order): an [`Answer::Budget`], whatever the interval.
///
/// # Errors
/// [`CommandError::Unsupported`] for a rule this engine can't place exactly
/// (see the module docs); otherwise what [`super::super::load`] refuses.
pub(super) fn budget(
    files: &[&Journal],
    options: &ReportOptions,
    pattern: Option<&str>,
) -> Result<Answer, CommandError> {
    let mut journal = super::super::load(files, options)?;
    refuse_rules(&journal.periodic_transactions)?;
    let actual_span = options.span(&JournalDates::of_journal(
        &journal,
        options.date2,
        &options.today,
    ))?;
    let actual_columns = actual_span.columns();
    let window = Window::of(actual_columns, options.accumulation);
    let types = super::super::load::account_types(&journal);
    let journal_styles = Styles::of(&journal);
    let shape = Shape {
        tree: options.layout == Layout::Tree,
        empty: options.empty,
        drop: options.drop,
        depth: &options.depth,
    };

    let budgeted = budgeted_accounts(&journal.periodic_transactions, window.as_ref())?;
    let renamed = |account: &str| rename(account, &budgeted, options.empty);
    // Both sides are valued at the actual report's period ends, as hledger
    // values each side's postings over the actual report's span.
    let valuer = super::valuer(&journal, options, actual_columns);
    let actual_postings = count(
        &journal,
        options,
        &renamed,
        window.as_ref(),
        actual_columns,
        &types,
        valuer.as_ref(),
    )?;
    let actual = side(
        actual_postings,
        actual_columns,
        options,
        &shape,
        &journal,
        valuer.as_ref(),
    )?;

    let pattern = pattern.unwrap_or_default().to_lowercase();
    let goal_rules: Vec<&PeriodicTransaction> = journal
        .periodic_transactions
        .iter()
        .filter(|rule| rule.header().2.to_lowercase().contains(&pattern))
        .collect();
    let goals = goal_transactions(&journal, &goal_rules, window.as_ref())?;
    // From here on the journal is hledger's budget journal: the same one
    // with the goal transactions in place of its own.
    journal.transactions = goals;
    check_goal_assertions(&journal)?;
    let styles = Looks {
        journal: journal_styles,
        goals: Styles::of(&journal),
    };
    let goal_span = options.span(&JournalDates::of_journal(
        &journal,
        options.date2,
        &options.today,
    ))?;
    let goal_columns = goal_span.columns();
    // hledger pivots the journal's transactions, never its rules.
    let goal_options = ReportOptions {
        query: options.query.goal_terms(),
        statuses: Vec::new(),
        real: false,
        pivot: None,
        ..options.clone()
    };
    let same_name = |account: &str| account.to_string();
    let goal_postings = count(
        &journal,
        &goal_options,
        &same_name,
        window.as_ref(),
        goal_columns,
        &types,
        valuer.as_ref(),
    )?;
    let any_goal = !goal_postings.is_empty();
    let goal_tree = side(
        goal_postings,
        goal_columns,
        &goal_options,
        &shape,
        &journal,
        valuer.as_ref(),
    )?;

    let actual_periods = periods(actual_columns);
    let mut root = if any_goal {
        Merged::of(
            Pair::Both(&actual, &goal_tree),
            &actual_periods,
            &periods(goal_columns),
        )
    } else {
        Merged::of(Pair::Actual(&actual), &actual_periods, &[])
    };
    if options.sort_amount {
        root.sort_by_actual(options.accumulation)?;
    } else {
        root.sort_by_declaration();
    }
    let mut shown = Vec::new();
    root.collect_rows(true, options.drop, &mut shown);
    let rows = shown
        .into_iter()
        .map(|(name, node)| row(Some(name), node, options.accumulation, &styles))
        .collect::<Result<Vec<_>, CommandError>>()?;
    let dates = match report_columns(options, actual_columns, goal_columns) {
        Some(columns) => columns
            .iter()
            .map(|column| json::Span {
                start: Some(column.start.clone()),
                end: Some(column.end.clone()),
            })
            .collect(),
        None => vec![json::Span::default()],
    };
    Ok(Answer::Budget(json::BudgetReport {
        dates,
        rows,
        totals: row(None, &root, options.accumulation, &styles)?,
    }))
}

/// The rules this engine can't turn into goals exactly: those whose period
/// it doesn't read.
fn refuse_rules(rules: &[PeriodicTransaction]) -> Result<(), CommandError> {
    match rules
        .iter()
        .find(|rule| rule.period.kind == PeriodKind::Unsupported)
    {
        Some(rule) => Err(CommandError::Unsupported(format!(
            "balance --budget with the periodic rule `~ {}`: its period isn't read natively \
             yet",
            rule.period.raw
        ))),
        None => Ok(()),
    }
}

/// The first balance assertion a rule's posting fails, checked over the
/// goal transactions alone (`budget`'s journal holds only those) in date
/// order, as hledger checks its budget journal: so `= $100` on a monthly
/// goal of $100 fails in the second month.
fn check_goal_assertions(budget: &Journal) -> Result<(), CommandError> {
    let failures = crate::assertions::check_balance_assertions(budget)
        .map_err(|_| CommandError::Unsupported("a goal balance too large to check".to_string()))?;
    match failures.first() {
        None => Ok(()),
        Some(failure) => Err(CommandError::Invalid(
            crate::hledger_check::Problem {
                stage: crate::hledger_check::Stage::Assertions,
                file: failure.source_file.clone(),
                line: Some(failure.position.line),
                message: failure.message(),
            }
            .to_string(),
        )),
    }
}

/// The days the report reads postings from: `[start, end)`, from the start
/// of time with `-H`. `None` when the report has no columns, and so reads
/// no postings at all.
struct Window {
    /// The report's first day, or `None` with `-H`.
    start: Option<String>,
    /// The report's first column's start, `-H` or not.
    first: String,
    /// The day after the report.
    end: String,
}

impl Window {
    fn of(columns: &[DateSpan], accumulation: Accumulation) -> Option<Self> {
        let (first, last) = (columns.first()?, columns.last()?);
        Some(Self {
            start: (accumulation != Accumulation::Historical).then(|| first.start.clone()),
            first: first.start.clone(),
            end: last.end.clone(),
        })
    }

    fn holds(&self, date: &str) -> bool {
        self.start.as_deref().is_none_or(|start| date >= start) && date < self.end.as_str()
    }
}

/// Each column's start: the keys a side's cells are merged by.
fn periods(columns: &[DateSpan]) -> Vec<String> {
    if columns.is_empty() {
        return vec![NO_PERIOD.to_string()];
    }
    columns.iter().map(|column| column.start.clone()).collect()
}

/// The report's columns: the actual side's with no interval, else both
/// sides' together when they run on with no gap (and agree where they
/// meet); `None` (one period with no dates) otherwise, or when the actual
/// side has none.
fn report_columns(
    options: &ReportOptions,
    actual: &[DateSpan],
    goal: &[DateSpan],
) -> Option<Vec<DateSpan>> {
    if actual.is_empty() {
        return None;
    }
    if options.interval.is_none() || goal.is_empty() {
        return Some(actual.to_vec());
    }
    let mut ends: BTreeMap<&str, &str> = BTreeMap::new();
    for column in goal.iter().chain(actual) {
        match ends.insert(&column.start, &column.end) {
            Some(end) if end != column.end => return None,
            _ => {}
        }
    }
    let columns: Vec<DateSpan> = ends
        .into_iter()
        .map(|(start, end)| DateSpan {
            start: start.to_string(),
            end: end.to_string(),
        })
        .collect();
    columns
        .windows(2)
        .all(|pair| pair[0].end == pair[1].start)
        .then_some(columns)
}

/// The accounts some rule posts to in the report's span, and their
/// ancestors: those actual postings keep (hledger's budgeted accounts, read
/// from every rule).
fn budgeted_accounts(
    rules: &[PeriodicTransaction],
    window: Option<&Window>,
) -> Result<BTreeSet<String>, CommandError> {
    let Some(window) = window else {
        return Ok(BTreeSet::new());
    };
    let last = add_days(&window.end, -1);
    let mut budgeted = BTreeSet::new();
    for rule in rules {
        if forecast_occurrences(&window.first, &last, &rule.period)
            .map_err(invalid)?
            .is_empty()
        {
            continue;
        }
        for posting in &rule.postings {
            budgeted.extend(self_and_ancestors(&posting.account.0).map(str::to_string));
        }
    }
    Ok(budgeted)
}

/// The name an actual posting to `account` is reported under (hledger's
/// `journalWithBudgetAccountNames`); `keep` is `-E`.
fn rename(account: &str, budgeted: &BTreeSet<String>, keep: bool) -> String {
    if budgeted.contains(account) {
        return account.to_string();
    }
    match self_and_ancestors(account)
        .skip(1)
        .find(|parent| budgeted.contains(*parent))
    {
        Some(_) if keep => account.to_string(),
        Some(parent) => parent.to_string(),
        None if keep => format!("{UNBUDGETED}:{account}"),
        None => UNBUDGETED.to_string(),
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
    /// `rule`'s, for the kinds [`refuse_rules`] lets through.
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

/// The goal transactions `rules` generate, from the goal start (see the
/// module docs) to the report's end, each balanced as hledger balances them
/// (a balance assignment from the goal transactions alone). None when the
/// report has no columns: it then reads no goal postings anyway.
fn goal_transactions(
    journal: &Journal,
    rules: &[&PeriodicTransaction],
    window: Option<&Window>,
) -> Result<Vec<Transaction>, CommandError> {
    let Some(window) = window else {
        return Ok(Vec::new());
    };
    let first = DataRange::of_journal(journal, false).map_or_else(
        || window.first.clone(),
        |range| range.first.min(window.first.clone()),
    );
    let longest = rules
        .iter()
        .map(|rule| (RuleInterval::of(rule), *rule))
        .max_by(|(a, _), (b, _)| a.cmp(b));
    let start = match longest {
        None => first,
        Some((_, rule)) => {
            let boundary = boundary_before(rule, &first);
            let floor = match &rule.period.start {
                Some(from) => boundary.max(from.clone()),
                None => boundary,
            };
            first.min(floor)
        }
    };
    let last = add_days(&window.end, -1);
    let mut firings = Vec::new();
    for rule in rules {
        for date in forecast_occurrences(&start, &last, &rule.period).map_err(invalid)? {
            firings.push((date, *rule));
        }
    }
    crate::assignments::resolve_occurrences(&[], &BTreeSet::new(), &firings)
        .map_err(|error| CommandError::Invalid(error.to_string()))
}

fn invalid(error: crate::reports::ReportError) -> CommandError {
    CommandError::Invalid(error.to_string())
}

/// One posting a side adds up: the account it counts in, its column (`None`
/// before the first), and the amounts it adds, with their precisions.
struct Counted {
    account: String,
    column: Option<usize>,
    amount: MixedAmount,
    precisions: Precisions,
}

/// The postings of `journal` a side adds up, in journal order: those dated
/// in `window` that `options`' query, statuses and `-R` select, each under
/// the name `rename` gives its account (its `--pivot` name, when `options`
/// pivot), in its column of `columns` (the last for one after them), with
/// the amounts the query keeps. None when the side has no columns.
fn count(
    journal: &Journal,
    options: &ReportOptions,
    rename: &dyn Fn(&str) -> String,
    window: Option<&Window>,
    columns: &[DateSpan],
    types: &Config,
    valuer: Option<&Valuer<'_>>,
) -> Result<Vec<Counted>, CommandError> {
    let Some(window) = window.filter(|_| !columns.is_empty()) else {
        return Ok(Vec::new());
    };
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let commodity_tags = crate::wire::commodity_tag_map(&journal.commodity_tags);
    let type_of = |name: &str| types.account_type(name);
    let tags_of = |posting: &Posting| {
        crate::wire::posting_tags_for_query(posting, &account_tags, &commodity_tags)
    };
    let pivot = super::Pivot::of(journal, options);
    let mut names: HashMap<&str, String> = HashMap::new();
    let mut counted = Vec::new();
    for txn in &journal.transactions {
        for posting in &txn.postings {
            if crate::lots::is_assertion_carrier(posting) {
                continue;
            }
            let date = posting_date(txn, posting, options.date2);
            if !window.holds(date) || !picks(options, txn, posting) {
                continue;
            }
            let name = match &pivot {
                None => names
                    .entry(posting.account.0.as_str())
                    .or_insert_with(|| rename(&posting.account.0))
                    .clone(),
                Some(pivot) => rename(&pivot.name(txn, posting, &tags_of)),
            };
            let tags = tags_of(posting);
            if !options.query.matches_as(
                txn,
                posting,
                &tags,
                &[name.as_str(), &posting.account.0],
                &type_of,
            ) {
                continue;
            }
            let Some(kept) = amounts::kept(posting, options)? else {
                continue;
            };
            let (amount, precisions) =
                super::value_posting(valuer, options, txn, posting, date, kept)?;
            counted.push(Counted {
                account: name,
                column: columns
                    .partition_point(|column| column.start.as_str() <= date)
                    .checked_sub(1),
                amount,
                precisions,
            });
        }
    }
    Ok(counted)
}

/// Whether `-C`/`-P`/`-U` and `-R` keep `posting`.
fn picks(options: &ReportOptions, txn: &Transaction, posting: &Posting) -> bool {
    let status = if posting.status == Status::Unmarked {
        txn.status
    } else {
        posting.status
    };
    (options.statuses.is_empty() || options.statuses.contains(&status))
        && !(options.real && posting.ptype != PostingType::Regular)
}

/// One side's account tree: `counted` added up over `columns`, accumulated
/// (and valued, when `valuer` values after adding up), inverted, its boring
/// accounts marked and its declared accounts added as `balance` does.
fn side(
    counted: Vec<Counted>,
    columns: &[DateSpan],
    options: &ReportOptions,
    shape: &Shape<'_>,
    journal: &Journal,
    valuer: Option<&Valuer<'_>>,
) -> Result<Node, CommandError> {
    let mut root = Node::root(columns.len().max(1));
    for posting in counted {
        let node = root.account_mut(&clip(&posting.account, options));
        let balances = match posting.column {
            Some(k) => &mut node.cols[k],
            None => &mut node.pre,
        };
        amounts::add(&mut balances.excl, &posting.amount)?;
        balances.excl_precisions.merge(&posting.precisions);
        balances.postings += 1;
    }
    root.sum_inclusive()?;
    root.accumulate(options.accumulation)?;
    super::value_after_sum(&mut root, columns, options, valuer)?;
    if options.invert {
        root.invert()?;
    }
    root.mark_boring(shape);
    if options.declared && options.empty {
        root.add_declared(&declared_accounts(journal, options, &|_| true));
    }
    root.set_declarations(&journal.accounts);
    Ok(root)
}

/// The same account on one side of the report or both.
#[derive(Clone, Copy)]
enum Pair<'a> {
    Actual(&'a Node),
    Goal(&'a Node),
    Both(&'a Node, &'a Node),
}

/// An amount with the decimal places hledger carries with it.
#[derive(Debug, Clone, Default)]
struct Placed {
    amount: MixedAmount,
    precisions: Precisions,
}

impl Placed {
    /// A column's amount including subaccounts.
    fn of(col: &Balances) -> Self {
        Self {
            amount: col.incl.clone(),
            precisions: col.incl_precisions.clone(),
        }
    }

    /// The sum of `parts`, at the largest of their places.
    fn sum<'a>(parts: impl IntoIterator<Item = &'a Self>) -> Result<Self, CommandError> {
        let mut sum = Self::default();
        for part in parts {
            amounts::add(&mut sum.amount, &part.amount)?;
            sum.precisions.merge(&part.precisions);
        }
        Ok(sum)
    }

    /// An average over `count` cells, at the sum's places.
    fn divide(&self, count: usize) -> Result<Self, CommandError> {
        Ok(Self {
            amount: amounts::divide(&self.amount, count)?,
            precisions: self.precisions.clone(),
        })
    }
}

/// One period of a merged account: its actual change, its goal, or both,
/// each including subaccounts.
#[derive(Debug, Clone)]
enum Cell {
    Actual(Placed),
    Goal(Placed),
    Both(Placed, Placed),
}

impl Cell {
    /// `(actual, goal)`: a goal alone has an actual change of zero.
    fn pair(&self) -> (Placed, Option<Placed>) {
        match self {
            Self::Actual(actual) => (actual.clone(), None),
            Self::Goal(goal) => (Placed::default(), Some(goal.clone())),
            Self::Both(actual, goal) => (actual.clone(), Some(goal.clone())),
        }
    }

    /// The actual change `-S` sorts by: zero for a goal alone.
    fn actual(&self) -> MixedAmount {
        match self {
            Self::Actual(actual) | Self::Both(actual, _) => actual.amount.clone(),
            Self::Goal(_) => MixedAmount::new(),
        }
    }
}

/// An account of the merged report (hledger's `mergeAccounts`).
#[derive(Debug, Clone)]
struct Merged {
    name: String,
    boring: bool,
    declared: Option<usize>,
    /// By period start: each side's own periods.
    cells: BTreeMap<String, Cell>,
    children: Vec<Merged>,
}

impl Merged {
    /// `pair` merged, with its subaccounts; `actual` and `goal` are each
    /// side's period starts.
    fn of(pair: Pair<'_>, actual: &[String], goal: &[String]) -> Self {
        let (node, a, g) = match pair {
            Pair::Actual(a) => (a, Some(a), None),
            Pair::Goal(g) => (g, None, Some(g)),
            Pair::Both(a, g) => (a, Some(a), Some(g)),
        };
        let mut cells: BTreeMap<String, Cell> = a
            .into_iter()
            .flat_map(|a| actual.iter().zip(&a.cols))
            .map(|(start, col)| (start.clone(), Cell::Actual(Placed::of(col))))
            .collect();
        for (start, col) in g.into_iter().flat_map(|g| goal.iter().zip(&g.cols)) {
            let cell = match cells.remove(start) {
                Some(Cell::Actual(actual)) => Cell::Both(actual, Placed::of(col)),
                _ => Cell::Goal(Placed::of(col)),
            };
            cells.insert(start.clone(), cell);
        }
        let mut subs: BTreeMap<&str, (Option<&Node>, Option<&Node>)> = BTreeMap::new();
        for child in a.into_iter().flat_map(|a| &a.children) {
            subs.entry(child.name.as_str()).or_default().0 = Some(child);
        }
        for child in g.into_iter().flat_map(|g| &g.children) {
            subs.entry(child.name.as_str()).or_default().1 = Some(child);
        }
        let children = subs
            .into_values()
            .filter_map(|sides| match sides {
                (Some(a), Some(g)) => Some(Pair::Both(a, g)),
                (Some(a), None) => Some(Pair::Actual(a)),
                (None, Some(g)) => Some(Pair::Goal(g)),
                (None, None) => None,
            })
            .map(|pair| Self::of(pair, actual, goal))
            .collect();
        Self {
            name: node.name.clone(),
            boring: a.is_none_or(|a| a.boring) && g.is_none_or(|g| g.boring),
            declared: a.and_then(|a| a.declared).or(g.and_then(|g| g.declared)),
            cells,
            children,
        }
    }

    /// Siblings in declaration order, then by name.
    fn sort_by_declaration(&mut self) {
        self.children.sort_by(|a, b| {
            (a.declared.unwrap_or(usize::MAX), &a.name)
                .cmp(&(b.declared.unwrap_or(usize::MAX), &b.name))
        });
        self.children.iter_mut().for_each(Self::sort_by_declaration);
    }

    /// Siblings by their actual amounts, largest first, then by name: the sum
    /// of the cells, or with `-H` or `--cumulative` the last one.
    fn sort_by_actual(&mut self, accumulation: Accumulation) -> Result<(), CommandError> {
        let mut keyed = std::mem::take(&mut self.children)
            .into_iter()
            .map(|child| {
                let key = match accumulation {
                    Accumulation::Change => {
                        amounts::sum(&child.cells.values().map(Cell::actual).collect::<Vec<_>>())?
                    }
                    Accumulation::Cumulative | Accumulation::Historical => child
                        .cells
                        .values()
                        .next_back()
                        .map(Cell::actual)
                        .unwrap_or_default(),
                };
                Ok((key, child))
            })
            .collect::<Result<Vec<_>, CommandError>>()?;
        keyed.sort_by(|(a_key, a), (b_key, b)| {
            amounts::compare(b_key, a_key).then_with(|| a.name.cmp(&b.name))
        });
        self.children = keyed.into_iter().map(|(_, child)| child).collect();
        self.children
            .iter_mut()
            .try_for_each(|child| child.sort_by_actual(accumulation))
    }

    /// The accounts shown, in tree order, each with the name its row has:
    /// the root (shown only with a depth of 0) is `...`, as `balance` names
    /// it.
    fn collect_rows<'m>(&'m self, is_root: bool, drop: usize, rows: &mut Vec<(String, &'m Self)>) {
        if !self.boring {
            let name = if is_root && drop == 0 {
                "...".to_string()
            } else {
                self.name.clone()
            };
            rows.push((name, self));
        }
        for child in &self.children {
            child.collect_rows(false, drop, rows);
        }
    }
}

/// The report's commodity styles: the journal's, else the goal
/// transactions'.
struct Looks {
    journal: Styles,
    goals: Styles,
}

impl Looks {
    fn json(&self, placed: &Placed) -> json::MixedAmount {
        self.journal
            .json_or(&placed.amount, &self.goals, &placed.precisions)
    }
}

/// `node`'s row: its cells, and their total and average (see the module
/// docs).
fn row(
    name: Option<String>,
    node: &Merged,
    accumulation: Accumulation,
    styles: &Looks,
) -> Result<json::PeriodicRow<json::BudgetCell>, CommandError> {
    let pairs: Vec<(Placed, Option<Placed>)> = node.cells.values().map(Cell::pair).collect();
    let actual_sum = Placed::sum(pairs.iter().map(|(actual, _)| actual))?;
    let actual_average = actual_sum.divide(pairs.len())?;
    let goals: Vec<&Placed> = pairs.iter().filter_map(|(_, goal)| goal.as_ref()).collect();
    let goal_sum = Placed::sum(goals.iter().copied())?;
    let goal_average = goal_sum.divide(goals.len())?;
    let total = match accumulation {
        Accumulation::Change => (actual_sum, Some(goal_sum)),
        Accumulation::Cumulative | Accumulation::Historical => pairs
            .last()
            .cloned()
            .unwrap_or_else(|| (Placed::default(), None)),
    };
    let cell = |(actual, goal): &(Placed, Option<Placed>)| json::BudgetCell {
        actual: Some(styles.json(actual)),
        budget: goal.as_ref().map(|goal| styles.json(goal)),
    };
    Ok(json::PeriodicRow {
        name,
        amounts: pairs.iter().map(cell).collect(),
        total: cell(&total),
        average: cell(&(actual_average, Some(goal_average))),
    })
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
