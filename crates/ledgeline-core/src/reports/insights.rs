//! Insights dashboard — period-over-period summary metrics.
//!
//! A single [`insights`] entry point composes the golden-validated report
//! engine (income statement, net worth, holdings, cash aggregation) into a
//! Monarch-style dashboard comparing a **current** period against the
//! **previous** one. The caller passes an inclusive `[start, end]` span; the
//! engine splits it down the middle (`mid`), so the previous period is
//! `[start, mid]` and the current period is `[mid + 1 day, end]`. For a span of
//! two whole years anchored on month boundaries this yields two clean 12-month
//! halves (the "Year-over-year" preset). A span covering an odd number of days
//! cannot be halved; the extra day goes to the previous period and both periods
//! publish their day count ([`InsightsPeriod::prev_days`]) so the imbalance is
//! visible rather than silent.
//!
//! # Commodities
//!
//! [`insights_converted`] reads every posting through a [`Conversion`]: as
//! recorded by default, or filtered, at cost, or shown in one commodity, as on
//! the statements. Flows (revenue, expenses, the change lists, top
//! transactions and payees) value each posting at its own date; balances (cash
//! and net worth) at each period's end. Net worth is always valued: as
//! recorded it is shown in the drawn commodity, at market.
//!
//! A single figure and a list row is one number, so each is drawn in ONE
//! commodity ([`InsightsReport::base`]): the Show in target, else the
//! commodity most of the span's kept amounts come out in. A box holding a sum
//! keeps its other commodities as extra lines; whatever a single figure or a
//! list leaves out is named in [`InsightsReport::not_shown`], and what could
//! not be converted in [`ReportMeta::unpriced`]. Nothing is dropped silently.
//!
//! The holdings boxes are valued from ONE price set — explicit `P` directives
//! plus the prices inferred from `@`/`@@` cost annotations — in the drawn
//! commodity.
//!
//! No new money-math primitive is introduced: every metric reuses exact-decimal
//! [`MixedAmount`]/[`Dec`] building blocks. Percent changes are the only `f64`s,
//! computed at the display boundary on the report's base commodity (so the types
//! are `PartialEq` but not `Eq`).

use super::ReportError;
use super::account_types::{
    AccountType, AccountTypes, account_decls, cash_predicate, declared_types, is_account_type,
};
use super::accounts::account_matches;
use super::aggregate::{effective_date, slot_mut};
use super::cash_flow_statement::is_closing_entry;
use super::conversion::{
    CommodityFilter, CommodityTally, Conversion, Converted, Converter, ReportPrices, ShowIn, admit,
    most_held_money,
};
use super::kpi::{KpiRole, declared_kpi_roles, kpi_resolver};
use super::mixed_amount::MixedAmount;
use super::periods::{Interval, add_days, add_months, bucket_end, bucket_key, days_between, parts};
use super::prices::{PriceDb, infer_market_prices};
use super::types::ReportMeta;
use crate::decimal::Dec;
use crate::holdings::engine::{
    HoldingsInputs, SoleFacts, holdings_report_with, holdings_window_pair,
};
use crate::holdings::{Holding, HoldingsReport, HoldingsScope, PriceSource, ScopeMode};
use crate::model::{Commodity, Journal, Posting, Transaction};
use crate::scope::{Entries, Entry};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// Number of rows shown in each "biggest / top" list box.
const TOP_N: usize = 5;

/// Number of rows in the Top Payees box. Twice [`TOP_N`]: the box exists to
/// show where the money goes, and the long tail past the first five payees is
/// usually where a surprising merchant hides.
const TOP_PAYEES_N: usize = 10;

/// Label suffix marking a parent account's OWN direct postings, as opposed to
/// its inclusive subtree total (see [`account_changes`]).
///
/// Separated by a SPACE rather than a colon on purpose. Consumers display the
/// last colon-segment of an account name, so a `:(own)` segment would render as
/// a bare "(own)" with the category name lost; ` (own)` renders as
/// "food (own)" with no change needed at the display layer.
const OWN_SUFFIX: &str = " (own)";

/// Inputs to [`insights`]. `start`/`end` are inclusive ISO dates.
#[derive(Debug, Clone)]
pub struct InsightsOpts<'a> {
    /// Inclusive start of the whole comparison span.
    pub start: &'a str,
    /// Inclusive end of the whole comparison span.
    pub end: &'a str,
    /// Account-name prefixes to exclude from the cost-of-living metric (matched
    /// as subtrees). Empty = all expenses count.
    pub cost_exclude: &'a [String],
    /// Minimum base-commodity magnitude for a leaf account to qualify as a
    /// "biggest change" (filters near-zero swings out of Boxes 7 & 9). Zero = no
    /// filter.
    pub change_min: Dec,
}

/// The resolved comparison window: the whole span plus its midpoint split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsightsPeriod {
    /// Inclusive span start (= `previous` start).
    pub start: String,
    /// Split boundary: the inclusive last day of the previous period.
    pub mid: String,
    /// Inclusive span end (= `current` end).
    pub end: String,
    /// Previous period start (`= start`).
    pub prev_start: String,
    /// Previous period end (`= mid`).
    pub prev_end: String,
    /// Current period start (`= mid + 1 day`).
    pub curr_start: String,
    /// Current period end (`= end`).
    pub curr_end: String,
    /// Inclusive day count of the previous period.
    ///
    /// A span covering an ODD number of days cannot be halved, so one period is
    /// necessarily a day longer than the other (`2026-01-01 … 2026-01-31` splits
    /// 16/15). That day is worth ~6.7% of a month-long period, and it lands in
    /// every delta and percent on the dashboard. The engine cannot make the
    /// asymmetry go away; publishing both day counts is what lets a caller SEE
    /// it — and normalise, since [`CostOfLiving`]'s whole-month counts are too
    /// coarse to resolve a single day.
    pub prev_days: u32,
    /// Inclusive day count of the current period. See [`InsightsPeriod::prev_days`].
    pub curr_days: u32,
}

/// A metric's current + previous value with the exact change and a base-
/// commodity percent change.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricDelta {
    /// Value over the current period (or as of its end).
    pub current: MixedAmount,
    /// Value over the previous period (or as of its end).
    pub previous: MixedAmount,
    /// Exact `current − previous`.
    pub delta: MixedAmount,
    /// Percent change of the base commodity (`(cur − prev) / |prev| × 100`);
    /// `None` when the previous base value is absent or zero.
    pub pct: Option<f64>,
}

/// Average monthly cost of living: expenses (minus the exclusion list) over each
/// period, with the month counts needed to average. Averaging is a display-time
/// division, so it is deliberately left to the presentation layer to keep the
/// engine exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostOfLiving {
    /// Total non-excluded expenses over the current period.
    pub current_total: MixedAmount,
    /// Total non-excluded expenses over the previous period.
    pub previous_total: MixedAmount,
    /// Number of calendar months spanned by the current period.
    pub months_current: u32,
    /// Number of calendar months spanned by the previous period.
    pub months_previous: u32,
}

/// One period's portfolio performance (base commodity): the market-value change
/// over the period and its percent. Both are `None` for an unpriced/empty
/// portfolio.
#[derive(Debug, Clone, PartialEq)]
pub struct PerfPoint {
    /// `marketValue(end) − marketValue(start)` in the base commodity.
    pub gain: Option<Dec>,
    /// `gain / marketValue(start) × 100`.
    pub gain_pct: Option<f64>,
}

/// Investment performance for both periods (Box 5). Unlike the other boxes the
/// "small" figure is the previous period's own performance, not a difference.
#[derive(Debug, Clone, PartialEq)]
pub struct InvestmentPerf {
    /// Performance over the current period.
    pub current: PerfPoint,
    /// Performance over the previous period.
    pub previous: PerfPoint,
}

/// How a leaf account changed between the two periods.
///
/// Accounts with NO activity in the previous period are deliberately not
/// reported at all: with nothing to compare against, their percent change is
/// undefined, and ranking them alongside real comparisons (they used to sort
/// first) crowded genuine changes out of the list entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// Both periods had activity.
    Changed,
    /// No activity in the current period (a −100% change).
    Ended,
}

/// One account's change between the two periods (Boxes 7 & 9). Values are the
/// base commodity, sign-adjusted so an increase reads positive for both expense
/// and revenue lists.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRow {
    /// The account name, carrying [`OWN_SUFFIX`] when the row covers only a
    /// parent's own direct postings rather than a whole leaf account.
    pub account: String,
    /// Current-period amount (base commodity, display-signed).
    pub current: Dec,
    /// Previous-period amount (base commodity, display-signed).
    pub previous: Dec,
    /// Exact `current − previous`.
    pub delta: Dec,
    /// Percent change against the previous period (always present — rows without
    /// a previous value are not reported).
    pub pct: Option<f64>,
    /// Changed vs. ended classification.
    pub kind: ChangeKind,
}

/// One stock's percent move over the current period (Box 8).
#[derive(Debug, Clone, PartialEq)]
pub struct MoverRow {
    /// The commodity symbol.
    pub symbol: String,
    /// The security's display name (`name:` tag), else the symbol.
    pub name: String,
    /// Windowed dollar gain over the current period (base commodity).
    pub gain: Option<Dec>,
    /// Windowed percent move over the current period.
    pub gain_pct: Option<f64>,
    /// True when the position's value at the START of the window had no market
    /// price directive and fell back to its purchase-cost annotation.
    ///
    /// The move is then measured from what the shares COST rather than what they
    /// were worth at the window start, so it degenerates toward the all-time gain
    /// since purchase. Journals without `P` price history before the window hit
    /// this for every holding; the UI flags it rather than silently presenting a
    /// lifetime gain as a period return.
    pub start_estimated: bool,
}

/// One of the largest transactions in the current period (Box 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopTxn {
    /// The transaction's 1-based journal index.
    pub index: u32,
    /// Transaction date (`YYYY-MM-DD`).
    pub date: String,
    /// The full description string.
    pub description: String,
    /// The base-commodity magnitude of money moved (one side's sum).
    pub amount: Dec,
    /// `Some` when this line stands for a month of posted recognition
    /// entries: one line per month rather than one per
    /// customer, so they don't crowd the box. `index` and `date` are then the
    /// month's latest entry, and `amount` the month's total.
    pub recognition: Option<RecognitionMonth>,
}

/// One payee's spending in each period (the Top Payees box): the signed sum of
/// the expense postings of every transaction written to that payee, in the base
/// commodity.
#[derive(Debug, Clone, PartialEq)]
pub struct PayeeRow {
    /// The payee as written (the description before `|`).
    pub payee: String,
    /// Net spending over the current period (refunds already subtracted).
    pub current: Dec,
    /// Net spending over the previous period; `None` when the payee had no
    /// expense postings in it at all — a new payee, not a zero.
    pub previous: Option<Dec>,
    /// Exact `current − previous`; `None` for a new payee.
    pub delta: Option<Dec>,
    /// Percent change against the previous period; `None` for a new payee or a
    /// previous total of zero (no defined percent).
    pub pct: Option<f64>,
}

/// A month of posted recognition entries, as one Top Transactions line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecognitionMonth {
    /// `YYYY-MM`.
    pub month: String,
    /// How many entries it stands for.
    pub count: usize,
}

/// The Insights dashboard's period-over-period core metrics (Boxes 1–6) plus the
/// list boxes (7–10).
#[derive(Debug, Clone, PartialEq)]
pub struct InsightsReport {
    /// The resolved comparison window.
    pub period: InsightsPeriod,
    /// The commodity every single figure, list row and percent change is drawn
    /// in: the Show in target, else the commodity most of the span's kept
    /// amounts come out in, else the journal's most-posted currency.
    pub base: String,
    /// Date of the journal's earliest transaction, if any.
    ///
    /// Lets the UI tell an honest comparison from a misleading one: when the
    /// journal only starts partway through the previous period, that period's
    /// totals cover less time than the current one, so every delta overstates
    /// growth. A caller that ignores this shows a doubling that is really just
    /// six months of history compared against twelve.
    pub journal_start: Option<String>,
    /// Box 1: total revenue.
    pub revenue: MetricDelta,
    /// Box 2: total expenses.
    pub expenses: MetricDelta,
    /// Box 3: net worth at each period end.
    pub net_worth: MetricDelta,
    /// Box 4: average monthly cost of living.
    pub cost_of_living: CostOfLiving,
    /// Box 5: investment performance.
    pub investment: InvestmentPerf,
    /// Box 6: cash balance at each period end.
    pub cash_balance: MetricDelta,
    /// Box 7: biggest expense-account changes (current vs previous).
    pub expense_changes: Vec<ChangeRow>,
    /// Box 9: biggest revenue-account changes (current vs previous).
    pub revenue_changes: Vec<ChangeRow>,
    /// Box 8: biggest stock movers over the current period.
    pub movers: Vec<MoverRow>,
    /// Box 10: largest transactions in the current period.
    pub top_txns: Vec<TopTxn>,
    /// Box 11: the payees that took the most spending in the current period,
    /// each with its previous-period figure.
    pub top_payees: Vec<PayeeRow>,
    /// True when the portfolio holds anything at the end of either half — the
    /// SPA hides Investment Performance (Box 5) when it is false.
    pub has_holdings: bool,
    /// A filter left the holdings boxes out, of books that hold something at
    /// the span's end.
    pub holdings_left_out: bool,
    /// The commodities besides [`InsightsReport::base`] that a single figure or
    /// a list leaves out (cost of living, the change lists, top transactions
    /// and payees), sorted — less the ones [`ReportMeta::unpriced`] already
    /// names. As recorded that is every other commodity the span's income and
    /// expenses hold; shown in one commodity, nothing but the unconvertible.
    pub not_shown: Vec<Commodity>,
    /// What the conversion could not convert, and the cost-implied prices it
    /// used. Net worth's part is scoped to the CURRENT period end, as
    /// [`super::net_worth::net_worth`] scopes its own: a security first priced
    /// late is legitimately unpriced at earlier period ends.
    pub meta: ReportMeta,
}

/// Explicit `P` directives PLUS the prices implied by `@`/`@@` cost annotations
/// (hledger's `--infer-market-prices`). Inferred go FIRST so an explicit price
/// wins a same-date tie — the precedence [`super::net_worth::net_worth`] already
/// uses, and exactly the set [`super::net_worth::net_worth_with_db`] expects.
///
/// The holdings boxes are handed this set so they value a position from the
/// same prices the net-worth box's [`ReportPrices`] holds (explicit and
/// cost-implied). Valuing net worth from the inferred set while the holdings
/// boxes saw only the explicit one put two different values for the same
/// position on one screen:
/// `fixtures/sample.journal`'s gifted GLD lot is priced solely by the `@ 0.005
/// GLD` annotation on its balancing equity leg, so net worth counted it at
/// 5 × $200 = $1,000 while holdings reported it unpriced and dropped it.
pub(super) fn all_prices(journal: &Journal) -> Result<PriceDb, ReportError> {
    Ok(PriceDb::with_inferred(
        &infer_market_prices(&journal.transactions)?,
        &journal.prices,
    ))
}

/// Base-commodity percent change, `None` when the previous base value is absent
/// or zero (a change from nothing has no defined percent).
fn pct_change(current: &MixedAmount, previous: &MixedAmount, base: &Commodity) -> Option<f64> {
    let prev = previous.get(base)?;
    dec_pct_change(current.get(base).unwrap_or_else(Dec::zero), prev)
}

/// `(current − previous) / |previous| × 100`, `None` when `previous` is zero.
fn dec_pct_change(current: Dec, previous: Dec) -> Option<f64> {
    if previous.is_zero() {
        return None;
    }
    let diff = current.floating_point() - previous.floating_point();
    Some(diff / previous.floating_point().abs() * 100.0)
}

/// Assemble a [`MetricDelta`] from a current/previous pair.
fn metric_delta(
    current: MixedAmount,
    previous: MixedAmount,
    base: &Commodity,
) -> Result<MetricDelta, ReportError> {
    let delta = current.ma_add(&previous.ma_neg()?)?;
    let pct = pct_change(&current, &previous, base);
    Ok(MetricDelta {
        current,
        previous,
        delta,
        pct,
    })
}

/// Sum of `direct`'s accounts of `category` (subtypes folded in), negated when
/// `flip`: an income-statement section's total, summed over its members exactly
/// as [`super::sections::build_section`] sums it.
fn section_total(
    direct: &BTreeMap<String, MixedAmount>,
    category: AccountType,
    declared: &BTreeMap<String, AccountType>,
    flip: bool,
) -> Result<MixedAmount, ReportError> {
    let mut sum = MixedAmount::new();
    for (account, ma) in direct {
        if is_account_type(account, declared, category) {
            sum = sum.ma_add(ma)?;
        }
    }
    Ok(if flip { sum.ma_neg()? } else { sum })
}

/// Net worth in `balances` (cumulative per-account totals): its asset and
/// liability accounts, by effective type, as [`super::net_worth::net_worth`]
/// chooses them.
fn net_worth_total(
    balances: &BTreeMap<String, MixedAmount>,
    declared: &BTreeMap<String, AccountType>,
) -> Result<MixedAmount, ReportError> {
    let mut sum = MixedAmount::new();
    for (account, ma) in balances {
        if is_account_type(account, declared, AccountType::Asset)
            || is_account_type(account, declared, AccountType::Liability)
        {
            sum = sum.ma_add(ma)?;
        }
    }
    Ok(sum)
}

/// The conversion net worth is valued under. A net worth summed across
/// commodities says nothing until it is valued, so as recorded it is shown in
/// the drawn commodity at market (`-X`); a chosen Show in is kept.
fn net_worth_conversion(conversion: &Conversion, drawn: &Commodity) -> Conversion {
    Conversion {
        show_in: match &conversion.show_in {
            ShowIn::AsRecorded => ShowIn::In(drawn.clone()),
            chosen => chosen.clone(),
        },
        ..conversion.clone()
    }
}

/// How every single figure and list row reads its amounts: through the
/// conversion, in the one drawn commodity, naming whatever else they hold.
struct Drawn<'c> {
    converter: Converter<'c>,
    /// The commodity drawn ([`InsightsReport::base`]).
    commodity: Commodity,
    /// Every other commodity a figure held and left out.
    left_out: BTreeSet<Commodity>,
}

impl<'c> Drawn<'c> {
    /// `ma`'s drawn-commodity part (zero when absent), naming the rest.
    fn part(&mut self, ma: &MixedAmount) -> Dec {
        for (commodity, quantity) in ma.iter() {
            if commodity != &self.commodity
                && !quantity.is_zero()
                && !self.left_out.contains(commodity)
            {
                self.left_out.insert(commodity.clone());
            }
        }
        ma.get(&self.commodity).unwrap_or_else(Dec::zero)
    }

    /// A second reading of the same kind, for deciding what a whole transaction
    /// is: what it names isn't on the report.
    fn aside(&self) -> Self {
        Self {
            converter: self.converter.afresh(),
            commodity: self.commodity.clone(),
            left_out: BTreeSet::new(),
        }
    }

    /// `posting`'s kept amounts valued at `date` as the conversion says, in the
    /// drawn commodity: what [`pnl_impact`] and [`top_payees`] rank.
    fn posting(&mut self, posting: &Posting, date: &str) -> Result<Dec, ReportError> {
        let mut figure = MixedAmount::new();
        self.converter.flow(posting, date, &mut figure)?;
        Ok(self.part(&figure))
    }
}

/// Summed balance of all cash-like accounts in `direct` (per-account totals for
/// postings dated ≤ the as-of date). Direct per-account totals never overlap, so
/// summing them cannot double-count. Natural signs; multi-commodity cash stays
/// mixed.
fn cash_balance(
    direct: &BTreeMap<String, MixedAmount>,
    is_cash: &dyn Fn(&str) -> bool,
) -> Result<MixedAmount, ReportError> {
    let mut sum = MixedAmount::new();
    for (account, ma) in direct {
        if is_cash(account) {
            sum = sum.ma_add(ma)?;
        }
    }
    Ok(sum)
}

/// Total expenses in `direct` (a period's per-account totals) excluding any
/// account under a `cost_exclude` prefix. Expense postings carry their natural
/// (positive-spent) sign.
fn cost_of_living_total(
    direct: &BTreeMap<String, MixedAmount>,
    cost_exclude: &[String],
    declared: &BTreeMap<String, AccountType>,
) -> Result<MixedAmount, ReportError> {
    let mut sum = MixedAmount::new();
    for (account, ma) in direct {
        if !is_account_type(account, declared, AccountType::Expense) {
            continue;
        }
        if cost_exclude
            .iter()
            .any(|prefix| account_matches(prefix, account))
        {
            continue;
        }
        sum = sum.ma_add(ma)?;
    }
    Ok(sum)
}

/// `(year, month)` parsed from an ISO date (0 for a malformed field).
///
/// Delegates to [`super::periods::parts`], the crate's one ISO field parser —
/// this used to re-slice `0..4`/`5..7` itself (DRY-2). The fallback is
/// unchanged: `parts` also yields 0 for a field it cannot parse.
fn year_month(date: &str) -> (i64, i64) {
    let (year, month, _) = parts(date);
    (year, month)
}

/// Inclusive day count of `[from, to]`, zero for an inverted range.
fn days_inclusive(from: &str, to: &str) -> u32 {
    u32::try_from(days_between(from, to) + 1).unwrap_or(0)
}

/// True when `date` is the first day of its month.
fn is_month_start(date: &str) -> bool {
    date.get(8..10) == Some("01")
}

/// True when `date` is the last day of its month (leap-aware, via bucket math).
fn is_month_end(date: &str) -> bool {
    bucket_end(&bucket_key(date, Interval::Monthly)).is_ok_and(|end| end == date)
}

/// The inclusive last day of the previous (first) period.
///
/// For a month-aligned span of an even number of months the split lands exactly
/// on the calendar-month boundary — two equal halves of `months / 2` months
/// each — so a leap day never shifts the divide (the "Year-over-year" preset
/// gets two clean 12-month halves). Any other span falls back to the pure
/// day-count midpoint.
///
/// When the span covers an odd number of days the halves cannot be equal and
/// the extra day goes to the PREVIOUS period. That is arbitrary but fixed, and
/// no shift of this boundary can remove the imbalance — `(n + 1) / 2` merely
/// moves it onto the spans that split evenly today, and `(n − 1) / 2` hands the
/// same advantage to the current period instead. The honest remedy is to report
/// the imbalance, which [`InsightsPeriod::prev_days`] / `curr_days` do.
fn split_mid(start: &str, end: &str) -> String {
    if is_month_start(start) && is_month_end(end) {
        let months = months_between(start, end);
        if months >= 2 && months.is_multiple_of(2) {
            // The last day of the FINAL month of the first half: step `start`
            // forward by `months / 2 − 1` calendar months, then take that
            // month's end. This used to re-derive `add_months`' month-index
            // arithmetic inline (DRY-2); `start` is a month start here (the
            // guard above), so `add_months`' day clamp is a no-op and the two
            // spellings agree exactly.
            let last_month = add_months(start, i64::from(months / 2) - 1);
            if let Ok(mid) = bucket_end(&bucket_key(&last_month, Interval::Monthly)) {
                return mid;
            }
        }
    }
    add_days(start, days_between(start, end) / 2)
}

/// Months of ELAPSED TIME in an inclusive `[from, to]` range, rounded to the
/// nearest whole month (`2025-07-01 … 2026-06-30` → 12, and so is the
/// non-aligned `2025-01-15 … 2026-01-14`). Never zero for a valid range.
///
/// Measured over the half-open span `[from, to + 1 day)`, which is exactly what
/// a period total covers. The previous definition counted every calendar month
/// the range TOUCHED (`month_index(to) − month_index(from) + 1`) and so
/// over-counted by up to a whole month on any span that is not month-aligned:
/// `2025-01-15 … 2025-07-15` touches 7 months but is 6 months long. Since the
/// caller divides a period total by this to get an average monthly cost of
/// living, the extra month understated the cost by ~14%.
///
/// Rounding (not truncating) the leftover keeps the two halves of a split span
/// symmetric: truncation reports `2025-07-16 … 2026-01-14` as 5 months — it is
/// 5 months and 30 days — against 6 for its sibling, which would swap a 14%
/// understatement for a 20% overstatement.
///
/// A sub-month range floors to 1. The caller divides by this value, and one
/// month is the coarsest honest answer a whole-month count can give (a six-day
/// period cannot express a monthly rate at all).
fn months_between(from: &str, to: &str) -> u32 {
    if to < from {
        return 0;
    }
    let end = add_days(to, 1);
    let (from_year, from_month) = year_month(from);
    let (end_year, end_month) = year_month(&end);
    // Calendar-month distance is an upper bound on the whole months elapsed:
    // exact once `end`'s day-of-month has reached `from`'s, one too many before
    // that — so a single correction step suffices.
    let approx = (end_year * 12 + end_month) - (from_year * 12 + from_month);
    let whole = if add_months(from, approx) > end {
        approx - 1
    } else {
        approx
    };
    // Round on the leftover fraction of the month that follows.
    let anniversary = add_months(from, whole);
    let remainder = days_between(&anniversary, &end);
    let step = days_between(&anniversary, &add_months(from, whole + 1));
    let months = if step > 0 && remainder * 2 >= step {
        whole + 1
    } else {
        whole
    };
    u32::try_from(months.max(1)).unwrap_or(1)
}

/// The whole (unscoped) portfolio over the previous window `(start, mid]` and
/// the current one `(mid, end]`, valued in `base`.
///
/// `inputs` carry the database built from the combined set from
/// [`all_prices`]: the explicit and the cost-implied prices, as the net-worth
/// box reads them.
///
/// This is the single most expensive call on the dashboard. A windowed
/// holdings report re-runs itself at the window start to get each position's
/// baseline value, so the two windows asked for separately were four full
/// engine passes, two of them the same replay to `mid`. [`holdings_window_pair`]
/// serves both from one pass. Boxes 5 and 8 both read the
/// current window and share it (PERF-5c).
fn window_holdings(
    inputs: &HoldingsInputs<'_>,
    facts: &SoleFacts,
    base: &Commodity,
    bounds: [&str; 3],
) -> Result<(HoldingsReport, HoldingsReport), ReportError> {
    holdings_window_pair(inputs, &whole_portfolio(bounds[2], base), bounds, facts)
}

/// Every holdings box's scope: all accounts, valued in `base`, no gain window.
fn whole_portfolio(as_of: &str, base: &Commodity) -> HoldingsScope {
    HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: as_of.to_string(),
        gain_since: None,
        value_in: Some(base.clone()),
        selection: Default::default(),
        return_income: Default::default(),
    }
}

/// One holding's windowed TOTAL return and the capital it was earned on:
/// `gain + realised` (the holdings report splits the two, as hledger does)
/// over `market_value − that`, the value at the window start plus the net
/// contributions. `None` without a gain or a value.
fn total_return(holding: &Holding) -> Option<(Dec, Dec)> {
    let (gain, value) = (holding.gain?, holding.market_value?);
    let total = gain.add(holding.realised.unwrap_or_else(Dec::zero)).ok()?;
    Some((total, value.sub(total).ok()?))
}

/// Box 5's figure for one window: the windowed holdings gain,
/// `marketValue(as_of) − marketValue(since)` less money in and out, in the
/// base commodity — the TOTAL return on what is held. The holdings report
/// splits a window's gain into unrealised (`gain`) and realised, so each
/// priced row's two are added back together here, over the capital the
/// return was earned on (`reference − realised`: the value at the start plus
/// the net contributions).
fn perf_of(holdings: &[&Holding]) -> PerfPoint {
    let rows: Vec<(Dec, Dec)> = holdings.iter().copied().filter_map(total_return).collect();
    if rows.is_empty() {
        return PerfPoint {
            gain: holdings.is_empty().then(Dec::zero),
            gain_pct: None,
        };
    }
    let sum = |pick: fn(&(Dec, Dec)) -> Dec| {
        rows.iter()
            .map(pick)
            .try_fold(Dec::zero(), |total, value| total.add(value).ok())
    };
    let gain = sum(|(gain, _)| *gain);
    let capital = sum(|(_, capital)| *capital);
    PerfPoint {
        gain,
        gain_pct: gain
            .zip(capital)
            .and_then(|(gain, capital)| crate::holdings::engine::gain_pct(gain, capital)),
    }
}

/// `report`'s rows the commodity filter keeps: a holding is one commodity, so
/// `cur:` keeps or drops it whole.
fn kept_holdings<'r>(report: &'r HoldingsReport, filter: &CommodityFilter) -> Vec<&'r Holding> {
    report
        .holdings
        .iter()
        .filter(|holding| filter.is_all() || filter.keeps(&Commodity(holding.symbol.clone())))
        .collect()
}

/// The base-commodity quantity of an optional account total (zero when absent).
fn base_of(total: Option<&MixedAmount>, base: &Commodity) -> Dec {
    total.and_then(|ma| ma.get(base)).unwrap_or_else(Dec::zero)
}

/// Biggest account changes within `category` between the two periods (Boxes 7 &
/// 9). Each posted account is compared on its OWN direct postings, so nothing
/// double-counts and a parent's direct spending is never lost; a parent that
/// also has posted children is labelled with [`OWN_SUFFIX`]. Values are the base
/// commodity; `flip` negates them so revenue increases read positive (income is
/// stored negative). Accounts with no previous-period activity are skipped
/// (nothing to compare); the rest are ranked by the size of the move in real
/// money, then top `TOP_N`.
struct ChangeOpts<'a> {
    /// Which accounts to compare, by effective type.
    category: AccountType,
    base: &'a Commodity,
    change_min: Dec,
    /// Negate values so an increase reads positive (revenue is stored negative).
    flip: bool,
    /// Declared account types, so classification never rests on account names.
    declared: &'a BTreeMap<String, AccountType>,
}

/// `curr_totals`/`prev_totals` are the two periods' per-account totals. They are
/// passed in rather than rebuilt because both call sites (expenses and revenue)
/// use the SAME two date windows, and so does Box 4 — one set of sweeps feeds
/// all of them instead of six (PERF-5c).
fn account_changes(
    curr_totals: &BTreeMap<String, MixedAmount>,
    prev_totals: &BTreeMap<String, MixedAmount>,
    opts: &ChangeOpts,
) -> Result<Vec<ChangeRow>, ReportError> {
    let &ChangeOpts {
        category,
        base,
        change_min,
        flip,
        declared,
    } = opts;

    // Union of in-category account names seen in either period.
    let mut names: BTreeSet<String> = BTreeSet::new();
    for account in curr_totals.keys().chain(prev_totals.keys()) {
        // Subtypes fold in: a `type: G` gain account is revenue.
        if is_account_type(account, declared, category) {
            names.insert(account.clone());
        }
    }
    // EVERY posted account contributes its own direct postings. `account_totals`
    // sums per FULL account name with no roll-up, so a parent's figure and its
    // children's are disjoint and listing both cannot double-count — the same
    // invariant `cash_balance` relies on.
    //
    // Dropping non-leaves (the previous behaviour) therefore discarded real
    // money instead of preventing double-counting: `expenses:food` posted
    // directly $500 → $900 alongside `expenses:food:dining` $100 → $120 reported
    // only the +$20 dining move, while Box 2 correctly showed the full +$420 —
    // one dashboard contradicting itself.
    //
    // A parent's own row is labelled `<account> (own)` so it is never mistaken
    // for the inclusive subtree rollup.
    //
    // `names` is sorted, so every descendant of `account` is contiguous starting
    // at the first key ≥ `account:` — if that key is not itself a descendant,
    // none are. One range probe per account replaces a scan of the whole set
    // (PERF-5c), and the prefix buffer is reused instead of reallocated.
    //
    // Note this is NOT the same as testing whether the account's IMMEDIATE
    // successor is prefixed by it: `expenses:food-truck` sorts between
    // `expenses:food` and `expenses:food:dining` (`-` < `:`), so that shortcut
    // would label a childless `expenses:food` as `(own)` whenever a sibling
    // merely shares its name as a prefix.
    let sorted: Vec<&String> = names.iter().collect();
    let mut prefix = String::new();
    let mut compared: Vec<(String, &String)> = Vec::with_capacity(sorted.len());
    for account in &sorted {
        prefix.clear();
        prefix.push_str(account);
        prefix.push(':');
        let index = sorted.partition_point(|other| other.as_str() < prefix.as_str());
        let has_children = sorted
            .get(index)
            .is_some_and(|other| other.starts_with(prefix.as_str()));
        let label = if has_children {
            format!("{account}{OWN_SUFFIX}")
        } else {
            (*account).clone()
        };
        compared.push((label, *account));
    }

    let threshold = change_min.abs()?;
    // Each row is carried with the exact magnitude it will be ranked by, so the
    // sort below never has to touch an `f64`.
    let mut rows: Vec<(Dec, ChangeRow)> = Vec::new();
    for (label, account) in compared {
        let mut cur = base_of(curr_totals.get(account), base);
        let mut prev = base_of(prev_totals.get(account), base);
        if flip {
            cur = cur.neg()?;
            prev = prev.neg()?;
        }
        // Nothing to compare against: a category with no previous activity has no
        // defined percent change, so it is not a "change" at all (see [`ChangeKind`]).
        if prev.is_zero() {
            continue;
        }
        // At least one side must clear the noise threshold.
        if cur.abs()? < threshold && prev.abs()? < threshold {
            continue;
        }
        let delta = cur.sub(prev)?;
        let (pct, kind) = if cur.is_zero() {
            (Some(-100.0), ChangeKind::Ended)
        } else {
            let change = (cur.floating_point() - prev.floating_point())
                / prev.floating_point().abs()
                * 100.0;
            (Some(change), ChangeKind::Changed)
        };
        rows.push((
            delta.abs()?,
            ChangeRow {
                account: label,
                current: cur,
                previous: prev,
                delta,
                pct,
                kind,
            },
        ));
    }
    // Rank by the SIZE OF THE MOVE in real money (desc), then name. Ranking by
    // percent instead would let a $10 → $30 category outrank a $2,000 → $3,000 one.
    //
    // The magnitude is compared as exact `Dec`. Via `f64` it was not just
    // imprecise but *lossy in the ranking*: two deltas differing below the 53-bit
    // mantissa compared equal, the tie fell through to the account name, and
    // `truncate(TOP_N)` then deleted the loser from the dashboard outright —
    // a row silently missing rather than merely mis-ordered (DRY-5).
    rows.sort_by(|(a_magnitude, a), (b_magnitude, b)| {
        b_magnitude
            .cmp(a_magnitude)
            .then_with(|| a.account.cmp(&b.account))
    });
    rows.truncate(TOP_N);
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

/// Snapshot the whole portfolio as of `as_of` (no gain window), valued with
/// `inputs`' database in `base`.
fn portfolio_at(
    inputs: &HoldingsInputs<'_>,
    facts: &SoleFacts,
    base: &Commodity,
    as_of: &str,
) -> Result<HoldingsReport, ReportError> {
    holdings_report_with(inputs, &whole_portfolio(as_of, base), facts)
}

/// Biggest stock movers over `(since, as_of]` (Box 8): the whole portfolio's
/// per-symbol windowed percent moves, ranked by magnitude, top `TOP_N`.
///
/// Each row records whether its value at the window START came from a real `P`
/// price directive or fell back to the purchase-cost annotation — see
/// [`MoverRow::start_estimated`], which the UI surfaces so a lifetime gain is
/// never mistaken for a period return.
/// `holdings` are the window's [`window_holdings`] rows the filter keeps,
/// shared with Box 5, `inputs` the holdings inputs they were computed from and
/// `base` the commodity they are valued in.
fn movers(
    journal: &Journal,
    inputs: &HoldingsInputs<'_>,
    facts: &SoleFacts,
    holdings: &[&Holding],
    base: &Commodity,
    since: &str,
) -> Result<Vec<MoverRow>, ReportError> {
    // Re-run the snapshot at the window start to inspect HOW each position was
    // priced there: a `Cost`-sourced (or absent) price means the baseline is the
    // purchase cost, not a market value.
    //
    // This probe deliberately uses the EXPLICIT `P` directives only, not the
    // combined set the values above came from. An INFERRED price is derived from
    // a cost annotation, so feeding the combined set here would report every
    // cost-priced position as `Directive`-sourced and silently clear the flag on
    // exactly the holdings it exists to warn about. Explicit-only keeps the flag
    // meaning what it says: "no real market quote existed at the window start".
    //
    // Only the price database differs, so the journal-wide setup and the
    // sole-symbol facts (price-independent, capped at the later window end)
    // are shared.
    let explicit = PriceDb::from_table(&journal.prices);
    let estimated: BTreeSet<String> =
        portfolio_at(&inputs.repriced(&explicit), facts, base, since)?
            .holdings
            .iter()
            .filter(|holding| {
                holding
                    .price
                    .as_ref()
                    .is_none_or(|price| price.source == PriceSource::Cost)
            })
            .map(|holding| holding.symbol.clone())
            .collect();

    let mut rows: Vec<MoverRow> = holdings
        .iter()
        .filter_map(|holding| {
            let (gain, capital) = total_return(holding)?;
            let gain_pct = crate::holdings::engine::gain_pct(gain, capital)?;
            Some(MoverRow {
                symbol: holding.symbol.clone(),
                name: holding.name.clone(),
                gain: Some(gain),
                gain_pct: Some(gain_pct),
                start_estimated: estimated.contains(&holding.symbol),
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        let (ma, mb) = (a.gain_pct.map(f64::abs), b.gain_pct.map(f64::abs));
        mb.partial_cmp(&ma)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    rows.truncate(TOP_N);
    Ok(rows)
}

/// True when `account` is where a bookkeeping entry parks its counterweight:
/// hledger's `type: E` (equity) or its `type: V` conversion subtype, which
/// `account_types::is_category` folds into `Equity` the same way it folds
/// `Cash`→`Asset` and `Gain`→`Revenue`.
fn is_equity_leg(account: &str, types: &AccountTypes) -> bool {
    types.is_type(account, AccountType::Equity)
}

/// True when `account` is a leg that makes a transaction an economic event:
/// revenue earned or an expense incurred. `Gain` counts as revenue through the
/// existing subtype hierarchy, so no extra arm is needed for it.
fn is_operating_leg(account: &str, types: &AccountTypes) -> bool {
    types.is_type(account, AccountType::Revenue) || types.is_type(account, AccountType::Expense)
}

/// True when `txn` is a bookkeeping artifact rather than an economic event, and
/// so must never compete for a place in the "largest transactions" box, nor
/// count as a month's flow in a projection's unusual-amount check.
///
/// The test is **equity-settled**: the transaction has an equity-ish leg
/// ([`is_equity_leg`]) and no revenue or expense leg. That is the shape of every
/// opening/closing-balance entry, every `equity:adjustment` reconcile and every
/// `equity:conversion` pair — the asset legs exist only to give the equity leg
/// somewhere to land, so the "amount moved" is an artifact of double entry
/// rather than money going anywhere. Left in, one opening balance is a whole net
/// worth and permanently owns the top of a list meant to show spending.
///
/// The revenue/expense escape hatch is what keeps the rule honest: a transaction
/// that genuinely earns or spends is an economic event whatever else it touches,
/// so it is never excluded here. That is also what separates an
/// `equity:adjustment` reconcile from a real purchase whose only unusual feature
/// is a balance assertion on one leg.
///
/// Membership is decided by DECLARED account type first — name inference is only
/// the fallback inside [`AccountTypes`] — so a chart of accounts that books
/// opening balances outside an `equity:` root, or in another language, is still
/// recognised.
///
/// # Why there is no separate balance-assertion arm
///
/// A transaction that exists ONLY to assert a balance moves nothing, and
/// [`top_transactions`] already drops every transaction of zero base magnitude.
/// Both spellings reduce to that: `acct = $5000` parses to a posting with an
/// EMPTY `amounts` vector (the inferred residual of a lone posting is zero), and
/// `acct $0 = $5000` parses to an explicit zero. A second predicate for them
/// could never change an outcome, so adding one would be a parallel mechanism
/// that never fires. `top_txns_skip_a_balance_check_transaction` pins the
/// behaviour regardless of which guard delivers it.
pub(crate) fn is_bookkeeping_only(txn: &Transaction, types: &AccountTypes) -> bool {
    let accounts = || {
        txn.postings
            .iter()
            .map(|posting| posting.account.0.as_str())
    };
    accounts().any(|account| is_equity_leg(account, types))
        && !accounts().any(|account| is_operating_leg(account, types))
}

/// A transaction's income-and-expense impact over `[from, to]`: the larger of
/// the debit-side and credit-side sums of its revenue- and expense-typed
/// postings dated in it, each read through the conversion at its own date, in the drawn
/// commodity ([`Drawn::posting`]; anything else it holds is named there).
///
/// Revenue DEBITS in a transaction that credits deferred revenue are moves to
/// deferred and are left out, so a combined recognise-and-move entry scores
/// only what it recognises, whether or not a filter shows the deferred leg.
/// Payments, transfers and pure deferral moves touch
/// no revenue or expense and score zero. A paycheck scores its gross revenue
/// (the credit side), not revenue plus withholding.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
fn pnl_impact(
    entry: &Entry<'_>,
    from: &str,
    to: &str,
    types: &AccountTypes,
    kpi: &dyn Fn(&str) -> Option<KpiRole>,
    drawn: &mut Drawn,
) -> Result<Dec, ReportError> {
    let txn = entry.txn;
    let deferred_credit = txn.postings.iter().any(|posting| {
        kpi(&posting.account.0) == Some(KpiRole::DeferredRevenue)
            && posting.amounts.iter().any(|a| a.quantity < Dec::zero())
    });
    let mut debits = Dec::zero();
    let mut credits = Dec::zero();
    for posting in entry.postings() {
        let account = posting.account.0.as_str();
        let date = effective_date(txn, posting);
        if date < from || date > to {
            continue;
        }
        let revenue = types.is_type(account, AccountType::Revenue);
        if !revenue && !types.is_type(account, AccountType::Expense) {
            continue;
        }
        // One figure per posting: its amounts, converted, net into the drawn
        // commodity, so a debit and a credit are told apart by its sign.
        let valued = drawn.posting(posting, date)?;
        if valued > Dec::zero() {
            if revenue && deferred_credit {
                continue;
            }
            debits = debits.add(valued)?;
        } else {
            credits = credits.sub(valued)?;
        }
    }
    Ok(debits.max(credits))
}

/// The largest transactions over `[from, to]` by income-and-expense impact
/// (Box 10): [`pnl_impact`], the amount displayed, so a posting counts on its
/// own date here as in every total. Ranking by
/// money MOVED filled the box with near-duplicates of one sale (invoice,
/// payment, deferral); ranking by what hits the P&L shows each once.
///
/// Closing entries and bookkeeping artifacts ([`is_bookkeeping_only`]) are
/// skipped; anything that scores zero (payments, transfers, pure moves to
/// deferred revenue) drops out.
///
/// Posted recognition entries are ranked as one line per
/// calendar month — "Recognition, Nov 2026", scoring the sum of the month's
/// entries — rather than one line each. Display grouping only: no total
/// anywhere else in the report reads this list.
fn top_transactions(
    entries: Entries<'_>,
    from: &str,
    to: &str,
    types: &AccountTypes,
    kpi: &dyn Fn(&str) -> Option<KpiRole>,
    drawn: &mut Drawn,
) -> Result<Vec<TopTxn>, ReportError> {
    let mut scored: Vec<TopTxn> = Vec::new();
    // Month → (total, entries, the latest entry's (date, index)).
    let mut months: BTreeMap<&str, (Dec, usize, (&str, u32))> = BTreeMap::new();
    for entry in entries {
        // What kind of entry it is, the whole of it says.
        let txn = entry.txn;
        if is_bookkeeping_only(txn, types) {
            continue;
        }
        if is_closing_entry(txn, types) {
            continue;
        }
        let amount = pnl_impact(&entry, from, to, types, kpi, drawn)?;
        if amount.is_zero() {
            continue;
        }
        if crate::accrual::is_posted_entry(txn)
            && let Some(month) = txn.date.get(..7)
        {
            let (total, count, latest) =
                months
                    .entry(month)
                    .or_insert((Dec::zero(), 0, (txn.date.as_str(), txn.index.0)));
            *total = total.add(amount)?;
            *count += 1;
            *latest = (*latest).max((txn.date.as_str(), txn.index.0));
            continue;
        }
        scored.push(TopTxn {
            index: txn.index.0,
            date: txn.date.clone(),
            description: txn.description.clone(),
            amount,
            recognition: None,
        });
    }
    scored.extend(
        months
            .into_iter()
            .map(|(month, (amount, count, (date, index)))| TopTxn {
                index,
                date: date.to_string(),
                description: format!("Recognition, {}", super::periods::bucket_label(month)),
                amount,
                recognition: Some(RecognitionMonth {
                    month: month.to_string(),
                    count,
                }),
            }),
    );
    scored.sort_by(|a, b| b.amount.cmp(&a.amount).then_with(|| a.index.cmp(&b.index)));
    scored.truncate(TOP_N);
    Ok(scored)
}

/// What [`top_payees`] reads besides the transactions.
struct PayeeOpts<'a> {
    period: &'a InsightsPeriod,
    /// The cost-of-living exclusion list (account subtrees), so taxes don't top
    /// the list.
    cost_exclude: &'a [String],
    types: &'a AccountTypes,
}

/// Which half of the comparison an effective posting date falls in.
#[derive(Clone, Copy)]
enum Half {
    Previous,
    Current,
}

/// A payee's running totals; `None` until the payee has a posting in that half.
#[derive(Default)]
struct PayeeSpend {
    previous: Option<Dec>,
    current: Option<Dec>,
    /// How often each spelling (whitespace collapsed, case kept) was written
    /// on a current-period transaction — the row shows the most frequent.
    spellings: BTreeMap<String, usize>,
}

/// `payee` trimmed with every whitespace run collapsed to one space: how a
/// payee is displayed. [`payee_key`] adds case folding for grouping.
pub(crate) fn payee_spelling(payee: &str) -> String {
    payee.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The grouping key: [`payee_spelling`], lowercased, so `COSTCO`, `Costco`
/// and `costco  ` are one payee.
pub(crate) fn payee_key(payee: &str) -> String {
    payee_spelling(payee).to_lowercase()
}

/// The spelling written most often; a tie goes to the first in byte order
/// (so `Costco` beats `costco`), which keeps the row stable across runs.
pub(crate) fn most_frequent_spelling(spellings: &BTreeMap<String, usize>) -> Option<&str> {
    spellings
        .iter()
        .max_by(|(a, a_count), (b, b_count)| a_count.cmp(b_count).then_with(|| b.cmp(a)))
        .map(|(spelling, _)| spelling.as_str())
}

/// True when `account` is where cash or credit actually moves: a Cash-typed
/// account (hledger's `C`, a subtype of Asset) or a liability. Plain assets
/// are not — a depreciation entry's accumulated-depreciation leg, or a
/// prepaid asset being drawn down, moves no money.
///
/// Types come from the shared resolver: own declaration, then the nearest
/// declared ancestor, then hledger's name heuristic (`assets:…:bank`,
/// `…:checking`, `…:cash`, …). That is exactly how the Cash Balance box
/// finds cash, so whatever it counts as cash, this does too.
fn is_cash_or_card(account: &str, types: &AccountTypes) -> bool {
    types.is_cash(account) || types.is_type(account, AccountType::Liability)
}

/// True when `txn` brings money IN: it has a revenue leg, and its revenue and
/// expense legs net to income. A paycheck is the case that matters — its
/// withholding lines are expense postings, and without this the employer would
/// rank as a top payee. A purchase with a cashback leg still nets to spending,
/// so it keeps its payee.
fn is_income(
    txn: &Transaction,
    types: &AccountTypes,
    drawn: &mut Drawn,
) -> Result<bool, ReportError> {
    if !txn
        .postings
        .iter()
        .any(|posting| types.is_type(&posting.account.0, AccountType::Revenue))
    {
        return Ok(false);
    }
    let net = txn
        .postings
        .iter()
        .filter(|posting| is_operating_leg(&posting.account.0, types))
        .try_fold(Dec::zero(), |sum, posting| {
            let value = drawn.posting(posting, effective_date(txn, posting))?;
            Ok::<Dec, ReportError>(sum.add(value)?)
        })?;
    Ok(net < Dec::zero())
}

/// The payees that took the most spending over the current period (Box 11),
/// with each one's previous-period figure.
///
/// Only EXPENSE postings count, classified by declared account type, and only
/// in a transaction where cash or credit actually moved ([`is_cash_or_card`]):
/// a purchase on a card or from a bank counts; depreciation, a prepaid asset
/// drawn down and other non-cash entries do not, and neither does a closing
/// entry (it touches no asset or liability). A card payment has no expense leg,
/// so it never appears — the purchases it paid for already did, under their
/// own payees — while mortgage interest, an expense posting paid from the bank,
/// does. Accounts under `cost_exclude` (taxes by default) are left out, and so
/// is income ([`is_income`]).
///
/// Sums are signed: a refund reduces its payee's total. Each posting is read
/// through the conversion at its own date, in the drawn commodity
/// ([`Drawn::posting`]), and counted in the half its date falls in.
///
/// The payee is [`super::subscriptions::payee_of`], the description before
/// `|`, grouped case-insensitively with whitespace collapsed ([`payee_key`]);
/// a row shows the spelling most used in the current period. A transaction
/// with no payee is skipped.
///
/// Ranked by current spending (exact `Dec`, descending), then payee, and only
/// payees with positive current spending are listed.
///
/// Under a filter the matching postings are summed, and whether a transaction
/// is a purchase is read off the whole of it, through `aside`.
fn top_payees<'c>(
    entries: Entries<'_>,
    opts: &PayeeOpts,
    drawn: &mut Drawn<'c>,
    mut aside: Option<Drawn<'c>>,
) -> Result<Vec<PayeeRow>, ReportError> {
    let PayeeOpts {
        period,
        cost_exclude,
        types,
    } = opts;
    let half_of = |date: &str| {
        if date < period.prev_start.as_str() || date > period.curr_end.as_str() {
            None
        } else if date <= period.prev_end.as_str() {
            Some(Half::Previous)
        } else {
            Some(Half::Current)
        }
    };
    let counted = |account: &str| {
        types.is_type(account, AccountType::Expense)
            && !cost_exclude
                .iter()
                .any(|prefix| account_matches(prefix, account))
    };

    let mut spend: BTreeMap<String, PayeeSpend> = BTreeMap::new();
    for entry in entries {
        let txn = entry.txn;
        let payee = super::subscriptions::payee_of(&txn.description);
        if payee.is_empty() {
            continue;
        }
        let mut postings = entry
            .postings()
            .filter(|posting| counted(&posting.account.0))
            .filter_map(|posting| {
                let date = effective_date(txn, posting);
                half_of(date).map(|half| (posting, date, half))
            })
            .peekable();
        if postings.peek().is_none()
            || !txn
                .postings
                .iter()
                .any(|posting| is_cash_or_card(&posting.account.0, types))
            || is_income(txn, types, aside.as_mut().unwrap_or(&mut *drawn))?
        {
            continue;
        }
        let row = spend.entry(payee_key(payee)).or_default();
        let mut in_current = false;
        for (posting, date, half) in postings {
            let value = drawn.posting(posting, date)?;
            let slot = match half {
                Half::Previous => &mut row.previous,
                Half::Current => {
                    in_current = true;
                    &mut row.current
                }
            };
            *slot = Some(slot.unwrap_or_else(Dec::zero).add(value)?);
        }
        if in_current {
            *row.spellings.entry(payee_spelling(payee)).or_default() += 1;
        }
    }

    let mut rows = spend
        .into_iter()
        .filter_map(|(key, totals)| {
            let current = totals.current.filter(|current| *current > Dec::zero())?;
            let shown = most_frequent_spelling(&totals.spellings)?.to_string();
            Some((key, shown, current, totals.previous))
        })
        .map(|(key, payee, current, previous)| {
            let delta = previous.map(|prev| current.sub(prev)).transpose()?;
            let pct = previous.and_then(|prev| dec_pct_change(current, prev));
            Ok((
                key,
                PayeeRow {
                    payee,
                    current,
                    previous,
                    delta,
                    pct,
                },
            ))
        })
        .collect::<Result<Vec<_>, ReportError>>()?;
    rows.sort_by(|(a_key, a), (b_key, b)| b.current.cmp(&a.current).then_with(|| a_key.cmp(b_key)));
    rows.truncate(TOP_PAYEES_N);
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

/// The comparison window for `[start, end]`: the span split at [`split_mid`]
/// into a previous and a current half, with each half's day count.
///
/// Shared by [`insights`] and [`super::saas::saas_metrics`], so the startup
/// metrics compare exactly the halves the rest of the dashboard does.
///
/// # Errors
/// Never in practice; `Result` so a future validation has somewhere to go
/// without changing every caller.
pub fn split_period(start: &str, end: &str) -> Result<InsightsPeriod, ReportError> {
    let mid = split_mid(start, end);
    let curr_start = add_days(&mid, 1);
    Ok(InsightsPeriod {
        start: start.to_string(),
        mid: mid.clone(),
        end: end.to_string(),
        prev_start: start.to_string(),
        prev_end: mid.clone(),
        prev_days: days_inclusive(start, &mid),
        curr_days: days_inclusive(&curr_start, end),
        curr_start,
        curr_end: end.to_string(),
    })
}

/// Compute the Insights dashboard's core metrics over `opts`'s span, split at
/// its midpoint into a previous and current period, as recorded:
/// [`insights_converted`] with no conversion.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math (both
/// unreachable for realistic journals, but never unwrapped).
pub fn insights(journal: &Journal, opts: &InsightsOpts) -> Result<InsightsReport, ReportError> {
    let prices = ReportPrices::of(journal)?;
    let whole = &journal.transactions;
    Ok(insights_converted(journal, whole, &prices, &Conversion::default(), opts)?.report)
}

/// Per-account totals swept once for the whole dashboard.
#[derive(Default)]
struct Sweep {
    /// Each account's flows over the previous half, converted at their dates.
    previous: BTreeMap<String, MixedAmount>,
    /// The same over the current half.
    current: BTreeMap<String, MixedAmount>,
    /// Each account's kept balance at `mid`, unvalued (at cost when asked).
    at_mid: BTreeMap<String, MixedAmount>,
    /// The same at `end`.
    at_end: BTreeMap<String, MixedAmount>,
    /// How many of the span's converted amounts came out in each commodity.
    /// Every posting counts, not only income and expenses: a vest paid in
    /// shares must not make a book in dollars draw its dashboard in shares.
    shown_in: BTreeMap<Commodity, usize>,
}

impl Sweep {
    /// The money most of the span's income and expense accounts hold
    /// ([`most_held_money`], as Home's panel leads), ties to the one most
    /// amounts came out in, then the lexically first: a rupee book that moves
    /// dollars between its own accounts more often than it earns or spends
    /// anything still draws its dashboard in rupees. Money only, so a vest
    /// paid in shares never wins. `None` when no income or expense account
    /// holds money.
    fn most_earned_or_spent_in(
        &self,
        declared: &BTreeMap<String, AccountType>,
        prices: &ReportPrices,
    ) -> Option<Commodity> {
        let flows = |account: &str| {
            is_account_type(account, declared, AccountType::Revenue)
                || is_account_type(account, declared, AccountType::Expense)
        };
        most_held_money(
            self.previous
                .iter()
                .chain(&self.current)
                .filter(|(account, _)| flows(account))
                .flat_map(|(account, figure)| {
                    figure
                        .iter()
                        .filter(|(_, quantity)| !quantity.is_zero())
                        .map(move |(commodity, _)| (account.as_str(), commodity))
                }),
            |commodity| prices.is_currency(commodity),
            |commodity| self.shown_in.get(commodity).copied().unwrap_or(0),
        )
        .cloned()
    }

    /// The commodity most of the span's converted amounts came out in, ties
    /// to the lexically first.
    fn most_shown_in(&self) -> Option<Commodity> {
        self.shown_in
            .iter()
            .max_by_key(|&(commodity, count)| (*count, std::cmp::Reverse(commodity)))
            .map(|(commodity, _)| commodity.clone())
    }
}

/// Count each commodity `figure` holds something of into `counts`.
fn count_shown_in(figure: &MixedAmount, counts: &mut BTreeMap<Commodity, usize>) {
    for (commodity, quantity) in figure.iter() {
        if quantity.is_zero() {
            continue;
        }
        match counts.get_mut(commodity) {
            Some(count) => *count += 1,
            None => {
                counts.insert(commodity.clone(), 1);
            }
        }
    }
}

/// Every posting dated on or before `period.end` through `converter`, into a
/// [`Sweep`], counted into `tally`. One pass feeds every box but the holdings
/// ones, which replay the journal themselves.
fn sweep(
    entries: Entries<'_>,
    period: &InsightsPeriod,
    converter: &mut Converter,
    tally: &mut CommodityTally,
) -> Result<Sweep, ReportError> {
    let conversion = converter.conversion();
    let mut swept = Sweep::default();
    for entry in entries {
        for posting in entry.postings() {
            let date = effective_date(entry.txn, posting);
            if date > period.end.as_str() {
                continue;
            }
            tally.note(posting, conversion)?;
            if !converter.keeps(posting) {
                continue;
            }
            let account = posting.account.0.as_str();
            converter.recorded(
                posting,
                slot_mut(&mut swept.at_end, account, MixedAmount::new),
            )?;
            if date <= period.mid.as_str() {
                converter.recorded(
                    posting,
                    slot_mut(&mut swept.at_mid, account, MixedAmount::new),
                )?;
            }
            if date < period.start.as_str() {
                continue;
            }
            let mut figure = MixedAmount::new();
            converter.flow(posting, date, &mut figure)?;
            count_shown_in(&figure, &mut swept.shown_in);
            let half = if date <= period.mid.as_str() {
                &mut swept.previous
            } else {
                &mut swept.current
            };
            slot_mut(half, account, MixedAmount::new).ma_add_assign(&figure)?;
        }
    }
    for totals in [
        &mut swept.previous,
        &mut swept.current,
        &mut swept.at_mid,
        &mut swept.at_end,
    ] {
        for ma in totals.values_mut() {
            ma.drop_zeros();
        }
    }
    Ok(swept)
}

/// [`insights`] with its amounts filtered and shown as `conversion` says,
/// through `prices`, and the commodities block over every posting up to the
/// span's end (net worth and cash read balances from the start of the books).
///
/// Flows are valued at each posting's date, balances at each period's end;
/// net worth is always valued ([`net_worth_conversion`]). Each single figure
/// and list row is drawn in [`InsightsReport::base`] and names what it leaves
/// out (see the module doc). The holdings boxes keep only the commodities the
/// filter keeps and are valued in the drawn commodity.
///
/// `entries` is what is counted: every transaction, or a
/// [`Scope`](crate::scope::Scope) of them. A filter leaves the holdings boxes
/// out ([`InsightsReport::has_holdings`] is false), since a position isn't made
/// of the postings it picks. The drawn commodity is the one most of what it
/// picks is in.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the dashboard converts into at either period end; [`ReportError`] on
/// decimal overflow or bad bucket math.
pub fn insights_converted<'t>(
    journal: &'t Journal,
    entries: impl Into<Entries<'t>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &InsightsOpts,
) -> Result<Converted<InsightsReport>, ReportError> {
    let txns = &journal.transactions;
    let entries = entries.into();
    let (start, end) = (opts.start, opts.end);
    let period = split_period(start, end)?;
    let mid = period.mid.clone();
    let curr_start = period.curr_start.clone();

    // The holdings boxes' price set, built once and shared by both windows and
    // the movers probe.
    let db = all_prices(journal)?;
    // Routed through the report's prices, as the Holdings page's Show in is,
    // so a holding quoted in euros reaches a rupee dashboard through dollars.
    let holdings_inputs = HoldingsInputs::with_db(
        txns,
        Cow::Borrowed(&db),
        &journal.accounts,
        &journal.commodity_tags,
    )?
    .routed(prices);
    // Declared account types drive EVERY box's classification, so a cost booked
    // outside an `expenses:` root (or in another language) is still a cost.
    let decls = account_decls(journal);
    let declared = declared_types(&decls);
    let is_cash = cash_predicate(&decls);
    // The same declarations, memoized, for the boxes that classify per POSTING
    // rather than per aggregated account (Boxes 10 and 11): each distinct
    // account name is resolved once (PERF-5e).
    let types = AccountTypes::from_declared(declared.clone());

    // One sweep for every box but the holdings ones, through the conversion.
    let mut converter = Converter::new(conversion, prices);
    let mut tally = CommodityTally::default();
    let swept = sweep(entries, &period, &mut converter, &mut tally)?;
    let dates = [mid.as_str(), end];
    admit(&tally, conversion, prices, &dates)?;
    let commodities = tally.commodities(prices, &dates)?;

    let base = conversion
        .target()
        .cloned()
        .or_else(|| swept.most_earned_or_spent_in(&declared, prices))
        .or_else(|| swept.most_shown_in())
        .unwrap_or_else(|| holdings_inputs.fallback_base().clone());
    let mut drawn = Drawn {
        converter,
        commodity: base.clone(),
        left_out: BTreeSet::new(),
    };
    // Whatever else the span's income and expenses hold is left out of the
    // single figures and lists drawn from them (Boxes 4, 7 and 9).
    for totals in [&swept.previous, &swept.current] {
        for (account, ma) in totals {
            if is_operating_leg(account, &types) {
                drawn.part(ma);
            }
        }
    }

    // Boxes 1 & 2 — revenue and expenses per period.
    let revenue = metric_delta(
        section_total(&swept.current, AccountType::Revenue, &declared, true)?,
        section_total(&swept.previous, AccountType::Revenue, &declared, true)?,
        &base,
    )?;
    let expenses = metric_delta(
        section_total(&swept.current, AccountType::Expense, &declared, false)?,
        section_total(&swept.previous, AccountType::Expense, &declared, false)?,
        &base,
    )?;

    // Box 3 — net worth at each period end (current end vs previous end = mid),
    // always valued. Only the CURRENT end's valuation names what is unpriced.
    let worth = net_worth_conversion(conversion, &base);
    let mut worth_now = Converter::new(&worth, prices);
    let net_worth_delta = metric_delta(
        worth_now.balance(&net_worth_total(&swept.at_end, &declared)?, end)?,
        Converter::new(&worth, prices)
            .balance(&net_worth_total(&swept.at_mid, &declared)?, &mid)?,
        &base,
    )?;

    // Box 6 — cash balance at each period end.
    let cash_balance_delta = metric_delta(
        drawn
            .converter
            .balance(&cash_balance(&swept.at_end, &is_cash)?, end)?,
        drawn
            .converter
            .balance(&cash_balance(&swept.at_mid, &is_cash)?, &mid)?,
        &base,
    )?;

    // Box 4 — average monthly cost of living (totals + month counts; averaged
    // at the display boundary).
    let cost_of_living = CostOfLiving {
        current_total: cost_of_living_total(&swept.current, opts.cost_exclude, &declared)?,
        previous_total: cost_of_living_total(&swept.previous, opts.cost_exclude, &declared)?,
        months_current: months_between(&curr_start, end),
        months_previous: months_between(start, &mid),
    };

    // Box 5 — investment performance (current: since mid; previous: since start).
    // The current window is ALSO what Box 8 ranks, so it is computed once here
    // and shared (PERF-5c) — the two boxes built byte-identical scopes.
    // One sole-symbol scan, capped at the latest date any holdings box asks
    // about, serves both windows and the movers probe.
    let holdings_facts = SoleFacts::new(&holdings_inputs, &whole_portfolio(end, &base), end);
    // Not under a filter, which picks postings and not positions.
    let windows = if entries.is_filtered() {
        None
    } else {
        Some(window_holdings(
            &holdings_inputs,
            &holdings_facts,
            &base,
            [start, &mid, end],
        )?)
    };
    let (previous_held, current_held) = match &windows {
        Some((previous, current)) => (
            kept_holdings(previous, &conversion.filter),
            kept_holdings(current, &conversion.filter),
        ),
        None => (Vec::new(), Vec::new()),
    };
    // A position the drawn commodity cannot value is in no gain: name it.
    for holding in &current_held {
        if holding.market_value.is_none() {
            drawn
                .converter
                .note_left_out(&Commodity(holding.symbol.clone()));
        }
    }
    let investment = InvestmentPerf {
        current: perf_of(&current_held),
        previous: perf_of(&previous_held),
    };

    // Boxes 7 & 9 — biggest leaf-account expense / revenue changes (current period
    // vs previous). Revenue is sign-flipped so an increase reads positive.
    let change_opts = ChangeOpts {
        category: AccountType::Expense,
        base: &base,
        change_min: opts.change_min,
        flip: false,
        declared: &declared,
    };
    let expense_changes = account_changes(&swept.current, &swept.previous, &change_opts)?;
    let revenue_changes = account_changes(
        &swept.current,
        &swept.previous,
        &ChangeOpts {
            category: AccountType::Revenue,
            flip: true,
            ..change_opts
        },
    )?;

    // Box 8 — biggest stock movers over the current period.
    let movers_list = if entries.is_filtered() {
        Vec::new()
    } else {
        movers(
            journal,
            &holdings_inputs,
            &holdings_facts,
            &current_held,
            &base,
            &mid,
        )?
    };

    // Box 10 — largest transactions in the current period.
    let kpi_declared = declared_kpi_roles(&journal.accounts);
    let kpi = kpi_resolver(&kpi_declared, &types);
    let top_txns = top_transactions(entries, &curr_start, end, &types, &kpi, &mut drawn)?;

    // Box 11 — the payees that took the most spending in the current period.
    let aside = entries.is_filtered().then(|| drawn.aside());
    let top_payees = top_payees(
        entries,
        &PayeeOpts {
            period: &period,
            cost_exclude: opts.cost_exclude,
            types: &types,
        },
        &mut drawn,
        aside,
    )?;

    let holdings_left_out = entries.is_filtered()
        && !portfolio_at(&holdings_inputs, &holdings_facts, &base, end)?
            .holdings
            .is_empty();
    let has_holdings = !current_held.is_empty() || !previous_held.is_empty();
    let meta = drawn.converter.meta().merged(worth_now.meta());
    let not_shown = drawn
        .left_out
        .into_iter()
        .filter(|commodity| !meta.unpriced.contains(commodity))
        .collect();

    Ok(Converted {
        report: InsightsReport {
            period,
            base: base.0,
            journal_start: txns.iter().map(|txn| txn.date.clone()).min(),
            revenue,
            expenses,
            net_worth: net_worth_delta,
            cost_of_living,
            investment,
            cash_balance: cash_balance_delta,
            expense_changes,
            revenue_changes,
            movers: movers_list,
            top_txns,
            top_payees,
            has_holdings,
            holdings_left_out,
            not_shown,
            meta,
        },
        commodities,
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{amount, price, txn, usd, with_assertion};
    use super::*;
    use crate::model::{Amount, Cost, CostKind, Journal, PriceDirective};

    /// A minimal journal wrapping hand-built transactions (no prices/decls).
    fn journal(transactions: Vec<Transaction>) -> Journal {
        journal_with_prices(transactions, Vec::new())
    }

    /// A minimal journal carrying explicit `P` price directives.
    fn journal_with_prices(transactions: Vec<Transaction>, prices: Vec<PriceDirective>) -> Journal {
        Journal {
            source_name: String::new(),
            source_files: Vec::new(),
            data_files: Vec::new(),
            transactions,
            time_transactions: Vec::new(),
            periodic_transactions: Vec::new(),
            auto_rules: Vec::new(),
            accounts: Vec::new(),
            aliases: Vec::new(),
            commodity_styles: Vec::new(),
            commodity_tags: Vec::new(),
            commodity_aliases: Vec::new(),
            declared_commodities: Vec::new(),
            assert_rules: Vec::new(),
            findings: Vec::new(),
            prices: prices.into(),
            default_commodity: None,
            decimal_mark: None,
            leading_comment: None,
            joined_types: None,
        }
    }

    /// Attach a per-unit (`@`) cost annotation to an amount.
    fn with_unit_cost(mut held: Amount, unit_cost: Amount) -> Amount {
        held.cost = Some(Box::new(Cost {
            kind: CostKind::Unit,
            amount: unit_cost,
            inferred: false,
        }));
        held
    }

    fn usd_ma(cents: i128) -> MixedAmount {
        MixedAmount::single(Commodity("$".into()), Dec::new(cents, 2))
    }

    /// Two 5- and 5-day halves of a 10-day span:
    /// previous = [01-01, 01-06], current = [01-07, 01-11].
    fn sample() -> Journal {
        journal(vec![
            // previous half: revenue $10, food $2
            txn(
                1,
                "2025-01-02",
                vec![
                    ("income:salary", vec![usd(-100_000)]),
                    ("assets:bank:checking", vec![usd(100_000)]),
                ],
            ),
            txn(
                2,
                "2025-01-03",
                vec![
                    ("expenses:food", vec![usd(20_000)]),
                    ("assets:bank:checking", vec![usd(-20_000)]),
                ],
            ),
            // current half: revenue $15, food $5, taxes $3
            txn(
                3,
                "2025-01-08",
                vec![
                    ("income:salary", vec![usd(-150_000)]),
                    ("assets:bank:checking", vec![usd(150_000)]),
                ],
            ),
            txn(
                4,
                "2025-01-09",
                vec![
                    ("expenses:food", vec![usd(50_000)]),
                    ("assets:bank:checking", vec![usd(-50_000)]),
                ],
            ),
            txn(
                5,
                "2025-01-10",
                vec![
                    ("expenses:taxes", vec![usd(30_000)]),
                    ("assets:bank:checking", vec![usd(-30_000)]),
                ],
            ),
        ])
    }

    fn run(j: &Journal) -> InsightsReport {
        insights(
            j,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2025-01-11",
                cost_exclude: &["expenses:taxes".to_string()],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds")
    }

    /// `months_between` measures ELAPSED months over `[from, to + 1 day)`, so a
    /// non-month-aligned span is no longer inflated by the calendar months it
    /// merely touches. Ties round up.
    #[test]
    fn months_between_counts_elapsed_months_not_touched_ones() {
        // Month-aligned spans: identical to the old touched-month count, which is
        // what keeps `split_mid`'s calendar branch and the presets stable.
        assert_eq!(months_between("2025-07-01", "2026-06-30"), 12);
        assert_eq!(months_between("2023-01-01", "2024-12-31"), 24);
        assert_eq!(months_between("2025-01-01", "2025-01-31"), 1);
        // Leap February is a whole month, not a short one.
        assert_eq!(months_between("2024-02-01", "2024-02-29"), 1);

        // Non-aligned spans: 2025-01-15 … 2026-01-14 is 12 months, not the 13
        // calendar months it touches.
        assert_eq!(months_between("2025-01-15", "2026-01-14"), 12);
        // ...and its two halves are 6 and 6, not 7 and 7.
        assert_eq!(months_between("2025-01-15", "2025-07-16"), 6);
        assert_eq!(months_between("2025-07-17", "2026-01-14"), 6);

        // Day-of-month clamping: 2025-01-31 … 2025-02-28 is 29 days ≈ 1 month.
        assert_eq!(months_between("2025-01-31", "2025-02-28"), 1);
        // 41 days rounds down to 1; 45 (exactly 1½) rounds up to 2.
        assert_eq!(months_between("2025-01-01", "2025-02-10"), 1);
        assert_eq!(months_between("2025-01-01", "2025-02-14"), 2);

        // Sub-month ranges floor to 1 — the caller divides by this.
        assert_eq!(months_between("2025-01-01", "2025-01-11"), 1);
        assert_eq!(months_between("2025-06-05", "2025-06-05"), 1);
        // Only an inverted range is zero.
        assert_eq!(months_between("2025-06-01", "2025-01-01"), 0);
    }

    #[test]
    fn splits_span_at_the_midpoint() {
        let report = run(&sample());
        assert_eq!(report.period.start, "2025-01-01");
        assert_eq!(report.period.mid, "2025-01-06");
        assert_eq!(report.period.curr_start, "2025-01-07");
        assert_eq!(report.period.end, "2025-01-11");
        assert_eq!(report.base, "$");
    }

    #[test]
    fn month_aligned_span_splits_on_calendar_boundary_despite_leap_day() {
        // 24 months with the leap day (Feb 29 2024) in the SECOND half: a naive
        // day-midpoint would land one day into the second half; the calendar
        // split gives two clean 12-month halves.
        let report = insights(
            &journal(Vec::new()),
            &InsightsOpts {
                start: "2023-01-01",
                end: "2024-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds");
        assert_eq!(report.period.mid, "2023-12-31");
        assert_eq!(report.period.curr_start, "2024-01-01");
        assert_eq!(report.cost_of_living.months_current, 12);
        assert_eq!(report.cost_of_living.months_previous, 12);
    }

    #[test]
    fn revenue_and_expense_deltas() {
        let report = run(&sample());
        assert_eq!(report.revenue.current, usd_ma(150_000));
        assert_eq!(report.revenue.previous, usd_ma(100_000));
        assert_eq!(report.revenue.delta, usd_ma(50_000));
        assert_eq!(report.revenue.pct, Some(50.0));

        // Expenses: current = food $5 + taxes $3 = $8; previous = food $2.
        assert_eq!(report.expenses.current, usd_ma(80_000));
        assert_eq!(report.expenses.previous, usd_ma(20_000));
        assert_eq!(report.expenses.delta, usd_ma(60_000));
        assert_eq!(report.expenses.pct, Some(300.0));
    }

    #[test]
    fn cost_of_living_excludes_the_exclusion_list() {
        let report = run(&sample());
        // Taxes excluded → current food-only $5, previous $2.
        assert_eq!(report.cost_of_living.current_total, usd_ma(50_000));
        assert_eq!(report.cost_of_living.previous_total, usd_ma(20_000));
        assert_eq!(report.cost_of_living.months_current, 1);
        assert_eq!(report.cost_of_living.months_previous, 1);
    }

    #[test]
    fn cash_balance_and_net_worth_at_period_ends() {
        let report = run(&sample());
        // Cash at mid (01-06): +100 − 20 = $80; at end (01-11): 80 + 150 − 50 − 30 = $150.
        assert_eq!(report.cash_balance.current, usd_ma(150_000));
        assert_eq!(report.cash_balance.previous, usd_ma(80_000));
        assert_eq!(report.cash_balance.delta, usd_ma(70_000));
        assert_eq!(report.cash_balance.pct, Some(87.5));

        // No liabilities/other assets, so net worth == cash here.
        assert_eq!(report.net_worth.current, usd_ma(150_000));
        assert_eq!(report.net_worth.previous, usd_ma(80_000));
        assert_eq!(report.net_worth.delta, usd_ma(70_000));
    }

    #[test]
    fn investment_is_empty_without_stocks() {
        let report = run(&sample());
        // No securities → windowed portfolio gain is a real zero, percent undefined.
        assert_eq!(report.investment.current.gain, Some(Dec::zero()));
        assert_eq!(report.investment.current.gain_pct, None);
        assert_eq!(report.investment.previous.gain_pct, None);
    }

    /// A `type: G` gain account is revenue: its change is listed with the
    /// revenue changes, wherever in the tree it lives.
    #[test]
    fn a_gain_typed_account_is_a_revenue_change() {
        let j = crate::parse_journal(
            "account trading:realised  ; type: G\n\n\
             2025-01-02 Sold\n    trading:realised  $-10.00\n    assets:bank:checking\n\n\
             2025-01-08 Sold\n    trading:realised  $-30.00\n    assets:bank:checking\n",
            "gain.journal",
        )
        .expect("parses");
        let report = run(&j);
        let gain = report
            .revenue_changes
            .iter()
            .find(|row| row.account == "trading:realised")
            .expect("the gain account is a revenue change");
        assert_eq!(gain.current, Dec::new(3_000, 2));
        assert_eq!(gain.previous, Dec::new(1_000, 2));
    }

    #[test]
    fn account_changes_movers_and_top_txns() {
        let report = run(&sample());

        // Expense changes: only food is comparable — the taxes category has no
        // previous-period activity, so it is not reported at all.
        let expenses: Vec<(&str, ChangeKind)> = report
            .expense_changes
            .iter()
            .map(|row| (row.account.as_str(), row.kind))
            .collect();
        assert_eq!(expenses, [("expenses:food", ChangeKind::Changed)]);
        let food = report
            .expense_changes
            .iter()
            .find(|row| row.account == "expenses:food")
            .unwrap();
        assert_eq!(food.current, Dec::new(50_000, 2));
        assert_eq!(food.previous, Dec::new(20_000, 2));
        assert_eq!(food.pct, Some(150.0));

        // Revenue changes are sign-flipped so a bigger paycheck reads positive.
        assert_eq!(report.revenue_changes.len(), 1);
        let salary = &report.revenue_changes[0];
        assert_eq!(salary.account, "income:salary");
        assert_eq!(salary.current, Dec::new(150_000, 2));
        assert_eq!(salary.previous, Dec::new(100_000, 2));
        assert_eq!(salary.pct, Some(50.0));

        // No securities → no movers.
        assert!(report.movers.is_empty());

        // Top transactions in the current half, by money moved, desc.
        let top: Vec<(u32, Dec)> = report
            .top_txns
            .iter()
            .map(|txn| (txn.index, txn.amount))
            .collect();
        assert_eq!(
            top,
            [
                (3, Dec::new(150_000, 2)),
                (4, Dec::new(50_000, 2)),
                (5, Dec::new(30_000, 2)),
            ]
        );
    }

    // ---- Box 10: bookkeeping artifacts never rank as "top transactions" ----

    /// The indices Box 10 ranked, in order.
    fn ranked(report: &InsightsReport) -> Vec<u32> {
        report.top_txns.iter().map(|row| row.index).collect()
    }

    /// One journal holding every shape Box 10 must ignore next to the two it
    /// must keep. All six land in the CURRENT half of `run`'s span
    /// (`[2025-01-07, 2025-01-11]`), and every MONEY-MOVING artifact is
    /// deliberately larger than both real transactions — unfiltered, the
    /// artifacts alone fill the box and neither real one is ever seen.
    fn bookkeeping_journal() -> Journal {
        journal(vec![
            // Opening balances: a whole net worth, entered on one day.
            txn(
                1,
                "2025-01-07",
                vec![
                    ("assets:bank:checking", vec![usd(9_999_900)]),
                    ("equity:opening balances", vec![usd(-9_999_900)]),
                ],
            ),
            // An equity adjustment — the fudge that makes a balance come out.
            txn(
                2,
                "2025-01-08",
                vec![
                    ("assets:bank:savings", vec![usd(800_000)]),
                    ("equity:adjustment", vec![usd(-800_000)]),
                ],
            ),
            // hledger's conversion idiom: currency crossing through
            // `equity:conversion`, which moves no money in or out.
            txn(
                3,
                "2025-01-09",
                vec![
                    ("assets:cash:eur", vec![amount("€", 60_000, 2)]),
                    ("equity:conversion", vec![amount("€", -60_000, 2)]),
                    ("equity:conversion", vec![usd(700_000)]),
                    ("assets:cash:usd", vec![usd(-700_000)]),
                ],
            ),
            // A balance check: every posting asserts, none of them moves money.
            with_assertion(
                txn(
                    4,
                    "2025-01-10",
                    vec![("assets:bank:checking", vec![usd(0)])],
                ),
                0,
                usd(9_999_900),
            ),
            // REAL: a paycheck that also pins the resulting bank balance. The
            // assertion rides on a transaction that genuinely moved money, so it
            // must still rank.
            with_assertion(
                txn(
                    5,
                    "2025-01-10",
                    vec![
                        ("income:salary", vec![usd(-400_000)]),
                        ("assets:bank:checking", vec![usd(400_000)]),
                    ],
                ),
                1,
                usd(10_399_900),
            ),
            // REAL: ordinary spending, no assertion.
            txn(
                6,
                "2025-01-11",
                vec![
                    ("expenses:food", vec![usd(120_000)]),
                    ("assets:bank:checking", vec![usd(-120_000)]),
                ],
            ),
        ])
    }

    #[test]
    fn top_txns_skip_opening_balances_equity_adjustments_and_conversions() {
        let report = run(&bookkeeping_journal());
        // Only the paycheck ($4,000) and the groceries ($1,200) are economic
        // events; every larger row in the journal is an artifact of double entry.
        assert_eq!(ranked(&report), [5, 6]);
        assert_eq!(report.top_txns[0].amount, Dec::new(400_000, 2));
        assert_eq!(report.top_txns[1].amount, Dec::new(120_000, 2));
    }

    /// A reconcile marker — an `equity:adjustment` posting absorbing the
    /// difference — is an artifact even though it moves a real amount, because
    /// the equity leg says the money did not come from anywhere.
    #[test]
    fn top_txns_skip_an_equity_settled_reconcile() {
        let report = run(&journal(vec![with_assertion(
            txn(
                1,
                "2025-01-08",
                vec![
                    ("assets:bank:checking", vec![usd(1_234)]),
                    ("equity:adjustment", vec![usd(-1_234)]),
                ],
            ),
            0,
            usd(501_234),
        )]));
        assert!(report.top_txns.is_empty());
    }

    /// A transaction written purely to pin a balance never ranks, in either of
    /// the two spellings the parser accepts. Both reduce to zero base magnitude
    /// (`= $5000` alone yields an EMPTY `amounts` vector; `$0 = $5000` an
    /// explicit zero), which is why [`is_bookkeeping_only`] needs no arm for it.
    /// This test owns that contract whichever guard enforces it.
    #[test]
    fn top_txns_skip_a_balance_check_transaction() {
        // `assets:bank:checking $0 = $5000` — the explicit-zero spelling.
        let explicit = run(&journal(vec![with_assertion(
            txn(
                1,
                "2025-01-08",
                vec![("assets:bank:checking", vec![usd(0)])],
            ),
            0,
            usd(500_000),
        )]));
        assert!(explicit.top_txns.is_empty());

        // `assets:bank:checking = $5000` — the amount-less spelling.
        let amountless = run(&journal(vec![with_assertion(
            txn(1, "2025-01-08", vec![("assets:bank:checking", Vec::new())]),
            0,
            usd(500_000),
        )]));
        assert!(amountless.top_txns.is_empty());
    }

    /// The predicate's boundary, stated as a test: an equity leg alone is not
    /// disqualifying. A transaction that genuinely spends is an economic event
    /// whatever else it touches, so it keeps its place.
    #[test]
    fn top_txns_keep_an_equity_transaction_that_also_spends() {
        let report = run(&journal(vec![
            // Equity-settled AND expensed: a closing entry that books a real fee.
            txn(
                1,
                "2025-01-08",
                vec![
                    ("assets:bank:checking", vec![usd(-500_000)]),
                    ("expenses:fees", vec![usd(2_500)]),
                    ("equity:draws", vec![usd(497_500)]),
                ],
            ),
        ]));
        assert_eq!(ranked(&report), [1]);
    }

    /// A plain transfer between the user's own accounts has no income or
    /// expense impact, so it now drops out of Box 10 (it used
    /// to rank by money moved).
    #[test]
    fn top_txns_drop_a_plain_transfer_between_asset_accounts() {
        let report = run(&journal(vec![txn(
            1,
            "2025-01-08",
            vec![
                ("assets:bank:savings", vec![usd(300_000)]),
                ("assets:bank:checking", vec![usd(-300_000)]),
            ],
        )]));
        assert!(ranked(&report).is_empty());
    }

    /// A month's posted recognition entries are one line —
    /// "Recognition, Jan 2025" — scoring their sum, at the latest entry; a
    /// restatement adjustment stays a line of its own; and no total moves.
    #[test]
    fn top_txns_collapse_a_month_of_recognition_entries() {
        let text = "\
account liabilities:deferred-revenue  ; type: L, kpi: deferred-revenue
account revenue:subscriptions  ; type: R
account expenses:rent  ; type: X
account assets:bank  ; type: C

2025-01-08 A Recognized  ; recognition: aaa111, recognized: 2025-01-08
    liabilities:deferred-revenue  $100.00
    revenue:subscriptions  $-100.00

2025-01-09 Rent
    expenses:rent  $250.00
    assets:bank

2025-01-09 B Recognized  ; recognition: bbb222, recognized: 2025-01-09
    liabilities:deferred-revenue  $100.00
    revenue:subscriptions  $-100.00

2025-01-10 C Recognized  ; recognition: ccc333, recognized: 2025-01-10
    liabilities:deferred-revenue  $100.00
    revenue:subscriptions  $-100.00

2025-01-10 A restated  ; recognition: aaa111, restated: 2025-01-10
    liabilities:deferred-revenue  $50.00
    revenue:subscriptions  $-50.00
";
        let grouped = run(&crate::parse_journal(text, "q7.journal").expect("parses"));
        let rows: Vec<(u32, &str, Dec, Option<usize>)> = grouped
            .top_txns
            .iter()
            .map(|row| {
                (
                    row.index,
                    row.description.as_str(),
                    row.amount,
                    row.recognition.as_ref().map(|r| r.count),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (4, "Recognition, Jan 2025", Dec::new(30000, 2), Some(3)),
                (2, "Rent", Dec::new(25000, 2), None),
                (5, "A restated", Dec::new(5000, 2), None),
            ]
        );
        assert_eq!(
            grouped.top_txns[0]
                .recognition
                .as_ref()
                .map(|r| r.month.as_str()),
            Some("2025-01")
        );
        // The same journal without the recognition tags: every total is the
        // same, only the box's lines differ.
        let plain = run(
            &crate::parse_journal(&text.replace("recognized:", "was:"), "q7.journal")
                .expect("parses"),
        );
        assert_eq!(grouped.revenue, plain.revenue);
        assert_eq!(grouped.expenses, plain.expenses);
        assert_eq!(plain.top_txns.len(), 5);
    }

    // ---- diagnostics: how movers behave with and without price history ----

    /// One 10-share buy at $100/sh on 2025-03-01 (before the split), priced by
    /// `prices`. Span 2025-01-01…2026-12-31 splits at 2025-12-31.
    fn stock_journal(prices: Vec<PriceDirective>) -> Journal {
        journal_with_prices(
            vec![txn(
                1,
                "2025-03-01",
                vec![
                    (
                        "assets:broker:stk",
                        vec![with_unit_cost(
                            amount("STK", 10, 0),
                            amount("$", 10_000, 2), // @ $100.00
                        )],
                    ),
                    ("assets:bank:checking", vec![usd(-100_000)]),
                ],
            )],
            prices,
        )
    }

    fn stock_insights(prices: Vec<PriceDirective>) -> InsightsReport {
        insights(
            &stock_journal(prices),
            &InsightsOpts {
                start: "2025-01-01",
                end: "2026-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds")
    }

    #[test]
    fn movers_report_a_true_period_move_when_priced_at_the_window_start() {
        // P at the split ($120) and later ($150): the period move is measured from
        // the market value at the split, NOT from the purchase cost.
        let report = stock_insights(vec![
            price("2025-12-31", "STK", amount("$", 12_000, 2)),
            price("2026-06-30", "STK", amount("$", 15_000, 2)),
        ]);
        assert_eq!(report.movers.len(), 1);
        let stk = &report.movers[0];
        // 10 × $150 − 10 × $120 = $300 (+25%), distinct from the all-time
        // $1,500 − $1,000 = $500 (+50%).
        assert_eq!(stk.gain, Some(Dec::new(300, 0)));
        assert!((stk.gain_pct.unwrap() - 25.0).abs() < 1e-9);
        assert!(
            !stk.start_estimated,
            "a real price directive at the window start is not an estimate"
        );
    }

    #[test]
    fn movers_degenerate_to_all_time_gain_without_a_price_before_the_window() {
        // The ONLY price is dated after the split, so valuing the position at the
        // split falls back to the purchase cost annotation ($100). The "period"
        // move then equals the all-time gain — the reported behavior.
        let report = stock_insights(vec![price("2026-06-30", "STK", amount("$", 15_000, 2))]);
        assert_eq!(report.movers.len(), 1);
        let stk = &report.movers[0];
        // 10 × $150 − 10 × $100 (cost fallback) = $500 (+50%) = the all-time gain.
        assert_eq!(stk.gain, Some(Dec::new(500, 0)));
        assert!((stk.gain_pct.unwrap() - 50.0).abs() < 1e-9);
        // ...and the row says so, so the UI can flag it rather than pass a
        // lifetime gain off as a period return.
        assert!(stk.start_estimated);
    }

    /// Five brand-new leaves plus one genuine change: the `New` rows currently
    /// sort first (infinite key) and crowd the real comparison out of the top 5.
    fn crowded_journal() -> Journal {
        let mut txns = vec![
            // A real comparison present in BOTH halves: $100 → $300.
            txn(
                1,
                "2025-03-01",
                vec![
                    ("expenses:food:groceries", vec![usd(10_000)]),
                    ("assets:bank:checking", vec![usd(-10_000)]),
                ],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    ("expenses:food:groceries", vec![usd(30_000)]),
                    ("assets:bank:checking", vec![usd(-30_000)]),
                ],
            ),
        ];
        // Five categories that exist ONLY in the current half.
        for (i, name) in ["alpha", "bravo", "charlie", "delta", "echo"]
            .iter()
            .enumerate()
        {
            txns.push(txn(
                (i as u32) + 3,
                "2026-04-01",
                vec![
                    (
                        Box::leak(format!("expenses:new:{name}").into_boxed_str()) as &str,
                        vec![usd(5_000)],
                    ),
                    ("assets:bank:checking", vec![usd(-5_000)]),
                ],
            ));
        }
        journal(txns)
    }

    #[test]
    fn expense_changes_surface_real_comparisons_not_only_new_categories() {
        let report = insights(
            &crowded_journal(),
            &InsightsOpts {
                start: "2025-01-01",
                end: "2026-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds");

        let accounts: Vec<&str> = report
            .expense_changes
            .iter()
            .map(|row| row.account.as_str())
            .collect();
        // Only the genuine comparison survives; the five previous-period-less
        // categories are not changes and never enter the ranking.
        assert_eq!(accounts, ["expenses:food:groceries"]);
        assert_eq!(report.expense_changes[0].pct, Some(200.0));
    }

    #[test]
    fn journal_start_exposes_partial_previous_period_coverage() {
        // The sample journal's earliest transaction is 2025-01-02, i.e. INSIDE the
        // previous half — so the UI can tell that half is only partly covered and
        // the deltas overstate growth.
        let report = run(&sample());
        assert_eq!(report.journal_start.as_deref(), Some("2025-01-02"));
        assert!(report.journal_start.as_deref() > Some(report.period.prev_start.as_str()));

        // An empty journal has no start date at all.
        let empty = run(&journal(Vec::new()));
        assert_eq!(empty.journal_start, None);
    }

    #[test]
    fn changes_rank_by_money_moved_not_percent() {
        // A small category doubling (+$20) must NOT outrank a large one that moved
        // ten times more money (+$200), even though its percent change is bigger.
        let j = journal(vec![
            txn(
                1,
                "2025-03-01",
                vec![
                    ("expenses:small", vec![usd(2_000)]),
                    ("expenses:big", vec![usd(100_000)]),
                    ("assets:bank:checking", vec![usd(-102_000)]),
                ],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    ("expenses:small", vec![usd(4_000)]), // +$20  (+100%)
                    ("expenses:big", vec![usd(120_000)]), // +$200 (+20%)
                    ("assets:bank:checking", vec![usd(-124_000)]),
                ],
            ),
        ]);
        let report = insights(
            &j,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2026-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds");
        let accounts: Vec<&str> = report
            .expense_changes
            .iter()
            .map(|row| row.account.as_str())
            .collect();
        assert_eq!(accounts, ["expenses:big", "expenses:small"]);
    }

    #[test]
    fn change_min_filters_out_noise() {
        // A $1,000 threshold is above every expense leaf here (food $500, taxes
        // $300), so the biggest-changes list comes back empty.
        let report = insights(
            &sample(),
            &InsightsOpts {
                start: "2025-01-01",
                end: "2025-01-11",
                cost_exclude: &[],
                change_min: Dec::new(100_000, 2), // $1,000 — above every leaf here
            },
        )
        .expect("insights succeeds");
        assert!(report.expense_changes.is_empty());
    }

    // ---- the unpriced-commodity warning reaches the dashboard ----

    /// 10 shares of an unpriced security bought for $1,000, plus $500 left in
    /// checking. There is no `P` directive for `NOPRICE` and no cost annotation
    /// to infer one from, so it cannot be valued in `$` at any date.
    fn unpriced_journal() -> Journal {
        journal(vec![
            txn(
                1,
                "2025-01-05",
                vec![
                    ("assets:bank:checking", vec![usd(150_000)]),
                    ("income:salary", vec![usd(-150_000)]),
                ],
            ),
            txn(
                2,
                "2025-01-08",
                vec![
                    ("assets:broker:noprice", vec![amount("NOPRICE", 10, 0)]),
                    ("assets:bank:checking", vec![usd(-100_000)]),
                ],
            ),
        ])
    }

    #[test]
    fn unpriced_commodities_stay_in_net_worth_and_are_named() {
        let report = run(&unpriced_journal());

        // Net worth is valued in dollars; the shares cannot be, so they stay
        // on the figure as themselves, an extra line beside the $500 still in
        // checking, rather than being dropped from it...
        assert_eq!(
            report.net_worth.current,
            usd_ma(50_000)
                .ma_add(&MixedAmount::single(
                    Commodity("NOPRICE".into()),
                    Dec::new(10, 0)
                ))
                .unwrap()
        );

        // ...and the report names the commodity it could not value.
        assert_eq!(
            report.meta,
            ReportMeta {
                unpriced: vec![Commodity("NOPRICE".to_string())],
                from_costs: Vec::new(),
            }
        );
    }

    #[test]
    fn a_fully_priced_journal_reports_no_caveat() {
        // A journal the engine can value completely names nothing.
        let report = run(&sample());
        assert_eq!(report.meta, ReportMeta::default());
        assert!(report.not_shown.is_empty());
    }

    #[test]
    fn changes_are_ranked_on_exact_magnitudes_not_float_images() {
        // Two deltas that differ by one cent in the 30th significant digit:
        // `f64` cannot tell them apart (53 bits ≈ 16 digits), so ranking by
        // `floating_point().abs()` compared them EQUAL, fell through to the
        // account-name tiebreak, and ordered them alphabetically. Exact `Dec`
        // ranks them by the money they actually moved, so `zzz` — the larger
        // move — leads despite sorting last by name.
        //
        // At TOP_N this is not a cosmetic reordering: the row pushed past the
        // cut is dropped from the dashboard entirely.
        let big = 1_000_000_000_000_000_000_000_000_000_000i128; // 10^30 cents
        let j = journal(vec![
            txn(
                1,
                "2025-03-01",
                vec![
                    ("expenses:aaa", vec![usd(100)]),
                    ("expenses:zzz", vec![usd(100)]),
                    ("assets:bank:checking", vec![usd(-200)]),
                ],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    ("expenses:aaa", vec![usd(big)]),
                    ("expenses:zzz", vec![usd(big + 1)]), // one cent more
                    ("assets:bank:checking", vec![usd(-(big * 2 + 1))]),
                ],
            ),
        ]);
        let report = insights(
            &j,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2026-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds");

        // The two deltas really are indistinguishable as f64...
        let deltas: Vec<f64> = report
            .expense_changes
            .iter()
            .map(|row| row.delta.floating_point().abs())
            .collect();
        assert_eq!(deltas[0], deltas[1], "f64 cannot separate these");
        // ...and really do differ by exactly one cent.
        let accounts: Vec<&str> = report
            .expense_changes
            .iter()
            .map(|row| row.account.as_str())
            .collect();
        assert_eq!(accounts, ["expenses:zzz", "expenses:aaa"]);
    }

    #[test]
    fn pct_is_none_when_previous_is_zero() {
        // Revenue only in the current half → previous base is zero → no percent.
        let j = journal(vec![txn(
            1,
            "2025-01-09",
            vec![
                ("income:salary", vec![usd(-100_000)]),
                ("assets:bank:checking", vec![usd(100_000)]),
            ],
        )]);
        let report = run(&j);
        assert_eq!(report.revenue.current, usd_ma(100_000));
        assert!(report.revenue.previous.is_zero());
        assert_eq!(report.revenue.pct, None);
    }

    // ---- Box 11: Top Payees ----

    /// Declarations shared by the Top Payees journals below.
    const PAYEE_DECLS: &str = "\
account assets:checking         ; type: C
account liabilities:card        ; type: L
account liabilities:mortgage    ; type: L
account income:salary           ; type: R
account income:rewards          ; type: R
account expenses                ; type: X
account equity:closing          ; type: E
";

    /// Top Payees over 2025, split at 2025-06-30 (previous = Jan–Jun,
    /// current = Jul–Dec), excluding `exclude`'s account subtrees.
    fn payees_excluding(body: &str, exclude: &[&str]) -> Vec<PayeeRow> {
        let text = format!("{PAYEE_DECLS}\n{body}");
        let journal = crate::parse_journal(&text, "payees.journal").expect("parses");
        let cost_exclude: Vec<String> =
            exclude.iter().map(|prefix| (*prefix).to_string()).collect();
        insights(
            &journal,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2025-12-31",
                cost_exclude: &cost_exclude,
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds")
        .top_payees
    }

    /// [`payees_excluding`] with the server's default exclusion list.
    fn payees(body: &str) -> Vec<PayeeRow> {
        payees_excluding(body, &["expenses:tax", "expenses:taxes"])
    }

    fn names(rows: &[PayeeRow]) -> Vec<&str> {
        rows.iter().map(|row| row.payee.as_str()).collect()
    }

    fn dollars(cents: i128) -> Dec {
        Dec::new(cents, 2)
    }

    /// The largest transactions are read by posting date, as every total is: a
    /// charge whose postings are dated in the next period ranks there, not in
    /// the period its transaction is dated in, and only for what falls there.
    #[test]
    fn top_txns_count_postings_on_their_own_dates() {
        let text = format!(
            "{PAYEE_DECLS}
2025-06-30 Card run | posts in July
    expenses:shopping       $30.00  ; date:2025-07-02
    assets:checking        $-30.00  ; date:2025-07-02

2025-12-31 Split | half posts next year
    expenses:shopping       $10.00
    expenses:shopping       $25.00  ; date:2026-01-02
    assets:checking

2025-12-30 Late | posts next year
    expenses:shopping       $99.00  ; date:2026-01-02
    assets:checking        $-99.00  ; date:2026-01-02
"
        );
        let journal = crate::parse_journal(&text, "dates.journal").expect("parses");
        let report = insights(
            &journal,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2025-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds");
        let ranked: Vec<(&str, Dec)> = report
            .top_txns
            .iter()
            .map(|row| (row.description.as_str(), row.amount))
            .collect();
        assert_eq!(
            ranked,
            [
                ("Card run | posts in July", dollars(3_000)),
                ("Split | half posts next year", dollars(1_000)),
            ]
        );
    }

    #[test]
    fn top_payees_never_list_a_card_payment() {
        let rows = payees(
            "
2025-07-10 Costco | groceries
    expenses:groceries     $300.00
    liabilities:card

2025-07-20 Chase | card payment
    liabilities:card       $300.00
    assets:checking
",
        );
        assert_eq!(names(&rows), ["Costco"]);
        assert_eq!(rows[0].current, dollars(30_000));
    }

    #[test]
    fn top_payees_count_mortgage_interest_but_not_principal() {
        let rows = payees(
            "
2025-08-01 Wells Fargo | mortgage payment
    expenses:interest:mortgage   $880.00
    liabilities:mortgage         $620.00
    assets:checking
",
        );
        assert_eq!(names(&rows), ["Wells Fargo"]);
        assert_eq!(rows[0].current, dollars(88_000));
    }

    #[test]
    fn top_payees_net_a_refund_against_its_payee() {
        let rows = payees(
            "
2025-03-01 Costco | groceries
    expenses:groceries     $500.00
    liabilities:card

2025-07-10 Costco | groceries and household
    expenses:groceries     $500.00
    expenses:shopping      $300.00
    liabilities:card

2025-08-10 Costco | return
    expenses:shopping     $-100.00
    liabilities:card

2025-09-01 Returns Only | refund
    expenses:shopping      $-40.00
    liabilities:card
",
        );
        // $800 − $100; a payee whose period nets to a refund is not "spending".
        assert_eq!(names(&rows), ["Costco"]);
        let costco = &rows[0];
        assert_eq!(costco.current, dollars(70_000));
        assert_eq!(costco.previous, Some(dollars(50_000)));
        assert_eq!(costco.delta, Some(dollars(20_000)));
        assert_eq!(costco.pct, Some(40.0));
    }

    #[test]
    fn top_payees_honour_the_exclusion_list() {
        let body = "
2025-07-05 IRS | estimated tax
    expenses:taxes:federal  $2,500.00
    assets:checking

2025-07-06 City Hall | parking
    expenses:taxes:local       $10.00
    expenses:parking           $15.00
    assets:checking
";
        // Default list: taxes are left out, so City Hall keeps only parking.
        let rows = payees(body);
        assert_eq!(names(&rows), ["City Hall"]);
        assert_eq!(rows[0].current, dollars(1_500));
        // `exclude=` (nothing excluded): IRS tops the list.
        let all = payees_excluding(body, &[]);
        assert_eq!(names(&all), ["IRS", "City Hall"]);
        assert_eq!(all[1].current, dollars(2_500));
    }

    #[test]
    fn top_payees_skip_a_paycheck_but_keep_a_cashback_purchase() {
        let rows = payees(
            "
2025-07-01 Acme Corp | salary
    income:salary          $-5,000.00
    expenses:insurance:health  $200.00
    assets:checking

2025-07-12 Whole Foods | groceries
    expenses:groceries       $400.00
    income:rewards            $-8.00
    liabilities:card
",
        );
        assert_eq!(names(&rows), ["Whole Foods"]);
        assert_eq!(rows[0].current, dollars(40_000));
    }

    #[test]
    fn top_payees_skip_a_closing_entry() {
        let rows = payees(
            "
2025-07-12 Whole Foods | groceries
    expenses:groceries       $400.00
    liabilities:card

2025-12-31 Year end | closing
    expenses:groceries      $-400.00
    equity:closing
",
        );
        assert_eq!(names(&rows), ["Whole Foods"]);
        assert_eq!(rows[0].current, dollars(40_000));
    }

    #[test]
    fn top_payees_classify_by_declared_type_not_name() {
        let rows = payees(
            "
account household:supplies        ; type: X
account expenses:prepaid          ; type: A

2025-07-03 Hardware Store | cleaning supplies
    household:supplies        $75.00
    liabilities:card

2025-07-04 Insurer | annual premium, prepaid
    expenses:prepaid         $1,200.00
    assets:checking
",
        );
        assert_eq!(names(&rows), ["Hardware Store"]);
    }

    #[test]
    fn a_new_payee_has_no_previous_amount() {
        let rows = payees(
            "
2025-03-01 Even Steven | purchase
    expenses:shopping         $50.00
    liabilities:card

2025-03-02 Even Steven | return
    expenses:shopping        $-50.00
    liabilities:card

2025-07-01 Even Steven | purchase
    expenses:shopping         $20.00
    liabilities:card

2025-07-02 Cafe Roma | lunch
    expenses:dining           $60.00
    liabilities:card
",
        );
        assert_eq!(names(&rows), ["Cafe Roma", "Even Steven"]);
        // Never seen before: no previous figure, no fake +100%.
        let cafe = &rows[0];
        assert_eq!(cafe.previous, None);
        assert_eq!(cafe.delta, None);
        assert_eq!(cafe.pct, None);
        // Seen, but netted to zero: a real $0 with an undefined percent.
        let even = &rows[1];
        assert_eq!(even.previous, Some(Dec::zero()));
        assert_eq!(even.delta, Some(dollars(2_000)));
        assert_eq!(even.pct, None);
    }

    #[test]
    fn top_payees_rank_by_current_spend_then_name_and_keep_ten() {
        // Twelve payees: two ties, and the two smallest fall off the end.
        let body: String = [
            ("Zeta", 900),
            ("Alpha", 900),
            ("Mike", 800),
            ("Bravo", 700),
            ("Lima", 700),
            ("Kilo", 600),
            ("Echo", 500),
            ("Golf", 400),
            ("Hotel", 300),
            ("India", 200),
            ("Juliet", 100),
            ("Oscar", 50),
        ]
        .iter()
        .map(|(payee, amount)| {
            format!(
                "2025-08-01 {payee}\n    expenses:shopping  ${amount}.00\n    liabilities:card\n\n"
            )
        })
        .collect();
        let rows = payees(&body);
        assert_eq!(
            names(&rows),
            [
                "Alpha", "Zeta", "Mike", "Bravo", "Lima", "Kilo", "Echo", "Golf", "Hotel", "India"
            ]
        );
        // The previous half has no spending at all: every payee is new.
        assert!(rows.iter().all(|row| row.previous.is_none()));
    }

    /// A bakery charge in three commodities: EUR is priced, WIDGET never is.
    const BAKERY: &str = "
P 2025-01-01 EUR $1.00
P 2025-08-01 EUR $1.10

2025-08-15 Bäckerei | bread
    expenses:food            20 EUR
    expenses:food             $5.00
    expenses:food            3 WIDGET
    liabilities:card
";

    /// [`BAKERY`]'s dashboard over 2025 under `conversion`.
    fn bakery(conversion: &Conversion) -> InsightsReport {
        let text = format!("{PAYEE_DECLS}\n{BAKERY}");
        let journal = crate::parse_journal(&text, "payees.journal").expect("parses");
        let prices =
            ReportPrices::new(&journal.transactions, &journal.prices, &[]).expect("prices");
        insights_converted(
            &journal,
            &journal.transactions,
            &prices,
            conversion,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2025-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds")
        .report
    }

    #[test]
    fn as_recorded_a_payee_counts_its_drawn_commodity_and_names_the_rest() {
        let report = bakery(&Conversion::default());
        assert_eq!(report.base, "$");
        assert_eq!(names(&report.top_payees), ["Bäckerei"]);
        // Only the $5.00; the euros are named, not dropped...
        assert_eq!(report.top_payees[0].current, dollars(500));
        assert_eq!(report.not_shown, [Commodity("EUR".into())]);
        // ...and so are the widgets, once: net worth (always valued) cannot
        // value the card's widget balance, and that names them already.
        assert_eq!(report.meta.unpriced, [Commodity("WIDGET".into())]);
    }

    #[test]
    fn shown_in_dollars_a_payee_values_other_commodities_at_the_posting_date() {
        let report = bakery(&Conversion {
            show_in: ShowIn::In(Commodity("$".into())),
            ..Conversion::default()
        });
        // 20 EUR × $1.10 (the price on 2025-08-15) + $5.00.
        assert_eq!(report.top_payees[0].current, dollars(2_700));
        // WIDGET has no price: named as unconverted, and only there.
        assert_eq!(report.meta.unpriced, [Commodity("WIDGET".into())]);
        assert!(report.not_shown.is_empty());
    }

    #[test]
    fn top_payees_group_by_the_description_before_the_bar() {
        let rows = payees(
            "
2025-07-01 Costco | groceries
    expenses:groceries     $100.00
    liabilities:card

2025-07-02 Costco|gas
    expenses:fuel           $40.00
    liabilities:card

2025-07-03 | no payee
    expenses:fuel           $40.00
    liabilities:card
",
        );
        assert_eq!(names(&rows), ["Costco"]);
        assert_eq!(rows[0].current, dollars(14_000));
    }

    #[test]
    fn top_payees_count_a_bank_purchase_and_a_card_purchase() {
        let rows = payees(
            "
2025-07-01 Farm Stand | eggs
    expenses:groceries      $12.00
    assets:checking

2025-07-02 Bookshop | novel
    expenses:books          $20.00
    liabilities:card
",
        );
        assert_eq!(names(&rows), ["Bookshop", "Farm Stand"]);
    }

    #[test]
    fn a_mortgage_payment_with_escrow_counts_only_its_interest() {
        let rows = payees(
            "
account assets:escrow           ; type: A

2025-08-01 Wells Fargo | mortgage payment
    expenses:interest:mortgage   $880.00
    liabilities:mortgage         $620.00
    assets:escrow                $300.00
    assets:checking
",
        );
        assert_eq!(names(&rows), ["Wells Fargo"]);
        assert_eq!(rows[0].current, dollars(88_000));
    }

    #[test]
    fn top_payees_skip_entries_where_no_cash_or_card_moved() {
        let rows = payees(
            "
account assets:car:accumulated depreciation  ; type: A
account assets:prepaid                       ; type: A

2025-07-01 Garage | oil change
    expenses:car              $90.00
    liabilities:card

2025-12-31 vehicle depreciation FY2025
    expenses:depreciation   $3,500.00
    assets:car:accumulated depreciation

2025-08-01 Geico | insurance recognized
    expenses:insurance       $100.00
    assets:prepaid
",
        );
        // Depreciation's asset leg and a prepaid drawdown move no money.
        assert_eq!(names(&rows), ["Garage"]);
    }

    /// Undeclared books fall back to hledger's name heuristic, as the Cash
    /// Balance box does: `assets:bank:…` is cash, `assets:house` is not.
    #[test]
    fn undeclared_books_find_cash_by_name() {
        let text = "
2025-07-01 Farm Stand | eggs
    expenses:groceries      $12.00
    assets:bank:checking

2025-07-02 Roofer | depreciation of the roof
    expenses:depreciation  $400.00
    assets:house
";
        let journal = crate::parse_journal(text, "undeclared.journal").expect("parses");
        let rows = insights(
            &journal,
            &InsightsOpts {
                start: "2025-01-01",
                end: "2025-12-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds")
        .top_payees;
        assert_eq!(names(&rows), ["Farm Stand"]);
    }

    /// A declared `assets ; type: A` parent makes an undeclared bank child a
    /// plain asset (the ancestor's type wins over the name, as in hledger), so
    /// its purchases need the bank declared `type: C`. Pinned so the docs'
    /// advice stays true.
    #[test]
    fn a_declared_asset_parent_hides_an_undeclared_bank() {
        let body = "
2025-07-01 Farm Stand | eggs
    expenses:groceries      $12.00
    assets:bank
";
        let plain = format!("account assets  ; type: A\n{body}");
        assert!(payees(&plain).is_empty());
        let declared = format!("account assets  ; type: A\naccount assets:bank  ; type: C\n{body}");
        assert_eq!(names(&payees(&declared)), ["Farm Stand"]);
    }

    #[test]
    fn payees_group_case_insensitively_and_show_the_most_used_spelling() {
        let rows = payees(
            "
2025-03-01 COSTCO WHOLESALE | old statements were upper case
    expenses:groceries     $100.00
    liabilities:card

2025-03-02 COSTCO WHOLESALE
    expenses:groceries     $100.00
    liabilities:card

2025-03-03 COSTCO WHOLESALE
    expenses:groceries     $100.00
    liabilities:card

2025-07-01 Costco  Wholesale | groceries
    expenses:groceries     $100.00
    liabilities:card

2025-07-02 Costco Wholesale
    expenses:groceries     $100.00
    liabilities:card

2025-07-03 costco wholesale
    expenses:groceries      $50.00
    liabilities:card

2025-07-04 trader joe's
    expenses:groceries      $40.00
    liabilities:card

2025-07-05 Trader Joe's
    expenses:groceries      $40.00
    liabilities:card
",
        );
        // One payee per name whatever the case or spacing; the current
        // period's commonest spelling shows (the previous period's upper case
        // doesn't vote), and a tie goes to byte order.
        assert_eq!(names(&rows), ["Costco Wholesale", "Trader Joe's"]);
        assert_eq!(rows[0].current, dollars(25_000));
        assert_eq!(rows[0].previous, Some(dollars(30_000)));
        assert_eq!(rows[1].current, dollars(8_000));
    }
}
