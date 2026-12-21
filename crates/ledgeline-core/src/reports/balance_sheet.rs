//! Balance sheet — port of `web/src/lib/reports/balanceSheet.ts`, plus the
//! grouped/valued three-box report.

use super::ReportError;
use super::account_groups::{
    AccountGroups, BsTerm, GroupSource, RETAINED_EARNINGS_GROUP, VALUATION_ADJUSTMENT_GROUP,
    group_rank, resolve_bs_term,
};
use super::account_types::{AccountType, AccountTypes};
use super::aggregate::{PostingFilter, account_totals, add_posting, at_depth, roll_up, slot_mut};
use super::conversion::{CommodityTally, Conversion, Converted, Converter, ReportPrices, admit};
use super::mixed_amount::MixedAmount;
use super::outline::{OutlineKind, clip, outline};
use super::prices::{PriceDb, ValuationMeta, priced_count, value_at};
use super::sections::build_section;
use super::types::{FromCost, ReportMeta, SectionedReport};
use crate::decimal::Dec;
use crate::model::{Amount, Commodity, Posting, Transaction};
use crate::price_table::PriceSet;
use std::collections::{BTreeMap, BTreeSet};

/// Asset + liability balances as of `as_of` (INCLUSIVE: postings dated ≤
/// `as_of`). Presentation matches `hledger bs`: liabilities are sign-flipped
/// (positive = owed); `grand_total` = assets − liabilities(displayed).
///
/// `declared` carries the journal's `type:` declarations so sections are keyed
/// on effective account type rather than on root names.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn balance_sheet(
    txns: &[Transaction],
    as_of: &str,
    depth: usize,
    declared: &BTreeMap<String, AccountType>,
) -> Result<SectionedReport, ReportError> {
    let direct = account_totals(
        txns,
        &PostingFilter {
            to: Some(as_of),
            ..PostingFilter::default()
        },
    )?;
    let clamped = at_depth(&roll_up(&direct)?, depth);
    let assets = build_section(
        "Assets",
        AccountType::Asset,
        &direct,
        &clamped,
        declared,
        false,
    )?;
    let liabilities = build_section(
        "Liabilities",
        AccountType::Liability,
        &direct,
        &clamped,
        declared,
        true,
    )?;
    let grand_total = assets.total.ma_add(&liabilities.total.ma_neg()?)?;
    Ok(SectionedReport {
        as_of: Some(as_of.to_string()),
        from: None,
        to: None,
        sections: vec![assets, liabilities],
        grand_total,
    })
}

// ===========================================================================
// Grouped, valued balance sheet
// ===========================================================================

/// The basis a grouped balance sheet reports its numbers on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Valuation {
    /// Market value at `as_of` in the base commodity — hledger's `-V`.
    /// Commodities no chain of prices reaches are left as written (and reported
    /// in `meta.unpriced`), never silently dropped.
    #[default]
    Market,
    /// Cost basis — hledger's `-B`.
    Cost,
    /// As written: no valuation at all — hledger's default.
    None,
}

/// Inputs to [`balance_sheet_grouped`].
#[derive(Debug, Clone)]
pub struct BsOpts<'a> {
    /// Point-in-time date (INCLUSIVE).
    pub as_of: &'a str,
    /// Account-depth clamp for the expandable rows inside each group, or `None`
    /// for no clamp at all. Group and section totals are summed over MEMBERS, so
    /// they do not move with it.
    ///
    /// `None` rather than a sentinel depth: `Some(0)` already means hledger's
    /// "totals only" (no rows), so unlimited cannot be spelled `0`, and spelling
    /// it as some large number would make "unclamped" a number that happens to
    /// exceed every chart of accounts rather than a stated fact.
    pub depth: Option<usize>,
    /// The basis every displayed number is on.
    pub value: Valuation,
    /// Override the valuation target; defaults to `prices.base_commodity()`.
    pub value_in: Option<Commodity>,
}

/// Which of the three boxes a section is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BsSectionKind {
    /// Assets (natural sign).
    Assets,
    /// Liabilities (displayed sign-flipped: positive = owed).
    Liabilities,
    /// Equity (displayed sign-flipped: positive = owner's stake).
    Equity,
}

impl BsSectionKind {
    /// The lowercase plural used inside a subtotal label ("Total current
    /// assets"), which is not always the box title lowercased.
    #[must_use]
    fn noun(self) -> &'static str {
        match self {
            Self::Assets => "assets",
            Self::Liabilities => "liabilities",
            Self::Equity => "equity",
        }
    }
}

/// One collapsible group of accounts, plus the two synthetic equity lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsGroup {
    /// Display name — a `bsgroup:` tag verbatim, a built-in, or a humanized
    /// path segment.
    pub name: String,
    /// Which resolution step named it.
    pub source: GroupSource,
    /// Which half of the box it prints under, or `None` when the journal
    /// declares no `bsterm:` at all and the split is therefore switched off.
    ///
    /// A group is keyed by (term, name), so one `bsgroup:` spanning both halves
    /// prints as two lines under two subheadings. That is not a defect: a
    /// receivable due this year and one due in five is genuinely two lines on a
    /// real statement.
    pub term: Option<BsTerm>,
    /// The group's member accounts, each clipped to `depth` (a deeper account
    /// folds into its ancestor, hledger's `--depth`), with its OWN figure on
    /// the display basis, signed as displayed. Empty for the synthetic
    /// (`Computed`) lines, which stand for no accounts, and at `Some(0)`.
    ///
    /// Data, not layout: [`Self::rows`] lays the readable outline over it, and
    /// [`pivot_balance_sheets`] lays one outline over every column's members.
    pub members: BTreeMap<String, MixedAmount>,
    /// Summed over the group's unclipped MEMBERS, so it is depth-independent
    /// (RPT-1/RPT-4).
    pub total: MixedAmount,
}

impl BsGroup {
    /// The group's outline rows: headings only where two or
    /// more members share an ancestor inside this group, labels from the
    /// accounts' own `name:` tags (`names`) else a humanized last segment.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub fn rows(
        &self,
        names: &BTreeMap<String, String>,
    ) -> Result<Vec<BsRow<MixedAmount>>, ReportError> {
        outline_rows(&self.members, names, MixedAmount::is_zero, |figures| {
            Ok(figures
                .into_iter()
                .try_fold(MixedAmount::new(), |acc, ma| acc.ma_add(ma))?)
        })
    }
}

/// One outline row of a group: what the screen and the workbook
/// print, already structured and labelled. `A` is one figure on a single-date
/// sheet, one per column on a pivoted one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsRow<A> {
    /// Heading, account, or a heading account's own postings.
    pub kind: OutlineKind,
    /// What to print.
    pub label: String,
    /// The full account path the row stands for (hover, journal drill-down).
    pub account: String,
    /// Indent below the group line, 0 = directly under it.
    pub level: usize,
    /// The row's members summed. On a HEADING this is its subtree's sum, which
    /// is never printed (the group total covers it); it is carried so
    /// no consumer has to re-add rounded rows to get it.
    pub amount: A,
}

/// The outline over `members` (each account's own figure, of type `A`), each
/// row's amount being `sum` over the figures of the members it shows.
///
/// A member that `is_zero` (on a pivot: zero in EVERY column) is left out
/// before the outline is built, so a closed account with nothing in the shown
/// dates is not listed, and a heading it alone would have earned is not
/// either. Totals are summed over members elsewhere, so dropping zeros can't
/// move them.
fn outline_rows<A>(
    members: &BTreeMap<String, A>,
    names: &BTreeMap<String, String>,
    is_zero: impl Fn(&A) -> bool,
    sum: impl Fn(Vec<&A>) -> Result<A, ReportError>,
) -> Result<Vec<BsRow<A>>, ReportError> {
    let accounts: BTreeSet<String> = members
        .iter()
        .filter(|(_, figure)| !is_zero(figure))
        .map(|(account, _)| account.clone())
        .collect();
    outline(&accounts, None, names)
        .into_iter()
        .map(|node| {
            let amount = sum(node.members.iter().filter_map(|m| members.get(m)).collect())?;
            Ok(BsRow {
                kind: node.kind,
                label: node.label,
                account: node.account,
                level: node.level,
                amount,
            })
        })
        .collect()
}

/// One half of a box: its subheading and its subtotal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsSubsection {
    /// Current or non-current.
    pub term: BsTerm,
    /// Subheading above the half — `"Current"` / `"Non-current"`.
    pub heading: String,
    /// Subtotal label — `"Total current assets"`, and so on. Built here rather
    /// than in each consumer so the screen and the spreadsheet cannot word it
    /// differently.
    pub label: String,
    /// Summed over this half's MEMBERS, like every other total on the sheet.
    pub total: MixedAmount,
}

/// One of the three boxes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsSection {
    /// Which box.
    pub kind: BsSectionKind,
    /// Display title.
    pub title: String,
    /// Groups in presentation order: by term (current first), then
    /// `account_groups::group_rank`, then name.
    pub groups: Vec<BsGroup>,
    /// The box's halves, current first. EMPTY when the split is off, which is
    /// the adaptive guarantee: a journal that declares no `bsterm:` gets exactly
    /// the report it got before this existed. Always empty for Equity.
    ///
    /// When non-empty, every group in this section has `Some` term, and groups
    /// sharing a term are contiguous — so a consumer can walk `groups` once and
    /// look each term up here.
    pub subsections: Vec<BsSubsection>,
    /// Summed over the section's MEMBERS, not over `groups`' rows.
    pub total: MixedAmount,
}

/// A grouped, valued balance sheet where `Assets == Liabilities + Equity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceSheetReport {
    /// The point-in-time date (INCLUSIVE).
    pub as_of: String,
    /// The commodity everything is valued into — `Some` only when
    /// [`Valuation::Market`] found a target, since neither of the other bases
    /// collapses to a single commodity. On a converted sheet
    /// ([`balance_sheet_converted`]), [`Converter::shown_in`].
    pub base: Option<Commodity>,
    /// Always exactly three, in order: Assets, Liabilities, Equity.
    pub sections: Vec<BsSection>,
    /// Assets − Liabilities, both as displayed.
    pub net_worth: MixedAmount,
    /// `A − L − E`, the EXACT residual. Never rounded, never tolerated — this is
    /// the number to show the user when [`Self::balanced`] is false.
    pub check: MixedAmount,
    /// Whether [`Self::check`] is small enough to be arithmetic dust rather than
    /// a real imbalance — see [`is_balanced`] for the rule, and for what the
    /// one-cent floor under it does and does not still catch.
    ///
    /// This, and never `check.is_zero()`, is what a caller should render a
    /// ✓/✗ from.
    pub balanced: bool,
    /// Commodities the market valuation could not reach (sorted, deduped).
    pub meta: ReportMeta,
}

/// The three sections, in presentation order: the type each selects, and
/// whether it is displayed sign-flipped. `Cash` folds into `Asset`, `Conversion`
/// folds into `Equity` (hledger's own subtyping — `bse` files a declared
/// `type: V` account under Equity), and these three types are mutually
/// exclusive, so every balance-sheet account belongs to exactly one of them —
/// which is what lets the check below be a sum.
const SECTIONS: [(BsSectionKind, &str, AccountType, bool); 3] = [
    (BsSectionKind::Assets, "Assets", AccountType::Asset, false),
    (
        BsSectionKind::Liabilities,
        "Liabilities",
        AccountType::Liability,
        true,
    ),
    (BsSectionKind::Equity, "Equity", AccountType::Equity, true),
];

/// A grouped balance sheet in which `Assets == Liabilities + Equity` holds
/// EXACTLY, so the `check` line is a real journal-integrity signal.
///
/// # Why the identity holds, and what breaks it
///
/// Transactions balance **at cost**, not as written: `10 AAPL @ $220.00`
/// against `$-2,200.00` sums to zero only once the cost annotation is applied.
/// So the textbook identity is an at-cost statement, and hledger agrees —
/// on `fixtures/sample.journal` at 2026-07-08, `bse -B` and `is -B` both report
/// a Net of `$42,998.91, -933,25 EUR`, i.e.
/// `Assets − Liabilities − Equity − RetainedEarnings ≡ 0`. Without `-B` they
/// differ, by exactly the cost residue of every priced posting.
///
/// This report therefore keeps COST as its backbone and books the difference:
///
/// - **Retained earnings** = `−(revenues + expenses)` at cost through `as_of` —
///   the same quantity, with the same sign handling, that
///   [`super::income_statement`] calls net income.
/// - **Valuation adjustment** = the balance sheet on the DISPLAY basis minus the
///   same accounts at cost. At [`Valuation::Cost`] that is exactly zero and the
///   line disappears; at [`Valuation::Market`] it is the unbooked revaluation;
///   at [`Valuation::None`] it is the cost residue. In every case it is precisely
///   what valuing the sheet moved, so `A = L + E` survives the valuation toggle.
///   See [`VALUATION_ADJUSTMENT_GROUP`] for why that, and not "unrealized
///   gains", is what the line may be called.
///
/// What is left over is `check = A − L − E`, which reduces algebraically to
/// **the sum of every classifiable account at cost** — nothing about
/// presentation survives into it. Every display-basis term appears once with
/// each sign (the three sections partition the very map the valuation
/// adjustment sums) and cancels EXACTLY, whatever the valuation did: `Dec`
/// addition is exact, `value_at` multiplies by one rate per commodity pair, and
/// multiplication distributes over that addition, so valuing per account and
/// summing equals valuing the sum. A rounded or reciprocal cross-rate is
/// therefore not a source of residue here — see
/// `tests::a_rounded_cross_rate_leaves_no_residue`.
///
/// The residual catches two real failures:
///
/// 1. a transaction that does not balance at cost, and
/// 2. an account whose effective type cannot be resolved — which appears in no
///    section at all, the "report reads zero" failure mode (RPT-1).
///
/// It is *not* reliably empty, though, and [`BalanceSheetReport::balanced`] —
/// not `check.is_zero()` — is the verdict. See [`is_balanced`].
///
/// # Valuation
///
/// `explicit_prices` are the only prices read here, as given: nothing is
/// inferred from a cost annotation, so a commodity they do not price stays as
/// its own quantity and is named in `meta.unpriced`. A projection passes its
/// own price stack this way. The balance sheet a reader asks for is
/// [`balance_sheet_converted`], whose [`ReportPrices`] add the prices the
/// journal's costs imply (hledger's `--infer-market-prices`) and which filters
/// and converts as hledger's `cur:`, `-B` and `-V`/`-X` do.
///
/// # Ordering
///
/// Membership is decided on the DIRECT totals and rolled up per group
/// afterwards (RPT-2), and every total is summed over members rather than over
/// displayed rows (RPT-1/RPT-4), so `depth` moves the rows and nothing else.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn balance_sheet_grouped(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &BsOpts,
    declared: &BTreeMap<String, AccountType>,
    groups: &BTreeMap<String, String>,
    terms: &BTreeMap<String, BsTerm>,
) -> Result<BalanceSheetReport, ReportError> {
    let totals = |at_cost| {
        account_totals(
            txns,
            &PostingFilter {
                to: Some(opts.as_of),
                at_cost,
                ..PostingFilter::default()
            },
        )
    };
    let prices = PriceDb::from_source(explicit_prices);
    SheetBuilder::new(&prices, opts, declared, groups, terms).report(
        opts.as_of,
        &totals(false)?,
        &totals(true)?,
        || WrittenPrecision::scan(txns, opts.as_of),
    )
}

/// [`balance_sheet_grouped`] at every date in `ends`: one report per entry, in
/// the order given, each EXACTLY the report `balance_sheet_grouped` returns with
/// `as_of` set to that date — same sections, `bsgroup:` groups, `bsterm:`
/// halves, retained earnings, valuation adjustment, `check` and `balanced`
/// verdict. `opts.as_of` is ignored; every other option applies to every
/// column.
///
/// Each column is valued at ITS OWN end, so a market-valued column uses the
/// prices in effect on that date; a date past the last `P` directive carries
/// the latest one flat, exactly as the single-date report does. A date past
/// the last transaction is simply the sheet with nothing new posted — and a
/// projection's synthetic future transactions are ordinary entries in `txns`,
/// its future prices ordinary entries in `explicit_prices`.
///
/// For interval columns, pass the bucket ends: each
/// [`super::periods::range_buckets`] span's `to`.
///
/// # Cost
///
/// ONE pass over the postings, not one per column: each posting is placed by
/// binary search in the first column whose end it falls on or before, and the
/// columns are then walked oldest → newest carrying cumulative totals forward.
/// Per column only the per-ACCOUNT work remains (grouping, valuation, rows),
/// which does not grow with the number of transactions. Calling
/// `balance_sheet_grouped` once per column costs `O(columns × postings)`; this
/// costs `O(postings × log columns + columns × accounts)`.
///
/// # Shape
///
/// The columns are independent reports, not a pivoted table: a group with a
/// balance at one date and none at another appears only where it has one, so a
/// consumer laying them side by side joins on (section kind, term, group name)
/// and on account.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn balance_sheet_columns(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &BsOpts,
    ends: &[String],
    declared: &BTreeMap<String, AccountType>,
    groups: &BTreeMap<String, String>,
    terms: &BTreeMap<String, BsTerm>,
) -> Result<Vec<BalanceSheetReport>, ReportError> {
    balance_sheet_columns_seeded(
        &[],
        &RunningTotals::default(),
        txns,
        &PriceDb::from_source(explicit_prices),
        opts,
        ends,
        declared,
        groups,
        terms,
    )
}

/// [`balance_sheet_columns`] continued from a seed: the sheet state
/// at some column ends already known (`seeded`, ascending), the cumulative
/// totals of every posting before `tail`'s (`running`), and only the remaining
/// postings (`tail`) to place.
///
/// With an empty seed this IS [`balance_sheet_columns`]. With a seed it gives
/// the same reports as the full scan over `seed postings ++ tail` provided every
/// `tail` posting, and every end not in `seeded`, is later than every seeded
/// end — which is how a projection's real side is split at its cutoff.
///
/// # Errors
/// [`ReportError::InvalidBucketKey`] when an end that the seed should hold is
/// missing from it (a seed built for different columns); [`ReportError`] on
/// decimal overflow.
#[allow(clippy::too_many_arguments)]
pub(crate) fn balance_sheet_columns_seeded(
    seeded: &[(String, SheetState)],
    running: &RunningTotals,
    tail: &[Transaction],
    prices: &PriceDb,
    opts: &BsOpts,
    ends: &[String],
    declared: &BTreeMap<String, AccountType>,
    groups: &BTreeMap<String, String>,
    terms: &BTreeMap<String, BsTerm>,
) -> Result<Vec<BalanceSheetReport>, ReportError> {
    let builder = SheetBuilder::new(prices, opts, declared, groups, terms);
    let dates = column_dates(ends);
    let last_seeded = seeded.last().map(|(end, _)| end.as_str());
    // The seeded dates come first: every one is earlier than every tail date.
    let split = dates.partition_point(|date| last_seeded.is_some_and(|last| *date <= last));
    let (early, late) = dates.split_at(split);

    let mut by_date: Vec<BalanceSheetReport> = Vec::with_capacity(dates.len());
    for end in early {
        let Some((_, state)) = seeded.iter().find(|(seed_end, _)| seed_end == end) else {
            return Err(ReportError::InvalidBucketKey(format!(
                "balance sheet column {end} is not in the seed"
            )));
        };
        by_date.push(builder.report(end, &state.written, &state.at_cost, || {
            state.precision.clone()
        })?);
    }
    let mut running = running.clone();
    for (end, postings) in late.iter().zip(arrivals(tail, late)) {
        for (_, posting) in postings {
            running.add(posting)?;
        }
        by_date.push(builder.report(
            end,
            &pruned(&running.written),
            &pruned(&running.at_cost),
            || running.precision.clone(),
        )?);
    }

    // Every `end` is in `dates` by construction, so `partition_point` lands on
    // it exactly and the index is in bounds.
    Ok(ends
        .iter()
        .map(|end| by_date[dates.partition_point(|date| *date < end.as_str())].clone())
        .collect())
}

/// [`balance_sheet_grouped`] with its amounts filtered and shown as
/// `conversion` says, through `prices` — the grouped balance sheet a reader
/// asks for, with the commodities it can be filtered by and shown in. See
/// [`balance_sheet_columns_converted`], which this is with one column.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the sheet converts into; [`ReportError`] on decimal overflow.
#[allow(clippy::too_many_arguments)]
pub fn balance_sheet_converted(
    txns: &[Transaction],
    prices: &ReportPrices,
    conversion: &Conversion,
    as_of: &str,
    depth: Option<usize>,
    declared: &BTreeMap<String, AccountType>,
    groups: &BTreeMap<String, String>,
    terms: &BTreeMap<String, BsTerm>,
) -> Result<Converted<BalanceSheetReport>, ReportError> {
    let Converted {
        report,
        commodities,
    } = balance_sheet_columns_converted(
        txns,
        prices,
        conversion,
        &[as_of.to_string()],
        depth,
        declared,
        groups,
        terms,
    )?;
    let report = report.into_iter().next().ok_or_else(|| {
        ReportError::InvalidBucketKey(format!("no balance sheet column at {as_of}"))
    })?;
    Ok(Converted {
        report,
        commodities,
    })
}

/// [`balance_sheet_columns`] with its amounts filtered and shown as
/// `conversion` says, through `prices`: one sheet per entry of `ends`, in the
/// order given, and the commodities block over every posting through the last
/// of them.
///
/// - Each box's balances are the kept amounts (at cost when asked), valued at
///   the column's end: hledger's `bs -X C --value=end`.
/// - **Retained earnings** is the income statement's net income on the same
///   basis — the kept revenue and expense amounts, each valued at its own
///   date — so the two statements agree.
/// - **Valuation adjustment** is what is left for `A = L + E` to hold: the
///   boxes on the display basis, less retained earnings, less every
///   classified account at cost. With nothing filtered that last term is the
///   journal's own residual, so the line is what valuation (or reading as
///   recorded rather than at cost) moved. Under a filter it also carries what
///   the hidden commodities would have balanced.
/// - The `check` is that residual, every classified account at cost with
///   nothing filtered: the integrity signal does not move with the view.
///
/// The groups read the as-written balances against the target (or the
/// commodity most things are priced in), as [`balance_sheet_grouped`]'s do.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the sheet converts into at any column's end; [`ReportError`] on decimal
/// overflow.
#[allow(clippy::too_many_arguments)]
pub fn balance_sheet_columns_converted(
    txns: &[Transaction],
    prices: &ReportPrices,
    conversion: &Conversion,
    ends: &[String],
    depth: Option<usize>,
    declared: &BTreeMap<String, AccountType>,
    groups: &BTreeMap<String, String>,
    terms: &BTreeMap<String, BsTerm>,
) -> Result<Converted<Vec<BalanceSheetReport>>, ReportError> {
    let builder = SheetBuilder::new(
        prices.db(),
        &BsOpts {
            as_of: "",
            depth,
            value: Valuation::None,
            value_in: conversion.target().cloned(),
        },
        declared,
        groups,
        terms,
    );
    let types = &builder.types;
    let dates = column_dates(ends);
    let arrived = arrivals(txns, &dates);
    let classified = |account: &str| is_on_sheet(types, account) || is_earnings(types, account);

    let mut tally = CommodityTally::default();
    for (_, posting) in arrived.iter().flatten() {
        if classified(&posting.account.0) {
            tally.note(posting, conversion)?;
        }
    }
    admit(&tally, conversion, prices, &dates)?;

    let mut converter = Converter::new(conversion, prices);
    let mut running = RunningTotals::default();
    let mut shown: BTreeMap<String, MixedAmount> = BTreeMap::new();
    let mut earnings = MixedAmount::new();
    let mut by_date: Vec<BalanceSheetReport> = Vec::with_capacity(dates.len());
    for (end, postings) in dates.iter().zip(arrived) {
        for (date, posting) in postings {
            running.add(posting)?;
            let account = posting.account.0.as_str();
            if is_on_sheet(types, account) {
                if converter.keeps(posting) {
                    converter.recorded(posting, slot_mut(&mut shown, account, MixedAmount::new))?;
                }
            } else if is_earnings(types, account) {
                converter.flow(posting, date, &mut earnings)?;
            }
        }
        let display = shown
            .iter()
            .map(|(account, ma)| Ok((account.clone(), converter.balance(ma, end)?)))
            .collect::<Result<BTreeMap<_, _>, ReportError>>()?;
        let mut retained = earnings.ma_neg()?;
        retained.drop_zeros();
        let classified_cost = pruned(&running.at_cost)
            .iter()
            .filter(|(account, _)| classified(account))
            .try_fold(MixedAmount::new(), |acc, (_, ma)| acc.ma_add(ma))?;
        let valuation_adjustment = sum_all(&display)?
            .ma_add(&retained.ma_neg()?)?
            .ma_add(&classified_cost.ma_neg()?)?;
        by_date.push(builder.assemble(
            end,
            &pruned(&running.written),
            SheetFigures {
                display,
                retained,
                valuation_adjustment,
            },
            || running.precision.clone(),
            None,
            ReportMeta::default(),
        )?);
    }

    let meta = converter.meta();
    let base = converter.shown_in();
    let report = ends
        .iter()
        .map(|end| {
            let mut sheet = by_date[dates.partition_point(|date| *date < end.as_str())].clone();
            sheet.base.clone_from(&base);
            sheet.meta = meta.clone();
            sheet
        })
        .collect();
    Ok(Converted {
        report,
        commodities: tally.commodities(prices, &dates)?,
    })
}

/// The distinct column ends, ascending: the order the one-pass column walks
/// ([`balance_sheet_columns`], [`balance_sheet_columns_converted`]) visit them
/// in.
fn column_dates(ends: &[String]) -> Vec<&str> {
    let mut dates: Vec<&str> = ends.iter().map(String::as_str).collect();
    dates.sort_unstable();
    dates.dedup();
    dates
}

/// Every posting, with its effective date, placed in the first of `dates`
/// (ascending, distinct) it falls on or before: the column it first counts in. A posting dated after the last
/// column lands at `dates.len()`, which has no slot, and is never read.
fn arrivals<'t>(txns: &'t [Transaction], dates: &[&str]) -> Vec<Vec<(&'t str, &'t Posting)>> {
    let mut slots: Vec<Vec<(&str, &Posting)>> = vec![Vec::new(); dates.len()];
    for txn in txns {
        for posting in &txn.postings {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            if let Some(slot) = slots.get_mut(dates.partition_point(|end| *end < date)) {
                slot.push((date, posting));
            }
        }
    }
    slots
}

/// The cumulative state [`balance_sheet_columns`] carries from one column to
/// the next: the two [`account_totals`] maps `balance_sheet_grouped` builds,
/// and the [`WrittenPrecision`] its verdict reads, all over the same postings.
///
/// Unpruned: a commodity at zero now keeps the scale a later addition aligns
/// to, exactly as `account_totals` keeps it until its final sweep.
#[derive(Debug, Default, Clone)]
pub(crate) struct RunningTotals {
    written: BTreeMap<String, MixedAmount>,
    at_cost: BTreeMap<String, MixedAmount>,
    precision: WrittenPrecision,
}

impl RunningTotals {
    pub(crate) fn add(&mut self, posting: &Posting) -> Result<(), ReportError> {
        add_posting(&mut self.written, posting, false)?;
        add_posting(&mut self.at_cost, posting, true)?;
        posting
            .amounts
            .iter()
            .for_each(|amount| self.precision.note(amount));
        Ok(())
    }

    /// Fold `other` in, exactly as if its postings had been added here: every
    /// account slot it has (empty ones included), every unpruned quantity, and
    /// every precision it noted.
    pub(crate) fn absorb(&mut self, other: &Self) -> Result<(), ReportError> {
        for (into, from) in [
            (&mut self.written, &other.written),
            (&mut self.at_cost, &other.at_cost),
        ] {
            for (account, ma) in from {
                let entry = into.entry(account.clone()).or_default();
                for (commodity, qty) in ma.iter() {
                    entry.accumulate(commodity, *qty)?;
                }
            }
        }
        self.precision.absorb(&other.precision);
        Ok(())
    }

    /// The sheet state a column at this point reads.
    pub(crate) fn state(&self) -> SheetState {
        SheetState {
            written: pruned(&self.written),
            at_cost: pruned(&self.at_cost),
            precision: self.precision.clone(),
        }
    }
}

/// What one balance-sheet column is built from: the cumulative totals through
/// its end, as written and at cost, zero commodities dropped, and the written
/// precision its verdict reads. A projection's real side keeps one per
/// lookback column.
#[derive(Debug, Clone)]
pub(crate) struct SheetState {
    written: BTreeMap<String, MixedAmount>,
    at_cost: BTreeMap<String, MixedAmount>,
    precision: WrittenPrecision,
}

/// A snapshot of running totals with zero commodities dropped — the final sweep
/// [`account_totals`] applies, taken without disturbing the accumulator (a
/// commodity at zero now may be posted to again in a later column).
fn pruned(totals: &BTreeMap<String, MixedAmount>) -> BTreeMap<String, MixedAmount> {
    totals
        .iter()
        .map(|(account, ma)| {
            let mut ma = ma.clone();
            ma.drop_zeros();
            (account.clone(), ma)
        })
        .collect()
}

/// Everything about a grouped balance sheet that does not depend on its date:
/// the price table, the valuation target, the type resolver and the grouping
/// inputs. Built once, then asked for a [`BalanceSheetReport`] at one date
/// ([`balance_sheet_grouped`]) or many ([`balance_sheet_columns`]), so the two
/// cannot assemble a sheet differently.
struct SheetBuilder<'a> {
    prices: &'a PriceDb,
    target: Option<Commodity>,
    types: AccountTypes,
    groups: &'a BTreeMap<String, String>,
    terms: &'a BTreeMap<String, BsTerm>,
    depth: Option<usize>,
    value: Valuation,
}

impl<'a> SheetBuilder<'a> {
    fn new(
        prices: &'a PriceDb,
        opts: &BsOpts,
        declared: &BTreeMap<String, AccountType>,
        groups: &'a BTreeMap<String, String>,
        terms: &'a BTreeMap<String, BsTerm>,
    ) -> Self {
        let target = opts
            .value_in
            .clone()
            .or_else(|| prices.base_commodity().cloned());
        Self {
            prices,
            target,
            types: AccountTypes::from_declared(declared.clone()),
            groups,
            terms,
            depth: opts.depth,
            value: opts.value,
        }
    }

    /// The sheet at `as_of`, from the [`account_totals`] through that date as
    /// written and at cost. `precision` is asked for only when the residual is
    /// non-zero, so the single-date report pays for its scan only then.
    fn report(
        &self,
        as_of: &str,
        written: &BTreeMap<String, MixedAmount>,
        at_cost: &BTreeMap<String, MixedAmount>,
        precision: impl FnOnce() -> WrittenPrecision,
    ) -> Result<BalanceSheetReport, ReportError> {
        let types = &self.types;
        let target = self.target.as_ref();
        // Only balance-sheet accounts are ever displayed — revenues and expenses
        // reach the report solely through retained earnings, at cost. Narrowing
        // here also keeps `meta.unpriced` to commodities the user can actually
        // see.
        let sheet_cost = on_sheet(types, at_cost);

        let mut meta = ValuationMeta::default();
        let display: BTreeMap<String, MixedAmount> = match (self.value, target) {
            (Valuation::Cost, _) => sheet_cost.clone(),
            (Valuation::None, _) | (Valuation::Market, None) => on_sheet(types, written),
            (Valuation::Market, Some(base)) => on_sheet(types, written)
                .iter()
                .map(|(account, ma)| {
                    Ok((
                        account.clone(),
                        valued_keeping_unpriced(ma, base, self.prices, as_of, &mut meta)?,
                    ))
                })
                .collect::<Result<_, ReportError>>()?,
        };

        let retained = sum_all(&members_of(at_cost, types, AccountType::Revenue))?
            .ma_add(&sum_all(&members_of(at_cost, types, AccountType::Expense))?)?
            .ma_neg()?;
        let valuation_adjustment = sum_all(&display)?.ma_add(&sum_all(&sheet_cost)?.ma_neg()?)?;
        meta.unpriced.sort();
        meta.unpriced.dedup();
        self.assemble(
            as_of,
            written,
            SheetFigures {
                display,
                retained,
                valuation_adjustment,
            },
            precision,
            match self.value {
                Valuation::Market => self.target.clone(),
                Valuation::Cost | Valuation::None => None,
            },
            ReportMeta {
                unpriced: meta.unpriced,
                from_costs: Vec::new(),
            },
        )
    }

    /// The sheet at `as_of` from its figures on the display basis: the boxes,
    /// groups and halves, the two synthetic equity lines, and the verdict.
    /// `written` is the as-written balances the group signal reads.
    fn assemble(
        &self,
        as_of: &str,
        written: &BTreeMap<String, MixedAmount>,
        figures: SheetFigures,
        precision: impl FnOnce() -> WrittenPrecision,
        base: Option<Commodity>,
        meta: ReportMeta,
    ) -> Result<BalanceSheetReport, ReportError> {
        let types = &self.types;
        let SheetFigures {
            display,
            retained,
            valuation_adjustment,
        } = figures;
        // The group signal reads the AS-WRITTEN balances, so flipping the
        // valuation never moves an account between groups.
        let account_groups = AccountGroups::new(
            self.groups.clone(),
            types.clone(),
            written,
            self.target.as_ref(),
        );

        // ADAPTIVE: with no `bsterm:` anywhere the split is off entirely and
        // every group's term is `None`, so the report is byte-identical to the
        // one this feature did not exist for. A personal ledger is never handed
        // a classification it did not ask for.
        let bs_terms = if self.terms.is_empty() {
            None
        } else {
            Some(self.terms)
        };

        let mut sections: Vec<BsSection> = Vec::with_capacity(SECTIONS.len());
        for (kind, title, category, flip) in SECTIONS {
            let members = members_of(&display, types, category);
            let mut total = signed(&sum_all(&members)?, flip)?;
            // Equity is never split — the question the split asks (when does
            // this convert to cash, when does this come due) is not asked of
            // capital.
            let section_terms = if kind == BsSectionKind::Equity {
                None
            } else {
                bs_terms
            };
            let mut section_groups =
                build_groups(&members, &account_groups, self.depth, flip, section_terms)?;
            if kind == BsSectionKind::Equity {
                // Retained earnings is a real line even at zero; the valuation
                // adjustment only exists when the display basis moved off cost.
                for (name, amount) in [
                    (RETAINED_EARNINGS_GROUP, &retained),
                    (VALUATION_ADJUSTMENT_GROUP, &valuation_adjustment),
                ] {
                    if name == VALUATION_ADJUSTMENT_GROUP && amount.is_zero() {
                        continue;
                    }
                    total = total.ma_add(amount)?;
                    section_groups.push(BsGroup {
                        name: name.to_string(),
                        source: GroupSource::Computed,
                        term: None,
                        members: BTreeMap::new(),
                        total: amount.clone(),
                    });
                }
                sort_groups(&mut section_groups);
            }
            let subsections = if section_terms.is_some() {
                build_subsections(kind, &section_groups)?
            } else {
                Vec::new()
            };
            sections.push(BsSection {
                kind,
                title: title.to_string(),
                groups: section_groups,
                subsections,
                total,
            });
        }

        let net_worth = sections[0].total.ma_add(&sections[1].total.ma_neg()?)?;
        let check = net_worth.ma_add(&sections[2].total.ma_neg()?)?;
        // Short-circuit: an empty residual is balanced under any precision, so
        // the precision is only computed when there is dust to judge.
        let balanced = check.is_zero() || is_balanced(&check, &precision());

        Ok(BalanceSheetReport {
            as_of: as_of.to_string(),
            base,
            sections,
            net_worth,
            check,
            balanced,
            meta,
        })
    }
}

/// What [`SheetBuilder::assemble`] lays out: the balance-sheet accounts on the
/// display basis, and the two synthetic equity lines.
struct SheetFigures {
    display: BTreeMap<String, MixedAmount>,
    retained: MixedAmount,
    valuation_adjustment: MixedAmount,
}

/// The accounts of `source` the three boxes display.
fn on_sheet(
    types: &AccountTypes,
    source: &BTreeMap<String, MixedAmount>,
) -> BTreeMap<String, MixedAmount> {
    source
        .iter()
        .filter(|(account, _)| is_on_sheet(types, account))
        .map(|(account, ma)| (account.clone(), ma.clone()))
        .collect()
}

/// Whether `account` is in one of the three boxes.
fn is_on_sheet(types: &AccountTypes, account: &str) -> bool {
    SECTIONS
        .iter()
        .any(|(_, _, category, _)| types.is_type(account, *category))
}

/// Whether `account` is a revenue or an expense: what retained earnings sums.
fn is_earnings(types: &AccountTypes, account: &str) -> bool {
    types.is_type(account, AccountType::Revenue) || types.is_type(account, AccountType::Expense)
}

/// True when valuing this balance sheet in `target` prices at least one of the
/// commodities it would display (vacuously true for an empty sheet).
///
/// The HTTP layer's admission test for an explicit `valueIn` on
/// `/api/reports/balancesheet/grouped` — the question
/// `holdings::prices_any_held` answers for the Holdings tabs, measured over
/// THIS report's own rows: the as-written balances, as of `as_of`, of every
/// account the three boxes display (the same [`SECTIONS`] narrowing
/// [`balance_sheet_grouped`] applies before valuing). The price set is the
/// explicit-`P`-only [`PriceDb`] the report itself values with — never
/// cost-inferred directives, see the valuation notes on
/// [`balance_sheet_grouped`] — so admission can never disagree with the report
/// it admits.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn prices_any_on_sheet(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    as_of: &str,
    declared: &BTreeMap<String, AccountType>,
    target: &Commodity,
) -> Result<bool, ReportError> {
    prices_any_on_sheets(
        txns,
        explicit_prices,
        &[as_of.to_string()],
        declared,
        target,
    )
}

/// [`prices_any_on_sheet`] for a multi-column sheet
/// ([`balance_sheet_columns`]): true when valuing it in `target` prices at
/// least one commodity it would display in ANY column, each column measured
/// at its own end through the same explicit-`P`-only [`PriceDb`] — the way the
/// columns themselves are valued. Vacuously true when no column displays
/// anything.
///
/// Any column rather than every column, as [`super::prices_any_on_statement`]
/// admits over its windows: a `valueIn` that prices the newest column but not
/// an old one before the holding existed is a real answer, not a typo. With
/// ONE end this is exactly [`prices_any_on_sheet`], which delegates here.
///
/// One pass over the postings, as [`balance_sheet_columns`] makes, so admission
/// costs no more than the report it admits.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn prices_any_on_sheets(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    ends: &[String],
    declared: &BTreeMap<String, AccountType>,
    target: &Commodity,
) -> Result<bool, ReportError> {
    let types = AccountTypes::from_declared(declared.clone());
    let on_sheet = |account: &str| {
        SECTIONS
            .iter()
            .any(|(_, _, category, _)| types.is_type(account, *category))
    };
    let db = PriceDb::from_source(explicit_prices);
    let dates = column_dates(ends);
    let mut written: BTreeMap<String, MixedAmount> = BTreeMap::new();
    let mut held_any = false;
    for (end, postings) in dates.iter().zip(arrivals(txns, &dates)) {
        for (_, posting) in postings {
            add_posting(&mut written, posting, false)?;
        }
        let held: BTreeSet<Commodity> = pruned(&written)
            .into_iter()
            .filter(|(account, _)| on_sheet(account))
            .flat_map(|(_, ma)| {
                ma.iter()
                    .map(|(commodity, _)| commodity.clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        if held.is_empty() {
            continue;
        }
        held_any = true;
        if priced_count(&held, target, &db, end)? > 0 {
            return Ok(true);
        }
    }
    Ok(!held_any)
}

// ---------------------------------------------------------------------------
// The balanced/not-balanced verdict
// ---------------------------------------------------------------------------

/// One hundredth of a unit — a cent, on a dollar book — as a count of decimal
/// places, which is the form [`is_balanced`] needs.
///
/// A FLOOR under the tolerance, never a ceiling: `10^-p` shrinks as `p` grows,
/// so `10^-min(p, 2)` is exactly `max(10^-p, 0.01)`. Clamping the places can
/// only widen the threshold.
const TOLERANCE_FLOOR_PLACES: u32 = 2;

/// Whether `check` is dust rather than an imbalance: true when EVERY commodity's
/// residual is strictly under that commodity's tolerance,
///
/// ```text
/// tolerance(c) = max(10^-p(c), 0.01)
/// ```
///
/// where `p(c)` is the widest precision the journal WRITES for `c` (see
/// [`WrittenPrecision`]). Equivalently, and as implemented, one unit at
/// `min(p(c), `[`TOLERANCE_FLOOR_PLACES`]`)` places.
///
/// # Why there is a tolerance at all
///
/// `check` is the exact at-cost sum, and on a real journal that is not zero. A
/// priced posting contributes `quantity × unit price`, and `Dec` multiplication
/// adds the scales — so `1.234 VTI @ $302.4567` costs `$373.2315678`, five
/// digits finer than the `$-373.23` written against it. hledger accepts the
/// entry (its balance check tolerates half a unit at the precision the entry was
/// WRITTEN at, which [`crate::parse::check_transaction_balances`] reproduces),
/// and hledger's own `bal -B` carries the same `$0.0015678` — it is simply
/// hidden behind two-decimal display. Ours was not hidden, so a journal both
/// tools call valid reported "should be zero, but it is $0.00227970".
///
/// # Why the written precision, and why a floor under it
///
/// A flat cent alone is meaningless for the share quantities that sit on the
/// same sheet (`5 GLD`), and wrong for a journal that is not dollar-denominated:
/// those commodities need a threshold of a whole unit, and the written precision
/// is what supplies one. So the data still sets the tolerance — upward.
///
/// It may no longer set it downward, and that is the bug this floor fixes. The
/// precision rule ALONE made the tolerance a function of the most finely written
/// posting anywhere in the book, which has nothing to do with how large a cost
/// residue can grow. Patrick's journal writes dollars at three and four places —
/// brokerage interest, FX conversions and dividend reinvestments all do — so
/// `p($)` was 4, the threshold collapsed to `$0.0001`, and the very
/// `$0.00227970` of dust `bs-cost-dust.journal` exists to excuse was called an
/// imbalance again. `bs-cent-floor.journal` is that journal reduced to three
/// transactions.
///
/// One hundredth is a deliberate **product** decision, asked for in those words:
/// the balance sheet ignores imbalances below one cent.
///
/// # What the floor can and cannot hide — the honest version
///
/// The precision rule carried a proof: `Dec` addition takes the *wider* of its
/// operands' scales, so a sum of amounts each written at ≤ `p` places is itself
/// at ≤ `p` places, and any non-zero such sum is therefore at least `10^-p` —
/// above the threshold by construction. Only cost multiplication, which
/// manufactures extra places, could land underneath.
///
/// **That proof does not survive the floor** for a commodity written finer than
/// two places: at `p = 4` a sum of written amounts can be `$0.0001`, and the
/// floor tolerates it. What holds instead, failure by failure:
///
/// - **An account in no section (RPT-1)** contributes that account's WHOLE
///   balance to the residual. The failure mode being detected is a report that
///   quietly reads zero while real money is missing; an account whose entire
///   balance is under one cent is not that.
///   `tests::check_flags_an_account_that_lands_in_no_section` pins `$-50.00`.
/// - **A transaction that does not balance at cost** still fires here when it is
///   worth flagging: `fixtures/reports/errors/bs-unbalanced.journal` is `$10.00`
///   out, a thousand cents clear of the floor. A SUB-cent one, in a journal that
///   writes finer than cents, no longer fires *here* — but it is not lost.
///   [`crate::parse::check_transaction_balances`] judges every entry on its own,
///   at hledger's own tolerance (half a unit at the precision that entry was
///   written at — `$0.00005` for a four-place entry), and raises it as a
///   diagnostic. This report is the second net for that class, never the only
///   one. Pinned by
///   `tests/balance_sheet_grouped.rs::a_sub_cent_entry_imbalance_is_caught_by_the_parser_not_by_the_floor`.
///
/// The one caveat worth stating plainly: the floor is one hundredth **of the
/// commodity**, not of a dollar. On a book denominated in something with a high
/// unit value — a BTC ledger — 0.01 units is a real sum, and an imbalance that
/// size would read as balanced here. The mitigation is only that
/// [`BalanceSheetReport::check`] always carries the exact residual, whatever the
/// verdict, so the number is on screen to be looked at.
fn is_balanced(check: &MixedAmount, precision: &WrittenPrecision) -> bool {
    check.iter().all(|(commodity, residual)| {
        under_one_unit(
            *residual,
            precision.of(commodity).min(TOLERANCE_FLOOR_PLACES),
        )
    })
}

/// `|residual| < 10^-precision`.
///
/// Deliberately STRICT: a residual of exactly one unit is a real cent (or a real
/// share), and something a posting could have been written for.
///
/// Shaped like [`crate::parse::check_transaction_balances`]'s own `looks_zero`,
/// which allows HALF a unit (`|residual| <= 0.5 × 10^-precision`) inclusively.
/// The two differ only in that threshold, and deliberately: that one judges a
/// single entry by what hledger accepts, this one judges a whole report by what
/// a posting could have said.
fn under_one_unit(residual: Dec, precision: u32) -> bool {
    let Some(extra) = residual.places.checked_sub(precision) else {
        // Coarser than the commodity's own precision: only an exact zero can be
        // under one unit of it.
        return residual.mantissa == 0;
    };
    // Past ~38 extra places one unit exceeds every representable `i128`
    // mantissa, so nothing can reach it.
    i128::checked_pow(10, extra)
        .is_none_or(|unit| residual.mantissa.unsigned_abs() < unit.unsigned_abs())
}

/// The widest precision the journal WRITES for each commodity, over the postings
/// this report draws on (effective date ≤ `as_of`, the rule
/// [`account_totals`] applies).
///
/// Posting amounts and cost annotations are kept apart because a cost is a
/// price, not a posting: `1.234 VTI @ $302.4567` says nothing about how finely
/// dollars are POSTED, and letting its four places set the dollar tolerance
/// would re-flag the very dust that annotation creates. The cost places are
/// still the fallback for a commodity that reaches the report only as a cost —
/// the same two-tier rule, for the same reason, as
/// `parse::Residual::tolerance_precision`.
#[derive(Debug, Default, Clone)]
struct WrittenPrecision {
    posted: BTreeMap<Commodity, u32>,
    costed: BTreeMap<Commodity, u32>,
}

impl WrittenPrecision {
    fn scan(txns: &[Transaction], as_of: &str) -> Self {
        txns.iter()
            .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
            .filter(|(txn, posting)| posting.date.as_deref().unwrap_or(&txn.date) <= as_of)
            .flat_map(|(_, posting)| &posting.amounts)
            .fold(Self::default(), |mut acc, amount| {
                acc.note(amount);
                acc
            })
    }

    /// Widen by one posted amount (and its cost annotation, if any).
    fn note(&mut self, amount: &Amount) {
        widen(&mut self.posted, &amount.commodity, amount.quantity.places);
        if let Some(cost) = amount.effective_cost() {
            widen(
                &mut self.costed,
                &cost.amount.commodity,
                cost.amount.quantity.places,
            );
        }
    }

    /// Widen by everything `other` noted, as if its amounts were noted here.
    fn absorb(&mut self, other: &Self) {
        for (commodity, places) in &other.posted {
            widen(&mut self.posted, commodity, *places);
        }
        for (commodity, places) in &other.costed {
            widen(&mut self.costed, commodity, *places);
        }
    }

    /// A commodity nothing in the window mentions gets 0 places — whole units,
    /// the most conservative reading available.
    fn of(&self, commodity: &Commodity) -> u32 {
        self.posted
            .get(commodity)
            .or_else(|| self.costed.get(commodity))
            .copied()
            .unwrap_or(0)
    }
}

fn widen(into: &mut BTreeMap<Commodity, u32>, commodity: &Commodity, places: u32) {
    // Look up before inserting: nearly every call finds the commodity already
    // there, and `entry` would clone its name each time to find out.
    match into.get_mut(commodity) {
        Some(slot) => *slot = (*slot).max(places),
        None => {
            into.insert(commodity.clone(), places);
        }
    }
}

/// Value `ma` into `target`, KEEPING the commodities no price reaches.
///
/// [`super::net_worth`]'s `valued` drops them, because a net-worth series has to
/// be one number per bucket. A balance sheet does not: dropping five GLD shares
/// would understate the assets with nothing on the row to say so, so they stay
/// visible alongside the valued part and are recorded in `meta` as well. That is
/// also exactly what `hledger bs -V` prints.
///
/// `pub(crate)` because [`super::income_statement::income_statement_grouped`]
/// values its rows on exactly these terms — `hledger is -V` keeps an unpriced
/// commodity on the line too — and a second copy of the keep-and-record dance is
/// a second chance to drop a holding silently. [`crate::projections`] values
/// its cash series on the same terms, so the runway judges one total.
pub(crate) fn valued_keeping_unpriced(
    ma: &MixedAmount,
    target: &Commodity,
    prices: &PriceDb,
    as_of: &str,
    meta: &mut ValuationMeta,
) -> Result<MixedAmount, ReportError> {
    let mut skipped = ValuationMeta::default();
    let mut out = MixedAmount::single(
        target.clone(),
        value_at(ma, target, prices, as_of, Some(&mut skipped))?,
    );
    for commodity in skipped.unpriced {
        if let Some(qty) = ma.get(&commodity) {
            out.accumulate(&commodity, qty)?;
        }
        meta.note_unpriced(&commodity);
    }
    out.drop_zeros();
    Ok(out)
}

/// The accounts in `totals` whose EFFECTIVE type is `category`.
fn members_of(
    totals: &BTreeMap<String, MixedAmount>,
    types: &AccountTypes,
    category: AccountType,
) -> BTreeMap<String, MixedAmount> {
    totals
        .iter()
        .filter(|(account, _)| types.is_type(account, category))
        .map(|(account, ma)| (account.clone(), ma.clone()))
        .collect()
}

/// Commodity-wise sum of every balance in `members`.
fn sum_all(members: &BTreeMap<String, MixedAmount>) -> Result<MixedAmount, ReportError> {
    Ok(members
        .values()
        .try_fold(MixedAmount::new(), |acc, ma| acc.ma_add(ma))?)
}

/// `ma`, negated when the section is displayed sign-flipped.
pub(super) fn signed(ma: &MixedAmount, flip: bool) -> Result<MixedAmount, ReportError> {
    Ok(if flip { ma.ma_neg()? } else { ma.clone() })
}

/// Known groups in balance-sheet order, then the rest alphabetically, then the
/// synthetic equity lines.
fn sort_groups(groups: &mut [BsGroup]) {
    groups.sort_by_key(|group| group_order(group.term, &group.name, group.source));
}

/// The presentation order of one group: term (current first; `None`, the
/// split switched off, is one bucket, so this reduces to the old ordering
/// exactly), then the built-in rank, then name. Shared by [`sort_groups`] and
/// [`pivot_balance_sheets`], so a pivoted column cannot order its groups
/// differently from the sheets it was built from.
fn group_order(term: Option<BsTerm>, name: &str, source: GroupSource) -> (usize, usize, String) {
    (
        term.map_or(0, BsTerm::rank),
        group_rank(name, source),
        name.to_string(),
    )
}

// ===========================================================================
// Pivoted columns
// ===========================================================================

/// One outline row across every column: its amount per column, empty where
/// the column has none of the row's members.
pub type BsColumnRow = BsRow<Vec<MixedAmount>>;

/// One group across every column. A group present in only some columns has
/// an empty total in the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsColumnGroup {
    /// [`BsGroup::name`].
    pub name: String,
    /// The first column's [`BsGroup::source`] for this group.
    pub source: GroupSource,
    /// [`BsGroup::term`]. Part of the group's identity, as it is there.
    pub term: Option<BsTerm>,
    /// ONE outline over the union of every column's members, so every column
    /// shows the same rows under the same headings.
    pub rows: Vec<BsColumnRow>,
    /// [`BsGroup::total`], per column.
    pub total: Vec<MixedAmount>,
}

/// One current/non-current band across every column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsColumnSubsection {
    /// [`BsSubsection::term`].
    pub term: BsTerm,
    /// [`BsSubsection::heading`].
    pub heading: String,
    /// [`BsSubsection::label`].
    pub label: String,
    /// [`BsSubsection::total`], per column.
    pub total: Vec<MixedAmount>,
}

/// One of the three boxes across every column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsColumnSection {
    /// Which box.
    pub kind: BsSectionKind,
    /// Display title.
    pub title: String,
    /// The union of every column's groups, in [`BsSection::groups`]' order.
    pub groups: Vec<BsColumnGroup>,
    /// The union of every column's bands, current first.
    pub subsections: Vec<BsColumnSubsection>,
    /// [`BsSection::total`], per column.
    pub total: Vec<MixedAmount>,
}

/// Several [`BalanceSheetReport`]s laid side by side: ONE tree of sections,
/// groups, bands and rows — the union of the columns' — with one figure per
/// column at every node.
///
/// [`balance_sheet_columns`] returns independent reports, and a group appears
/// only in the columns where it has a balance. A reader showing them side by
/// side has to join them; this is that join, done once, so every consumer
/// shows the same rows in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceSheetColumns {
    /// Each column's [`BalanceSheetReport::as_of`], in the order given.
    pub as_of: Vec<String>,
    /// The first column's [`BalanceSheetReport::base`] that is `Some`. Every
    /// column is built with the same options and prices, so they agree.
    pub base: Option<Commodity>,
    /// Always the three boxes, in order, when there is at least one column.
    pub sections: Vec<BsColumnSection>,
    /// [`BalanceSheetReport::net_worth`], per column.
    pub net_worth: Vec<MixedAmount>,
    /// [`BalanceSheetReport::check`], per column.
    pub check: Vec<MixedAmount>,
    /// [`BalanceSheetReport::balanced`], per column.
    pub balanced: Vec<bool>,
    /// Every column's unpriced commodities (sorted, deduped).
    pub meta: ReportMeta,
}

/// Join `reports` into one [`BalanceSheetColumns`]: the union of their groups
/// (keyed by section, term and name) and bands (by term), each carrying one
/// figure per report and an empty amount where a report had no such node.
/// Each group's rows are the readable outline over the union of its members
/// across the columns (`names`: the accounts' own `name:` tags), so a member
/// that exists in only some columns cannot give the columns different
/// headings.
///
/// Group order is the single-date order ([`group_order`]); since every
/// column is already sorted by it, the union is too.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn pivot_balance_sheets(
    reports: &[BalanceSheetReport],
    names: &BTreeMap<String, String>,
) -> Result<BalanceSheetColumns, ReportError> {
    let columns = reports.len();
    let empty = || vec![MixedAmount::new(); columns];
    let kinds: Vec<(BsSectionKind, String)> = reports
        .first()
        .map(|first| {
            first
                .sections
                .iter()
                .map(|section| (section.kind, section.title.clone()))
                .collect()
        })
        .unwrap_or_default();

    let sections = kinds
        .into_iter()
        .map(|(kind, title)| {
            let mut total = empty();
            let mut groups: BTreeMap<(usize, usize, String, Option<BsTerm>), BsColumnGroup> =
                BTreeMap::new();
            let mut members: BTreeMap<
                (Option<BsTerm>, String),
                BTreeMap<String, Vec<MixedAmount>>,
            > = BTreeMap::new();
            let mut subsections: BTreeMap<usize, BsColumnSubsection> = BTreeMap::new();
            for (column, report) in reports.iter().enumerate() {
                let Some(section) = report.sections.iter().find(|s| s.kind == kind) else {
                    continue;
                };
                total[column] = section.total.clone();
                for group in &section.groups {
                    let (term_rank, rank, name) =
                        group_order(group.term, &group.name, group.source);
                    let entry = groups
                        .entry((term_rank, rank, name, group.term))
                        .or_insert_with(|| BsColumnGroup {
                            name: group.name.clone(),
                            source: group.source,
                            term: group.term,
                            rows: Vec::new(),
                            total: empty(),
                        });
                    entry.total[column] = group.total.clone();
                    let by_account = members.entry((group.term, group.name.clone())).or_default();
                    for (account, figure) in &group.members {
                        by_account.entry(account.clone()).or_insert_with(empty)[column] =
                            figure.clone();
                    }
                }
                for band in &section.subsections {
                    subsections
                        .entry(band.term.rank())
                        .or_insert_with(|| BsColumnSubsection {
                            term: band.term,
                            heading: band.heading.clone(),
                            label: band.label.clone(),
                            total: empty(),
                        })
                        .total[column] = band.total.clone();
                }
            }
            let groups = groups
                .into_values()
                .map(|mut group| {
                    let by_account = members
                        .remove(&(group.term, group.name.clone()))
                        .unwrap_or_default();
                    group.rows = outline_rows(
                        &by_account,
                        names,
                        |per: &Vec<MixedAmount>| per.iter().all(MixedAmount::is_zero),
                        |figures| {
                            (0..columns).try_fold(empty(), |mut acc, column| {
                                acc[column] =
                                    figures.iter().try_fold(MixedAmount::new(), |sum, per| {
                                        sum.ma_add(&per[column])
                                    })?;
                                Ok(acc)
                            })
                        },
                    )?;
                    Ok(group)
                })
                .collect::<Result<_, ReportError>>()?;
            Ok(BsColumnSection {
                kind,
                title,
                groups,
                subsections: subsections.into_values().collect(),
                total,
            })
        })
        .collect::<Result<_, ReportError>>()?;

    let unpriced: BTreeSet<Commodity> = reports
        .iter()
        .flat_map(|report| report.meta.unpriced.iter().cloned())
        .collect();
    let from_costs: BTreeSet<FromCost> = reports
        .iter()
        .flat_map(|report| report.meta.from_costs.iter().cloned())
        .collect();
    Ok(BalanceSheetColumns {
        as_of: reports.iter().map(|report| report.as_of.clone()).collect(),
        base: reports.iter().find_map(|report| report.base.clone()),
        sections,
        net_worth: reports
            .iter()
            .map(|report| report.net_worth.clone())
            .collect(),
        check: reports.iter().map(|report| report.check.clone()).collect(),
        balanced: reports.iter().map(|report| report.balanced).collect(),
        meta: ReportMeta {
            unpriced: unpriced.into_iter().collect(),
            from_costs: from_costs.into_iter().collect(),
        },
    })
}

/// Partition `members` into groups, each with its members clipped to `depth`.
///
/// When two accounts resolve to the same NAME by different steps (a `bsgroup:
/// Investments` tag beside a commodity-detected `Investments`), the group keeps
/// the lexically-first member's source. The accounts are grouped either way;
/// only the provenance label is ambiguous, and it is resolved deterministically.
///
/// A group every one of whose members is exactly zero is dropped, matching
/// hledger's own omission of all-zero accounts: a closed position leaves an
/// account behind whose as-written balance is nothing at all, and a header with
/// nothing under it is noise. Since its total is zero by definition, dropping it
/// cannot move the section total (which is summed over members regardless).
/// Zero ROWS inside a non-empty group are kept, exactly as `build_section` keeps
/// them.
fn build_groups(
    members: &BTreeMap<String, MixedAmount>,
    groups: &AccountGroups,
    depth: Option<usize>,
    flip: bool,
    terms: Option<&BTreeMap<String, BsTerm>>,
) -> Result<Vec<BsGroup>, ReportError> {
    // Keyed by (term, name): with the split ON, one `bsgroup:` whose accounts
    // straddle the halves prints as two lines under two subheadings, which is
    // what a statement does with a receivable due this year and one due in five.
    // With it OFF every key's term is `None` and this is the old grouping
    // exactly.
    type Bucket = (GroupSource, BTreeMap<String, MixedAmount>);
    let mut buckets: BTreeMap<(Option<BsTerm>, String), Bucket> = BTreeMap::new();
    for (account, ma) in members {
        let (name, source) = groups.resolve(account);
        let term = terms.map(|declared| resolve_bs_term(account, &name, declared));
        buckets
            .entry((term, name))
            .or_insert_with(|| (source, BTreeMap::new()))
            .1
            .insert(account.clone(), ma.clone());
    }

    let mut out: Vec<BsGroup> = buckets
        .into_iter()
        .filter(|(_, (_, group_members))| group_members.values().any(|ma| !ma.is_zero()))
        .map(|((term, name), (source, group_members))| {
            Ok(BsGroup {
                name,
                source,
                term,
                members: clipped(&group_members, depth, flip)?,
                total: signed(&sum_all(&group_members)?, flip)?,
            })
        })
        .collect::<Result<_, ReportError>>()?;
    sort_groups(&mut out);
    Ok(out)
}

/// The halves of one box, current first, each with its own subtotal.
///
/// Summed over the GROUPS' totals, which are themselves summed over members —
/// so a subtotal is depth-independent for the same reason every other total on
/// this sheet is, and the halves add to the section total by construction.
fn build_subsections(
    kind: BsSectionKind,
    groups: &[BsGroup],
) -> Result<Vec<BsSubsection>, ReportError> {
    let mut out: Vec<BsSubsection> = Vec::new();
    for term in [BsTerm::Current, BsTerm::NonCurrent] {
        let mut total = MixedAmount::new();
        let mut seen = false;
        for group in groups.iter().filter(|group| group.term == Some(term)) {
            total = total.ma_add(&group.total)?;
            seen = true;
        }
        // A half with no groups gets no subheading: an empty "Non-current" above
        // an empty subtotal is the sort of blank scaffolding the adaptive rule
        // exists to avoid.
        if seen {
            out.push(BsSubsection {
                term,
                heading: term.heading().to_string(),
                label: format!("Total {} {}", term.heading().to_lowercase(), kind.noun()),
                total,
            });
        }
    }
    Ok(out)
}

/// One group's members as the outline reads them: each clipped to `depth`
/// (an account deeper than the clip folds its figure into its ancestor, so the
/// outline shows the ancestor standing for its subtree, as hledger's
/// `--depth`), signed as displayed. `Some(0)` is hledger's totals-only: no
/// members, so no rows.
///
/// Only THIS group's accounts are folded: an ancestor shared with another
/// group carries only what this group put under it, so a clipped row can never
/// restate another group's money. Totals are summed over the unclipped members
/// elsewhere, so nothing here can move a number.
fn clipped(
    members: &BTreeMap<String, MixedAmount>,
    depth: Option<usize>,
    flip: bool,
) -> Result<BTreeMap<String, MixedAmount>, ReportError> {
    if depth == Some(0) {
        return Ok(BTreeMap::new());
    }
    members
        .iter()
        .try_fold(BTreeMap::new(), |mut acc, (account, ma)| {
            let name = depth.map_or(account.as_str(), |d| clip(account, d));
            let entry: &mut MixedAmount = acc.entry(name.to_string()).or_default();
            *entry = entry.ma_add(&signed(ma, flip)?)?;
            Ok(acc)
        })
}

#[cfg(test)]
mod tests {
    use super::super::account_groups::{CASH_GROUP, INVESTMENTS_GROUP};
    use super::super::test_support::{amount, mixed, price, txn, usd};
    use super::*;
    use crate::model::PriceDirective;
    use crate::model::{Amount, Cost, CostKind};
    use crate::reports::mixed_amount::MixedAmount;

    fn sample() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2026-01-05",
                vec![
                    ("assets:bank:checking", vec![usd(100_000)]),
                    ("equity:opening", vec![usd(-100_000)]),
                ],
            ),
            txn(
                2,
                "2026-02-10",
                vec![
                    ("expenses:food", vec![usd(2500)]),
                    ("liabilities:cc:visa", vec![usd(-2500)]),
                ],
            ),
            txn(
                3,
                "2026-03-15",
                vec![
                    ("assets:bank:savings", vec![usd(50_000)]),
                    ("assets:bank:checking", vec![usd(-50_000)]),
                ],
            ),
            txn(
                4,
                "2026-04-01",
                vec![
                    ("assets:bank", vec![usd(1000)]),
                    ("income:interest", vec![usd(-1000)]),
                ],
            ),
            txn(
                5,
                "2026-07-01",
                vec![
                    ("assets:bank:checking", vec![usd(99_999)]),
                    ("income:salary", vec![usd(-99_999)]),
                ],
            ),
        ]
    }

    fn usd_ma(cents: i128) -> MixedAmount {
        mixed(&[("$", cents, 2)])
    }

    #[test]
    fn assets_and_sign_flipped_liabilities_as_of_inclusive_date() {
        let report = balance_sheet(&sample(), "2026-06-30", 3, &BTreeMap::new()).unwrap();
        assert_eq!(report.as_of.as_deref(), Some("2026-06-30"));
        assert_eq!(
            report
                .sections
                .iter()
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>(),
            ["Assets", "Liabilities"]
        );
        let assets = &report.sections[0];
        assert_eq!(
            assets
                .rows
                .iter()
                .map(|r| (r.account.as_str(), r.depth))
                .collect::<Vec<_>>(),
            [
                ("assets", 1),
                ("assets:bank", 2),
                ("assets:bank:checking", 3),
                ("assets:bank:savings", 3),
            ]
        );
        assert_eq!(assets.rows[2].inclusive, usd_ma(50_000)); // checking: 1000 − 500, July excluded
        assert_eq!(assets.rows[3].inclusive, usd_ma(50_000));
        assert_eq!(assets.total, usd_ma(101_000));

        let liabilities = &report.sections[1];
        assert_eq!(
            liabilities
                .rows
                .iter()
                .map(|r| r.account.as_str())
                .collect::<Vec<_>>(),
            ["liabilities", "liabilities:cc", "liabilities:cc:visa"]
        );
        assert_eq!(liabilities.rows[0].inclusive, usd_ma(2500)); // displayed positive
        assert_eq!(liabilities.total, usd_ma(2500));

        assert_eq!(report.grand_total, usd_ma(98_500)); // 1010 − 25
    }

    #[test]
    fn distinguishes_own_from_inclusive() {
        let report = balance_sheet(&sample(), "2026-06-30", 2, &BTreeMap::new()).unwrap();
        let bank = report.sections[0]
            .rows
            .iter()
            .find(|r| r.account == "assets:bank")
            .unwrap();
        assert_eq!(bank.own, usd_ma(1000)); // only the direct $10 posting
        assert_eq!(bank.inclusive, usd_ma(101_000)); // checking + savings + own
        let root = report.sections[0]
            .rows
            .iter()
            .find(|r| r.account == "assets")
            .unwrap();
        assert_eq!(root.own, MixedAmount::new());
        assert_eq!(root.inclusive, usd_ma(101_000));
    }

    #[test]
    fn clamps_to_depth_one() {
        let report = balance_sheet(&sample(), "2026-06-30", 1, &BTreeMap::new()).unwrap();
        assert_eq!(report.sections[0].rows.len(), 1);
        assert_eq!(report.sections[0].rows[0].account, "assets");
        assert_eq!(report.sections[0].rows[0].own, MixedAmount::new());
        assert_eq!(report.sections[0].rows[0].inclusive, usd_ma(101_000));
        assert_eq!(report.sections[1].rows.len(), 1);
        assert_eq!(report.sections[1].rows[0].account, "liabilities");
        assert_eq!(report.sections[1].rows[0].inclusive, usd_ma(2500));
        assert_eq!(report.grand_total, usd_ma(98_500));
    }

    #[test]
    fn empty_sections_before_all_activity() {
        let report = balance_sheet(&sample(), "2025-12-31", 3, &BTreeMap::new()).unwrap();
        assert!(report.sections[0].rows.is_empty());
        assert_eq!(report.grand_total, MixedAmount::new());
    }

    // ---- grouped balance sheet ------------------------------------------

    fn c(symbol: &str) -> Commodity {
        Commodity(symbol.into())
    }

    /// An amount carrying a per-unit (`@`) cost, at any precision.
    fn at_unit(commodity: &str, mantissa: i128, places: u32, cost: Amount) -> Amount {
        let mut a = amount(commodity, mantissa, places);
        a.cost = Some(Box::new(Cost {
            kind: CostKind::Unit,
            amount: cost,
            inferred: false,
        }));
        a
    }

    /// An amount carrying a per-unit (`@`) cost in whole cents.
    fn at(commodity: &str, mantissa: i128, places: u32, cost_cents: i128) -> Amount {
        at_unit(commodity, mantissa, places, usd(cost_cents))
    }

    /// A tiny journal that balances AT COST: 10 STK bought for $2,000 out of
    /// $10,000 of opening cash, one $250 expense on a credit card, and $1,000 of
    /// revenue banked.
    fn grouped_sample() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2026-01-01",
                vec![
                    ("assets:bank:checking", vec![usd(1_000_000)]),
                    ("equity:opening", vec![usd(-1_000_000)]),
                ],
            ),
            txn(
                2,
                "2026-02-01",
                vec![
                    ("assets:broker:stk", vec![at("STK", 10, 0, 20_000)]),
                    ("assets:bank:checking", vec![usd(-200_000)]),
                ],
            ),
            txn(
                3,
                "2026-03-01",
                vec![
                    ("expenses:food", vec![usd(25_000)]),
                    ("liabilities:cc:visa", vec![usd(-25_000)]),
                ],
            ),
            txn(
                4,
                "2026-04-01",
                vec![
                    ("assets:bank:checking", vec![usd(100_000)]),
                    ("income:consulting", vec![usd(-100_000)]),
                ],
            ),
        ]
    }

    /// `P 2026-06-30 STK $300.00` — a 50% gain on the $200 basis.
    fn stk_prices() -> Vec<PriceDirective> {
        vec![price("2026-06-30", "STK", amount("$", 30_000, 2))]
    }

    fn grouped(
        value: Valuation,
        depth: Option<usize>,
        groups: &BTreeMap<String, String>,
    ) -> BalanceSheetReport {
        balance_sheet_grouped(
            &grouped_sample(),
            &stk_prices(),
            &BsOpts {
                as_of: "2026-07-01",
                depth,
                value,
                value_in: None,
            },
            &BTreeMap::new(),
            groups,
            &BTreeMap::new(),
        )
        .expect("grouped balance sheet")
    }

    fn group<'a>(report: &'a BalanceSheetReport, section: usize, name: &str) -> &'a BsGroup {
        report.sections[section]
            .groups
            .iter()
            .find(|group| group.name == name)
            .unwrap_or_else(|| panic!("group {name} in section {section}"))
    }

    #[test]
    fn always_three_sections_in_order() {
        let report = grouped(Valuation::Market, Some(3), &BTreeMap::new());
        assert_eq!(
            report
                .sections
                .iter()
                .map(|s| (s.kind, s.title.as_str()))
                .collect::<Vec<_>>(),
            [
                (BsSectionKind::Assets, "Assets"),
                (BsSectionKind::Liabilities, "Liabilities"),
                (BsSectionKind::Equity, "Equity"),
            ]
        );
        assert_eq!(report.as_of, "2026-07-01");
        assert_eq!(report.base, Some(c("$")));
    }

    /// The HTTP layer's admission question, measured over THIS report's rows:
    /// commodities the sheet holds admit themselves, a typo prices nothing and
    /// is refused, and an empty sheet admits vacuously.
    #[test]
    fn prices_any_on_sheet_answers_the_valuation_admission_question() {
        let txns = grouped_sample();
        let prices = stk_prices();
        let admits = |target: &str| {
            prices_any_on_sheet(&txns, &prices, "2026-07-01", &BTreeMap::new(), &c(target))
                .expect("no overflow")
        };
        assert!(admits("$"), "the sheet holds dollars themselves");
        assert!(admits("STK"), "the sheet holds STK themselves");
        assert!(!admits("USDD"), "a typo prices nothing on the sheet");
        assert!(
            prices_any_on_sheet(&[], &prices, "2026-07-01", &BTreeMap::new(), &c("USDD"))
                .expect("no overflow"),
            "an empty sheet admits vacuously — there is nothing to misvalue"
        );
    }

    /// The multi-column admission is the single-date one asked of every column
    /// and OR-ed: a target admitted at any column's end admits the sheet, one
    /// admitted at none is refused, and a sheet empty in every column admits
    /// vacuously. Before February only dollars are held, so some column sets
    /// below hold STK in a later column only.
    #[test]
    fn prices_any_on_sheets_is_any_column_admitting() {
        let txns = grouped_sample();
        let prices = stk_prices();
        let ends = |dates: &[&str]| dates.iter().map(|d| (*d).to_string()).collect::<Vec<_>>();
        let admits = |set: &[String], target: &str| {
            prices_any_on_sheets(&txns, &prices, set, &BTreeMap::new(), &c(target))
                .expect("no overflow")
        };
        let sets = [
            ends(&["2026-01-15"]),
            ends(&["2026-01-15", "2026-03-15"]),
            ends(&["2026-03-15", "2026-01-15", "2026-03-15"]),
            ends(&["2026-01-31", "2026-02-28", "2026-07-01"]),
        ];
        for set in &sets {
            for target in ["$", "STK", "USDD", "EUR"] {
                let single = set.iter().any(|end| {
                    prices_any_on_sheet(&txns, &prices, end, &BTreeMap::new(), &c(target))
                        .expect("no overflow")
                });
                assert_eq!(admits(set, target), single, "{target} over {set:?}");
            }
        }
        assert!(
            admits(&ends(&["2026-01-15", "2026-03-15"]), "STK"),
            "STK is held at the March column only, and that admits it"
        );
        assert!(
            !admits(&ends(&["2026-01-15", "2026-07-01"]), "USDD"),
            "a typo prices nothing in any column"
        );
        assert!(
            admits(&ends(&["2025-06-30", "2025-12-31"]), "USDD"),
            "every column is empty, so there is nothing to misvalue"
        );
        assert!(
            admits(&[], "USDD"),
            "no columns at all admits vacuously too"
        );
    }

    /// The set is the SHEET's, not the whole journal's: a commodity that
    /// appears only on an income-statement account cannot admit a `valueIn`
    /// the three boxes will never value — the wrong-set failure the holdings
    /// tabs' split admission exists to prevent, measured for this report.
    #[test]
    fn prices_any_on_sheet_ignores_off_sheet_commodities() {
        let txns = vec![txn(
            1,
            "2026-01-01",
            vec![
                ("expenses:fx-fees", vec![amount("EUR", 500, 2)]),
                ("assets:bank:checking", vec![usd(-600)]),
            ],
        )];
        let admits = |target: &str| {
            prices_any_on_sheet(&txns, &[], "2026-07-01", &BTreeMap::new(), &c(target))
                .expect("no overflow")
        };
        assert!(
            !admits("EUR"),
            "EUR lives only on an expense account, which the sheet never values"
        );
        assert!(admits("$"), "the bank balance itself admits the dollar");
    }

    /// Every clamp the report can be asked for, `None` (unclamped) included.
    const DEPTHS: [Option<usize>; 6] = [Some(0), Some(1), Some(2), Some(3), Some(9), None];

    /// The whole point: `A − L − E` is empty on every basis, because the
    /// synthetic equity lines book exactly what valuation moved.
    #[test]
    fn check_is_empty_on_every_basis() {
        for value in [Valuation::Market, Valuation::Cost, Valuation::None] {
            for depth in DEPTHS {
                let report = grouped(value, depth, &BTreeMap::new());
                assert_eq!(
                    report.check,
                    MixedAmount::new(),
                    "check at {value:?}, depth {depth:?}"
                );
                assert!(report.balanced, "balanced at {value:?}, depth {depth:?}");
            }
        }
    }

    /// $10,000 opening − $2,000 spent on stock + $1,000 revenue = $9,000 cash;
    /// 10 STK at $300 = $3,000 (basis $2,000); $250 owed. hledger's own answer
    /// for the same journal shape.
    #[test]
    fn values_assets_at_market_and_books_the_gain_to_equity() {
        let report = grouped(Valuation::Market, Some(3), &BTreeMap::new());
        assert_eq!(group(&report, 0, CASH_GROUP).total, usd_ma(900_000));
        assert_eq!(group(&report, 0, INVESTMENTS_GROUP).total, usd_ma(300_000));
        assert_eq!(report.sections[0].total, usd_ma(1_200_000));
        assert_eq!(report.sections[1].total, usd_ma(25_000)); // displayed positive
        assert_eq!(report.net_worth, usd_ma(1_175_000));

        // Equity: $10,000 contributed + ($1,000 − $250) retained + $1,000 gain.
        assert_eq!(group(&report, 2, "Opening").total, usd_ma(1_000_000));
        assert_eq!(
            group(&report, 2, RETAINED_EARNINGS_GROUP).total,
            usd_ma(75_000)
        );
        assert_eq!(
            group(&report, 2, VALUATION_ADJUSTMENT_GROUP).total,
            usd_ma(100_000)
        );
        assert_eq!(report.sections[2].total, usd_ma(1_175_000));
    }

    /// At cost there is nothing unbooked, so the line is absent entirely —
    /// and the stock is carried at its $2,000 basis.
    #[test]
    fn cost_basis_has_no_valuation_adjustment_line() {
        let report = grouped(Valuation::Cost, Some(3), &BTreeMap::new());
        assert_eq!(group(&report, 0, INVESTMENTS_GROUP).total, usd_ma(200_000));
        assert_eq!(report.sections[0].total, usd_ma(1_100_000));
        assert!(
            !report.sections[2]
                .groups
                .iter()
                .any(|group| group.name == VALUATION_ADJUSTMENT_GROUP),
            "a zero valuation-adjustment line must not be shown"
        );
        assert_eq!(
            report.base, None,
            "cost basis collapses to no one commodity"
        );
    }

    /// Unvalued, the stock is 10 STK; the identity still holds because the
    /// valuation-adjustment line books the cost residue instead.
    #[test]
    fn unvalued_keeps_share_counts() {
        let report = grouped(Valuation::None, Some(3), &BTreeMap::new());
        assert_eq!(
            group(&report, 0, INVESTMENTS_GROUP).total,
            mixed(&[("STK", 10, 0)])
        );
        assert_eq!(report.check, MixedAmount::new());
        assert!(report.meta.unpriced.is_empty(), "nothing is valued at all");
    }

    /// Group and section totals are summed over MEMBERS, so no total may move
    /// with `depth` — only the rows may (RPT-1/RPT-4).
    #[test]
    fn totals_are_depth_independent() {
        let baseline = grouped(Valuation::Market, None, &BTreeMap::new());
        for depth in DEPTHS {
            let report = grouped(Valuation::Market, depth, &BTreeMap::new());
            assert_eq!(
                report.net_worth, baseline.net_worth,
                "net worth at {depth:?}"
            );
            assert_eq!(report.check, baseline.check, "check at {depth:?}");
            for (section, want) in report.sections.iter().zip(&baseline.sections) {
                assert_eq!(
                    section.total, want.total,
                    "{} at depth {depth:?}",
                    section.title
                );
                assert_eq!(
                    section
                        .groups
                        .iter()
                        .map(|g| (g.name.clone(), g.total.clone()))
                        .collect::<Vec<_>>(),
                    want.groups
                        .iter()
                        .map(|g| (g.name.clone(), g.total.clone()))
                        .collect::<Vec<_>>(),
                    "{} groups at depth {depth:?}",
                    section.title
                );
            }
        }
        // ... and the rows really do move, so the test above is not vacuous.
        // Unclipped, the cash group is its one account; at depth 2 it folds
        // into `assets:bank`, carrying only this group's money.
        let accounts = |report: &BalanceSheetReport| -> Vec<String> {
            report.sections[0]
                .groups
                .iter()
                .flat_map(|g| g.members.keys().cloned())
                .collect()
        };
        assert_eq!(
            group(&baseline, 0, CASH_GROUP)
                .members
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["assets:bank:checking"]
        );
        assert_eq!(
            accounts(&grouped(Valuation::Market, Some(2), &BTreeMap::new())),
            ["assets:bank", "assets:broker"]
        );
        assert!(
            grouped(Valuation::Market, Some(0), &BTreeMap::new()).sections[0]
                .groups
                .iter()
                .all(|g| g.members.is_empty()),
            "depth 0 is totals-only"
        );
    }

    /// A `bsgroup:` tag overrides every inferred signal, including the Cash type
    /// that would otherwise claim `assets:bank:checking`.
    #[test]
    fn a_bsgroup_tag_overrides_the_inferred_group() {
        let tagged: BTreeMap<String, String> = [
            ("assets:bank".to_string(), "Operating cash".to_string()),
            ("assets:broker".to_string(), "Portfolio".to_string()),
        ]
        .into_iter()
        .collect();
        let report = grouped(Valuation::Market, Some(3), &tagged);
        assert_eq!(
            report.sections[0]
                .groups
                .iter()
                .map(|g| (g.name.as_str(), g.source))
                .collect::<Vec<_>>(),
            // Both tagged, so both sort alphabetically after the built-ins.
            [
                ("Operating cash", GroupSource::Tag),
                ("Portfolio", GroupSource::Tag),
            ]
        );
        // Regrouping must not move a single number.
        let untagged = grouped(Valuation::Market, Some(3), &BTreeMap::new());
        assert_eq!(report.sections[0].total, untagged.sections[0].total);
        assert_eq!(report.check, MixedAmount::new());
    }

    /// A commodity with no `P` directive is left as a share count on the row —
    /// never dropped — and named in `meta.unpriced`.
    #[test]
    fn unpriced_commodities_stay_visible_and_are_reported() {
        let report = balance_sheet_grouped(
            &grouped_sample(),
            &[], // no prices at all: STK cannot be valued
            &BsOpts {
                as_of: "2026-07-01",
                depth: Some(3),
                value: Valuation::Market,
                value_in: Some(c("$")),
            },
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.meta.unpriced, vec![c("STK")]);
        assert_eq!(
            group(&report, 0, INVESTMENTS_GROUP).total,
            mixed(&[("STK", 10, 0)]),
            "the shares stay on the row rather than vanishing"
        );
        assert_eq!(report.check, MixedAmount::new());
    }

    /// An untypeable account belongs to NO section, so the three boxes really
    /// do not add up — and the check says so instead of hiding it.
    #[test]
    fn check_flags_an_account_that_lands_in_no_section() {
        let mut txns = grouped_sample();
        txns.push(txn(
            5,
            "2026-05-01",
            vec![
                ("mystery:pot", vec![usd(5000)]),
                ("assets:bank:checking", vec![usd(-5000)]),
            ],
        ));
        let report = balance_sheet_grouped(
            &txns,
            &stk_prices(),
            &BsOpts {
                as_of: "2026-07-01",
                depth: Some(3),
                value: Valuation::Cost,
                value_in: None,
            },
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.check, usd_ma(-5000));
        assert!(
            !report.balanced,
            "an unclassifiable account is 50 dollars, not dust — RPT-1 must still fire"
        );
    }

    // ---- the balanced verdict --------------------------------------------

    /// $10,000 of opening cash, then `1.234 STK @ $302.4567` — a cost of
    /// `$373.2315678` — settled with `cash_cents` of cash.
    ///
    /// The cash leg can only be written to the cent, so the five surplus digits
    /// the multiplication produced cannot be cancelled by anything a journal is
    /// able to say. They are real and exact: hledger's own `bal -B` carries the
    /// same `$0.0015678` (verified against 1.52, forced to eight decimals with
    /// `-c '$1000.00000000'`) and merely hides it behind two-decimal display,
    /// while `hledger check` passes because its balance test tolerates half a
    /// unit at the precision the entry was WRITTEN at.
    ///
    /// This shape is what made a valid journal report "assets − liabilities −
    /// equity should be zero, but it is $0.00227970".
    fn dusty(cash_cents: i128) -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2026-01-01",
                vec![
                    ("assets:bank:checking", vec![usd(1_000_000)]),
                    ("equity:opening", vec![usd(-1_000_000)]),
                ],
            ),
            txn(
                2,
                "2026-02-01",
                vec![
                    (
                        "assets:broker:stk",
                        vec![at_unit("STK", 1234, 3, amount("$", 3_024_567, 4))],
                    ),
                    ("assets:bank:checking", vec![usd(cash_cents)]),
                ],
            ),
        ]
    }

    fn dust_report(txns: &[Transaction]) -> BalanceSheetReport {
        balance_sheet_grouped(
            txns,
            &[],
            &BsOpts {
                as_of: "2026-07-01",
                depth: None,
                value: Valuation::Cost,
                value_in: None,
            },
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .expect("grouped balance sheet")
    }

    #[test]
    fn sub_cent_cost_dust_is_balanced_but_still_reported_exactly() {
        let report = dust_report(&dusty(-37_323));
        assert_eq!(
            report.check,
            mixed(&[("$", 15678, 7)]),
            "the exact residual is preserved for display"
        );
        assert!(!report.check.is_zero(), "and it really is non-zero");
        assert!(
            report.balanced,
            "$0.0015678 is under one cent, so it cannot be a posting"
        );
    }

    /// The boundary is the wider of one written unit and one hundredth. The
    /// dollar postings here are written to two places, so both readings give the
    /// same `$0.01`, and two ADJACENT cents of settlement straddle it.
    #[test]
    fn one_unit_of_the_commoditys_own_precision_is_the_boundary() {
        // Settled a cent high: still dust, and the largest residual that is.
        let just_under = dust_report(&dusty(-37_324));
        assert_eq!(just_under.check, mixed(&[("$", -84_322, 7)]));
        assert!(just_under.balanced, "$0.0084322 < $0.01");

        // The next cent the other way: $0.0115678, which a posting could carry.
        let just_over = dust_report(&dusty(-37_322));
        assert_eq!(just_over.check, mixed(&[("$", 115_678, 7)]));
        assert!(!just_over.balanced, "$0.0115678 >= $0.01");
    }

    /// **Regression.** Writing dollars more finely than the cent must not tighten
    /// the threshold. This is the shape that made the shipped warning fire on a
    /// journal hledger accepts: the extra entry balances exactly, so it moves the
    /// PRECISION without moving the residual by a digit, and the report flipped
    /// to "not balanced" anyway. `fixtures/reports/bs-cent-floor.journal` is the
    /// same story end to end.
    #[test]
    fn a_finer_written_precision_cannot_tighten_the_threshold_below_a_cent() {
        for places in [3, 4, 8] {
            let mut txns = dusty(-37_323);
            txns.push(txn(
                3,
                "2026-03-01",
                vec![
                    ("assets:bank:checking", vec![amount("$", 1234, places)]),
                    ("equity:opening", vec![amount("$", -1234, places)]),
                ],
            ));
            let report = dust_report(&txns);
            assert_eq!(
                report.check,
                mixed(&[("$", 15678, 7)]),
                "same residual at {places} places"
            );
            assert!(
                report.balanced,
                "$0.0015678 is under a cent whatever else the journal writes \
                 ({places} places)"
            );
        }
    }

    /// A precision table claiming `places` for `$` and knowing nothing else.
    fn dollars_written_at(places: u32) -> WrittenPrecision {
        WrittenPrecision {
            posted: [(c("$"), places)].into_iter().collect(),
            costed: BTreeMap::new(),
        }
    }

    /// The whole rule, tabulated: `tolerance = max(10^-p, 0.01)`, strictly.
    ///
    /// Both halves matter. A commodity written COARSELY keeps its wider
    /// threshold — whole shares are not denominated in cents, which is why the
    /// floor is a floor and not a replacement. A commodity written FINELY is
    /// lifted to a cent and no further.
    #[test]
    fn the_tolerance_is_the_wider_of_one_written_unit_and_one_hundredth() {
        // (places written, places the threshold actually lands at)
        for (written, threshold) in [(0, 0), (1, 1), (2, 2), (3, 2), (4, 2), (8, 2)] {
            let precision = dollars_written_at(written);
            // Residuals stated at a scale finer than either, so "one ulp under"
            // is expressible for every row.
            let unit = 10_i128.pow(9 - threshold);
            assert!(
                is_balanced(&mixed(&[("$", unit - 1, 9)]), &precision),
                "one ulp under the threshold, p={written}"
            );
            assert!(
                !is_balanced(&mixed(&[("$", unit, 9)]), &precision),
                "exactly the threshold is NOT dust, p={written}"
            );
        }
    }

    /// A cost annotation must NOT set the tolerance. `$302.4567` is four places,
    /// but it is a price, not a posting — measuring dollars against it would
    /// re-flag the very dust that multiplying by it created.
    #[test]
    fn a_cost_annotations_places_do_not_tighten_the_tolerance() {
        let precision = WrittenPrecision::scan(&dusty(-37_323), "2026-07-01");
        assert_eq!(precision.of(&c("$")), 2, "from the cash postings");
        assert_eq!(precision.of(&c("STK")), 3);
        assert_eq!(
            precision.costed.get(&c("$")).copied(),
            Some(4),
            "the price's own places are recorded, just not used here"
        );
        // A commodity the window never mentions falls back to whole units.
        assert_eq!(precision.of(&c("NOPE")), 0);
    }

    /// Postings after `as_of` are not summed into `check`, so they must not set
    /// its tolerance either. Asserted on the scan rather than on the verdict:
    /// past two places the floor makes the difference invisible to `balanced`,
    /// but the scan is what a coarser commodity's threshold still rides on.
    #[test]
    fn the_precision_scan_respects_the_as_of_window() {
        let mut txns = dusty(-37_323);
        txns.push(txn(
            3,
            "2026-12-01",
            vec![
                ("assets:bank:checking", vec![amount("$", 1234, 3)]),
                ("equity:opening", vec![amount("$", -1234, 3)]),
            ],
        ));
        assert_eq!(
            WrittenPrecision::scan(&txns, "2026-07-01").of(&c("$")),
            2,
            "December's third place is out of the window"
        );
    }

    /// **The hypothesis this refutes.** A reverse price edge makes `PriceGraph`
    /// divide, and `1/3` does not terminate, so the rate is rounded. That still
    /// cannot leave residue in `check`: the three sections partition exactly the
    /// map the valuation adjustment sums, `Dec` addition is exact, and
    /// multiplication by the one rounded rate distributes over it — so valuing
    /// per account and summing equals valuing the sum, term for term.
    ///
    /// Here EUR is priced in `$` and STK is priced in EUR at a third of a EUR,
    /// so valuing STK into `$` needs a two-hop chain, and the dollar leg has to
    /// be valued through the REVERSE of the EUR price.
    #[test]
    fn a_rounded_cross_rate_leaves_no_residue() {
        let txns = vec![
            txn(
                1,
                "2026-01-01",
                vec![
                    ("assets:bank:checking", vec![usd(1_000_000)]),
                    ("equity:opening", vec![usd(-1_000_000)]),
                ],
            ),
            txn(
                2,
                "2026-02-01",
                vec![
                    ("assets:broker:stk", vec![at("STK", 7, 0, 30_000)]),
                    ("assets:bank:checking", vec![usd(-210_000)]),
                ],
            ),
            txn(
                3,
                "2026-03-01",
                vec![
                    ("assets:bank:eur", vec![at("EUR", 100_000, 2, 117)]),
                    ("assets:bank:checking", vec![usd(-117_000)]),
                ],
            ),
        ];
        let prices = vec![
            // 1 EUR = $1.17, whose reciprocal (0.8547008547…) does not terminate.
            price("2026-06-30", "EUR", amount("$", 117, 2)),
            // 1 STK = 1/3 EUR, so STK → $ is a two-hop chain over a rate that
            // cannot be written exactly at any precision.
            price("2026-06-30", "STK", amount("EUR", 3_333_333_333, 10)),
        ];
        for value in [Valuation::Market, Valuation::Cost, Valuation::None] {
            for value_in in [None, Some(c("$")), Some(c("EUR")), Some(c("STK"))] {
                let report = balance_sheet_grouped(
                    &txns,
                    &prices,
                    &BsOpts {
                        as_of: "2026-07-01",
                        depth: None,
                        value,
                        value_in: value_in.clone(),
                    },
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                )
                .unwrap();
                assert_eq!(
                    report.check,
                    MixedAmount::new(),
                    "check at {value:?} into {value_in:?} — valuation cannot leave dust"
                );
                assert!(report.balanced);
            }
        }
    }

    #[test]
    fn under_one_unit_is_strict_and_survives_extreme_scales() {
        // Two places: a cent is the unit.
        assert!(under_one_unit(Dec::new(999_999, 8), 2)); // $0.00999999
        assert!(!under_one_unit(Dec::new(1_000_000, 8), 2)); // exactly $0.01
        assert!(under_one_unit(Dec::new(0, 8), 2));
        // Whole units (a share count): anything fractional is dust, 1 is not.
        assert!(under_one_unit(Dec::new(9999, 4), 0));
        assert!(!under_one_unit(Dec::new(10_000, 4), 0));
        // Residual COARSER than the commodity's precision: only exact zero.
        assert!(under_one_unit(Dec::new(0, 0), 2));
        assert!(!under_one_unit(Dec::new(1, 0), 2));
        assert!(!under_one_unit(Dec::new(-1, 1), 2));
        // Past i128's reach, one unit exceeds every representable mantissa.
        assert!(under_one_unit(Dec::new(i128::MAX, 60), 2));
        assert!(under_one_unit(Dec::new(i128::MIN, 60), 2));
    }

    // ---- outline rows ---------------------------------------------------

    /// Two banks with checking and savings each; bank A also takes postings
    /// of its own; a `Reserves` group that spans two subtrees.
    fn banks() -> Vec<Transaction> {
        [
            ("2026-01-02", "assets:bank:a", 5_000),
            ("2026-01-02", "assets:bank:a:checking", 100_000),
            ("2026-01-02", "assets:bank:a:savings", 200_000),
            ("2026-01-02", "assets:bank:b:checking", 300_000),
            ("2026-01-02", "assets:bank:b:savings", 400_000),
            ("2026-01-02", "assets:bank:b:reserve", 50_000),
            ("2026-01-02", "assets:broker:mm", 60_000),
            ("2026-03-02", "assets:broker:cd", 70_000),
        ]
        .into_iter()
        .zip(1..)
        .map(|((date, account, cents), index)| {
            txn(
                index,
                date,
                vec![
                    (account, vec![usd(cents)]),
                    ("equity:opening", vec![usd(-cents)]),
                ],
            )
        })
        .collect()
    }

    fn bank_groups() -> BTreeMap<String, String> {
        [
            ("assets:bank", "Cash"),
            ("assets:bank:b:reserve", "Reserves"),
            ("assets:broker", "Reserves"),
        ]
        .into_iter()
        .map(|(account, name)| (account.to_string(), name.to_string()))
        .collect()
    }

    fn bank_names() -> BTreeMap<String, String> {
        [("assets:bank:a", "Bank A"), ("assets:bank:b", "Bank B")]
            .into_iter()
            .map(|(account, name)| (account.to_string(), name.to_string()))
            .collect()
    }

    fn bank_opts(as_of: &str) -> BsOpts<'_> {
        BsOpts {
            as_of,
            depth: None,
            value: Valuation::Cost,
            value_in: None,
        }
    }

    fn bank_sheet() -> BalanceSheetReport {
        balance_sheet_grouped(
            &banks(),
            &[],
            &bank_opts("2026-12-31"),
            &BTreeMap::new(),
            &bank_groups(),
            &BTreeMap::new(),
        )
        .expect("grouped balance sheet")
    }

    /// `"<indent><marker> <label> <amount>"`; headings print no amount.
    fn lines<A>(rows: &[BsRow<A>], amount: impl Fn(&A) -> String) -> Vec<String> {
        rows.iter()
            .map(|row| {
                let indent = "  ".repeat(row.level);
                match row.kind {
                    OutlineKind::Heading => format!("{indent}# {}", row.label),
                    OutlineKind::Account => {
                        format!("{indent}- {} {}", row.label, amount(&row.amount))
                    }
                    OutlineKind::Other => {
                        format!("{indent}~ {} {}", row.label, amount(&row.amount))
                    }
                    OutlineKind::Total => {
                        format!("{indent}= {} {}", row.label, amount(&row.amount))
                    }
                }
            })
            .collect()
    }

    fn cents(ma: &MixedAmount) -> String {
        // Every figure here is whole cents, written at two places.
        ma.get(&c("$")).map_or_else(
            || "-".to_string(),
            |q| {
                assert_eq!(q.places, 2, "{q:?}");
                format!("{}.{:02}", q.mantissa / 100, q.mantissa % 100)
            },
        )
    }

    #[test]
    fn two_banks_read_as_banks_with_their_accounts() {
        let sheet = bank_sheet();
        let cash = group(&sheet, 0, "Cash");
        assert_eq!(
            lines(&cash.rows(&bank_names()).unwrap(), cents),
            [
                "# Bank A",
                "  ~ Bank A (other) 50.00",
                "  - Checking 1000.00",
                "  - Savings 2000.00",
                "# Bank B",
                "  - Checking 3000.00",
                "  - Savings 4000.00",
            ]
        );
        // Without `name:` the code-like segment is the label.
        let unnamed = cash.rows(&BTreeMap::new()).unwrap();
        assert_eq!(
            unnamed
                .iter()
                .filter(|row| row.kind == OutlineKind::Heading)
                .map(|row| (row.label.as_str(), row.account.as_str()))
                .collect::<Vec<_>>(),
            [("A", "assets:bank:a"), ("B", "assets:bank:b")]
        );
        // A heading carries its subtree's sum (never printed); the group
        // total is unchanged and equals the non-heading rows.
        assert_eq!(cents(&unnamed[0].amount), "3050.00");
        assert_eq!(cents(&cash.total), "10050.00");
    }

    #[test]
    fn a_cross_subtree_group_heads_only_shared_ancestors() {
        let sheet = bank_sheet();
        assert_eq!(
            lines(
                &group(&sheet, 0, "Reserves").rows(&bank_names()).unwrap(),
                cents
            ),
            // `assets:bank:b:reserve` has no sibling in this group, so its
            // chain collapses into it, labelled with the chain's first level
            // (`assets:bank`); Bank B's own name is not borrowed.
            [
                "- Bank · Reserve 500.00",
                "# Broker",
                "  - Cd 700.00",
                "  - Mm 600.00"
            ]
        );
    }

    /// `banks()` plus two closures: `assets:bank:b:old` opens and closes in
    /// January, `assets:broker:mm` is emptied in February.
    fn banks_with_closed_accounts() -> Vec<Transaction> {
        let closures = [
            ("2026-01-05", "assets:bank:b:old", 10_000),
            ("2026-01-20", "assets:bank:b:old", -10_000),
            ("2026-02-15", "assets:broker:mm", -60_000),
        ];
        banks()
            .into_iter()
            .chain(
                closures
                    .into_iter()
                    .zip(100..)
                    .map(|((date, account, cents), index)| {
                        txn(
                            index,
                            date,
                            vec![
                                (account, vec![usd(cents)]),
                                ("equity:opening", vec![usd(-cents)]),
                            ],
                        )
                    }),
            )
            .collect()
    }

    /// A closed account is not listed: zero on a single date, zero in EVERY
    /// column of a pivot. Zero in only some columns keeps it.
    #[test]
    fn zero_accounts_are_not_listed() {
        let journal = banks_with_closed_accounts();
        let sheet = balance_sheet_grouped(
            &journal,
            &[],
            &bank_opts("2026-12-31"),
            &BTreeMap::new(),
            &bank_groups(),
            &BTreeMap::new(),
        )
        .unwrap();
        // `mm` is zero: the Broker heading it earned goes with it.
        assert_eq!(
            lines(
                &group(&sheet, 0, "Reserves").rows(&BTreeMap::new()).unwrap(),
                cents
            ),
            ["- Bank · Reserve 500.00", "- Broker · Cd 700.00"]
        );
        assert!(
            group(&sheet, 0, "Cash")
                .rows(&bank_names())
                .unwrap()
                .iter()
                .all(|row| row.account != "assets:bank:b:old")
        );

        let ends = ["2026-01-31".to_string(), "2026-03-31".to_string()];
        let reports = balance_sheet_columns(
            &journal,
            &[],
            &bank_opts("2026-03-31"),
            &ends,
            &BTreeMap::new(),
            &bank_groups(),
            &BTreeMap::new(),
        )
        .unwrap();
        let pivot = pivot_balance_sheets(&reports, &bank_names()).unwrap();
        let rows_of = |name: &str| {
            let group = pivot.sections[0]
                .groups
                .iter()
                .find(|g| g.name == name)
                .unwrap();
            lines(&group.rows, |figures: &Vec<MixedAmount>| {
                figures.iter().map(cents).collect::<Vec<_>>().join("|")
            })
        };
        // `mm` had money in January, so it stays; `old` never did at a column end.
        assert_eq!(
            rows_of("Reserves"),
            [
                "- Bank · Reserve 500.00|500.00",
                "# Broker",
                "  - Cd -|700.00",
                "  - Mm 600.00|-",
            ]
        );
        assert!(rows_of("Cash").iter().all(|line| !line.contains("Old")));
    }

    /// The pivot lays ONE outline over every column's members, so a member
    /// that only appears later gives every column the same rows.
    #[test]
    fn the_pivot_shares_one_outline_across_columns() {
        let ends = ["2026-01-31".to_string(), "2026-03-31".to_string()];
        let reports = balance_sheet_columns(
            &banks(),
            &[],
            &bank_opts("2026-03-31"),
            &ends,
            &BTreeMap::new(),
            &bank_groups(),
            &BTreeMap::new(),
        )
        .unwrap();
        // In January the Reserves group is one broker account and one bank
        // account: no Broker heading yet.
        assert_eq!(
            lines(
                &group(&reports[0], 0, "Reserves")
                    .rows(&BTreeMap::new())
                    .unwrap(),
                cents
            ),
            ["- Bank · Reserve 500.00", "- Broker · Mm 600.00"]
        );
        let pivot = pivot_balance_sheets(&reports, &bank_names()).unwrap();
        let reserves = pivot.sections[0]
            .groups
            .iter()
            .find(|g| g.name == "Reserves")
            .unwrap();
        assert_eq!(
            lines(&reserves.rows, |figures: &Vec<MixedAmount>| figures
                .iter()
                .map(cents)
                .collect::<Vec<_>>()
                .join("|")),
            [
                "- Bank · Reserve 500.00|500.00",
                "# Broker",
                "  - Cd -|700.00",
                "  - Mm 600.00|600.00"
            ]
        );
    }
}
