//! Native (non-hledger) report + budget endpoints.
//!
//! These routes expose the golden-verified `ledgeline_core::reports` engine over
//! HTTP for the SPA. Unlike the Phase-2 wire endpoints (whose bodies are
//! precomputed once from the journal), reports depend on request query params, so
//! they are computed per request from the parsed journal held in [`AppState`].
//!
//! The JSON contract is the engine's own native shape (NOT hledger's), designed
//! to map 1:1 onto `web/src/lib/reports/types.ts`:
//! - `Dec` → `{"mantissa": <string>, "places": <number>}`. The mantissa is
//!   STRING-encoded (decoded via `BigInt` on the SPA): unlike parsed amounts,
//!   COMPUTED values (e.g. holdings `marketValue = shares × price`, non-
//!   normalized) can exceed the JS safe-integer range, so a JSON number would
//!   silently lose precision.
//! - `MixedAmount` → `{"<commodity>": <Dec>, …}` (TS `Map<string, Dec>`), with
//!   zero commodities dropped (the additive-identity contract).
//! - `SectionedReport`/`PeriodReport`/`BudgetReport` use camelCase keys matching
//!   the TS interfaces (`grandTotal`, `asOf`, …).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::{Query, State};
use ledgeline_core::Dec;
use ledgeline_core::holdings::{
    AccountCommodities, AnchorHorizon, ClosedPosition, Holding, HoldingPrice, HoldingsPoint,
    HoldingsReport, HoldingsScope, HoldingsSeries, HoldingsTotals, HoldingsWarning, OtherHolding,
    OtherHoldingsReport, OtherHoldingsTotals, OtherHoldingsWarning, OtherInputs, OtherWarningKind,
    PriceSource, ReturnIncome, ReturnRange, ScopeMode, SeriesWindow, ValueRange, WarningKind,
    anchor_range, anchor_window, auto_interval, first_holding_date_with, last_held_dates_with,
    return_anchor_range, series_count,
};
use ledgeline_core::holdings::{
    CurrencyTotals, HoldingsFlows, HoldingsView, ShownHoldings, ShownOtherHoldings, ShownSeries,
    shown_holdings, shown_holdings_series, shown_other_holdings, shown_other_holdings_series,
};
use ledgeline_core::model::{Commodity, Journal};
use ledgeline_core::price_table::PriceSet;
use ledgeline_core::reports::outline::{OutlineKind, account_names};
use ledgeline_core::reports::periods;
use ledgeline_core::reports::periods::MAX_BUCKETS;
use ledgeline_core::reports::prices::{PriceLayer, PriceStack};
use ledgeline_core::reports::{
    Amounts, BalanceSheetColumns, BalanceSheetReport, BarLabel, BsColumnGroup, BsColumnRow,
    BsColumnSection, BsColumnSubsection, BsGroup, BsRow, BsSection, BsSectionKind, BsSubsection,
    BsTerm, BucketSpan, BudgetBar, BudgetCell, BudgetGaps, BudgetHealth, BudgetOpts, BudgetReport,
    BudgetRow, BudgetSection, BudgetSectionKind, BudgetSummary, Cadence, CashFlowStatement,
    CfLineSource, CfOpts, CfTags, ChangeKind, ChangeRow, Columns, CommodityCost, CommodityFilter,
    Conversion, Converted, CostOfLiving, DEFAULT_EXCLUDE_DESC, DateRange, FlowGraph, FlowLink,
    FlowNode, FlowOpts, FlowReport, FlowSide, FromCost, GapRow, Goals, GroupSource, IS_GROUP_TAG,
    IncomeStatementReport, InsightsOpts, InsightsPeriod, InsightsReport, Interval, InvestmentPerf,
    IsGroup, IsOpts, IsRow, IsSection, IsSectionKind, IsSubtotal, IsSubtotalKind, LabelKind,
    MetricDelta, MixedAmount, Money, MoverRow, NetWorthOpts, PayeeRow, PerfPoint, PeriodReport,
    PeriodRow, ReportCommodities, ReportError, ReportMeta, ReportPrices, ReportRow, RowKind,
    Section, SectionedReport, ShowIn, Subscription, SubscriptionOpts, SubscriptionsReport, TopTxn,
    Valuation, account_decls, account_report_converted, account_sections, balance_sheet,
    balance_sheet_columns_converted, balance_sheet_converted, budget_gaps_converted,
    budget_report_converted, budget_summary, declared_groups, declared_types,
    detect_subscriptions_converted, gap_totals, income_statement,
    income_statement_columns_converted, income_statement_converted,
    income_statement_flows_converted, insights_converted, pivot_balance_sheets, range_buckets,
    range_goals,
};
use ledgeline_core::reports::{
    BillingCustomers, Bridge, BridgeCustomers, COVERAGE_MIN_DEFAULT, CustomerMove, CustomerRow,
    DIMENSION_KEYS_DEFAULT, HiddenReason, RunwayBasis, SaasAvailability, SaasMonth, SaasOpts,
    SaasPeriodMetrics, SaasReport, SegmentBreakdown, TOP_N_DEFAULT, saas_metrics_of,
};
use ledgeline_core::reports::{
    account_matches, cash_flow_statement_converted, net_worth_converted,
};
use ledgeline_core::scope::{Entries, Scope};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::error::AppError;
use crate::filter_api::{Answer, Asked, FilterNote, FilterQuery, Reading, WholeOnly, filtered};

/// What Holdings says of a filter it can't follow, or can only in part.
const HOLDINGS_WHOLE: WholeOnly = WholeOnly {
    single_transactions: "This filter picks single transactions, and a holding needs all of them.",
    tagged_entries: "Some single transactions carry this tag too. A holding needs all of its \
                     transactions, so only the accounts and stocks with the tag are counted here.",
};
/// The same for Budget.
const BUDGET_WHOLE: WholeOnly = WholeOnly {
    single_transactions: "This filter picks single transactions, and a budget goal is for a whole account.",
    tagged_entries: "Some single transactions carry this tag too. What they spent is counted, but \
                     only the goals of accounts with the tag are shown.",
};

/// Account-depth clamp default (mirrors `ReportParams` in `web/.../params.ts`).
const DEFAULT_DEPTH: usize = 2;
/// Lookback bucket-count default (mirrors `ReportParams`).
const DEFAULT_COUNT: usize = 12;

// ===========================================================================
// Wire representation of the report result types
// ===========================================================================
//
// EVERY `Wire*` struct below carries `#[serde(rename_all = "camelCase")]`,
// including the ones whose fields are all single-word today and for which the
// attribute is therefore a no-op (DRY-3). It is deliberately unconditional: the
// SPA mirror in `web/src/lib/api/nativeDecode.ts` is hand-written and spells
// every key camelCase, so a struct without the attribute is a trap that springs
// the first time somebody adds a multi-word field — serde would emit
// `first_seen`, the decoder would read `firstSeen`, and (for a money field) the
// SPA would render `$0.00` with no error on either side. Adding it everywhere
// costs nothing and removes the trap rather than documenting it.
//
// The `fixtures/native/v1/` goldens (`just snapshot-native`) are the other half
// of that guard: they pin the actual bytes, and are replayed by
// `tests/native_wire_golden.rs` and decoded by `nativeDecode.test.ts`, so a
// renamed field fails on both sides instead of silently zeroing a report.

/// A commodity-keyed bag of exact quantities → the SPA `Map<string, Dec>`. Zero
/// commodities are dropped, matching the engine's zero-free result contract.
///
/// A plain function rather than a `From` impl: both `BTreeMap` and
/// [`MixedAmount`] are foreign types, so the orphan rule forbids the impl.
/// The report wire's exact decimal: `ledgeline_core::edit_wire::WireDec`.
pub(crate) use ledgeline_core::edit_wire::WireDec;

pub(crate) type WireMixed = BTreeMap<String, WireDec>;

pub(crate) fn wire_mixed(ma: &MixedAmount) -> WireMixed {
    ma.iter()
        .filter(|(_, dec)| !dec.is_zero())
        .map(|(commodity, dec)| (commodity.0.clone(), WireDec::from(*dec)))
        .collect()
}

/// One row of a sectioned report.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireReportRow {
    account: String,
    depth: usize,
    own: WireMixed,
    inclusive: WireMixed,
}

impl From<&ReportRow> for WireReportRow {
    fn from(row: &ReportRow) -> Self {
        Self {
            account: row.account.clone(),
            depth: row.depth,
            own: wire_mixed(&row.own),
            inclusive: wire_mixed(&row.inclusive),
        }
    }
}

/// A titled group of rows plus its subtree total.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSection {
    title: String,
    rows: Vec<WireReportRow>,
    total: WireMixed,
}

impl From<&Section> for WireSection {
    fn from(section: &Section) -> Self {
        Self {
            title: section.title.clone(),
            rows: section.rows.iter().map(WireReportRow::from).collect(),
            total: wire_mixed(&section.total),
        }
    }
}

/// Balance sheet / income statement.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSectionedReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    as_of: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    sections: Vec<WireSection>,
    grand_total: WireMixed,
}

impl From<&SectionedReport> for WireSectionedReport {
    fn from(report: &SectionedReport) -> Self {
        Self {
            as_of: report.as_of.clone(),
            from: report.from.clone(),
            to: report.to.clone(),
            sections: report.sections.iter().map(WireSection::from).collect(),
            grand_total: wire_mixed(&report.grand_total),
        }
    }
}

// ---------------------------------------------------------------------------
// Grouped balance sheet
// ---------------------------------------------------------------------------

/// One collapsible group. `source` names the resolution step that chose it, so
/// the UI can explain a grouping the user did not ask for.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsGroup {
    name: String,
    /// `"tag" | "type" | "commodity" | "segment" | "computed"`.
    source: &'static str,
    /// `"current" | "noncurrent"`, or null when the split is off (and always
    /// null for the synthetic equity lines).
    term: Option<&'static str>,
    /// The group's outline rows. Empty for the `computed` lines,
    /// which stand for no accounts.
    rows: Vec<WireBsRow<WireMixed>>,
    total: WireMixed,
}

impl WireBsGroup {
    fn new(group: &BsGroup, names: &BTreeMap<String, String>) -> Result<Self, ReportError> {
        Ok(Self {
            name: group.name.clone(),
            term: group.term.map(BsTerm::code),
            source: group_source(group.source),
            rows: group.rows(names)?.iter().map(WireBsRow::from).collect(),
            total: wire_mixed(&group.total),
        })
    }
}

/// One outline row of a balance sheet group:
/// `{kind, label, account, level, amount}`. `amount` is one figure on the
/// single-date sheet and one per column on the multi-column one; a `heading`'s
/// is its subtree's sum and is not for display.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsRow<A> {
    /// `"heading" | "account" | "other"`.
    kind: &'static str,
    label: String,
    /// The full account path: hover text and the journal drill-down.
    account: String,
    level: usize,
    amount: A,
}

impl From<&BsRow<MixedAmount>> for WireBsRow<WireMixed> {
    fn from(row: &BsRow<MixedAmount>) -> Self {
        Self {
            kind: outline_kind(row.kind),
            label: row.label.clone(),
            account: row.account.clone(),
            level: row.level,
            amount: wire_mixed(&row.amount),
        }
    }
}

impl From<&BsColumnRow> for WireBsRow<Vec<WireMixed>> {
    fn from(row: &BsColumnRow) -> Self {
        Self {
            kind: outline_kind(row.kind),
            label: row.label.clone(),
            account: row.account.clone(),
            level: row.level,
            amount: row.amount.iter().map(wire_mixed).collect(),
        }
    }
}

/// The one `GroupSource` → wire spelling, shared by both grouped statements so
/// a `tag` on the balance sheet cannot become a `tagged` on the P&L.
fn group_source(source: GroupSource) -> &'static str {
    match source {
        GroupSource::Tag => "tag",
        GroupSource::Type => "type",
        GroupSource::Commodity => "commodity",
        GroupSource::Segment => "segment",
        GroupSource::Computed => "computed",
    }
}

/// The one `OutlineKind` → wire spelling, shared by every statement that
/// sends outline rows: P&L, Cash Flow and Balance Sheet.
fn outline_kind(kind: OutlineKind) -> &'static str {
    match kind {
        OutlineKind::Heading => "heading",
        OutlineKind::Account => "account",
        OutlineKind::Other => "other",
        OutlineKind::Total => "total",
    }
}

/// One half of a box: `{term, heading, label, total}`. `term` is
/// `"current" | "noncurrent"`.
///
/// `heading` and `label` are engine-supplied strings rather than something the
/// SPA derives from `term`, because that mapping would then exist in the view
/// AND in the xlsx exporter — the two-copies shape DRY-3 is about.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsSubsection {
    term: &'static str,
    heading: String,
    label: String,
    total: WireMixed,
}

impl From<&BsSubsection> for WireBsSubsection {
    fn from(sub: &BsSubsection) -> Self {
        Self {
            term: sub.term.code(),
            heading: sub.heading.clone(),
            label: sub.label.clone(),
            total: wire_mixed(&sub.total),
        }
    }
}

/// One of the three boxes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsSection {
    /// `"assets" | "liabilities" | "equity"`.
    kind: &'static str,
    title: String,
    groups: Vec<WireBsGroup>,
    /// EMPTY when the journal declares no `bsterm:` — the adaptive guarantee, and
    /// what lets an untagged journal decode to exactly the report it did before
    /// the current/non-current split existed. Always empty for Equity.
    subsections: Vec<WireBsSubsection>,
    total: WireMixed,
}

impl WireBsSection {
    fn new(section: &BsSection, names: &BTreeMap<String, String>) -> Result<Self, ReportError> {
        Ok(Self {
            kind: bs_section_kind(section.kind),
            title: section.title.clone(),
            groups: section
                .groups
                .iter()
                .map(|group| WireBsGroup::new(group, names))
                .collect::<Result<_, _>>()?,
            subsections: section
                .subsections
                .iter()
                .map(WireBsSubsection::from)
                .collect(),
            total: wire_mixed(&section.total),
        })
    }
}

/// The one `BsSectionKind` → wire spelling, shared by the single-date and the
/// multi-column balance sheet.
fn bs_section_kind(kind: BsSectionKind) -> &'static str {
    match kind {
        BsSectionKind::Assets => "assets",
        BsSectionKind::Liabilities => "liabilities",
        BsSectionKind::Equity => "equity",
    }
}

/// The grouped, valued balance sheet. `check` is `{}` when the journal
/// balances; anything else is a real problem and the UI must show it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireBalanceSheetReport {
    as_of: String,
    /// The commodity everything is valued into — `null` on the cost and
    /// unvalued bases, neither of which collapses to a single commodity. Kept
    /// (not omitted) so the decoder always sees the key.
    base: Option<String>,
    /// The basis the numbers are on, echoed back from the request.
    value: &'static str,
    sections: Vec<WireBsSection>,
    net_worth: WireMixed,
    /// The EXACT `A − L − E` residual — what to show when `balanced` is false.
    /// Not the verdict: on a journal holding priced lots this is routinely a
    /// non-zero speck of cost-multiplication dust.
    check: WireMixed,
    /// The verdict. Every client renders its ✓/✗ from THIS, so the page, the
    /// workbook it exports and any other consumer cannot reach three different
    /// conclusions from one residual.
    balanced: bool,
    /// Always present here (unlike `WirePeriodReport`'s), because the balance
    /// sheet's unpriced banner keys off it on every request.
    meta: WireReportMeta,
    /// The Commodities control's choices (see [`WireCommodities`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    commodities: Option<WireCommodities>,
}

impl WireBalanceSheetReport {
    /// `value` is the request's own spelling, so the response says which basis
    /// produced the numbers it carries. `names` are the accounts' own `name:`
    /// tags, for the outline labels.
    fn new(
        report: &BalanceSheetReport,
        value: &'static str,
        names: &BTreeMap<String, String>,
    ) -> Result<Self, ReportError> {
        Ok(Self {
            as_of: report.as_of.clone(),
            base: report.base.as_ref().map(|base| base.0.clone()),
            value,
            sections: report
                .sections
                .iter()
                .map(|section| WireBsSection::new(section, names))
                .collect::<Result<_, _>>()?,
            net_worth: wire_mixed(&report.net_worth),
            check: wire_mixed(&report.check),
            balanced: report.balanced,
            meta: WireReportMeta::converted(&report.meta),
            commodities: None,
        })
    }
}

// ---------------------------------------------------------------------------
// Multi-column balance sheet
// ---------------------------------------------------------------------------
//
// The SAME tree as `WireBalanceSheetReport` — same keys at every level — with
// every figure (and `balanced`) an ARRAY, one entry per column. Pivoted once
// in the engine (`pivot_balance_sheets`), so a group that appears only in
// later columns reads `{}` in the earlier ones rather than being missing, and
// every client shows the same rows in the same order.

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsColumnGroup {
    name: String,
    source: &'static str,
    term: Option<&'static str>,
    rows: Vec<WireBsRow<Vec<WireMixed>>>,
    total: Vec<WireMixed>,
}

impl From<&BsColumnGroup> for WireBsColumnGroup {
    fn from(group: &BsColumnGroup) -> Self {
        Self {
            name: group.name.clone(),
            source: group_source(group.source),
            term: group.term.map(BsTerm::code),
            rows: group.rows.iter().map(WireBsRow::from).collect(),
            total: group.total.iter().map(wire_mixed).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsColumnSubsection {
    term: &'static str,
    heading: String,
    label: String,
    total: Vec<WireMixed>,
}

impl From<&BsColumnSubsection> for WireBsColumnSubsection {
    fn from(sub: &BsColumnSubsection) -> Self {
        Self {
            term: sub.term.code(),
            heading: sub.heading.clone(),
            label: sub.label.clone(),
            total: sub.total.iter().map(wire_mixed).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBsColumnSection {
    kind: &'static str,
    title: String,
    groups: Vec<WireBsColumnGroup>,
    subsections: Vec<WireBsColumnSubsection>,
    total: Vec<WireMixed>,
}

impl From<&BsColumnSection> for WireBsColumnSection {
    fn from(section: &BsColumnSection) -> Self {
        Self {
            kind: bs_section_kind(section.kind),
            title: section.title.clone(),
            groups: section.groups.iter().map(WireBsColumnGroup::from).collect(),
            subsections: section
                .subsections
                .iter()
                .map(WireBsColumnSubsection::from)
                .collect(),
            total: section.total.iter().map(wire_mixed).collect(),
        }
    }
}

/// A balance sheet at the end of each of several periods, side by side.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireBalanceSheetColumns {
    /// One per column, oldest → newest; each column is the sheet as of its
    /// `to`. The same spans the income statement and cash flow statement
    /// beside it carry, so the three line up column for column.
    columns: Vec<WireBucketSpan>,
    base: Option<String>,
    value: &'static str,
    sections: Vec<WireBsColumnSection>,
    net_worth: Vec<WireMixed>,
    check: Vec<WireMixed>,
    /// The engine's verdict, per column.
    balanced: Vec<bool>,
    meta: WireReportMeta,
    /// Reports only: the Commodities control's choices. Absent on a
    /// projection's sheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    commodities: Option<WireCommodities>,
}

impl WireBalanceSheetColumns {
    /// `spans` are the periods whose ends the columns were built at, in the
    /// same order.
    pub(crate) fn new(
        report: &BalanceSheetColumns,
        spans: &[BucketSpan],
        value: &'static str,
    ) -> Self {
        debug_assert_eq!(report.as_of.len(), spans.len());
        Self {
            columns: spans.iter().map(WireBucketSpan::from).collect(),
            base: report.base.as_ref().map(|base| base.0.clone()),
            value,
            sections: report
                .sections
                .iter()
                .map(WireBsColumnSection::from)
                .collect(),
            net_worth: report.net_worth.iter().map(wire_mixed).collect(),
            check: report.check.iter().map(wire_mixed).collect(),
            balanced: report.balanced.clone(),
            meta: WireReportMeta::from(&report.meta),
            commodities: None,
        }
    }

    /// The Reports sheet: [`Self::new`] with the convertible reports' meta and
    /// the Commodities control's choices.
    fn converted(
        report: &BalanceSheetColumns,
        spans: &[BucketSpan],
        value: &'static str,
        commodities: &ReportCommodities,
    ) -> Self {
        Self {
            meta: WireReportMeta::converted(&report.meta),
            commodities: Some(WireCommodities::from(commodities)),
            ..Self::new(report, spans, value)
        }
    }
}

// ---------------------------------------------------------------------------
// Grouped income statement
// ---------------------------------------------------------------------------

/// One figure per window. `prior` is ABSENT (not null) when `compare=none`, so
/// a client cannot mistake "not compared" for "the prior period was empty".
///
/// Interval mode ([`Columns`]) rides the same object: `values` carries one
/// figure per report bucket and `current` is their sum, the Total column — so
/// `current` always means "this line over the report's whole `[from, to]`, as
/// displayed". `values` is absent in Total mode, which keeps that mode's bytes
/// exactly as they were.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAmounts {
    current: WireMixed,
    #[serde(skip_serializing_if = "Option::is_none")]
    prior: Option<WireMixed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    values: Option<Vec<WireMixed>>,
}

impl From<&Amounts> for WireAmounts {
    fn from(amounts: &Amounts) -> Self {
        Self {
            current: wire_mixed(&amounts.current),
            prior: amounts.prior.as_ref().map(wire_mixed),
            values: None,
        }
    }
}

impl From<&Columns> for WireAmounts {
    fn from(columns: &Columns) -> Self {
        Self {
            current: wire_mixed(&columns.total),
            prior: None,
            values: Some(columns.values.iter().map(wire_mixed).collect()),
        }
    }
}

/// One report column's display facts (`periods` on every period report): its
/// key, its human label and its natural (unclamped) bounds — see
/// [`periods::period_info`]. Served so clients need not re-derive them from
/// the key's grammar.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePeriodInfo {
    key: String,
    label: String,
    start: String,
    end: String,
}

impl WirePeriodInfo {
    /// One entry per bucket key, in the report's order.
    pub(crate) fn all(buckets: &[String]) -> Vec<Self> {
        buckets
            .iter()
            .map(|key| {
                let info = periods::period_info(key);
                Self {
                    key: info.key,
                    label: info.label,
                    start: info.start,
                    end: info.end,
                }
            })
            .collect()
    }
}

/// One interval-mode column: its bucket key (for the header label) and the
/// inclusive dates it covers, clamped to the report's range.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBucketSpan {
    key: String,
    /// The key rendered for a person (`bucket_label`), e.g. `Jan 2026`.
    label: String,
    from: String,
    to: String,
}

impl From<&BucketSpan> for WireBucketSpan {
    fn from(span: &BucketSpan) -> Self {
        Self {
            key: span.key.clone(),
            label: periods::bucket_label(&span.key),
            from: span.from.clone(),
            to: span.to.clone(),
        }
    }
}

/// The window a set of `prior` figures covers, for the column header.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireDateRange {
    from: String,
    to: String,
}

impl From<&DateRange> for WireDateRange {
    fn from(range: &DateRange) -> Self {
        Self {
            from: range.from.clone(),
            to: range.to.clone(),
        }
    }
}

/// One outline row inside an expanded group: `kind` is
/// `"heading" | "account" | "other"`, `label` what to print, `level` the
/// indent within the group, `account` the full path for hover.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireIsRow {
    kind: &'static str,
    label: String,
    level: usize,
    account: String,
    depth: usize,
    amounts: WireAmounts,
    /// Present only with `budget=1`: see [`wire_budget`].
    #[serde(skip_serializing_if = "Option::is_none")]
    budget: Option<Option<WireMixed>>,
}

/// A Budget-column figure: ABSENT when the column is off, so
/// those bytes don't move, and `null` when the column is on but no goal sits
/// here. The same absent-vs-null split as `prior`/`buckets`: the report's
/// `netIncomeBudget` key is the switch.
fn wire_budget(budgeted: bool, budget: Option<&MixedAmount>) -> Option<Option<WireMixed>> {
    budgeted.then(|| budget.map(wire_mixed))
}

impl<A> From<&IsRow<A>> for WireIsRow
where
    for<'a> WireAmounts: From<&'a A>,
{
    fn from(row: &IsRow<A>) -> Self {
        Self {
            kind: outline_kind(row.kind),
            label: row.label.clone(),
            level: row.level,
            account: row.account.clone(),
            depth: row.depth,
            amounts: WireAmounts::from(&row.amounts),
            budget: None,
        }
    }
}

impl WireIsRow {
    fn new<A>(row: &IsRow<A>, budgeted: bool) -> Self
    where
        for<'a> WireAmounts: From<&'a A>,
    {
        Self {
            budget: wire_budget(budgeted, row.budget.as_ref()),
            ..Self::from(row)
        }
    }
}

/// One line of a box.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireIsGroup {
    name: String,
    /// `"tag" | "segment"` — this statement has no built-in groups, so the other
    /// three [`GroupSource`] spellings cannot occur here.
    source: &'static str,
    total: WireAmounts,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget: Option<Option<WireMixed>>,
    rows: Vec<WireIsRow>,
}

impl WireIsGroup {
    fn new<A>(group: &IsGroup<A>, budgeted: bool) -> Self
    where
        for<'a> WireAmounts: From<&'a A>,
    {
        Self {
            name: group.name.clone(),
            source: group_source(group.source),
            total: WireAmounts::from(&group.total),
            budget: wire_budget(budgeted, group.budget.as_ref()),
            rows: group
                .rows
                .iter()
                .map(|row| WireIsRow::new(row, budgeted))
                .collect(),
        }
    }
}

/// A subtotal ruled beneath the box it follows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireIsSubtotal {
    /// `"grossProfit" | "ebitda" | "operatingIncome" | "pretaxIncome"`.
    ///
    /// camelCase, not the kebab-case `WarningKind` uses for `"missing-basis"`.
    /// The section codes are all single words, so identical either way; the
    /// rest are multi-word values. camelCase is chosen because it is what every other key
    /// on this wire is, and because these values are read straight into the TS
    /// union `IsSubtotalKind` in `web/src/lib/reports/types.ts` — whose
    /// `decodeEnum` allow-list THROWS on an unrecognised value, so the two
    /// spellings are not merely untidy but mutually exclusive.
    kind: &'static str,
    label: String,
    total: WireAmounts,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget: Option<Option<WireMixed>>,
}

impl WireIsSubtotal {
    fn new<A>(subtotal: &IsSubtotal<A>, budgeted: bool) -> Self
    where
        for<'a> WireAmounts: From<&'a A>,
    {
        Self {
            kind: match subtotal.kind {
                IsSubtotalKind::GrossProfit => "grossProfit",
                IsSubtotalKind::Ebitda => "ebitda",
                IsSubtotalKind::OperatingIncome => "operatingIncome",
                IsSubtotalKind::PretaxIncome => "pretaxIncome",
            },
            label: subtotal.label.clone(),
            total: WireAmounts::from(&subtotal.total),
            budget: wire_budget(budgeted, subtotal.budget.as_ref()),
        }
    }
}

/// One box of the statement.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireIsSection {
    /// `"revenue" | "cogs" | "opex" | "depreciation" | "interest" | "tax" | "other"`.
    kind: &'static str,
    title: String,
    groups: Vec<WireIsGroup>,
    total: WireAmounts,
    /// Subtotals printed AFTER this box; `[]` for most of them.
    trailing: Vec<WireIsSubtotal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget: Option<Option<WireMixed>>,
    /// Present only with `budget=1`: goals spread over several groups, shown
    /// in this box's total only.
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_unplaced: Option<Vec<WireUnplacedBudget>>,
}

/// One `budgetUnplaced` footnote entry.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireUnplacedBudget {
    account: String,
    label: String,
}

impl WireIsSection {
    fn new<A>(section: &IsSection<A>, budgeted: bool) -> Self
    where
        for<'a> WireAmounts: From<&'a A>,
    {
        Self {
            kind: match section.kind {
                IsSectionKind::Revenue => "revenue",
                IsSectionKind::Cogs => "cogs",
                IsSectionKind::Opex => "opex",
                IsSectionKind::Depreciation => "depreciation",
                IsSectionKind::Interest => "interest",
                IsSectionKind::Tax => "tax",
                IsSectionKind::Other => "other",
            },
            title: section.title.clone(),
            groups: section
                .groups
                .iter()
                .map(|group| WireIsGroup::new(group, budgeted))
                .collect(),
            total: WireAmounts::from(&section.total),
            trailing: section
                .trailing
                .iter()
                .map(|subtotal| WireIsSubtotal::new(subtotal, budgeted))
                .collect(),
            budget: wire_budget(budgeted, section.budget.as_ref()),
            budget_unplaced: budgeted.then(|| {
                section
                    .budget_unplaced
                    .iter()
                    .map(|goal| WireUnplacedBudget {
                        account: goal.account.clone(),
                        label: goal.label.clone(),
                    })
                    .collect()
            }),
        }
    }
}

/// The grouped, valued income statement with its adaptive GAAP ladder.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireIncomeStatementReport {
    from: String,
    to: String,
    /// The window the comparison column covers, or an EXPLICIT `null` when
    /// `compare=none`.
    ///
    /// Deliberately not omitted, unlike [`WireAmounts::prior`], and the two
    /// conventions are load-bearing rather than inconsistent. This key is the
    /// SWITCH: the client reads it first, derives "am I comparing?" from it, and
    /// then requires every `Amounts` in the tree to agree. A switch has to be
    /// present to be read, so it is `DateRange | null`; the figures it governs
    /// are absent-or-present, so a missing one is caught instead of defaulting
    /// to an empty period.
    prior: Option<WireDateRange>,
    /// Interval mode's columns, oldest → newest — the switch that says every
    /// `Amounts` in the tree carries `values`, one per bucket. ABSENT in Total
    /// mode (so that mode's bytes did not move), never empty when present.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    buckets: Vec<WireBucketSpan>,
    /// The commodity everything is valued into — `null` on the cost and
    /// unvalued bases. Kept (not omitted) so the decoder always sees the key.
    base: Option<String>,
    /// The basis the numbers are on, echoed back from the request.
    value: &'static str,
    /// Whether the GAAP ladder materialised — which is also what decides whether
    /// `opex` is titled "Expenses" or "Operating expenses".
    multi_step: bool,
    /// The deepest member account's segment count, unclipped: the Depth
    /// slider's max. `0` when the statement has no members.
    max_depth: usize,
    /// Non-empty sections only, in ladder order.
    sections: Vec<WireIsSection>,
    net_income: WireAmounts,
    /// The Budget column's switch: ABSENT without `budget=1`;
    /// with it, the goals' net income or `null`, and every row, group,
    /// section and subtotal then carries a `budget` key too.
    #[serde(skip_serializing_if = "Option::is_none")]
    net_income_budget: Option<Option<WireMixed>>,
    /// Always present, because the unpriced banner keys off it on every request.
    meta: WireReportMeta,
    /// Reports only: the Commodities control's choices. Absent on a
    /// projection's statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    commodities: Option<WireCommodities>,
}

impl WireIncomeStatementReport {
    /// `value` is the request's own spelling, so the response says which basis
    /// produced the numbers it carries.
    fn new<A>(report: &IncomeStatementReport<A>, value: &'static str) -> Self
    where
        for<'a> WireAmounts: From<&'a A>,
    {
        Self {
            from: report.from.clone(),
            to: report.to.clone(),
            prior: report.prior.as_ref().map(WireDateRange::from),
            buckets: report.buckets.iter().map(WireBucketSpan::from).collect(),
            base: report.base.as_ref().map(|base| base.0.clone()),
            value,
            multi_step: report.multi_step,
            max_depth: report.max_depth,
            sections: report
                .sections
                .iter()
                .map(|section| WireIsSection::new(section, report.budgeted))
                .collect(),
            net_income: WireAmounts::from(&report.net_income),
            net_income_budget: wire_budget(report.budgeted, report.net_income_budget.as_ref()),
            meta: WireReportMeta::from(&report.meta),
            commodities: None,
        }
    }

    /// The Reports statement: [`Self::new`] with the convertible reports' meta
    /// and the Commodities control's choices.
    fn converted<A>(converted: &Converted<IncomeStatementReport<A>>, value: &'static str) -> Self
    where
        for<'a> WireAmounts: From<&'a A>,
    {
        Self {
            meta: WireReportMeta::converted(&converted.report.meta),
            commodities: Some(WireCommodities::from(&converted.commodities)),
            ..Self::new(&converted.report, value)
        }
    }

    /// An interval-mode converted statement, for a caller outside this
    /// module (the projected statements).
    pub(crate) fn columns(
        converted: &Converted<IncomeStatementReport<Columns>>,
        value: &'static str,
    ) -> Self {
        Self::converted(converted, value)
    }
}

// ---------------------------------------------------------------------------
// Income-statement flow graphs (the Sankey diagrams above Revenue and Expenses)
// ---------------------------------------------------------------------------

/// One end of a link.
///
/// `total` is a bare [`WireDec`] rather than a [`WireMixed`], and so is every
/// other figure in this subtree. It is the one place the native wire narrows a
/// money field to a single commodity, and the reason is geometry: a link's WIDTH
/// is one number, so a second commodity beside it has nowhere to go. Whatever the
/// valuation could not reach is named in `meta.unpriced`, exactly as on the
/// statement, rather than silently folded in.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFlowNode {
    key: String,
    label: String,
    /// `"source" | "target"`.
    side: &'static str,
    /// The account this node stands for, or `null` for a statement line.
    account: Option<String>,
    total: WireDec,
}

impl From<&FlowNode> for WireFlowNode {
    fn from(node: &FlowNode) -> Self {
        Self {
            key: node.key.clone(),
            label: node.label.clone(),
            side: match node.side {
                FlowSide::Source => "source",
                FlowSide::Target => "target",
            },
            account: node.account.clone(),
            total: WireDec::from(node.total),
        }
    }
}

/// One link, by [`WireFlowNode::key`] at each end.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFlowLink {
    source: String,
    target: String,
    value: WireDec,
}

impl From<&FlowLink> for WireFlowLink {
    fn from(link: &FlowLink) -> Self {
        Self {
            source: link.source.clone(),
            target: link.target.clone(),
            value: WireDec::from(link.value),
        }
    }
}

/// One diagram.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFlowGraph {
    nodes: Vec<WireFlowNode>,
    links: Vec<WireFlowLink>,
    /// Summed over `links`.
    total: WireDec,
    /// The statement figure `links` decompose. Sent even when it equals `total`,
    /// which it does on any ordinary journal: the client shows the two side by
    /// side, and a client that had to infer "these agree" from an absent key
    /// could not tell that from a renamed one.
    section_total: WireDec,
}

impl From<&FlowGraph> for WireFlowGraph {
    fn from(graph: &FlowGraph) -> Self {
        Self {
            nodes: graph.nodes.iter().map(WireFlowNode::from).collect(),
            links: graph.links.iter().map(WireFlowLink::from).collect(),
            total: WireDec::from(graph.total),
            section_total: WireDec::from(graph.section_total),
        }
    }
}

/// Both flow graphs over one window.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFlowReport {
    from: String,
    to: String,
    /// The commodity every width is in, or `null` when the journal has several
    /// and nothing prices them against each other. Both graphs are then empty.
    base: Option<String>,
    inflows: WireFlowGraph,
    outflows: WireFlowGraph,
    /// Always present, because the unpriced banner keys off it on every request.
    meta: WireReportMeta,
    /// The Commodities control's choices (see [`WireCommodities`]).
    commodities: WireCommodities,
    /// As recorded: the commodities the widths leave out because a width is
    /// one number, so the panel can name them. Always sent, empty when there
    /// are none and whenever the report is valued (those are in `unpriced`).
    not_drawn: Vec<String>,
}

impl From<&Converted<FlowReport>> for WireFlowReport {
    fn from(converted: &Converted<FlowReport>) -> Self {
        let report = &converted.report;
        Self {
            from: report.from.clone(),
            to: report.to.clone(),
            base: report.base.as_ref().map(|base| base.0.clone()),
            inflows: WireFlowGraph::from(&report.inflows),
            outflows: WireFlowGraph::from(&report.outflows),
            meta: WireReportMeta::converted(&report.meta),
            commodities: WireCommodities::from(&converted.commodities),
            not_drawn: report
                .not_drawn
                .iter()
                .map(|commodity| commodity.0.clone())
                .collect(),
        }
    }
}

/// One row of a period report: one `MixedAmount` per bucket.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePeriodRow {
    account: String,
    depth: usize,
    values: Vec<WireMixed>,
    /// Net worth only: `"asset"`, `"liability"` or `"mixed"` — the balance-sheet
    /// side the row's balance comes from, by effective declared type (never by
    /// sign or name). Omitted, not `null`, for every other period report, so
    /// their bytes are unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    /// Cash flow only: the sum of `values`, the row's Total column. Omitted for
    /// net worth, whose columns are snapshots that mean nothing summed.
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<WireMixed>,
}

impl From<&PeriodRow> for WirePeriodRow {
    fn from(row: &PeriodRow) -> Self {
        Self {
            account: row.account.clone(),
            depth: row.depth,
            values: row.values.iter().map(wire_mixed).collect(),
            kind: row.kind.map(RowKind::as_str),
            total: row.total.as_ref().map(wire_mixed),
        }
    }
}

/// Extra result info: the commodities a valuation left as they were, and —
/// on the reports a reader can convert — the cost-implied prices it used.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireReportMeta {
    unpriced: Vec<String>,
    /// The prices taken from costs (hledger's `--infer-market-prices`) some
    /// figure was valued with: each is only as current as its purchase, which
    /// is what a reader is told. Present (possibly empty) exactly on the
    /// convertible reports — the grouped balance sheet and its columns, the
    /// grouped income statement and its flows, and Reports › Accounts.
    #[serde(skip_serializing_if = "Option::is_none")]
    from_costs: Option<Vec<WireFromCost>>,
}

impl From<&ReportMeta> for WireReportMeta {
    fn from(meta: &ReportMeta) -> Self {
        Self {
            unpriced: meta.unpriced.iter().map(|c| c.0.clone()).collect(),
            from_costs: None,
        }
    }
}

impl WireReportMeta {
    /// A convertible report's meta: `fromCosts` always present.
    pub(crate) fn converted(meta: &ReportMeta) -> Self {
        Self {
            from_costs: Some(meta.from_costs.iter().map(WireFromCost::from).collect()),
            ..Self::from(meta)
        }
    }
}

/// One cost-implied price: one unit of `commodity` was worth `price` units of
/// `target` on `date`, the date of the transaction whose cost says so.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFromCost {
    commodity: String,
    target: String,
    date: String,
    price: WireDec,
}

impl From<&FromCost> for WireFromCost {
    fn from(price: &FromCost) -> Self {
        Self {
            commodity: price.commodity.0.clone(),
            target: price.target.0.clone(),
            date: price.date.clone(),
            price: WireDec::from(price.price),
        }
    }
}

/// What a convertible report can be filtered by and shown in, beside its
/// `meta`: the SPA's Commodities control reads it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireCommodities {
    /// Every commodity in the report before any filter or conversion, most
    /// used first.
    present: Vec<String>,
    /// The valid `valueIn` targets for the commodities kept, most used first.
    show_in: Vec<String>,
    /// Whether a kept amount carries a cost, so `atCost=1` means something.
    has_costs: bool,
}

impl From<&ReportCommodities> for WireCommodities {
    fn from(block: &ReportCommodities) -> Self {
        let symbols = |commodities: &[Commodity]| commodities.iter().map(|c| c.0.clone()).collect();
        Self {
            present: symbols(&block.present),
            show_in: symbols(&block.show_in),
            has_costs: block.has_costs,
        }
    }
}

/// Cash flow / net worth: one column per bucket, oldest → newest.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePeriodReport {
    buckets: Vec<String>,
    /// One entry per `buckets` key: its label and bounds.
    periods: Vec<WirePeriodInfo>,
    rows: Vec<WirePeriodRow>,
    totals: Vec<WireMixed>,
    /// Cash flow only: the sum of `totals`, the Net row's Total column. Its
    /// presence is the switch a client reads to draw a Total column at all, and
    /// it is present exactly when every row carries a `total`.
    #[serde(skip_serializing_if = "Option::is_none")]
    grand_total: Option<WireMixed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<WireReportMeta>,
    /// Net worth: the Commodities control's choices (see [`WireCommodities`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    commodities: Option<WireCommodities>,
}

impl WirePeriodReport {
    /// Net worth: its figures, its meta (always present, `fromCosts`
    /// included) and its commodities block.
    fn converted(converted: &Converted<PeriodReport>) -> Self {
        let report = &converted.report;
        Self {
            meta: Some(WireReportMeta::converted(
                &report.meta.clone().unwrap_or_default(),
            )),
            commodities: Some(WireCommodities::from(&converted.commodities)),
            ..Self::from(report)
        }
    }
}

impl From<&PeriodReport> for WirePeriodReport {
    fn from(report: &PeriodReport) -> Self {
        Self {
            buckets: report.buckets.clone(),
            periods: WirePeriodInfo::all(&report.buckets),
            rows: report.rows.iter().map(WirePeriodRow::from).collect(),
            totals: report.totals.iter().map(wire_mixed).collect(),
            grand_total: report.grand_total.as_ref().map(wire_mixed),
            meta: report.meta.as_ref().map(WireReportMeta::from),
            commodities: None,
        }
    }
}

/// The sectioned Accounts report (2026-10-28): Reports › Accounts and the
/// Projections Accounts tab. Assets and liabilities carry each period's
/// BALANCE and a Δ over the window as `summary`; equity, revenue, expenses
/// and other carry each period's net CHANGE and their Total as `summary`.
/// `reading` says which, so a client never infers it from the section name.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireAccountReport {
    buckets: Vec<String>,
    /// One entry per `buckets` key: its label and bounds.
    periods: Vec<WirePeriodInfo>,
    sections: Vec<WireAccountSection>,
    /// Reports › Accounts only: what a conversion left as it was and the
    /// cost-implied prices it used. Absent on the Projections tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<WireReportMeta>,
    /// Reports › Accounts only: the Commodities control's choices (see
    /// [`WireCommodities`]). Absent on the Projections tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    commodities: Option<WireCommodities>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAccountSection {
    /// `assets` | `liabilities` | `equity` | `revenue` | `expenses` | `other`.
    section: &'static str,
    /// `balance` | `change`.
    reading: &'static str,
    rows: Vec<WireAccountRow>,
    totals: Vec<WireMixed>,
    summary: WireMixed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAccountRow {
    account: String,
    depth: usize,
    values: Vec<WireMixed>,
    summary: WireMixed,
}

impl From<&ledgeline_core::reports::AccountReport> for WireAccountReport {
    fn from(report: &ledgeline_core::reports::AccountReport) -> Self {
        Self {
            buckets: report.buckets.clone(),
            periods: WirePeriodInfo::all(&report.buckets),
            sections: report
                .sections
                .iter()
                .map(|section| WireAccountSection {
                    section: section.section.code(),
                    reading: match section.reading {
                        ledgeline_core::reports::Reading::Balance => "balance",
                        ledgeline_core::reports::Reading::Change => "change",
                    },
                    rows: section
                        .rows
                        .iter()
                        .map(|row| WireAccountRow {
                            account: row.account.clone(),
                            depth: row.depth,
                            values: row.values.iter().map(wire_mixed).collect(),
                            summary: wire_mixed(&row.summary),
                        })
                        .collect(),
                    totals: section.totals.iter().map(wire_mixed).collect(),
                    summary: wire_mixed(&section.summary),
                })
                .collect(),
            meta: None,
            commodities: None,
        }
    }
}

/// One account × bucket budget cell. `goal` is `null` when the account has no
/// goal (e.g. `<unbudgeted>`); an empty object `{}` is a budgeted account with no
/// goal in that bucket.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBudgetCell {
    actual: WireMixed,
    goal: Option<WireMixed>,
}

impl From<&BudgetCell> for WireBudgetCell {
    fn from(cell: &BudgetCell) -> Self {
        Self {
            actual: wire_mixed(&cell.actual),
            goal: cell.goal.as_ref().map(wire_mixed),
        }
    }
}

/// One budget row: an account and its per-bucket cells.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBudgetRow {
    account: String,
    depth: usize,
    cells: Vec<WireBudgetCell>,
}

impl From<&BudgetRow> for WireBudgetRow {
    fn from(row: &BudgetRow) -> Self {
        Self {
            account: row.account.clone(),
            depth: row.depth,
            cells: row.cells.iter().map(WireBudgetCell::from).collect(),
        }
    }
}

/// A budget report: bucket keys, rows, a grand-total row of cells, and the
/// span summary the Budget tab draws.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireBudgetReport {
    buckets: Vec<String>,
    /// One entry per `buckets` key: its label and bounds.
    periods: Vec<WirePeriodInfo>,
    rows: Vec<WireBudgetRow>,
    totals: Vec<WireBudgetCell>,
    /// The span totals, pace, health and labels.
    summary: WireBudgetSummary,
    /// What the conversion could not convert, and the cost-implied prices it
    /// used. Always present.
    meta: WireReportMeta,
    /// The Commodities control's choices (see [`WireCommodities`]).
    commodities: WireCommodities,
}

impl WireBudgetReport {
    fn new(converted: &Converted<BudgetReport>, summary: &BudgetSummary) -> Self {
        let report = &converted.report;
        Self {
            buckets: report.buckets.clone(),
            periods: WirePeriodInfo::all(&report.buckets),
            rows: report.rows.iter().map(WireBudgetRow::from).collect(),
            totals: report.totals.iter().map(WireBudgetCell::from).collect(),
            summary: WireBudgetSummary::from(summary),
            meta: WireReportMeta::converted(&report.meta),
            commodities: WireCommodities::from(&converted.commodities),
        }
    }
}

/// The Budget tab's reading of the report: one bar per leaf budget over the
/// whole span, judged against pace. Every amount is a MAGNITUDE; `income` says
/// which way round the goal was written, so a client negates nothing.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBudgetSummary {
    /// Inclusive span start (the first day of the oldest bucket).
    from: String,
    /// Inclusive span end.
    to: String,
    /// The day pace is measured at.
    as_of: String,
    /// Days of the span elapsed by `asOf`, clamped to `0..=spanDays`; pace is
    /// exactly `goal × elapsedDays ÷ spanDays`.
    elapsed_days: u32,
    span_days: u32,
    /// Income then Expenses, each present only when it has a budget.
    sections: Vec<WireBudgetSection>,
}

impl From<&BudgetSummary> for WireBudgetSummary {
    fn from(summary: &BudgetSummary) -> Self {
        Self {
            from: summary.from.clone(),
            to: summary.to.clone(),
            as_of: summary.as_of.clone(),
            elapsed_days: summary.elapsed.done,
            span_days: summary.elapsed.span,
            sections: summary
                .sections
                .iter()
                .map(WireBudgetSection::from)
                .collect(),
        }
    }
}

/// One half of the Budget tab.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBudgetSection {
    /// `revenue` | `expense`, by the accounts' resolved type.
    kind: BudgetSectionKind,
    /// The section's "spent of budgeted" bar; `account` is empty.
    overall: WireBudgetBar,
    /// One bar per leaf budget, in account order (the client sorts).
    bars: Vec<WireBudgetBar>,
}

impl From<&BudgetSection> for WireBudgetSection {
    fn from(section: &BudgetSection) -> Self {
        Self {
            kind: section.kind,
            overall: WireBudgetBar::from(&section.overall),
            bars: section.bars.iter().map(WireBudgetBar::from).collect(),
        }
    }
}

/// One bullet bar.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBudgetBar {
    account: String,
    /// The goal is credit-normal: word it as earnings ("earned … of … target").
    income: bool,
    actual: WireMixed,
    /// The span total.
    goal: WireMixed,
    /// Where `actual` should be by `asOf`.
    pace: WireMixed,
    /// `goal − actual`.
    remaining: WireMixed,
    /// `healthy` | `behind` | `over`, or `null` for a multi-commodity line,
    /// which has no single bar to draw.
    health: Option<BudgetHealth>,
    label: WireBarLabel,
}

impl From<&BudgetBar> for WireBudgetBar {
    fn from(bar: &BudgetBar) -> Self {
        Self {
            account: bar.account.clone(),
            income: bar.income,
            actual: wire_mixed(&bar.actual),
            goal: wire_mixed(&bar.goal),
            pace: wire_mixed(&bar.pace),
            remaining: wire_mixed(&bar.remaining),
            health: bar.health,
            label: WireBarLabel::from(&bar.label),
        }
    }
}

/// The words under a bar: which sentence, and the amount it quotes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBarLabel {
    /// `onPlan` | `behindPace` | `aboveTarget` | `toGo` | `over` |
    /// `aheadOfPace` | `left`.
    kind: LabelKind,
    /// `null` for `onPlan`.
    amount: Option<WireMixed>,
}

impl From<&BarLabel> for WireBarLabel {
    fn from(label: &BarLabel) -> Self {
        Self {
            kind: label.kind,
            amount: label.amount.as_ref().map(wire_mixed),
        }
    }
}

/// One unbudgeted category: an account with activity that no goal measures.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireGapRow {
    account: String,
    depth: usize,
    /// The span total, in the journal's own signs.
    total: WireMixed,
    /// `|total|`, the figure the section shows.
    magnitude: WireMixed,
}

impl WireGapRow {
    fn new(row: &GapRow) -> Result<Self, ReportError> {
        Ok(Self {
            account: row.account.clone(),
            depth: row.depth,
            total: wire_mixed(&row.total),
            magnitude: wire_mixed(&ledgeline_core::reports::budget_summary::magnitude(
                &row.total,
            )?),
        })
    }
}

/// What the budget does not cover, split by resolved account type, with the
/// span it covers echoed so the UI cannot mislabel the figures.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireBudgetGaps {
    revenue: Vec<WireGapRow>,
    expense: Vec<WireGapRow>,
    from: String,
    to: String,
    /// `|Σ revenue|`.
    revenue_total: WireMixed,
    /// `|Σ expense|`.
    expense_total: WireMixed,
    /// `|Σ revenue| + |Σ expense|` — summed separately, never netted.
    headline: WireMixed,
    /// What the conversion could not convert, and the cost-implied prices it
    /// used. Always present.
    meta: WireReportMeta,
}

impl WireBudgetGaps {
    fn new(gaps: &BudgetGaps) -> Result<Self, ReportError> {
        let totals = gap_totals(gaps)?;
        Ok(Self {
            revenue: gaps
                .revenue
                .iter()
                .map(WireGapRow::new)
                .collect::<Result<_, _>>()?,
            expense: gaps
                .expense
                .iter()
                .map(WireGapRow::new)
                .collect::<Result<_, _>>()?,
            from: gaps.from.clone(),
            to: gaps.to.clone(),
            revenue_total: wire_mixed(&totals.revenue),
            expense_total: wire_mixed(&totals.expense),
            headline: wire_mixed(&totals.headline),
            meta: WireReportMeta::converted(&gaps.meta),
        })
    }
}

// ===========================================================================
// Wire representation of the insights dashboard
// ===========================================================================

/// The resolved comparison window (all camelCase ISO dates).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireInsightsPeriod {
    start: String,
    mid: String,
    end: String,
    prev_start: String,
    prev_end: String,
    curr_start: String,
    curr_end: String,
}

impl From<&InsightsPeriod> for WireInsightsPeriod {
    fn from(period: &InsightsPeriod) -> Self {
        Self {
            start: period.start.clone(),
            mid: period.mid.clone(),
            end: period.end.clone(),
            prev_start: period.prev_start.clone(),
            prev_end: period.prev_end.clone(),
            curr_start: period.curr_start.clone(),
            curr_end: period.curr_end.clone(),
        }
    }
}

/// A current/previous metric with its exact change and a base-commodity percent.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireMetricDelta {
    current: WireMixed,
    previous: WireMixed,
    delta: WireMixed,
    pct: Option<f64>,
}

impl From<&MetricDelta> for WireMetricDelta {
    fn from(metric: &MetricDelta) -> Self {
        Self {
            current: wire_mixed(&metric.current),
            previous: wire_mixed(&metric.previous),
            delta: wire_mixed(&metric.delta),
            pct: metric.pct,
        }
    }
}

/// Cost-of-living totals + month counts (the SPA averages for display).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCostOfLiving {
    current_total: WireMixed,
    previous_total: WireMixed,
    months_current: u32,
    months_previous: u32,
}

impl From<&CostOfLiving> for WireCostOfLiving {
    fn from(col: &CostOfLiving) -> Self {
        Self {
            current_total: wire_mixed(&col.current_total),
            previous_total: wire_mixed(&col.previous_total),
            months_current: col.months_current,
            months_previous: col.months_previous,
        }
    }
}

/// One period's portfolio performance in the base commodity.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePerfPoint {
    gain: Option<WireDec>,
    gain_pct: Option<f64>,
}

impl From<&PerfPoint> for WirePerfPoint {
    fn from(point: &PerfPoint) -> Self {
        Self {
            gain: point.gain.map(WireDec::from),
            gain_pct: point.gain_pct,
        }
    }
}

/// A leaf-account change row (Boxes 7 & 9). `kind` is `"changed" | "new" | "ended"`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireChangeRow {
    account: String,
    current: WireDec,
    previous: WireDec,
    delta: WireDec,
    pct: Option<f64>,
    kind: &'static str,
}

impl From<&ChangeRow> for WireChangeRow {
    fn from(row: &ChangeRow) -> Self {
        Self {
            account: row.account.clone(),
            current: row.current.into(),
            previous: row.previous.into(),
            delta: row.delta.into(),
            pct: row.pct,
            kind: match row.kind {
                ChangeKind::Changed => "changed",
                ChangeKind::Ended => "ended",
            },
        }
    }
}

/// A stock mover row (Box 8).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireMoverRow {
    symbol: String,
    name: String,
    gain: Option<WireDec>,
    gain_pct: Option<f64>,
    /// The window-start value fell back to purchase cost (no market price) — the
    /// move then approximates the all-time gain. Surfaced as a caveat in the UI.
    start_estimated: bool,
}

impl From<&MoverRow> for WireMoverRow {
    fn from(row: &MoverRow) -> Self {
        Self {
            symbol: row.symbol.clone(),
            name: row.name.clone(),
            gain: row.gain.map(WireDec::from),
            gain_pct: row.gain_pct,
            start_estimated: row.start_estimated,
        }
    }
}

/// A top-transaction row (Box 10).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireTopTxn {
    index: u32,
    date: String,
    description: String,
    amount: WireDec,
    /// Set when the line stands for a month of posted
    /// recognition entries (`index` is then the month's latest entry).
    #[serde(skip_serializing_if = "Option::is_none")]
    recognition: Option<WireRecognitionMonth>,
}

/// `{month: "YYYY-MM", count}`.
#[derive(Serialize)]
struct WireRecognitionMonth {
    month: String,
    count: usize,
}

impl From<&TopTxn> for WireTopTxn {
    fn from(txn: &TopTxn) -> Self {
        Self {
            index: txn.index,
            date: txn.date.clone(),
            description: txn.description.clone(),
            amount: txn.amount.into(),
            recognition: txn.recognition.as_ref().map(|month| WireRecognitionMonth {
                month: month.month.clone(),
                count: month.count,
            }),
        }
    }
}

/// A Top Payees row (Box 11). `previous`, `delta` and `pct` are `null` for a
/// payee with no spending in the previous period.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePayeeRow {
    payee: String,
    current: WireDec,
    previous: Option<WireDec>,
    delta: Option<WireDec>,
    pct: Option<f64>,
}

impl From<&PayeeRow> for WirePayeeRow {
    fn from(row: &PayeeRow) -> Self {
        Self {
            payee: row.payee.clone(),
            current: row.current.into(),
            previous: row.previous.map(WireDec::from),
            delta: row.delta.map(WireDec::from),
            pct: row.pct,
        }
    }
}

/// The full insights dashboard payload.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireInsightsReport {
    period: WireInsightsPeriod,
    /// The one commodity every single figure, list row and percent is drawn
    /// in: the Show in target, else the most used.
    base: String,
    /// Earliest transaction date in the journal — lets the SPA warn when the
    /// previous period is only partly covered by the data.
    journal_start: Option<String>,
    revenue: WireMetricDelta,
    expenses: WireMetricDelta,
    net_worth: WireMetricDelta,
    cost_of_living: WireCostOfLiving,
    investment: WireInvestmentPerf,
    cash_balance: WireMetricDelta,
    expense_changes: Vec<WireChangeRow>,
    revenue_changes: Vec<WireChangeRow>,
    movers: Vec<WireMoverRow>,
    top_txns: Vec<WireTopTxn>,
    top_payees: Vec<WirePayeeRow>,
    /// Anything held at the end of either half — the SPA hides Investment
    /// Performance when false.
    has_holdings: bool,
    /// The commodities besides `base` that a single figure or list leaves out,
    /// less those `meta.unpriced` already names.
    not_shown: Vec<String>,
    /// What the conversion could not convert (net worth's part as of the
    /// current end), and the cost-implied prices it used.
    meta: WireReportMeta,
    /// What the dashboard can be filtered by and shown in.
    commodities: WireCommodities,
}

/// Investment performance for both periods.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireInvestmentPerf {
    current: WirePerfPoint,
    previous: WirePerfPoint,
}

impl From<&InvestmentPerf> for WireInvestmentPerf {
    fn from(perf: &InvestmentPerf) -> Self {
        Self {
            current: (&perf.current).into(),
            previous: (&perf.previous).into(),
        }
    }
}

impl From<&Converted<InsightsReport>> for WireInsightsReport {
    fn from(converted: &Converted<InsightsReport>) -> Self {
        let report = &converted.report;
        Self {
            period: (&report.period).into(),
            base: report.base.clone(),
            journal_start: report.journal_start.clone(),
            revenue: (&report.revenue).into(),
            expenses: (&report.expenses).into(),
            net_worth: (&report.net_worth).into(),
            cost_of_living: (&report.cost_of_living).into(),
            investment: (&report.investment).into(),
            cash_balance: (&report.cash_balance).into(),
            expense_changes: report
                .expense_changes
                .iter()
                .map(WireChangeRow::from)
                .collect(),
            revenue_changes: report
                .revenue_changes
                .iter()
                .map(WireChangeRow::from)
                .collect(),
            movers: report.movers.iter().map(WireMoverRow::from).collect(),
            top_txns: report.top_txns.iter().map(WireTopTxn::from).collect(),
            top_payees: report.top_payees.iter().map(WirePayeeRow::from).collect(),
            has_holdings: report.has_holdings,
            not_shown: report.not_shown.iter().map(|c| c.0.clone()).collect(),
            meta: WireReportMeta::converted(&report.meta),
            commodities: WireCommodities::from(&converted.commodities),
        }
    }
}

// ===========================================================================
// Wire representation of the startup metrics
// ===========================================================================
//
// `None` is OMITTED throughout (`skip_serializing_if`), as are empty lists and
// an empty `unvalued`, so a household journal's response is small: `period`,
// `base`, `available`, `months` (tier-A fields only) and `current`/`previous`
// (revenue, burn, cash, runway).

/// Which metrics the journal supports.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSaasAvailability {
    recurring: bool,
    customers: bool,
    business: bool,
    cogs: bool,
    dimensions: Vec<String>,
    /// `"no-customer-tags" | "low-coverage" | "billing-clearing"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    customers_hidden_reason: Option<&'static str>,
    /// Attributed share of recurring revenue, 0–100. Present whenever
    /// `recurring` is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage_pct: Option<f64>,
    inferred_customers: bool,
    /// Customer counts come from billings.
    billing_customers: bool,
    /// The data horizon, `YYYY-MM`: the last month holding any
    /// recurring posting. Present whenever `recurring` is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    closed_through: Option<String>,
}

impl From<&SaasAvailability> for WireSaasAvailability {
    fn from(available: &SaasAvailability) -> Self {
        Self {
            recurring: available.recurring,
            customers: available.customers,
            business: available.business,
            cogs: available.cogs,
            dimensions: available.dimensions.clone(),
            customers_hidden_reason: available.customers_hidden_reason.map(HiddenReason::code),
            coverage_pct: available.coverage_pct,
            inferred_customers: available.inferred_customers,
            billing_customers: available.billing_customers,
            closed_through: available.closed_through.clone(),
        }
    }
}

/// An MRR bridge: positive amounts, a signed `other`, and logo counts.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBridge {
    new: WireDec,
    expansion: WireDec,
    contraction: WireDec,
    churn: WireDec,
    reactivation: WireDec,
    other: WireDec,
    new_logos: u32,
    churned_logos: u32,
    reactivated_logos: u32,
}

impl From<&Bridge> for WireBridge {
    fn from(bridge: &Bridge) -> Self {
        Self {
            new: bridge.new.into(),
            expansion: bridge.expansion.into(),
            contraction: bridge.contraction.into(),
            churn: bridge.churn.into(),
            reactivation: bridge.reactivation.into(),
            other: bridge.other.into(),
            new_logos: bridge.new_logos,
            churned_logos: bridge.churned_logos,
            reactivated_logos: bridge.reactivated_logos,
        }
    }
}

fn wire_opt(value: Option<Dec>) -> Option<WireDec> {
    value.map(WireDec::from)
}

/// One calendar month of the span.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSaasMonth {
    month: String,
    partial: bool,
    /// After the data horizon: the books aren't closed yet. Omitted when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    open: bool,
    mrr: WireDec,
    usage: WireDec,
    unattributed: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    customers: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bridge: Option<WireBridge>,
    revenue: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    cogs: Option<WireDec>,
    net_burn: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    net_burn_adjusted: Option<WireDec>,
    cash_end: WireDec,
    sm: WireDec,
    rnd: WireDec,
    ga: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    deferred_end: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ar_end: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ap_end: Option<WireDec>,
}

impl From<&SaasMonth> for WireSaasMonth {
    fn from(month: &SaasMonth) -> Self {
        Self {
            month: month.month.clone(),
            partial: month.partial,
            open: month.open,
            mrr: month.mrr.into(),
            usage: month.usage.into(),
            unattributed: month.unattributed.into(),
            customers: month.customers,
            bridge: month.bridge.as_ref().map(WireBridge::from),
            revenue: month.revenue.into(),
            cogs: wire_opt(month.cogs),
            net_burn: month.net_burn.into(),
            net_burn_adjusted: wire_opt(month.net_burn_adjusted),
            cash_end: month.cash_end.into(),
            sm: month.sm.into(),
            rnd: month.rnd.into(),
            ga: month.ga.into(),
            deferred_end: wire_opt(month.deferred_end),
            ar_end: wire_opt(month.ar_end),
            ap_end: wire_opt(month.ap_end),
        }
    }
}

/// One half's metrics. Every optional field is omitted when `None`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSaasPeriodMetrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    month: Option<String>,
    months: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    mrr: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arr: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mrr_growth_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cmgr_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    net_new_arr: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bridge: Option<WireBridge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    customers: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    customer_growth_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logo_churn_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arpa: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    acv: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nrr_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    grr_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quick_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top1_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top5_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top10_pct: Option<f64>,
    revenue: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    gross_profit: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gross_margin_pct: Option<f64>,
    net_burn: WireDec,
    /// Σ adjusted net burn over the half.
    #[serde(skip_serializing_if = "Option::is_none")]
    net_burn_adjusted: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    net_burn_avg3: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    net_burn_adjusted_avg3: Option<WireDec>,
    /// `"adjusted" | "cash"`: which burn the runway uses.
    #[serde(skip_serializing_if = "Option::is_none")]
    runway_basis: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cash: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runway_months: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cash_out_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    burn_multiple: Option<f64>,
    /// `"adjusted" | "cash"`, present whenever `burnMultiple` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    burn_multiple_basis: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule_of_40: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sm: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rnd: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ga: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sm_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rnd_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ga_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cac: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cac_payback_months: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deferred_revenue: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    billings: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dso_days: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dpo_days: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    billing_customers: Option<WireBillingCustomers>,
}

/// Customer counts from billings.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBillingCustomers {
    customers: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    customer_growth_pct: Option<f64>,
    new_logos: u32,
    lapsed_logos: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    logo_churn_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    acv: Option<WireDec>,
    window_short: bool,
    inferred: bool,
}

impl From<&BillingCustomers> for WireBillingCustomers {
    fn from(billed: &BillingCustomers) -> Self {
        Self {
            customers: billed.customers,
            customer_growth_pct: billed.customer_growth_pct,
            new_logos: billed.new_logos,
            lapsed_logos: billed.lapsed_logos,
            logo_churn_pct: billed.logo_churn_pct,
            acv: wire_opt(billed.acv),
            window_short: billed.window_short,
            inferred: billed.inferred,
        }
    }
}

impl From<&SaasPeriodMetrics> for WireSaasPeriodMetrics {
    fn from(m: &SaasPeriodMetrics) -> Self {
        Self {
            month: m.month.clone(),
            months: m.months,
            mrr: wire_opt(m.mrr),
            arr: wire_opt(m.arr),
            usage: wire_opt(m.usage),
            mrr_growth_pct: m.mrr_growth_pct,
            cmgr_pct: m.cmgr_pct,
            net_new_arr: wire_opt(m.net_new_arr),
            bridge: m.bridge.as_ref().map(WireBridge::from),
            customers: m.customers,
            customer_growth_pct: m.customer_growth_pct,
            logo_churn_pct: m.logo_churn_pct,
            arpa: wire_opt(m.arpa),
            acv: wire_opt(m.acv),
            nrr_pct: m.nrr_pct,
            grr_pct: m.grr_pct,
            quick_ratio: m.quick_ratio,
            top1_pct: m.top1_pct,
            top5_pct: m.top5_pct,
            top10_pct: m.top10_pct,
            revenue: m.revenue.into(),
            gross_profit: wire_opt(m.gross_profit),
            gross_margin_pct: m.gross_margin_pct,
            net_burn: m.net_burn.into(),
            net_burn_adjusted: wire_opt(m.net_burn_adjusted),
            net_burn_avg3: wire_opt(m.net_burn_avg3),
            net_burn_adjusted_avg3: wire_opt(m.net_burn_adjusted_avg3),
            runway_basis: m.runway_basis.map(RunwayBasis::code),
            cash: wire_opt(m.cash),
            runway_months: m.runway_months,
            cash_out_date: m.cash_out_date.clone(),
            burn_multiple: m.burn_multiple,
            burn_multiple_basis: m.burn_multiple_basis.map(RunwayBasis::code),
            rule_of_40: m.rule_of_40,
            sm: wire_opt(m.sm),
            rnd: wire_opt(m.rnd),
            ga: wire_opt(m.ga),
            sm_pct: m.sm_pct,
            rnd_pct: m.rnd_pct,
            ga_pct: m.ga_pct,
            cac: wire_opt(m.cac),
            cac_payback_months: m.cac_payback_months,
            deferred_revenue: wire_opt(m.deferred_revenue),
            billings: wire_opt(m.billings),
            dso_days: m.dso_days,
            dpo_days: m.dpo_days,
            billing_customers: m.billing_customers.as_ref().map(WireBillingCustomers::from),
        }
    }
}

/// One value of a dimension key.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSegmentRow {
    value: String,
    mrr_curr: WireDec,
    mrr_prev: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    customers_curr: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arpa: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nrr_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bridge: Option<WireBridge>,
}

/// One dimension key's rows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSegmentBreakdown {
    key: String,
    rows: Vec<WireSegmentRow>,
}

impl From<&SegmentBreakdown> for WireSegmentBreakdown {
    fn from(breakdown: &SegmentBreakdown) -> Self {
        Self {
            key: breakdown.key.clone(),
            rows: breakdown
                .rows
                .iter()
                .map(|row| WireSegmentRow {
                    value: row.value.clone(),
                    mrr_curr: row.mrr_curr.into(),
                    mrr_prev: row.mrr_prev.into(),
                    customers_curr: row.customers_curr,
                    arpa: wire_opt(row.arpa),
                    nrr_pct: row.nrr_pct,
                    bridge: row.bridge.as_ref().map(WireBridge::from),
                })
                .collect(),
        }
    }
}

/// A customer's contribution to one bridge category.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCustomerMove {
    customer: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    segment: Option<String>,
    amount: WireDec,
    inferred: bool,
}

fn wire_moves(moves: &[CustomerMove]) -> Vec<WireCustomerMove> {
    moves
        .iter()
        .map(|item| WireCustomerMove {
            customer: item.customer.clone(),
            name: item.name.clone(),
            segment: item.segment.clone(),
            amount: item.amount.into(),
            inferred: item.inferred,
        })
        .collect()
}

/// The current half's top customers per category.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBridgeCustomers {
    new: Vec<WireCustomerMove>,
    expansion: Vec<WireCustomerMove>,
    contraction: Vec<WireCustomerMove>,
    churn: Vec<WireCustomerMove>,
    reactivation: Vec<WireCustomerMove>,
}

impl From<&BridgeCustomers> for WireBridgeCustomers {
    fn from(moves: &BridgeCustomers) -> Self {
        Self {
            new: wire_moves(&moves.new),
            expansion: wire_moves(&moves.expansion),
            contraction: wire_moves(&moves.contraction),
            churn: wire_moves(&moves.churn),
            reactivation: wire_moves(&moves.reactivation),
        }
    }
}

/// A customer's share of MRR at the current half's last complete month.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCustomerShare {
    customer: String,
    name: String,
    mrr: WireDec,
    pct: f64,
}

/// One row of the export's customer × month matrix.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCustomerRow {
    customer: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    segment: Option<String>,
    /// Aligned to `months`.
    values: Vec<WireDec>,
}

/// The `/api/saas` payload.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSaasReport {
    period: WireInsightsPeriod,
    base: String,
    available: WireSaasAvailability,
    months: Vec<WireSaasMonth>,
    current: WireSaasPeriodMetrics,
    previous: WireSaasPeriodMetrics,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    segments: Vec<WireSegmentBreakdown>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bridge_customers: Option<WireBridgeCustomers>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    top_customers: Vec<WireCustomerShare>,
    /// Present only with `detail=customers` (and customer metrics available).
    #[serde(skip_serializing_if = "Option::is_none")]
    customer_matrix: Option<Vec<WireCustomerRow>>,
    /// Recurring/usage revenue in commodities with no price to `base`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    unvalued: WireMixed,
}

impl From<&SaasReport> for WireSaasReport {
    fn from(report: &SaasReport) -> Self {
        Self {
            period: (&report.period).into(),
            base: report.base.clone(),
            available: (&report.available).into(),
            months: report.months.iter().map(WireSaasMonth::from).collect(),
            current: (&report.current).into(),
            previous: (&report.previous).into(),
            segments: report
                .segments
                .iter()
                .map(WireSegmentBreakdown::from)
                .collect(),
            bridge_customers: report
                .bridge_customers
                .as_ref()
                .map(WireBridgeCustomers::from),
            top_customers: report
                .top_customers
                .iter()
                .map(|share| WireCustomerShare {
                    customer: share.customer.clone(),
                    name: share.name.clone(),
                    mrr: share.mrr.into(),
                    pct: share.pct,
                })
                .collect(),
            customer_matrix: report.customer_matrix.as_ref().map(|rows| {
                rows.iter()
                    .map(|row: &CustomerRow| WireCustomerRow {
                        customer: row.customer.clone(),
                        name: row.name.clone(),
                        segment: row.segment.clone(),
                        values: row.values.iter().copied().map(WireDec::from).collect(),
                    })
                    .collect()
            }),
            unvalued: wire_mixed(&report.unvalued),
        }
    }
}

// ===========================================================================
// Wire representation of the subscriptions report
// ===========================================================================

/// One detected recurring charge. `cadence` is `"monthly" | "annual"`; every
/// amount is in `commodity`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSubscription {
    payee: String,
    commodity: String,
    cadence: &'static str,
    typical_amount: WireDec,
    annualized_cost: WireDec,
    occurrences: usize,
    first_seen: String,
    last_seen: String,
    next_expected: String,
    accounts: Vec<String>,
    /// Hand-added via a `subscription:true` tag rather than detected.
    manual: bool,
}

impl From<&Subscription> for WireSubscription {
    fn from(subscription: &Subscription) -> Self {
        Self {
            payee: subscription.payee.clone(),
            commodity: subscription.commodity.0.clone(),
            cadence: match subscription.cadence {
                Cadence::Monthly => "monthly",
                Cadence::Annual => "annual",
            },
            typical_amount: subscription.typical_amount.into(),
            annualized_cost: subscription.annualized_cost.into(),
            occurrences: subscription.occurrences,
            first_seen: subscription.first_seen.clone(),
            last_seen: subscription.last_seen.clone(),
            next_expected: subscription.next_expected.clone(),
            accounts: subscription.accounts.clone(),
            manual: subscription.manual,
        }
    }
}

/// One commodity's yearly cost over a list: `{commodity, perYear}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCommodityCost {
    commodity: String,
    per_year: WireDec,
}

impl From<&CommodityCost> for WireCommodityCost {
    fn from(cost: &CommodityCost) -> Self {
        Self {
            commodity: cost.commodity.0.clone(),
            per_year: cost.per_year.into(),
        }
    }
}

/// Detected subscriptions split by cadence, each grouped by commodity and
/// sorted by annual cost desc within one, with each list's yearly cost per
/// commodity.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSubscriptionsReport {
    as_of: String,
    lookback_start: String,
    monthly: Vec<WireSubscription>,
    annual: Vec<WireSubscription>,
    monthly_totals: Vec<WireCommodityCost>,
    annual_totals: Vec<WireCommodityCost>,
    /// What the conversion could not convert. Always present.
    meta: WireReportMeta,
    /// The Commodities control's choices (see [`WireCommodities`]).
    commodities: WireCommodities,
}

impl From<&Converted<SubscriptionsReport>> for WireSubscriptionsReport {
    fn from(converted: &Converted<SubscriptionsReport>) -> Self {
        let report = &converted.report;
        Self {
            as_of: report.as_of.clone(),
            lookback_start: report.lookback_start.clone(),
            monthly: report.monthly.iter().map(WireSubscription::from).collect(),
            annual: report.annual.iter().map(WireSubscription::from).collect(),
            monthly_totals: report
                .monthly_totals
                .iter()
                .map(WireCommodityCost::from)
                .collect(),
            annual_totals: report
                .annual_totals
                .iter()
                .map(WireCommodityCost::from)
                .collect(),
            meta: WireReportMeta::converted(&report.meta),
            commodities: WireCommodities::from(&converted.commodities),
        }
    }
}

// ===========================================================================
// Wire representation of the holdings result types
// ===========================================================================

/// A holding's resolved price → `{qty, date, source}` (`source` kebab-free:
/// `"directive"` | `"cost"`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHoldingPrice {
    qty: WireDec,
    date: String,
    source: &'static str,
}

impl From<&HoldingPrice> for WireHoldingPrice {
    fn from(price: &HoldingPrice) -> Self {
        Self {
            qty: price.qty.into(),
            date: price.date.clone(),
            source: match price.source {
                PriceSource::Directive => "directive",
                PriceSource::Cost => "cost",
            },
        }
    }
}

/// One holding row. Null-valued keys (basis/price/gain/…) are kept (not omitted),
/// matching the TS `Holding` shape.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHolding {
    symbol: String,
    name: String,
    accounts: Vec<String>,
    shares: WireDec,
    basis: Option<WireDec>,
    first_basis_date: Option<String>,
    price: Option<WireHoldingPrice>,
    market_value: Option<WireDec>,
    gain: Option<WireDec>,
    gain_pct: Option<f64>,
    /// Basis parity: the gain realised by sales, all time or in the
    /// `gainSince` window; null when unknowable. `gain` is the unrealised
    /// part, so `gain + realised` is hledger's `bal --gain`.
    realised: Option<WireDec>,
    /// The commodity this row's money is in: the report's `base`, or as
    /// recorded the currency the holding is quoted in.
    currency: String,
    /// Shown in a currency the holding is not quoted in: the part of `gain`
    /// the holding's own price made (its gain in its quote currency, at the
    /// valuation date's rate). Absent where nothing was converted.
    #[serde(skip_serializing_if = "Option::is_none")]
    price_gain: Option<WireDec>,
    /// The rest of `gain`: what the exchange rate's move since purchase made.
    /// Present exactly when `priceGain` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    currency_gain: Option<WireDec>,
}

impl From<&Holding> for WireHolding {
    fn from(holding: &Holding) -> Self {
        Self {
            symbol: holding.symbol.clone(),
            name: holding.name.clone(),
            accounts: holding.accounts.clone(),
            shares: holding.shares.into(),
            basis: holding.basis.map(WireDec::from),
            first_basis_date: holding.first_basis_date.clone(),
            price: holding.price.as_ref().map(WireHoldingPrice::from),
            market_value: holding.market_value.map(WireDec::from),
            gain: holding.gain.map(WireDec::from),
            gain_pct: holding.gain_pct,
            realised: holding.realised.map(WireDec::from),
            currency: holding.currency.clone(),
            price_gain: holding.price_gain.map(WireDec::from),
            currency_gain: holding.currency_gain.map(WireDec::from),
        }
    }
}

/// A position closed over the report's period whose sales realised a gain:
/// no row, but counted in `totals.realised` (basis parity).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireClosedPosition {
    symbol: String,
    name: String,
    realised: Option<WireDec>,
    /// The commodity `realised` is in, as [`WireHolding`]'s `currency`.
    currency: String,
}

impl From<&ClosedPosition> for WireClosedPosition {
    fn from(position: &ClosedPosition) -> Self {
        Self {
            symbol: position.symbol.clone(),
            name: position.name.clone(),
            realised: position.realised.map(WireDec::from),
            currency: position.currency.clone(),
        }
    }
}

/// A scope-local warning → `{symbol, kind, message}` (`kind` kebab-case, matching
/// the TS union: `"missing-basis"` | `"negative-shares"` | `"unpriced"` |
/// `"ticker-mismatch"`, the last one added by [`ticker_warnings`], not the
/// engine).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireWarning {
    symbol: String,
    kind: &'static str,
    message: String,
}

impl From<&HoldingsWarning> for WireWarning {
    fn from(warning: &HoldingsWarning) -> Self {
        Self {
            symbol: warning.symbol.clone(),
            kind: match warning.kind {
                WarningKind::MissingBasis => "missing-basis",
                WarningKind::NegativeShares => "negative-shares",
                WarningKind::Unpriced => "unpriced",
            },
            message: warning.message.clone(),
        }
    }
}

/// The ticker check's Holdings half: one `ticker-mismatch` warning per row whose
/// ticker the last chart reply this process saw judged wrong — a coin-tagged
/// commodity answered by an ETF (refused, so the row keeps its older price),
/// or an untagged `BTC` priced as the Grayscale ETF. Memory only, like the
/// instrument it reads ([`crate::intraday::QuoteCache::instrument`]): nothing
/// is said about a ticker no fetch has answered since launch.
fn ticker_warnings(
    quotes: &crate::intraday::QuoteCache,
    journal: &Journal,
    report: &HoldingsReport,
) -> Vec<WireWarning> {
    let tickers = crate::tickers::Tickers::with_base(journal, &report.base);
    report
        .holdings
        .iter()
        .filter_map(|holding| {
            let symbol = tickers.resolve(&holding.symbol);
            let instrument = quotes.instrument(&symbol.yahoo_ticker);
            match crate::tickers::judge(&symbol, instrument.as_ref()) {
                crate::tickers::Verdict::Accept => None,
                crate::tickers::Verdict::Warn(message)
                | crate::tickers::Verdict::Refuse(message) => Some(WireWarning {
                    symbol: holding.symbol.clone(),
                    kind: "ticker-mismatch",
                    message,
                }),
            }
        })
        .collect()
}

/// Portfolio totals: `marketValue` always present; `basis`/`gain`/`gainPct`
/// null when refused.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHoldingsTotals {
    market_value: WireDec,
    basis: Option<WireDec>,
    gain: Option<WireDec>,
    gain_pct: Option<f64>,
    /// Every known realised gain, held rows and closed positions alike.
    realised: Option<WireDec>,
    /// `gain` split as each row's is ([`WireHolding`]): present only when
    /// some row's gain is split, and then over the same rows as `gain`.
    #[serde(skip_serializing_if = "Option::is_none")]
    price_gain: Option<WireDec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    currency_gain: Option<WireDec>,
}

impl From<&HoldingsTotals> for WireHoldingsTotals {
    fn from(totals: &HoldingsTotals) -> Self {
        Self {
            market_value: totals.market_value.into(),
            basis: totals.basis.map(WireDec::from),
            gain: totals.gain.map(WireDec::from),
            gain_pct: totals.gain_pct,
            realised: totals.realised.map(WireDec::from),
            price_gain: totals.price_gain.map(WireDec::from),
            currency_gain: totals.currency_gain.map(WireDec::from),
        }
    }
}

/// One currency's totals on a holdings report whose rows are in several:
/// `{currency, totals}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCurrencyTotals<T> {
    currency: String,
    totals: T,
}

/// What a holdings route adds as the Holdings page shows it: the totals per
/// currency, the Commodities control's offer, and the conversion's meta
/// (`unpriced`: the currencies a Show in left as they were).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireShown<T> {
    totals_by_currency: Vec<WireCurrencyTotals<T>>,
    commodities: WireCommodities,
    meta: WireReportMeta,
}

impl<T> WireShown<T> {
    fn new<R, S>(shown: &ledgeline_core::holdings::Shown<R, S>) -> Self
    where
        for<'s> T: From<&'s S>,
    {
        let totals = |entry: &CurrencyTotals<S>| WireCurrencyTotals {
            currency: entry.currency.0.clone(),
            totals: T::from(&entry.totals),
        };
        Self {
            totals_by_currency: shown.by_currency.iter().map(totals).collect(),
            commodities: WireCommodities::from(&shown.commodities),
            meta: WireReportMeta::converted(&shown.meta),
        }
    }
}

/// The full holdings report.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireHoldingsReport {
    as_of: String,
    base: String,
    holdings: Vec<WireHolding>,
    /// Positions closed over the period with a realised gain (additive).
    closed: Vec<WireClosedPosition>,
    accounts: Vec<String>,
    totals: WireHoldingsTotals,
    top_gainers: Vec<WireHolding>,
    top_losers: Vec<WireHolding>,
    warnings: Vec<WireWarning>,
    /// `live=1`: the newest intraday quote time (Unix seconds) that
    /// valued a row of this report, or `null` when none did.
    live_at: Option<i64>,
    /// `/api/holdings`: the report as the Holdings page shows it.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    shown: Option<WireShown<WireHoldingsTotals>>,
}

impl From<&HoldingsReport> for WireHoldingsReport {
    fn from(report: &HoldingsReport) -> Self {
        Self {
            as_of: report.as_of.clone(),
            base: report.base.clone(),
            holdings: report.holdings.iter().map(WireHolding::from).collect(),
            closed: report.closed.iter().map(WireClosedPosition::from).collect(),
            accounts: report.accounts.clone(),
            totals: (&report.totals).into(),
            top_gainers: report.top_gainers.iter().map(WireHolding::from).collect(),
            top_losers: report.top_losers.iter().map(WireHolding::from).collect(),
            warnings: report.warnings.iter().map(WireWarning::from).collect(),
            live_at: None,
            shown: None,
        }
    }
}

impl From<&ShownHoldings> for WireHoldingsReport {
    fn from(shown: &ShownHoldings) -> Self {
        Self {
            shown: Some(WireShown::new(shown)),
            ..Self::from(&shown.report)
        }
    }
}

/// One point of the holdings trend.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHoldingsPoint {
    date: String,
    bucket: String,
    label: String,
    market_value: WireDec,
    basis: Option<WireDec>,
    /// Net money INTO the scoped holdings during the bucket ending
    /// here — buys/transfers in positive, sells/transfers out negative; `0` on
    /// the first point.
    flow: WireDec,
    /// Cumulative time-weighted return since the first point, as
    /// a fraction; `null` before anything is held.
    return_pct: Option<f64>,
}

impl From<&HoldingsPoint> for WireHoldingsPoint {
    fn from(point: &HoldingsPoint) -> Self {
        Self {
            date: point.date.clone(),
            bucket: point.bucket.clone(),
            label: point.label.clone(),
            market_value: point.market_value.into(),
            basis: point.basis.map(WireDec::from),
            flow: point.flow.into(),
            return_pct: point.return_pct,
        }
    }
}

/// The holdings-over-time series.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireHoldingsSeries {
    base: String,
    points: Vec<WireHoldingsPoint>,
    has_basis: bool,
    /// The value range over the `anchor=` horizon unioned with
    /// these points (leading `<= 0` skipped), unpadded. `null` when no
    /// `anchor` was asked for, or nothing in either is above zero.
    anchor: Option<WireValueRange>,
    /// The return range (fractions) over the `anchor=` horizon,
    /// rebased to these points' start, unioned with their own `returnPct`.
    /// `null` when no `anchor` was asked for, or there is no return at all.
    return_anchor: Option<WireReturnRange>,
    /// `live=1`: the newest intraday quote time (Unix seconds) that
    /// valued the last point, or `null` when none did.
    live_at: Option<i64>,
    /// The currencies of the holdings the series leaves out, because a
    /// chart is drawn in one: as recorded, every currency but `base`; under
    /// a Show in, the ones nothing converts into it. Absent when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    not_shown: Vec<String>,
}

impl From<&HoldingsSeries> for WireHoldingsSeries {
    fn from(series: &HoldingsSeries) -> Self {
        Self {
            base: series.base.clone(),
            points: series.points.iter().map(WireHoldingsPoint::from).collect(),
            has_basis: series.has_basis,
            anchor: None,
            return_anchor: None,
            live_at: None,
            not_shown: Vec::new(),
        }
    }
}

impl From<&ShownSeries> for WireHoldingsSeries {
    fn from(shown: &ShownSeries) -> Self {
        Self {
            not_shown: shown.not_shown.iter().map(|c| c.0.clone()).collect(),
            ..Self::from(&shown.series)
        }
    }
}

/// `{min, max}`, each a [`WireDec`] like every other money value here.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireValueRange {
    min: WireDec,
    max: WireDec,
}

/// `{min, max}` returns as plain fractions — display-boundary numbers, like
/// every other percentage on this wire.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireReturnRange {
    min: f64,
    max: f64,
}

impl From<ReturnRange> for WireReturnRange {
    fn from(range: ReturnRange) -> Self {
        Self {
            min: range.min,
            max: range.max,
        }
    }
}

impl From<ValueRange> for WireValueRange {
    fn from(range: ValueRange) -> Self {
        Self {
            min: range.min.into(),
            max: range.max.into(),
        }
    }
}

/// One Other-holdings row: an ACCOUNT you own that is neither a security nor
/// cash. `commodities` is the balance as written, so the UI can print `1 HOUSE`
/// beside the dollar value. Null-valued keys are kept, matching `WireHolding`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOtherHolding {
    account: String,
    name: String,
    commodities: WireMixed,
    value: Option<WireDec>,
    cost: Option<WireDec>,
    change: Option<WireDec>,
    change_pct: Option<f64>,
    /// The commodity `value`, `cost` and `change` are in, as
    /// [`WireHolding`]'s `currency`.
    currency: String,
}

impl From<&OtherHolding> for WireOtherHolding {
    fn from(holding: &OtherHolding) -> Self {
        Self {
            account: holding.account.clone(),
            name: holding.name.clone(),
            commodities: wire_mixed(&holding.commodities),
            value: holding.value.map(WireDec::from),
            cost: holding.cost.map(WireDec::from),
            change: holding.change.map(WireDec::from),
            change_pct: holding.change_pct,
            currency: holding.currency.clone(),
        }
    }
}

/// An Other-holdings warning → `{account, kind, message}`. Keyed by ACCOUNT
/// rather than by symbol, because that is what a row is here.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOtherWarning {
    account: String,
    kind: &'static str,
    message: String,
}

impl From<&OtherHoldingsWarning> for WireOtherWarning {
    fn from(warning: &OtherHoldingsWarning) -> Self {
        Self {
            account: warning.account.clone(),
            kind: match warning.kind {
                OtherWarningKind::Unpriced => "unpriced",
                OtherWarningKind::UnpricedCost => "unpriced-cost",
            },
            message: warning.message.clone(),
        }
    }
}

/// Other-holdings totals: `value` always present; the rest null when refused.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOtherHoldingsTotals {
    value: WireDec,
    cost: Option<WireDec>,
    change: Option<WireDec>,
    change_pct: Option<f64>,
}

impl From<&OtherHoldingsTotals> for WireOtherHoldingsTotals {
    fn from(totals: &OtherHoldingsTotals) -> Self {
        Self {
            value: totals.value.into(),
            cost: totals.cost.map(WireDec::from),
            change: totals.change.map(WireDec::from),
            change_pct: totals.change_pct,
        }
    }
}

/// The full Other-holdings report.
///
/// The matching TREND has no wire type of its own: it is a
/// [`WireHoldingsSeries`], byte for byte, so the SPA decodes both trends with
/// one function and draws them with one chart component.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireOtherHoldingsReport {
    as_of: String,
    base: String,
    holdings: Vec<WireOtherHolding>,
    accounts: Vec<String>,
    totals: WireOtherHoldingsTotals,
    warnings: Vec<WireOtherWarning>,
    /// As [`WireHoldingsReport`]'s.
    live_at: Option<i64>,
    /// As [`WireHoldingsReport`]'s.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    shown: Option<WireShown<WireOtherHoldingsTotals>>,
}

impl From<&OtherHoldingsReport> for WireOtherHoldingsReport {
    fn from(report: &OtherHoldingsReport) -> Self {
        Self {
            as_of: report.as_of.clone(),
            base: report.base.clone(),
            holdings: report.holdings.iter().map(WireOtherHolding::from).collect(),
            accounts: report.accounts.clone(),
            totals: (&report.totals).into(),
            warnings: report.warnings.iter().map(WireOtherWarning::from).collect(),
            live_at: None,
            shown: None,
        }
    }
}

impl From<&ShownOtherHoldings> for WireOtherHoldingsReport {
    fn from(shown: &ShownOtherHoldings) -> Self {
        Self {
            shown: Some(WireShown::new(shown)),
            ..Self::from(&shown.report)
        }
    }
}

// ===========================================================================
// Query params, defaults, and helpers
// ===========================================================================

/// Seconds since the Unix epoch, from the system clock (0 for a clock set
/// before 1970). The server's one clock read: [`today_utc`] is built on it.
pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Current UTC date as `YYYY-MM-DD`, from the system clock.
///
/// The report engine is deliberately clock-free (see `reports::periods`);
/// "today" is a server-side request default only, so it lives here rather than
/// in `ledgeline-core`, and needs no third-party date dependency.
pub(crate) fn today_utc() -> String {
    let days = i64::try_from(unix_now() / 86_400).unwrap_or(0);
    // The calendar itself lives in `reports::periods` — this file used to carry a
    // verbatim copy of Howard Hinnant's `civil_from_days` (DRY-2). The clock read
    // stays here, because `reports` is deliberately clock-free.
    periods::iso_from_days(days)
}

/// Whether `date` is today somewhere, when it is `utc_today` in UTC. The page
/// sends its reader's own date: a day behind UTC's on a US evening, a day ahead
/// of it on an Asian morning.
fn could_be_today(date: &str, utc_today: &str) -> bool {
    (-1..=1).any(|days| periods::add_days(utc_today, days) == date)
}

/// Parse a report interval, defaulting to monthly when absent. Returns a `400`
/// for an unrecognized value.
pub(crate) fn parse_interval(raw: Option<&str>) -> Result<Interval, AppError> {
    match raw {
        None => Ok(Interval::Monthly),
        Some("daily") => Ok(Interval::Daily),
        Some("weekly") => Ok(Interval::Weekly),
        Some("monthly") => Ok(Interval::Monthly),
        Some("quarterly") => Ok(Interval::Quarterly),
        Some("yearly") => Ok(Interval::Yearly),
        Some(other) => Err(AppError::BadRequest(format!(
            "unknown interval '{other}' (expected daily|weekly|monthly|quarterly|yearly)"
        ))),
    }
}

/// Validate a bucket count, defaulting to [`DEFAULT_COUNT`] when absent. Returns
/// a `400` for anything outside `1..=MAX_BUCKETS`.
///
/// This REJECTS rather than clamps, deliberately. `count` drives how many
/// periods a chart plots, so silently turning `count=1000000` into 1200 would
/// answer a question the caller did not ask with a plausible-looking chart —
/// exactly the "displays a plausible number instead of an error" failure mode
/// this review is against. `count=0` is likewise a caller bug, not a request for
/// an empty chart. A 400 with the accepted range is the honest answer, and it
/// matches [`parse_interval`]'s established handling of an unrecognized value.
///
/// Note `count` deserializes as `usize`, so a negative or non-integer value is
/// already rejected by serde as a `400` before reaching here; this covers the
/// in-range-for-`usize`-but-nonsensical values (`0`, `u64::MAX`) that reached
/// `Vec::with_capacity` and aborted the request with a `capacity overflow`
/// panic. See SEC-2.
fn parse_count(raw: Option<usize>) -> Result<usize, AppError> {
    match raw {
        None => Ok(DEFAULT_COUNT),
        Some(count) if (1..=MAX_BUCKETS).contains(&count) => Ok(count),
        Some(other) => Err(AppError::BadRequest(format!(
            "count {other} is out of range (expected 1..={MAX_BUCKETS})"
        ))),
    }
}

/// The `since` value that asks for a series starting at the scope's first
/// holding activity rather than at a date the caller already knows.
const SINCE_INCEPTION: &str = "inception";

/// Resolve a holdings series' [`SeriesWindow`] from its query: either the
/// original `interval` + `count` pair (unchanged, `count` trailing buckets
/// ending at `asOf`), or a `since` START from which the count is derived. A
/// dated `since` is also where the first point is taken (`SeriesWindow::start`).
///
/// `since` is how the SPA asks for a window it cannot count itself. "All time"
/// begins at the scope's first holding activity on THIS tab, which only the
/// engine knows, so `since=inception` resolves it here rather than making the
/// SPA guess; `interval=auto` then picks a granularity for the span
/// ([`auto_interval`]). An explicit date works with any interval.
///
/// Every mis-combination is a `400`, matching [`parse_interval`] and
/// [`parse_count`]: `count` beside `since` (two answers to one question),
/// `auto` without `since` (nothing to size it by), a `since` after `asOf`, or a
/// span needing more than [`MAX_BUCKETS`] buckets.
///
/// `inception` answers the tab's first holding date, and is only called for
/// `since=inception`. Runs on the blocking pool: that scans the journal.
pub(crate) fn series_window(
    scope: &HoldingsScope,
    interval: Option<&str>,
    count: Option<usize>,
    since: Option<&str>,
    inception: impl FnOnce() -> Result<Option<String>, AppError>,
) -> Result<SeriesWindow, AppError> {
    let Some(since) = since.map(str::trim).filter(|value| !value.is_empty()) else {
        if interval == Some("auto") {
            return Err(AppError::BadRequest(
                "interval=auto needs a since to size the window by".to_string(),
            ));
        }
        return Ok(SeriesWindow::counted(
            parse_interval(interval)?,
            parse_count(count)?,
        ));
    };
    if let Some(count) = count {
        return Err(AppError::BadRequest(format!(
            "count {count} and since '{since}' both set the window's length; send one"
        )));
    }
    let dated = since != SINCE_INCEPTION;
    let start = if !dated {
        let first = inception()?;
        // Nothing held yet: a one-point series at `asOf`, which the chart
        // reports as empty in words rather than as a line on the axis.
        first.unwrap_or_else(|| scope.as_of.clone())
    } else {
        checked_date("since", since)?
    };
    if start.as_str() > scope.as_of.as_str() {
        return Err(AppError::BadRequest(format!(
            "since {start} is after asOf {}",
            scope.as_of
        )));
    }
    let interval = match interval {
        Some("auto") => auto_interval(&start, &scope.as_of),
        other => parse_interval(other)?,
    };
    let count = series_count(&start, &scope.as_of, interval);
    if count > MAX_BUCKETS {
        return Err(AppError::BadRequest(format!(
            "since {start} needs {count} buckets at this interval (at most {MAX_BUCKETS}); \
             choose a coarser interval"
        )));
    }
    Ok(SeriesWindow {
        interval,
        count,
        start: dated.then_some(start),
    })
}

/// The deepest account a `depth` param may ask for.
///
/// Nothing in the engine breaks past it — `at_depth` is a filter, and hledger
/// imposes no limit of its own — so this is not a crash guard. It is
/// [`parse_count`]'s judgement applied to the other clamp: no chart of accounts
/// is a hundred segments deep, so `depth=1000000` is a typo, and serving it the
/// same report `depth=100` would give hides the typo behind a plausible-looking
/// answer.
const MAX_DEPTH: usize = 100;

/// Validate an account-depth clamp, passing ABSENT through as "no clamp".
///
/// `depth=0` stays legal: it is hledger's "totals only", and every total this
/// crate serves is summed from the unclamped accounts, so it reports figures
/// rather than zeros (RPT-4). A negative or non-integer value is already a `400`
/// from serde before it reaches here.
///
/// Because `0` is already spoken for, "unlimited" cannot be a depth VALUE at
/// all — so it is the absence of one, which is also what an omitted clamp
/// naturally reads as. The alternative, some large sentinel, would make the
/// contract "a number nobody's chart of accounts exceeds" instead of a stated
/// fact, and `MAX_DEPTH` below exists precisely to reject numbers like that as
/// the typos they usually are.
///
/// Only the NEW `/api/reports/balancesheet/grouped` route runs this. The older
/// report routes still take `depth` unchecked; tightening them would change
/// answers the committed `fixtures/native/v1/` goldens pin, so that is a
/// separate change with its own regeneration.
fn parse_depth(raw: Option<usize>) -> Result<Option<usize>, AppError> {
    match raw {
        None => Ok(None),
        Some(depth) if depth <= MAX_DEPTH => Ok(Some(depth)),
        Some(other) => Err(AppError::BadRequest(format!(
            "depth {other} is out of range (expected 0..={MAX_DEPTH})"
        ))),
    }
}

/// The query parameters a convertible report reads (the grouped balance
/// sheet and its columns, the grouped income statement and its flows, and
/// Reports › Accounts), as sent.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ConversionQuery<'a> {
    /// `none` (default) | `market` | `cost`.
    pub(crate) value: Option<&'a str>,
    /// A commodity to show everything in (hledger's `-X`); implies `market`.
    pub(crate) value_in: Option<&'a str>,
    /// `1` | `0`: amounts with a cost become that cost first (hledger's `-B`).
    pub(crate) at_cost: Option<&'a str>,
    /// Comma list: keep only amounts in these (hledger's `cur:`).
    pub(crate) only: Option<&'a str>,
    /// Comma list: drop amounts in these.
    pub(crate) except: Option<&'a str>,
}

/// Parse a convertible report's [`ConversionQuery`] into a [`Conversion`],
/// with the `value` spelling the response echoes.
///
/// - `value`: `none` (as recorded, the default), `market` (market value:
///   each commodity in its own latest `P` price's commodity, as hledger's
///   `-V`, or else its purchase price's, see [`ShowIn::Market`]), or `cost`
///   (the older spelling of `atCost=1` with nothing converted).
/// - `valueIn`, trimmed: show everything in it, hledger's `-X`. It implies
///   `market` whatever `value` says, and composes with `cost`/`atCost=1` as
///   `-B -X` does. Admission (does it convert anything here?) is the report's
///   own question, asked over its own postings. Present but empty
///   (`valueIn=`) is the bare-number commodity `""`; only an absent one
///   converts nothing.
/// - `atCost`: `1`/`true` or `0`/`false`.
/// - `only` / `except`: comma lists, each entry trimmed; applied to each
///   amount's own commodity before anything else. An entry that is empty is
///   the bare-number commodity `""`, so `only=` keeps the bare amounts alone
///   and `only=$,` keeps them beside `$`. Both at once is a `400`.
///
/// The echo is `market` whenever something is valued, else `cost` for
/// at-cost amounts, else `none`, so the response says which basis produced
/// the numbers it carries.
pub(crate) fn parse_conversion(
    query: ConversionQuery<'_>,
) -> Result<(Conversion, &'static str), AppError> {
    parse_expecting(query, "market|cost|none")
}

/// [`parse_conversion`], whose `400` for any other `value` says it `expected`
/// one of these.
fn parse_expecting(
    query: ConversionQuery<'_>,
    expected: &str,
) -> Result<(Conversion, &'static str), AppError> {
    let (market, cost) = match query.value {
        None | Some("none") => (false, false),
        Some("market") => (true, false),
        Some("cost") => (false, true),
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "unknown value '{other}' (expected {expected})"
            )));
        }
    };
    let at_cost = match query.at_cost {
        None | Some("0" | "false") => cost,
        Some("1" | "true") => true,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "atCost={other}: expected 1 or 0"
            )));
        }
    };
    let target = query
        .value_in
        .map(|symbol| Commodity(symbol.trim().to_string()));
    let show_in = match target {
        Some(target) => ShowIn::In(target),
        None if market => ShowIn::Market,
        None => ShowIn::AsRecorded,
    };
    let filter = match (
        parse_commodity_list(query.only),
        parse_commodity_list(query.except),
    ) {
        (Some(_), Some(_)) => {
            return Err(AppError::BadRequest(
                "only and except cannot be combined: send one of them".to_string(),
            ));
        }
        (Some(kept), None) => CommodityFilter::Only(kept),
        (None, Some(dropped)) => CommodityFilter::Except(dropped),
        (None, None) => CommodityFilter::All,
    };
    let conversion = Conversion {
        filter,
        at_cost,
        show_in,
    };
    let label = value_label(&conversion);
    Ok((conversion, label))
}

/// [`parse_conversion`] for a report that also takes `value=main`: the money
/// the books mostly use ([`Asked::MainMoney`]), worked out from the journal
/// where the report is. What the app asks for when the user has chosen
/// nothing. A `valueIn` beside it wins, as over every `value`.
pub(crate) fn parse_asked(query: ConversionQuery<'_>) -> Result<Asked, AppError> {
    let main = query.value == Some("main");
    let query_without_main = ConversionQuery {
        value: query.value.filter(|_| !main),
        ..query
    };
    let (conversion, _) = parse_expecting(query_without_main, "market|main|cost|none")?;
    Ok(if main && query.value_in.is_none() {
        Asked::MainMoney(conversion)
    } else {
        Asked::Exactly(conversion)
    })
}

/// The `value` a response says its figures are on: `market`, `cost` or `none`.
fn value_label(conversion: &Conversion) -> &'static str {
    match (&conversion.show_in, conversion.at_cost) {
        (ShowIn::Market | ShowIn::In(_), _) => "market",
        (ShowIn::AsRecorded, true) => "cost",
        (ShowIn::AsRecorded, false) => "none",
    }
}

/// A comma list of commodity symbols, each trimmed; `None` when absent. An
/// entry that is empty is the bare-number commodity `""` (hledger reads a
/// bare `2,500.00` as one commodity with an empty name), so a present but
/// empty list names it alone.
fn parse_commodity_list(raw: Option<&str>) -> Option<BTreeSet<Commodity>> {
    raw.map(|list| {
        list.split(',')
            .map(|symbol| Commodity(symbol.trim().to_string()))
            .collect()
    })
}

/// The price source every convertible report reads: the journal's `P`
/// directives, the prices its costs imply, and its unit aliases' rates, with
/// which commodities the journal uses as money.
pub(crate) fn report_prices(journal: &Journal) -> Result<ReportPrices, ReportError> {
    Ok(ReportPrices::of(journal)?)
}

/// Parse the grouped income statement's `compare` mode, defaulting to the
/// preceding equal-length window.
///
/// Rejects rather than defaults, exactly as [`parse_conversion`] does: `compare`
/// decides whether a whole column of figures is on the page, so quietly serving
/// the default for `compare=yoy` would answer a question the caller did not ask.
fn parse_compare(raw: Option<&str>) -> Result<bool, AppError> {
    match raw {
        None | Some("previous") => Ok(true),
        Some("none") => Ok(false),
        Some(other) => Err(AppError::BadRequest(format!(
            "unknown compare '{other}' (expected previous|none)"
        ))),
    }
}

/// Parse a ranged report's column grain: `total` is `None` — ONE column over
/// the whole `[from, to]` — and anything else is a bucketing [`Interval`],
/// spelled as [`parse_interval`] spells it. Absent is `default`, which is what
/// lets the P&L default to Total while cash flow keeps defaulting to monthly.
fn parse_grain(raw: Option<&str>, default: Option<Interval>) -> Result<Option<Interval>, AppError> {
    match raw {
        None => Ok(default),
        Some("total") => Ok(None),
        Some(other) => parse_interval(Some(other)).map(Some).map_err(|_| {
            AppError::BadRequest(format!(
                "unknown interval '{other}' (expected total|daily|weekly|monthly|quarterly|yearly)"
            ))
        }),
    }
}

/// Validate a ranged report's window: `from` may not be after `to`, and the
/// `interval` may not split it into more than [`MAX_BUCKETS`] columns.
///
/// Both are rejected rather than repaired, for [`parse_count`]'s reason: a
/// backwards range served as an empty report, or a daily century silently cut
/// to 1200 columns, is a plausible-looking answer to a question nobody asked.
/// The count is measured arithmetically ([`series_count`]) before anything is
/// walked.
pub(crate) fn check_range(
    from: &str,
    to: &str,
    interval: Option<Interval>,
) -> Result<(), AppError> {
    if from > to {
        return Err(AppError::BadRequest(format!(
            "from {from} is after to {to}"
        )));
    }
    match interval.map(|interval| series_count(from, to, interval)) {
        Some(count) if count > MAX_BUCKETS => Err(AppError::BadRequest(format!(
            "{from} to {to} is {count} columns at this interval (at most {MAX_BUCKETS})"
        ))),
        _ => Ok(()),
    }
}

/// Validate one date and normalize it to ISO `YYYY-MM-DD`, or return the reason
/// it is not a date. [`parse_date`] wraps the reason in a `400`.
///
/// **Why this has to exist (RPT-4).** The whole report engine orders and windows
/// dates by comparing the strings themselves (`reports::aggregate`,
/// `reports::periods`), which is only chronological because every date it has
/// ever seen came out of the journal parser as a fixed-width `YYYY-MM-DD`. A
/// query param bypassed that parser entirely, so a hand-typed `?end=2026-7-1`
/// stayed `"2026-7-1"` — a string that sorts ABOVE `"2026-12-31"` and whose
/// month slice is `"7-"`, i.e. bucket `2026-00`. Nothing errored: the balance
/// sheet quietly served the all-time total, the period reports grew a garbage
/// trailing bucket, and `?asOf=` (empty) sorted below everything and served an
/// empty report with a `200`. Validating the shape here restores the invariant
/// the engine assumes rather than teaching every comparison to distrust it.
///
/// **What is accepted** is exactly what hledger's own `-b`/`-e` accept, verified
/// against `hledger 1.52`: a four-digit year, `-`, `/` or `.` separators, and
/// unpadded month/day components. `2026-7-1`, `2026/7/1` and `2026.7.1` all
/// normalize to `2026-07-01` — the same normalization Ledgeline's journal parser
/// (`parse::normalize_date`) already applies to journal dates, so a date that is
/// legal INSIDE a journal is also legal in a URL, and a URL answer agrees with
/// `hledger -e <same-date>`. hledger rejects `26-07-01`, `2026-13-01`,
/// `2026-02-30` and `garbage`; so do we.
fn normalize_iso_date(raw: &str) -> Result<String, String> {
    const SHAPE: &str = "expected YYYY-MM-DD (a four-digit year, then month and day, \
                         separated by `-`, `/` or `.`)";

    let parts: Vec<&str> = raw.split(['-', '/', '.']).collect();
    let [year_src, month_src, day_src] = parts[..] else {
        return Err(SHAPE.to_string());
    };
    // Digits only, and width-checked: a 4-digit year is what keeps the ISO form
    // fixed-width, which is what makes the engine's lexical ordering correct.
    let component = |src: &str, widths: std::ops::RangeInclusive<usize>| -> Option<i64> {
        (widths.contains(&src.len()) && src.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| src.parse().ok())
            .flatten()
    };
    let (Some(year), Some(month), Some(day)) = (
        component(year_src, 4..=4),
        component(month_src, 1..=2),
        component(day_src, 1..=2),
    ) else {
        return Err(SHAPE.to_string());
    };
    // The day must be valid FOR ITS MONTH: `2026-02-30` and `2023-02-29` are
    // shaped like dates but are not dates, and hledger rejects both. Mirrors the
    // PARSE-6 check the journal parser applies (`parse::normalize_date`).
    if !(1..=12).contains(&month) {
        return Err(format!("there is no month {month}"));
    }
    if !(1..=periods::days_in_month(year, month)).contains(&day) {
        return Err(format!(
            "month {month:02} of {year:04} has no day {day} (it has {})",
            periods::days_in_month(year, month)
        ));
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

/// Validate `raw` as an ISO date, naming `field` in the `400` message.
///
/// `pub(crate)` because a projection scenario carries event DATES in its request
/// BODY rather than in a query string, and those dates reach the same bucket
/// math with the same RPT-4 exposure: an unvalidated `2027-6-1` sorts above
/// `2027-12-31` and buckets as `2027-00`.
pub(crate) fn checked_date(field: &str, raw: &str) -> Result<String, AppError> {
    normalize_iso_date(raw)
        .map_err(|reason| AppError::BadRequest(format!("invalid {field} date '{raw}': {reason}")))
}

/// Validate a date param, falling back to `default` when it is absent.
///
/// An EXPLICIT but malformed value — including an explicit empty one, which used
/// to sort below every real date and produce an empty report — is a `400`,
/// matching [`parse_interval`] and [`parse_count`]: the caller asked a question
/// we cannot answer, and a report for some other date is not the answer. (The
/// SPA's `queryString` omits empty params rather than sending them, so this
/// costs it nothing.)
pub(crate) fn parse_date(
    field: &str,
    raw: Option<String>,
    default: impl FnOnce() -> String,
) -> Result<String, AppError> {
    match raw {
        None => Ok(default()),
        Some(value) => checked_date(field, &value),
    }
}

/// Validate an OPTIONAL date param, where absent AND empty both mean `None`.
///
/// Only `gainSince` uses this: an empty `gainSince` is its documented sentinel
/// for "all-time gain" (see [`holdings`]), so unlike the defaulted params above
/// an empty value here is a real request, not a malformed date.
pub(crate) fn parse_opt_date(field: &str, raw: Option<String>) -> Result<Option<String>, AppError> {
    match raw.filter(|value| !value.is_empty()) {
        None => Ok(None),
        Some(value) => checked_date(field, &value).map(Some),
    }
}

/// The "biggest change" floor used when `changeMin` is absent: $10 in the base
/// commodity.
const DEFAULT_CHANGE_MIN: Dec = Dec::new(1000, 2);

/// Validate a `changeMin` magnitude, defaulting to [`DEFAULT_CHANGE_MIN`] when
/// absent or empty. Returns a `400` for anything [`Dec::parse`] rejects.
///
/// This REJECTS rather than falling back, for the same reason as [`parse_count`]:
/// `changeMin` is the floor that decides which rows appear in the "biggest
/// change" boxes, so quietly substituting $10 for a value the caller wrote (say
/// `changeMin=$500`, or a comma-decimal `changeMin=500,00`) answers a different
/// question with a shorter, plausible-looking list and no way to tell.
///
/// Note the decimal mark is `.`, so `,`/`_`/space are digit-group separators —
/// `changeMin=1,000` is a well-formed 1000 and stays accepted.
fn parse_change_min(raw: Option<&str>) -> Result<Dec, AppError> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(DEFAULT_CHANGE_MIN),
        Some(value) => Dec::parse(value, '.')
            .map_err(|err| AppError::BadRequest(format!("invalid changeMin '{value}': {err}"))),
    }
}

/// Parse a holdings scope mode, defaulting to `include` when absent. Returns a
/// `400` for an unrecognized value.
fn parse_mode(raw: Option<&str>) -> Result<ScopeMode, AppError> {
    match raw {
        None | Some("include") => Ok(ScopeMode::Include),
        Some("exclude") => Ok(ScopeMode::Exclude),
        Some(other) => Err(AppError::BadRequest(format!(
            "unknown mode '{other}' (expected include|exclude)"
        ))),
    }
}

/// The `400` for a holdings `valueIn` nothing in scope converts into: an
/// [`AppError::Unconvertible`], as on the reports.
fn unvaluable(target: &Commodity) -> AppError {
    AppError::Unconvertible(format!(
        "cannot value these holdings in '{}': no price directive or cost annotation connects \
         any holding in scope to it",
        target.0
    ))
}

/// A Holdings view's error as the holdings routes answer it: a Show in
/// nothing converts into is [`unvaluable`].
fn holdings_error(error: ReportError) -> AppError {
    match error {
        ReportError::Unconvertible(target) => unvaluable(&target),
        other => other.into(),
    }
}

/// The scope a holdings route reads: its accounts, date and gain window,
/// with no valuation commodity — on the Holdings page's routes the view
/// ([`holdings_conversion`]) says what the money is shown in.
fn request_scope(
    accounts: Option<&str>,
    mode: Option<&str>,
    as_of: Option<String>,
    gain_since: Option<String>,
    return_income: ReturnIncome,
) -> Result<HoldingsScope, AppError> {
    Ok(HoldingsScope {
        accounts: parse_accounts(accounts),
        mode: parse_mode(mode)?,
        as_of: parse_date("asOf", as_of, today_utc)?,
        gain_since: parse_opt_date("gainSince", gain_since)?,
        value_in: None,
        selection: BTreeSet::new(),
        return_income,
    })
}

/// What the Holdings page's Commodities control asks of a holdings route,
/// read as every convertible report reads it ([`parse_conversion`]):
///
/// - `valueIn`, trimmed: show everything in it, each price converted at the
///   valuation date's rate and each lot's basis at its purchase date's, by
///   any chain of `P` directives and cost-implied prices. Nothing in scope
///   converting into it is a `400`. Absent: as recorded, each holding in the
///   currency it is quoted in. Present but empty is the bare-number
///   commodity `""`, as on the reports.
/// - `value`: `none` or `market`, both as recorded (Holdings is always at
///   market). `cost`, like `atCost=1`, is a `400`: a holding's basis is its
///   cost already.
/// - `only` / `except`: keep, or drop, the holdings quoted (on Other, held)
///   in these currencies, matched by currency identity. Both at once is a
///   `400`.
fn holdings_conversion(
    value: Option<&str>,
    value_in: Option<&str>,
    at_cost: Option<&str>,
    only: Option<&str>,
    except: Option<&str>,
) -> Result<Conversion, AppError> {
    let (conversion, _) = parse_conversion(ConversionQuery {
        value,
        value_in,
        at_cost,
        only,
        except,
    })?;
    if conversion.at_cost {
        return Err(AppError::BadRequest(
            "holdings have no at-cost view: each holding's basis is its cost already".to_string(),
        ));
    }
    Ok(conversion)
}

/// [`holdings_conversion`]'s choice as the holdings engine reads it.
pub(crate) fn holdings_view(conversion: &Conversion) -> HoldingsView {
    HoldingsView {
        show_in: match &conversion.show_in {
            ShowIn::In(target) => Some(target.clone()),
            ShowIn::Market | ShowIn::AsRecorded => None,
        },
        filter: conversion.filter.clone(),
    }
}

/// The holdings a filter leaves: `None` without one.
type FilterHoldings = Option<AccountCommodities>;

/// `scope` over `kept`, the ones [`Reading::whole_holdings`] found.
fn within_filter(scope: HoldingsScope, kept: &FilterHoldings) -> HoldingsScope {
    match kept {
        None => scope,
        Some(kept) => scope.narrowed(kept),
    }
}

/// The accounts a page offers to choose from, of those the filter leaves
/// something of: in the account, or in one below it, which it can be a row for.
fn offered_accounts(offered: Vec<String>, kept: &FilterHoldings) -> Vec<String> {
    match kept {
        None => offered,
        Some(kept) => offered
            .into_iter()
            .filter(|account| kept.keys().any(|held| account_matches(account, held)))
            .collect(),
    }
}

/// The holdings filter on a resolved scope: `raw` is the tab's comma
/// list — `symbols` on Stocks, `rows` (row accounts) on Other — in the same
/// shape as `accounts`, and empty/absent keeps every row.
fn with_selection(scope: HoldingsScope, raw: Option<&str>) -> HoldingsScope {
    HoldingsScope {
        selection: parse_accounts(raw),
        ..scope
    }
}

/// Split a comma-separated `accounts` param into a set of subtree roots, trimming
/// whitespace and dropping empties. `None`/empty ⇒ the empty set = all accounts.
/// The holdings `symbols`/`rows` filters are the same shape and parse here too.
fn parse_accounts(raw: Option<&str>) -> BTreeSet<String> {
    raw.map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|account| !account.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

/// The default cost-of-living exclusion list when the request omits `exclude`:
/// tax accounts. (Mortgage principal and investment/savings transfers are not
/// expense postings, so they never enter the expense total in the first place.)
/// Overridable per request; a config file will supersede this later.
const DEFAULT_COST_EXCLUDE: &[&str] = &["expenses:tax", "expenses:taxes"];

/// Split a comma-separated exclusion param, falling back to `defaults` when the
/// param is absent. An explicit empty value (`exclude=`) means "exclude
/// nothing" — distinct from omitting it, which keeps the defaults.
fn parse_csv(raw: Option<&str>, defaults: &[&str]) -> Vec<String> {
    match raw {
        None => defaults.iter().map(|item| (*item).to_string()).collect(),
        Some(value) => value
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

/// The default comparison-span start when the request omits `start`: the first
/// day of the month 24 months before `end` (a trailing two-year "Year-over-
/// year" window). The SPA normally sends explicit month-aligned dates.
///
/// This was a third copy of the month-index arithmetic, with its OWN malformed-
/// date fallback (`1970`/`1`, where `periods::parts` falls back to `0`). The
/// fallback is unreachable — `end` has already been through `parse_date` →
/// `normalize_iso_date`, so a malformed value is a 400 and the default is
/// `today_utc()` — so unforking it costs nothing and removes the divergence.
fn default_insights_start(end: &str) -> String {
    format!("{}-01", &periods::add_months(end, -24)[..7])
}

/// The `end`/`interval`/`count`/`depth` window shared by the three bucketed
/// reports (`cashflow`, `networth`, `budget`), resolved and validated once.
///
/// The query STRUCTS stay separate and flat on purpose. The obvious collapse —
/// one `Window` struct `#[serde(flatten)]`ed into each query — does not work
/// here: `axum::extract::Query` deserializes through `serde_urlencoded`, and
/// `flatten` forces every value through serde's internal `Content` buffer,
/// which for urlencoded input is always a string. `?depth=2` then fails with
/// `invalid type: string "2", expected usize`, turning five working endpoints
/// into `400`s. (Verified against `serde_urlencoded 0.7.1`; the golden fixtures
/// pin `depth=`/`count=`, so the suite catches it — but the deduplication has to
/// happen on THIS side of the extractor, not in the derive.)
///
/// `pub(crate)` for [`projections_api`](crate::projections_api), which resolves
/// the same four params: an interval the cash-flow report rejects has to be
/// rejected there identically, and a second copy of this would be a second
/// answer to "is `count=0` a request or a bug".
#[derive(Debug)]
pub(crate) struct Window {
    pub(crate) end: String,
    pub(crate) interval: Interval,
    pub(crate) count: usize,
    pub(crate) depth: usize,
}

impl Window {
    /// Validate the four params together, in the order the handlers used to.
    pub(crate) fn resolve(
        end: Option<String>,
        interval: Option<&str>,
        count: Option<usize>,
        depth: Option<usize>,
    ) -> Result<Self, AppError> {
        Self::resolve_named("end", end, interval, count, depth)
    }

    /// [`Window::resolve`], naming the date param something other than `end`.
    ///
    /// The projections run endpoint calls its date `asOf` — it is the day
    /// opening balances are taken, not the day a report ends — and a `400`
    /// reading "invalid end" for a field the caller spelled `asOf` sends them
    /// looking for a param they did not send.
    pub(crate) fn resolve_named(
        field: &str,
        date: Option<String>,
        interval: Option<&str>,
        count: Option<usize>,
        depth: Option<usize>,
    ) -> Result<Self, AppError> {
        Ok(Self {
            end: parse_date(field, date, today_utc)?,
            interval: parse_interval(interval)?,
            count: parse_count(count)?,
            depth: depth.unwrap_or(DEFAULT_DEPTH),
        })
    }
}

/// The journal's statement declarations, read by the Reports handlers and the
/// projected statements alike (see [`StatementShape`]'s own docs in core).
pub(crate) use ledgeline_core::reports::StatementShape;

/// `?asOf=&depth=` — balance sheet.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BalanceSheetQuery {
    as_of: Option<String>,
    depth: Option<usize>,
}

/// `?asOf=&depth=&value=&valueIn=&atCost=&only=&except=` — grouped balance
/// sheet.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BalanceSheetGroupedQuery {
    as_of: Option<String>,
    depth: Option<usize>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show every figure in this commodity (hledger's `-X`), implying
    /// `market`. A commodity nothing on the report converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// `?from=&to=&interval=&depth=&value=&valueIn=&atCost=&only=&except=` — the
/// grouped balance sheet at the end of each period (see
/// [`balancesheet_columns`]).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BalanceSheetColumnsQuery {
    from: Option<String>,
    to: Option<String>,
    /// `total` | `monthly` (default) | `quarterly` | `yearly` (also daily/weekly).
    interval: Option<String>,
    depth: Option<usize>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show every figure in this commodity (hledger's `-X`), implying
    /// `market`. A commodity nothing on the report converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// `?from=&to=&depth=` — income statement.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncomeStatementQuery {
    from: Option<String>,
    to: Option<String>,
    depth: Option<usize>,
}

/// `?from=&to=&value=&valueIn=&atCost=&only=&except=&compare=` — grouped
/// income statement.
///
/// Deliberately NO `depth`: this report has none. Groups are the reading and the
/// accounts inside one are a drill-down, so a clamp could only hide accounts the
/// reader has no remaining control to ask for — the same correction that took
/// the slider off the balance-sheet tab.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncomeStatementGroupedQuery {
    from: Option<String>,
    to: Option<String>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show every figure in this commodity (hledger's `-X`), implying
    /// `market`. A commodity nothing on the report converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
    /// `previous` (default) | `none`. Must be absent or `none` when `interval`
    /// is not `total`: an interval statement has no prior comparison.
    compare: Option<String>,
    /// `total` (default) | `monthly` | `quarterly` | `yearly` (also `daily`,
    /// `weekly`). Anything but `total` reports one column per bucket across
    /// `[from, to]` plus their Total.
    interval: Option<String>,
    /// Clip each group's rows to this many account segments,
    /// `hledger is --depth N`. Absent = unlimited; `0` = no rows (totals only).
    depth: Option<usize>,
    /// `1` adds the Budget column: every row and total gains a
    /// `budget` figure from the journal's `~` goals over `[from, to]`.
    budget: Option<String>,
}

/// `?from=&to=&value=&valueIn=&atCost=&only=&except=` for the income
/// statement's flow graphs: the statement's own conversion, so the diagrams
/// and the table beside them read the same figures.
///
/// No `depth` for [`IncomeStatementGroupedQuery`]'s reason, and no `compare`
/// because neither graph has a comparison column.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncomeStatementFlowsQuery {
    from: Option<String>,
    to: Option<String>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show every figure in this commodity (hledger's `-X`), implying
    /// `market`. A commodity nothing on the report converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// Each convertible report's query, read as a [`ConversionQuery`].
macro_rules! conversion_query {
    ($($query:ty),+) => {$(
        impl $query {
            fn conversion(&self) -> ConversionQuery<'_> {
                ConversionQuery {
                    value: self.value.as_deref(),
                    value_in: self.value_in.as_deref(),
                    at_cost: self.at_cost.as_deref(),
                    only: self.only.as_deref(),
                    except: self.except.as_deref(),
                }
            }
        }
    )+};
}

conversion_query!(
    BalanceSheetGroupedQuery,
    BalanceSheetColumnsQuery,
    IncomeStatementGroupedQuery,
    IncomeStatementFlowsQuery,
    AccountsQuery,
    CashFlowQuery,
    NetWorthQuery
);

/// `?from=&to=&interval=&depth=&value=&valueIn=&atCost=&only=&except=` —
/// cash flow — or the legacy `?end=&interval=&count=&depth=` window when
/// `from` is absent.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CashFlowQuery {
    from: Option<String>,
    to: Option<String>,
    end: Option<String>,
    interval: Option<String>,
    count: Option<usize>,
    depth: Option<usize>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show everything in this commodity (hledger's `-X`).
    value_in: Option<String>,
    /// `1`: cash with a cost is taken at that cost too (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// `?end=&interval=&count=&depth=&value=&valueIn=&atCost=&only=&except=` —
/// net worth, which is always valued (see [`networth`]).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetWorthQuery {
    end: Option<String>,
    interval: Option<String>,
    count: Option<usize>,
    depth: Option<usize>,
    /// `market` (the default) | `cost`. `none` is refused: net worth values.
    value: Option<String>,
    /// Show everything in this commodity (hledger's `-X`).
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// `?end=&interval=&count=&depth=&budgetDesc=&asOf=` plus the conversion
/// params — budget report.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BudgetQuery {
    end: Option<String>,
    interval: Option<String>,
    count: Option<usize>,
    depth: Option<usize>,
    budget_desc: Option<String>,
    /// The day the summary's pace is measured at — the CLIENT's today, so the
    /// server's time zone cannot move a bar (as `?today=` on diagnostics).
    /// Defaults to the server's UTC date.
    as_of: Option<String>,
    /// `none` (default) | `market` | `cost`. See [`parse_conversion`].
    value: Option<String>,
    /// Show every actual and goal in this commodity, implying `market`. A
    /// commodity nothing on the report converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// `?end=&interval=&count=&depth=` plus the conversion params — the budget's
/// unbudgeted categories.
///
/// The same window params as [`BudgetQuery`], resolved through the same
/// [`Window`], so the bars and the gaps under them cannot be given different
/// spans, and the same conversion, so they read in the same commodity. No
/// `budgetDesc`: the question is "what does my budget not mention", which a
/// description filter over the rules cannot narrow.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GapsQuery {
    end: Option<String>,
    interval: Option<String>,
    count: Option<usize>,
    depth: Option<usize>,
    /// As [`BudgetQuery::value`].
    value: Option<String>,
    /// As [`BudgetQuery::value_in`].
    value_in: Option<String>,
    /// As [`BudgetQuery::at_cost`].
    at_cost: Option<String>,
    /// As [`BudgetQuery::only`].
    only: Option<String>,
    /// As [`BudgetQuery::except`].
    except: Option<String>,
}

conversion_query!(BudgetQuery, GapsQuery);

/// `?start=&end=&exclude=` — insights dashboard.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InsightsQuery {
    start: Option<String>,
    end: Option<String>,
    /// Comma-separated account-name prefixes excluded from cost of living.
    exclude: Option<String>,
    /// Minimum base-commodity magnitude for a "biggest change" row (e.g. `10`).
    change_min: Option<String>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show the dashboard in this commodity: flows at their dates, balances at
    /// each period's end. A commodity nothing converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only these commodities, before any conversion.
    only: Option<String>,
    /// Comma list: drop these commodities, before any conversion.
    except: Option<String>,
}

conversion_query!(InsightsQuery);

/// `?start=&end=&dims=&detail=` — startup metrics.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaasQuery {
    start: Option<String>,
    end: Option<String>,
    /// Comma-separated dimension keys (default `segment,product,class,region`).
    dims: Option<String>,
    /// `customers` adds the customer × month matrix (the export's detail).
    detail: Option<String>,
    /// "Today" (default: the server's today, as `/api/subscriptions`): a
    /// month counts as complete only once its last day is on or before both
    /// `end` and `asOf`.
    as_of: Option<String>,
}

/// `?asOf=&lookback=&minMonthly=&minAnnual=` — subscription detection.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SubscriptionsQuery {
    as_of: Option<String>,
    /// Months of history to scan (default 24).
    lookback: Option<i64>,
    /// Charges needed before a monthly cadence is believed (default 5).
    min_monthly: Option<usize>,
    /// Charges needed before an annual cadence is believed (default 2).
    min_annual: Option<usize>,
    /// Months a charge may go unseen — measured against its funding account's
    /// own latest activity — before it counts as cancelled (default 3).
    stale_months: Option<i64>,
    /// Comma-separated case-insensitive description substrings to exclude
    /// (default [`DEFAULT_EXCLUDE_DESC`]). An explicit empty value excludes
    /// nothing.
    exclude_desc: Option<String>,
    /// `none` (default) | `market` | `cost`. See [`parse_conversion`].
    value: Option<String>,
    /// Show every charge in this commodity, each valued at its own date. A
    /// commodity no charge converts into is a `400`.
    value_in: Option<String>,
    /// `1`: charges with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only charges in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop charges in these, before any conversion.
    except: Option<String>,
}

conversion_query!(SubscriptionsQuery);

/// `?asOf=&accounts=&mode=&gainSince=&valueIn=` — holdings snapshot.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HoldingsQuery {
    as_of: Option<String>,
    accounts: Option<String>,
    mode: Option<String>,
    /// Commodity to show the holdings in (e.g. `$`, `EUR`), the Commodities
    /// control's Show in: see [`holdings_conversion`]. Absent, each holding is in
    /// the currency it is quoted in.
    value_in: Option<String>,
    /// `none` | `market`: both as recorded on Holdings, which is always
    /// valued at market. `cost` is a `400`. See [`holdings_conversion`].
    value: Option<String>,
    /// `1` is a `400`: a holding's basis is already its cost.
    at_cost: Option<String>,
    /// Comma list: keep only the holdings quoted (Other: held) in these
    /// currencies, matched by currency, so `EUR` keeps `€`.
    only: Option<String>,
    /// Comma list: drop the holdings quoted (Other: held) in these.
    except: Option<String>,
    /// Gain-measurement window start (`YYYY-MM-DD`). Absent/empty = all-time
    /// average-cost gain (unchanged). When set, `gain`/`gainPct` (and totals +
    /// gainers/losers) become `marketValue(asOf) − valueAtStart`; `basis` stays
    /// all-time. See [`holdings`] for the full contract.
    gain_since: Option<String>,
    /// Comma list of symbols the Stocks report counts (empty =
    /// all). Ignored by `/api/holdings/other`.
    symbols: Option<String>,
    /// Comma list of row accounts the Other report counts (empty
    /// = all). Ignored by `/api/holdings`.
    rows: Option<String>,
    /// `1` values today with the cached intraday quotes. Ignored
    /// unless `asOf` is today.
    live: Option<String>,
}

/// `?asOf=&accounts=&mode=&interval=&count=&since=&valueIn=` — holdings trend.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HoldingsSeriesQuery {
    as_of: Option<String>,
    accounts: Option<String>,
    mode: Option<String>,
    /// `daily|weekly|monthly|quarterly|yearly`, or `auto` alongside `since`.
    interval: Option<String>,
    count: Option<usize>,
    /// Where the series starts instead of `count` buckets back: a
    /// `YYYY-MM-DD`, or `inception` for the scope's first holding activity on
    /// this tab. See [`series_window`].
    since: Option<String>,
    /// Commodity to show the trend in. Same contract as [`HoldingsQuery`]'s,
    /// and validated against the same scope, so the chart and the table beside
    /// it can never end up in different commodities.
    value_in: Option<String>,
    /// As [`HoldingsQuery`]'s.
    value: Option<String>,
    /// As [`HoldingsQuery`]'s.
    at_cost: Option<String>,
    /// As [`HoldingsQuery`]'s.
    only: Option<String>,
    /// As [`HoldingsQuery`]'s.
    except: Option<String>,
    /// As [`HoldingsQuery`]'s. On `/api/holdings/benchmarks` this param name
    /// already lists the BENCHMARKS, so there the filter is read from
    /// `holdings=` instead ([`Self::with_symbols`]).
    symbols: Option<String>,
    /// As [`HoldingsQuery`]'s.
    rows: Option<String>,
    /// `1yr|5yr|all` — answer an `anchor` range over that horizon.
    anchor: Option<String>,
    /// As [`HoldingsQuery`]'s.
    live: Option<String>,
}

impl HoldingsSeriesQuery {
    /// This query with its Stocks filter replaced — for the benchmark route,
    /// whose own `symbols` param names benchmarks, not holdings.
    pub(crate) fn with_symbols(self, symbols: Option<String>) -> Self {
        Self { symbols, ..self }
    }
}

// ===========================================================================
// Handlers
// ===========================================================================

/// How many report computations may run at once.
///
/// The report engine is synchronous and CPU-bound, so this is really "how many
/// cores may a pile of open tabs claim". Without a ceiling, N tabs each polling
/// `/api/holdings/series` spawn N blocking threads, and at 200k transactions
/// each one wants a core and hundreds of megabytes. The tokio *worker* threads
/// are protected by `spawn_blocking` alone; this is what keeps the machine
/// responsive as well.
pub(crate) fn report_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
        tokio::sync::Semaphore::new(cores)
    })
}

/// Run one report on the blocking pool and wrap the result as JSON (PERF-3).
///
/// Every handler below calls straight into the synchronous engine, which at 200k
/// transactions is 0.5–1.6 seconds of solid CPU. Run directly on a tokio worker
/// that blocks the whole runtime — 20 concurrent `/api/holdings/series` made a
/// trivial `/version` take 1,051 ms instead of 0.3 ms, and because the desktop
/// GUI hosts this runtime in-process, it stalls the app rather than merely an
/// API. `spawn_blocking` moves the work to the blocking pool, where blocking is
/// what the threads are for.
///
/// A panic inside `job` arrives here as a `JoinError` rather than unwinding
/// through `CatchPanicLayer`, so it is mapped to the same `500` that layer would
/// have produced (SEC-2: a panic must never drop the connection).
///
/// [`rules_api`](crate::rules_api) shares it for a related but distinct reason:
/// its work is a DIRECTORY WALK plus file reads, not CPU, and a cold or
/// network-mounted journal directory is exactly the blocking I/O
/// `spawn_blocking` exists for. The semaphore bounds concurrent walks for the
/// same reason it bounds concurrent reports — a pile of open tabs must not be
/// able to claim every blocking thread.
pub(crate) async fn compute<T, F>(job: F) -> Result<Json<T>, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let Ok(_permit) = report_slots().acquire().await else {
        return Err(AppError::Unavailable(
            "the report scheduler is shutting down".to_string(),
        ));
    };
    match tokio::task::spawn_blocking(job).await {
        Ok(result) => result.map(Json),
        Err(error) => Err(AppError::Internal(format!(
            "the report task failed: {error}"
        ))),
    }
}

/// `GET /api/reports/balancesheet` — assets + liabilities as of a date.
pub(crate) async fn balancesheet(
    State(state): State<AppState>,
    Query(query): Query<BalanceSheetQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireSectionedReport>>, AppError> {
    let as_of = parse_date("asOf", query.as_of, today_utc)?;
    let depth = query.depth.unwrap_or(DEFAULT_DEPTH);
    filtered(
        state.snapshot(),
        filter.parse()?,
        Conversion::default(),
        move |reading, _| {
            let declared = declared_types(&account_decls(reading.journal()));
            let report = balance_sheet(reading.entries(), &as_of, depth, &declared)?;
            Ok(WireSectionedReport::from(&report))
        },
    )
    .await
}

/// `GET /api/reports/balancesheet/grouped` — the three-box balance sheet:
/// assets, liabilities and equity, each split into collapsible groups, with a
/// `check` line that is `{}` exactly when the journal balances.
///
/// - `asOf=YYYY-MM-DD` (default: today)
/// - `depth=N` (range `0..=100`; ABSENT means no clamp at all) — clips each
///   group's accounts into their ancestor at that depth before the rows are
///   laid out, so it moves the ROWS only; every total is summed over members,
///   so none of them move with it. The SPA omits it: the balance sheet reads
///   as groups, the accounts inside one are a drill-down, and a drill-down
///   that stops part-way down the tree just hides accounts with no way to ask
///   for them.
/// - `value`, `valueIn`, `atCost`, `only`, `except`: what the sheet shows
///   and what it shows it in ([`parse_conversion`]). As recorded by default.
///   Balances are valued at `asOf`; retained earnings is the income
///   statement's net income on the same basis, each posting valued at its own
///   date. A `valueIn` nothing on the sheet converts into is a `400`.
///
/// Each group's `rows` are the readable outline (`{kind, label, account, level,
/// amount}`): headings only over two or more of the group's accounts, labels
/// from the account's own `name:` tag else its humanized last segment.
///
/// Prices are the journal's `P` directives and the prices its costs imply
/// (hledger's `--infer-market-prices`); a figure valued through a
/// cost-implied price lists it in `meta.fromCosts`. Commodities no price
/// reaches stay on the row as they are and are listed in `meta.unpriced`.
/// `commodities` carries the Commodities control's choices.
///
/// `/api/reports/balancesheet` is untouched and still serves the flat
/// hledger-parity shape.
pub(crate) async fn balancesheet_grouped(
    State(state): State<AppState>,
    Query(query): Query<BalanceSheetGroupedQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireBalanceSheetReport>>, AppError> {
    let asked = parse_asked(query.conversion())?;
    let as_of = parse_date("asOf", query.as_of, today_utc)?;
    let depth = parse_depth(query.depth)?;

    filtered(
        state.snapshot(),
        filter.parse()?,
        asked,
        move |reading, conversion| {
            let journal = reading.journal();
            let shape = StatementShape::of(journal);
            // Inferring prices and admitting `valueIn` both walk the whole
            // journal, so they belong on the blocking side with the report.
            let converted = balance_sheet_converted(
                reading.entries(),
                &*reading.snapshot().view.report_prices(journal)?,
                conversion,
                &as_of,
                depth,
                &shape.declared,
                &shape.bs_groups,
                &shape.bs_terms,
            )?;
            Ok(WireBalanceSheetReport {
                commodities: Some(WireCommodities::from(&converted.commodities)),
                ..WireBalanceSheetReport::new(
                    &converted.report,
                    value_label(conversion),
                    &account_names(journal),
                )?
            })
        },
    )
    .await
}

/// `GET /api/reports/balancesheet/columns` — the grouped balance sheet at the
/// end of each period across `[from, to]`, pivoted into one tree with a figure
/// per column (`WireBalanceSheetColumns`, the shape the projection run's
/// `balanceSheet` already has).
///
/// - `from=YYYY-MM-DD` (default: the first of the month eleven months before
///   `to`, so twelve monthly columns) and `to=YYYY-MM-DD` (default: today),
///   both INCLUSIVE. The columns are [`range_buckets`] over the range, and
///   each column is the sheet as of its span's `to`: every bucket's own end,
///   the last one clamped to `to`, so the newest column IS the single-date
///   sheet as of `to`.
/// - `interval=total|monthly|quarterly|yearly` (also `daily`/`weekly`;
///   default `monthly`). `total` is ONE column, at `to`.
/// - `depth`, `value`, `valueIn`, `atCost`, `only`, `except`: exactly as on
///   [`balancesheet_grouped`], applied to every column, each valued at its own
///   end. `valueIn` is admitted if it converts something on the sheet at ANY
///   column's end, and is otherwise a `400`.
///
/// A backwards range, or one splitting into more than `MAX_BUCKETS` columns,
/// is a `400`, as on the other ranged reports.
pub(crate) async fn balancesheet_columns(
    State(state): State<AppState>,
    Query(query): Query<BalanceSheetColumnsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireBalanceSheetColumns>>, AppError> {
    let asked = parse_asked(query.conversion())?;
    let to = parse_date("to", query.to, today_utc)?;
    let from = match query.from {
        Some(raw) => checked_date("from", &raw)?,
        None => trailing_year_start(&to)?,
    };
    let depth = parse_depth(query.depth)?;
    let grain = parse_grain(query.interval.as_deref(), Some(Interval::Monthly))?;
    check_range(&from, &to, grain)?;

    filtered(
        state.snapshot(),
        filter.parse()?,
        asked,
        move |reading, conversion| {
            let journal = reading.journal();
            let shape = StatementShape::of(journal);
            let spans = range_buckets(&from, &to, grain)?;
            let ends: Vec<String> = spans.iter().map(|span| span.to.clone()).collect();
            let converted = balance_sheet_columns_converted(
                reading.entries(),
                &*reading.snapshot().view.report_prices(journal)?,
                conversion,
                &ends,
                depth,
                &shape.declared,
                &shape.bs_groups,
                &shape.bs_terms,
            )?;
            Ok(WireBalanceSheetColumns::converted(
                &pivot_balance_sheets(&converted.report, &account_names(journal))?,
                &spans,
                value_label(conversion),
                &converted.commodities,
            ))
        },
    )
    .await
}

/// The first day of the month eleven months before `to`'s: the start of the
/// twelve monthly columns ending with `to`'s month — the SPA's own default
/// (`trailingYear` in `params.ts`) and cash flow's.
fn trailing_year_start(to: &str) -> Result<String, AppError> {
    let keys = periods::last_n_buckets(to, Interval::Monthly, DEFAULT_COUNT)?;
    // `last_n_buckets` returns exactly `DEFAULT_COUNT` keys for any count up
    // to `MAX_BUCKETS`, so the first is always there.
    let first = keys.first().map_or(to, String::as_str);
    Ok(periods::bucket_start(first)?)
}

/// `GET /api/reports/incomestatement` — revenues + expenses over a range.
pub(crate) async fn incomestatement(
    State(state): State<AppState>,
    Query(query): Query<IncomeStatementQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireSectionedReport>>, AppError> {
    let today = today_utc();
    // `bucket_start(bucket_key(today, Yearly))`, not `&today[..4]`: a raw byte
    // slice of a date string is the shape DRY-2 exists to stop, and it would
    // panic rather than degrade on a short input.
    let from = parse_date("from", query.from, || {
        format!("{}-01-01", periods::bucket_key(&today, Interval::Yearly))
    })?;
    let to = parse_date("to", query.to, || today)?;
    let depth = query.depth.unwrap_or(DEFAULT_DEPTH);
    filtered(
        state.snapshot(),
        filter.parse()?,
        Conversion::default(),
        move |reading, _| {
            let declared = declared_types(&account_decls(reading.journal()));
            let report = income_statement(reading.entries(), &from, &to, depth, &declared)?;
            Ok(WireSectionedReport::from(&report))
        },
    )
    .await
}

/// `GET /api/reports/incomestatement/grouped` — the adaptive-GAAP income
/// statement: revenue and expense accounts collapsed into named lines, with a
/// subtotal ladder that materialises rung by rung as the journal's
/// `issection:` tags ask for it.
///
/// - `from=YYYY-MM-DD` (default: Jan 1 of the current year)
/// - `to=YYYY-MM-DD` (default: today) — both INCLUSIVE
/// - `value`, `valueIn`, `atCost`, `only`, `except`: what the statement shows
///   and what it shows it in ([`parse_conversion`]). As recorded by default.
///   Each posting is valued at its own date (hledger's `--value=then`), each
///   of the Budget column's goals on the day its rule fires. A `valueIn`
///   nothing on the statement converts into, in any of its windows, is a
///   `400`. Prices as on
///   [`balancesheet_grouped`]; `commodities` carries the Commodities
///   control's choices.
/// - `compare=previous|none` (default: `previous`) — the immediately preceding
///   window of EQUAL length.
/// - `interval=total|monthly|quarterly|yearly` (also `daily`/`weekly`; default
///   `total`). `total` is the statement above. Anything else is INTERVAL mode:
///   one column per bucket across `[from, to]` (the first clamped to `from`,
///   the last to `to`), plus a Total that is the SUM of the columns. Interval mode has no comparison, so `compare` must be
///   absent or `none` (`previous` is a `400`), and the range may not be
///   backwards or span more than `MAX_BUCKETS` columns.
/// - `depth=N` (default: unlimited) — clip each group's outline rows to `N`
///   account segments, as `hledger is --depth N`. Totals never
///   move. The response's `maxDepth` is the deepest member account, the
///   slider's max.
///
/// Each group's `rows` are its readable outline: `{kind, label,
/// level, account, depth, amounts}`, headings where two or more rows share an
/// ancestor, labels from the account's own `name:` tag or its last segment.
///
/// An untagged journal gets two boxes and a Net income figure, with no ladder at
/// all; `sections` carries only the boxes that have members, so there are never
/// empty headings. `prior` keys are absent rather than null when `compare=none`.
/// In interval mode the report carries `buckets` (`[{key, from, to}]`) and every
/// figure carries `values` (one per bucket) with `current` as their Total.
///
/// An `account` directive declaring an `issection:` outside the closed
/// vocabulary is read as declaring none, and is reported as a diagnostic.
///
/// `/api/reports/incomestatement` is untouched and still serves the flat
/// hledger-parity shape.
pub(crate) async fn incomestatement_grouped(
    State(state): State<AppState>,
    Query(query): Query<IncomeStatementGroupedQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireIncomeStatementReport>>, AppError> {
    let asked = parse_asked(query.conversion())?;
    let today = today_utc();
    let from = parse_date("from", query.from, || {
        format!("{}-01-01", periods::bucket_key(&today, Interval::Yearly))
    })?;
    let to = parse_date("to", query.to, || today)?;
    let grain = parse_grain(query.interval.as_deref(), None)?;
    let compare = match (grain, query.compare.as_deref()) {
        (None, raw) => parse_compare(raw)?,
        (Some(_), None | Some("none")) => false,
        (Some(_), Some(other)) => {
            return Err(AppError::BadRequest(format!(
                "compare={other} needs interval=total: an interval statement has no prior comparison"
            )));
        }
    };
    check_range(&from, &to, grain)?;
    let depth = query.depth;
    let with_budget = match query.budget.as_deref() {
        None | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "budget={other}: expected 1 or 0"
            )));
        }
    };

    let filter = filter.parse()?;
    // A goal is for an account, so it follows a filter that picks accounts and
    // means nothing beside single transactions.
    let without_goals = with_budget && filter.as_ref().is_some_and(|f| !f.accounts_only());
    let with_budget = with_budget && !without_goals;

    filtered(
        state.snapshot(),
        filter,
        asked,
        move |reading, conversion| {
            if without_goals {
                reading.note(FilterNote::no_goals());
            }
            let journal = reading.journal();
            let StatementShape {
                declared,
                is_sections: sections,
                is_groups: groups,
                names,
                ..
            } = StatementShape::of(journal);
            let prices = reading.snapshot().view.report_prices(journal)?;
            // The Budget column covers the Total column's span.
            let goals = with_budget
                .then(|| {
                    let first = ledgeline_core::reports::first_date(&journal.transactions);
                    let goals = range_goals(&journal.periodic_transactions, first, &from, &to)?;
                    Ok::<_, ReportError>(match reading.filter() {
                        Some(filter) => goals.only(filter.accounts(journal)),
                        None => goals,
                    })
                })
                .transpose()?;
            let opts = IsOpts {
                from: &from,
                to: &to,
                value: Valuation::None,
                value_in: None,
                compare,
                depth,
                names: &names,
                budget: goals.as_ref(),
            };
            Ok(match grain {
                None => WireIncomeStatementReport::converted(
                    &income_statement_converted(
                        reading.entries(),
                        &prices,
                        conversion,
                        &opts,
                        &declared,
                        &sections,
                        &groups,
                    )?,
                    value_label(conversion),
                ),
                Some(interval) => WireIncomeStatementReport::converted(
                    &income_statement_columns_converted(
                        reading.entries(),
                        &prices,
                        conversion,
                        &opts,
                        interval,
                        &declared,
                        &sections,
                        &groups,
                    )?,
                    value_label(conversion),
                ),
            })
        },
    )
    .await
}

/// `GET /api/reports/incomestatement/flows` returns the two money-flow graphs the
/// P&L tab draws above its Revenue and Expenses boxes.
///
/// - `from=YYYY-MM-DD` (default: Jan 1 of the current year)
/// - `to=YYYY-MM-DD` (default: today), both INCLUSIVE
/// - `value`, `valueIn`, `atCost`, `only`, `except`: the statement's own
///   conversion ([`incomestatement_grouped`]), each posting valued at its own
///   date. A link's width is one number, so the widths are in `valueIn`, or,
///   without one, in the commodity most of the statement's postings come out
///   in; anything else is left out of the widths and named in
///   `meta.unpriced` or, as recorded, in `notDrawn`. A `valueIn` the statement
///   would refuse is refused here too, on the same postings.
///
/// **Money in** decomposes Revenue: each revenue line to the accounts its money
/// landed in. **Money out** decomposes the cost boxes: the accounts that funded
/// the spending, to the lines they funded. Each graph carries `total` (what its
/// links draw) beside `sectionTotal` (the figure they decompose), so a client can
/// say whether the picture is complete instead of implying it.
///
/// A SIBLING of `/api/reports/incomestatement/grouped`, not a field on it: this
/// is a second pass over every posting, and the panels are collapsible, so a
/// reader who has them shut should not pay for them.
pub(crate) async fn incomestatement_flows(
    State(state): State<AppState>,
    Query(query): Query<IncomeStatementFlowsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireFlowReport>>, AppError> {
    let asked = parse_asked(query.conversion())?;
    let today = today_utc();
    let from = parse_date("from", query.from, || {
        format!("{}-01-01", periods::bucket_key(&today, Interval::Yearly))
    })?;
    let to = parse_date("to", query.to, || today)?;
    check_range(&from, &to, None)?;

    filtered(
        state.snapshot(),
        filter.parse()?,
        asked,
        move |reading, conversion| {
            let journal = reading.journal();
            let converted = income_statement_flows_converted(
                reading.entries(),
                &*reading.snapshot().view.report_prices(journal)?,
                conversion,
                &FlowOpts {
                    from: &from,
                    to: &to,
                    value_in: None,
                },
                &declared_types(&account_decls(journal)),
                &account_sections(journal),
                &declared_groups(journal, IS_GROUP_TAG),
            )?;
            Ok(WireFlowReport::from(&converted))
        },
    )
    .await
}

/// The two ways a cash-flow request names its columns.
enum CashFlowWindow {
    /// `from`/`to` plus a grain (`None` = one Total column).
    Range {
        from: String,
        to: String,
        interval: Option<Interval>,
        depth: usize,
    },
    /// The legacy `end`/`count` window, still honoured when `from` is absent so
    /// older URLs and API callers keep working.
    Trailing(Window),
}

impl CashFlowWindow {
    /// Resolve the query. `from` is the switch: with it the window is the range
    /// (`to` defaulting to today, `interval` to monthly, `total` allowed);
    /// without it, the legacy params as they always were. Mixing the two is a
    /// `400` — `end`/`count` beside `from` would be two answers to one question,
    /// and a `to` without a `from` would be silently ignored.
    fn resolve(query: CashFlowQuery) -> Result<Self, AppError> {
        let Some(from) = query.from else {
            if query.to.is_some() {
                return Err(AppError::BadRequest(
                    "to needs a from (or use end and count)".to_string(),
                ));
            }
            return Ok(Self::Trailing(Window::resolve(
                query.end,
                query.interval.as_deref(),
                query.count,
                query.depth,
            )?));
        };
        if query.end.is_some() || query.count.is_some() {
            return Err(AppError::BadRequest(
                "from/to and end/count both set the window; send one".to_string(),
            ));
        }
        let from = parse_date("from", Some(from), String::new)?;
        let to = parse_date("to", query.to, today_utc)?;
        let interval = parse_grain(query.interval.as_deref(), Some(Interval::Monthly))?;
        check_range(&from, &to, interval)?;
        Ok(Self::Range {
            from,
            to,
            interval,
            depth: query.depth.unwrap_or(DEFAULT_DEPTH),
        })
    }

    /// The window as `(from, to, interval, depth)`: a trailing one starts
    /// where its first bucket does.
    fn columns(self) -> Result<(String, String, Option<Interval>, usize), ReportError> {
        match self {
            Self::Range {
                from,
                to,
                interval,
                depth,
            } => Ok((from, to, interval, depth)),
            Self::Trailing(window) => {
                let buckets = ledgeline_core::reports::last_n_buckets(
                    &window.end,
                    window.interval,
                    window.count,
                )?;
                let first = buckets.first().cloned().unwrap_or_default();
                let (from, _) = ledgeline_core::reports::bucket_span(&first, &window.end)?;
                Ok((from, window.end, Some(window.interval), window.depth))
            }
        }
    }
}

/// `?from=&to=&interval=&depth=&empty=` — Reports › Accounts. The window is
/// the cash flow statement's ([`CashFlowWindow`]).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountsQuery {
    from: Option<String>,
    to: Option<String>,
    end: Option<String>,
    interval: Option<String>,
    count: Option<usize>,
    depth: Option<usize>,
    /// `1`/`true`: every declared and posted-to account is a row, even an
    /// all-zero one (hledger's `-E --declared`).
    #[serde(default)]
    empty: Option<String>,
    /// The older spelling of `only` with one commodity, still read for one
    /// release. Combined with `only` or `except` it is a `400`.
    commodity: Option<String>,
    /// `none` (default) | `market` | `main` | `cost`. See [`parse_asked`].
    value: Option<String>,
    /// Show every figure in this commodity (hledger's `-X`), implying
    /// `market`. A commodity nothing on the report converts into is a `400`.
    value_in: Option<String>,
    /// `1`: amounts with a cost become that cost first (hledger's `-B`).
    at_cost: Option<String>,
    /// Comma list: keep only amounts in these, before any conversion.
    only: Option<String>,
    /// Comma list: drop amounts in these, before any conversion.
    except: Option<String>,
}

/// `GET /api/reports/accounts` — every account per period, each section read
/// its own way (see [`WireAccountReport`]), natural signs. Window parameters
/// as `/api/reports/cashflow`.
///
/// As written by default. `value`, `valueIn`, `atCost`, `only` and `except`
/// filter and convert as on the other convertible reports
/// ([`parse_conversion`], [`account_report_converted`]): a balance section is
/// valued at each period's end, a change section posting by posting at its
/// own date, so `only=AAPL&valueIn=$` is the AAPL holdings' market value. A
/// `valueIn` nothing in the report converts into is a `400`. The older
/// `commodity=X` still reads as `only=X`. `meta` and `commodities` are always
/// present.
///
/// [`account_report_converted`]: ledgeline_core::reports::account_report_converted
pub(crate) async fn accounts(
    State(state): State<AppState>,
    Query(query): Query<AccountsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireAccountReport>>, AppError> {
    let empty = matches!(query.empty.as_deref(), Some("1" | "true"));
    let legacy_only = query
        .commodity
        .as_deref()
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty());
    if legacy_only.is_some() && (query.only.is_some() || query.except.is_some()) {
        return Err(AppError::BadRequest(
            "commodity is the older spelling of only: send only or except, not both".to_string(),
        ));
    }
    let asked = parse_asked(ConversionQuery {
        only: legacy_only.or(query.only.as_deref()),
        ..query.conversion()
    })?;
    let window = CashFlowWindow::resolve(CashFlowQuery {
        from: query.from,
        to: query.to,
        end: query.end,
        interval: query.interval,
        count: query.count,
        depth: query.depth,
        ..CashFlowQuery::default()
    })?;
    let (from, to, interval, depth) = window.columns()?;
    filtered(
        state.snapshot(),
        filter.parse()?,
        asked,
        move |reading, conversion| {
            let journal = reading.journal();
            let types = ledgeline_core::reports::AccountTypes::from_declared(declared_types(
                &account_decls(journal),
            ));
            // hledger's `-E --declared`: every declared account and every account
            // a transaction posts to, those the filter accepts.
            let accepts = reading.filter().map(|filter| filter.accounts(journal));
            let known: Option<Vec<String>> = empty.then(|| {
                journal
                    .accounts
                    .iter()
                    .map(|declared| declared.name.0.clone())
                    .filter(|account| accepts.as_ref().is_none_or(|accepts| accepts(account)))
                    .chain(reading.entries().into_iter().flat_map(|entry| {
                        entry.postings().map(|posting| posting.account.0.clone())
                    }))
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect()
            });
            let opts = ledgeline_core::reports::AccountReportOpts {
                from: &from,
                to: &to,
                interval,
                depth,
                known: known.as_deref(),
                types: &types,
            };
            let converted = account_report_converted(
                reading.entries(),
                &*reading.snapshot().view.report_prices(journal)?,
                conversion,
                &opts,
            )?;
            Ok(WireAccountReport {
                meta: Some(WireReportMeta::converted(&converted.report.meta)),
                commodities: Some(WireCommodities::from(&converted.commodities)),
                ..WireAccountReport::from(&converted.report)
            })
        },
    )
    .await
}

/// `GET /api/reports/cashflow` — the statement of cash flows, indirect method:
/// net income, the change in every
/// non-cash balance-sheet account by operating/investing/financing, and the
/// cash balances it reconciles to.
///
/// - `from=YYYY-MM-DD`, `to=YYYY-MM-DD` (default: today), both INCLUSIVE — one
///   column per `interval` bucket across the range, the first clamped to `from`
///   and the last to `to`.
/// - `interval=total|monthly|quarterly|yearly` (also `daily`/`weekly`; default
///   `monthly`). `total` is ONE column over the whole range.
/// - `depth=N` (default 2): account lines without a `cfgroup:` roll up to it.
///
/// - `value`, `valueIn`, `atCost`, `only`, `except`: what the statement shows
///   and what it shows it in ([`parse_conversion`]). As recorded by default.
///   Converted, the activities are valued at each posting's date and the
///   cash balances at their own dates; the effect of exchange rates keeps
///   the reconciliation. A `valueIn` nothing on the statement converts into
///   is a `400`.
///
/// Without `from`, the legacy `end=&count=&interval=` window is converted to
/// the range it covers: the first of the `count` buckets ending with the one
/// containing `end`, through `end`.
pub(crate) async fn cashflow(
    State(state): State<AppState>,
    Query(query): Query<CashFlowQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireCashFlow>>, AppError> {
    let asked = parse_asked(query.conversion())?;
    let window = CashFlowWindow::resolve(query)?;

    let (from, to, interval, depth) = window.columns()?;
    filtered(
        state.snapshot(),
        filter.parse()?,
        asked,
        move |reading, conversion| {
            let journal = reading.journal();
            let prices = reading.snapshot().view.report_prices(journal)?;
            let converted = cash_flow_statement_converted(
                reading.entries(),
                &prices,
                conversion,
                &CfOpts {
                    from: &from,
                    to: &to,
                    interval,
                    depth,
                },
                &CfTags::from_journal(journal),
            )?;
            Ok(WireCashFlow {
                from_starting: reading
                    .filter()
                    .map(|_| WireCfColumns::from(&converted.report.from_starting)),
                from_rest: reading
                    .filter()
                    .map(|_| WireCfColumns::from(&converted.report.from_rest)),
                ..WireCashFlow::converted(&converted)
            })
        },
    )
    .await
}

// ---------------------------------------------------------------------------
// Statement of cash flows
// ---------------------------------------------------------------------------

/// One figure per column, and the Total column. For a flow the Total is the
/// sum; for a balance (beginning/ending cash) it is the first or last
/// column's, never a sum.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireCfColumns {
    values: Vec<WireMixed>,
    total: WireMixed,
}

impl From<&Columns> for WireCfColumns {
    fn from(columns: &Columns) -> Self {
        Self {
            values: columns.values.iter().map(wire_mixed).collect(),
            total: wire_mixed(&columns.total),
        }
    }
}

fn wire_cf_source(source: CfLineSource) -> &'static str {
    match source {
        CfLineSource::Group => "group",
        CfLineSource::Account => "account",
    }
}

/// One outline row of a line: `kind` is `"heading"` (label only,
/// its amounts not printed), `"account"` or `"other"`; `account` is the full
/// path, for hover; `level` indents within the line.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCfRow {
    account: String,
    kind: &'static str,
    label: String,
    level: usize,
    amounts: WireCfColumns,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCfLine {
    name: String,
    /// `"group"` (a `cfgroup:` tag) or `"account"` (the account at depth).
    source: &'static str,
    /// What to print: the group name, or the account's display label.
    label: String,
    /// The line's account (full path, for hover); null for a group line.
    account: Option<String>,
    total: WireCfColumns,
    rows: Vec<WireCfRow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCfSection {
    /// `"operating" | "investing" | "financing"`.
    kind: &'static str,
    title: String,
    lines: Vec<WireCfLine>,
    total: WireCfColumns,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCfCashRow {
    account: String,
    kind: &'static str,
    label: String,
    level: usize,
    beginning: WireCfColumns,
    ending: WireCfColumns,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCfCashLine {
    name: String,
    source: &'static str,
    label: String,
    account: Option<String>,
    beginning: WireCfColumns,
    ending: WireCfColumns,
    rows: Vec<WireCfCashRow>,
}

/// `GET /api/reports/cashflow`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireCashFlow {
    from: String,
    to: String,
    buckets: Vec<WireBucketSpan>,
    net_income: WireCfColumns,
    sections: Vec<WireCfSection>,
    /// Effect of exchange rates on cash; all-empty in a single-currency journal.
    exchange: WireCfColumns,
    /// Under a filter only: what the accounts shown held when the books began,
    /// where the entry that opened them is only partly shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    from_starting: Option<WireCfColumns>,
    /// Under a filter only: what moved to or from the rest of the books,
    /// positive when it came in.
    #[serde(skip_serializing_if = "Option::is_none")]
    from_rest: Option<WireCfColumns>,
    net_change: WireCfColumns,
    cash: Vec<WireCfCashLine>,
    beginning_cash: WireCfColumns,
    ending_cash: WireCfColumns,
    reconciles: bool,
    /// Segments in the deepest account behind any line: the Depth control's max.
    max_depth: usize,
    /// Reports only: the commodity a `valueIn` shows everything in, `null`
    /// as recorded. Absent on a projection's statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<Option<String>>,
    /// Reports only: what a conversion left as it was, and the cost-implied
    /// prices it used. Absent on a projection's statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<WireReportMeta>,
    /// Reports only: the Commodities control's choices (see
    /// [`WireCommodities`]). Absent on a projection's statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    commodities: Option<WireCommodities>,
}

impl WireCashFlow {
    /// The Reports statement: its figures, base, meta and commodities block.
    fn converted(converted: &Converted<CashFlowStatement>) -> Self {
        let report = &converted.report;
        Self {
            base: Some(report.base.as_ref().map(|base| base.0.clone())),
            meta: Some(WireReportMeta::converted(&report.meta)),
            commodities: Some(WireCommodities::from(&converted.commodities)),
            ..Self::from(report)
        }
    }
}

impl From<&CashFlowStatement> for WireCashFlow {
    fn from(report: &CashFlowStatement) -> Self {
        Self {
            from: report.from.clone(),
            to: report.to.clone(),
            buckets: report.buckets.iter().map(WireBucketSpan::from).collect(),
            net_income: WireCfColumns::from(&report.net_income),
            sections: report
                .sections
                .iter()
                .map(|section| WireCfSection {
                    kind: section.kind.code(),
                    title: section.title.clone(),
                    lines: section
                        .lines
                        .iter()
                        .map(|line| WireCfLine {
                            name: line.name.clone(),
                            source: wire_cf_source(line.source),
                            label: line.label.clone(),
                            account: line.account.clone(),
                            total: WireCfColumns::from(&line.total),
                            rows: line
                                .rows
                                .iter()
                                .map(|row| WireCfRow {
                                    account: row.account.clone(),
                                    kind: outline_kind(row.kind),
                                    label: row.label.clone(),
                                    level: row.level,
                                    amounts: WireCfColumns::from(&row.amounts),
                                })
                                .collect(),
                        })
                        .collect(),
                    total: WireCfColumns::from(&section.total),
                })
                .collect(),
            exchange: WireCfColumns::from(&report.exchange),
            from_starting: None,
            from_rest: None,
            net_change: WireCfColumns::from(&report.net_change),
            cash: report
                .cash
                .iter()
                .map(|line| WireCfCashLine {
                    name: line.name.clone(),
                    source: wire_cf_source(line.source),
                    label: line.label.clone(),
                    account: line.account.clone(),
                    beginning: WireCfColumns::from(&line.beginning),
                    ending: WireCfColumns::from(&line.ending),
                    rows: line
                        .rows
                        .iter()
                        .map(|row| WireCfCashRow {
                            account: row.account.clone(),
                            kind: outline_kind(row.kind),
                            label: row.label.clone(),
                            level: row.level,
                            beginning: WireCfColumns::from(&row.beginning),
                            ending: WireCfColumns::from(&row.ending),
                        })
                        .collect(),
                })
                .collect(),
            beginning_cash: WireCfColumns::from(&report.beginning_cash),
            ending_cash: WireCfColumns::from(&report.ending_cash),
            reconciles: report.reconciles,
            max_depth: report.max_depth,
            base: None,
            meta: None,
            commodities: None,
        }
    }
}

/// `GET /api/reports/networth` — net worth per bucket, always valued. Prices
/// come from the journal's `P` directives, the prices its costs imply (hledger
/// `--infer-market-prices`) and its unit aliases; `depth` clamps the account
/// rows.
///
/// - `value`: `market` (the default) is market value, as on every report
///   ([`parse_conversion`]): each commodity in the commodity of its own latest
///   `P` price, or else of its purchase price; `cost` is the older spelling of
///   `atCost=1`. `none` is a `400`: net worth always values.
/// - `valueIn`, `atCost`, `only`, `except`: as on the balance sheet
///   ([`parse_conversion`]): `-X`, `-B`, and the commodity filter.
///
/// What isn't money and has no price or cost is left out of the figures and
/// named in `meta.unpriced`, over every bucket, so a row never shows a stock
/// symbol; an account left out entirely, in every bucket, has no row. Each
/// price taken from a cost is named in `meta.fromCosts`. A `valueIn` nothing
/// in net worth converts into is a `400`.
pub(crate) async fn networth(
    State(state): State<AppState>,
    Query(query): Query<NetWorthQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WirePeriodReport>>, AppError> {
    if query.value.as_deref() == Some("none") {
        return Err(AppError::BadRequest(
            "net worth is always valued: send value=market or value=cost".to_string(),
        ));
    }
    let (conversion, _) = parse_conversion(query.conversion())?;
    let window = Window::resolve(
        query.end,
        query.interval.as_deref(),
        query.count,
        query.depth,
    )?;

    filtered(
        state.snapshot(),
        filter.parse()?,
        conversion,
        move |reading, conversion| {
            let declared = declared_types(&account_decls(reading.journal()));
            let prices = reading.snapshot().view.report_prices(reading.journal())?;
            let converted = net_worth_converted(
                reading.entries(),
                &prices,
                // Always valued: as recorded is each thing's own market value.
                &match conversion.show_in {
                    ShowIn::AsRecorded => Conversion {
                        show_in: ShowIn::Market,
                        ..conversion.clone()
                    },
                    ShowIn::Market | ShowIn::In(_) => conversion.clone(),
                },
                &NetWorthOpts {
                    end: &window.end,
                    interval: window.interval,
                    count: window.count,
                    depth: window.depth,
                    value_in: None,
                    declared: &declared,
                },
            )?;
            if converted.report.rows.is_empty() {
                reading.shows_nothing();
            }
            Ok(WirePeriodReport::converted(&converted))
        },
    )
    .await
}

/// `GET /api/budget` — actuals vs. periodic-rule goals per bucket, as recorded
/// by default (`hledger bal -M --budget`).
///
/// The conversion params filter and convert both sides: actuals are flows,
/// each posting valued at its own date, and goals on the day their rule fires,
/// as `bal --budget --value=then,X` values both. The summary's bars compare
/// each leaf's actual with its goal in the report's basis; a part in another
/// commodity withholds the verdict and is named. `meta` and `commodities` are always
/// present.
pub(crate) async fn budget(
    State(state): State<AppState>,
    Query(query): Query<BudgetQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireBudgetReport>>, AppError> {
    let filter = filter.parse()?;
    let snapshot = state.snapshot();
    let (conversion, _) = parse_conversion(query.conversion())?;
    let window = Window::resolve(
        query.end,
        query.interval.as_deref(),
        query.count,
        query.depth,
    )?;
    let budget_desc = query.budget_desc.filter(|pattern| !pattern.is_empty());
    let as_of = parse_date("asOf", query.as_of, today_utc)?;

    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let declared = declared_types(&account_decls(journal));
        let opts = BudgetOpts {
            end: &window.end,
            interval: window.interval,
            count: window.count,
            depth: window.depth,
            budget_desc: budget_desc.as_deref(),
        };
        let nothing = Scope::default();
        let (entries, goals) = budgeted(reading, &nothing);
        let converted = budget_report_converted(
            entries,
            goals,
            &*reading.snapshot().view.report_prices(journal)?,
            conversion,
            &opts,
        )?;
        let summary = budget_summary(&converted.report, &declared, &window.end, &as_of)?;
        Ok(WireBudgetReport::new(&converted, &summary))
    })
    .await
}

/// What the budget's pages count of `reading`: the postings its filter picks
/// and the goals of the accounts it accepts, or `nothing` when it doesn't pick
/// accounts.
fn budgeted<'a>(reading: &'a Reading, nothing: &'a Scope) -> (Entries<'a>, Goals<'a>) {
    let journal = reading.journal();
    let rules = &journal.periodic_transactions;
    let Some(filter) = reading.filter() else {
        return (reading.entries(), rules.into());
    };
    reading.whole_accounts(&BUDGET_WHOLE);
    if !reading.applies() {
        return (nothing.entries(journal), Goals::only(rules, |_| false));
    }
    let accepts = filter.accounts(journal);
    reading.counts_goals_of(
        rules
            .iter()
            .flat_map(|rule| &rule.postings)
            .map(|posting| posting.account.0.clone())
            .filter(|account| accepts(account))
            .collect(),
    );
    (reading.entries(), Goals::only(rules, accepts))
}

/// `GET /api/budget/gaps` — the revenue and expense categories the budget's `~`
/// rules do not mention, over the same window as `/api/budget`.
///
/// Its own route rather than a field on the budget report: that report is
/// refetched on every control change AND after every goal save, while this is
/// read by a section the UI opens collapsed. A collapsed section must not make
/// any of those refetches slower.
///
/// Takes the budget's conversion params, each posting valued at its own date,
/// so the list reads in the bars' commodity.
pub(crate) async fn budget_gaps_report(
    State(state): State<AppState>,
    Query(query): Query<GapsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireBudgetGaps>>, AppError> {
    let filter = filter.parse()?;
    let snapshot = state.snapshot();
    let (conversion, _) = parse_conversion(query.conversion())?;
    let window = Window::resolve(
        query.end,
        query.interval.as_deref(),
        query.count,
        query.depth,
    )?;

    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let declared = declared_types(&account_decls(journal));
        let opts = BudgetOpts {
            end: &window.end,
            interval: window.interval,
            count: window.count,
            depth: window.depth,
            budget_desc: None,
        };
        // Every goal, whatever the filter: an account under a goal it leaves
        // out is still budgeted.
        let nothing = Scope::default();
        let (entries, _) = budgeted(reading, &nothing);
        let gaps = budget_gaps_converted(
            entries,
            &journal.periodic_transactions,
            &declared,
            &*reading.snapshot().view.report_prices(journal)?,
            conversion,
            &opts,
        )?;
        Ok(WireBudgetGaps::new(&gaps)?)
    })
    .await
}

/// `GET /api/insights` — the period-over-period dashboard. `start`/`end` bound
/// the whole comparison span (default: a trailing 24 months ending today); the
/// engine splits it at its midpoint into a previous and current period.
/// `exclude` overrides the cost-of-living exclusion list.
///
/// As recorded by default; the conversion params filter and convert as on the
/// statements. Each single figure and list is drawn in `base` and the
/// commodities it leaves out are named in `notShown`; net worth is always
/// valued, in `base` when nothing else is chosen.
pub(crate) async fn insights_report(
    State(state): State<AppState>,
    Query(query): Query<InsightsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireInsightsReport>>, AppError> {
    let filter = filter.parse()?;
    let snapshot = state.snapshot();
    let asked = parse_asked(query.conversion())?;
    let end = parse_date("end", query.end, today_utc)?;
    let start = parse_date("start", query.start, || default_insights_start(&end))?;
    // Both are normalised `YYYY-MM-DD`, so text order is date order.
    if start > end {
        return Err(AppError::BadRequest(format!(
            "start ({start}) is after end ({end})"
        )));
    }
    let cost_exclude = parse_csv(query.exclude.as_deref(), DEFAULT_COST_EXCLUDE);
    let change_min = parse_change_min(query.change_min.as_deref())?;
    filtered(snapshot, filter, asked, move |reading, conversion| {
        let journal = reading.journal();
        let opts = InsightsOpts {
            start: &start,
            end: &end,
            cost_exclude: &cost_exclude,
            change_min,
        };
        let converted = insights_converted(
            journal,
            reading.entries(),
            &*reading.snapshot().view.report_prices(journal)?,
            conversion,
            &opts,
        )?;
        if converted.report.holdings_left_out {
            reading.note(FilterNote::no_holdings());
        }
        Ok(WireInsightsReport::from(&converted))
    })
    .await
}

/// Resolve `/api/saas`'s `dims` (default [`DIMENSION_KEYS_DEFAULT`]). An
/// explicit value that names no key (`dims=`, `dims=,`) is a `400`: a startup
/// report with no dimension to consider is a broken request, not a quiet
/// "no breakdowns".
fn parse_dims(raw: Option<&str>) -> Result<Vec<String>, AppError> {
    let dims = parse_csv(raw, &DIMENSION_KEYS_DEFAULT);
    if dims.is_empty() {
        return Err(AppError::BadRequest(
            "dims must name at least one dimension key (e.g. segment,product)".to_string(),
        ));
    }
    Ok(dims)
}

/// Resolve `/api/saas`'s `detail`: absent, or `customers`. Anything else is a
/// `400` naming the value.
fn parse_detail(raw: Option<&str>) -> Result<bool, AppError> {
    match raw {
        None => Ok(false),
        Some("customers") => Ok(true),
        Some(other) => Err(AppError::BadRequest(format!(
            "unknown detail '{other}' (expected customers)"
        ))),
    }
}

/// `GET /api/saas` — the startup metrics on Insights. `start`/`end` work
/// exactly as `/api/insights`'s (same defaults, parsing and errors), and the
/// span is split into the same halves.
pub(crate) async fn saas_report(
    State(state): State<AppState>,
    Query(query): Query<SaasQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireSaasReport>>, AppError> {
    let filter = filter.parse()?;
    let snapshot = state.snapshot();
    let end = parse_date("end", query.end, today_utc)?;
    let start = parse_date("start", query.start, || default_insights_start(&end))?;
    let dims = parse_dims(query.dims.as_deref())?;
    let with_customer_matrix = parse_detail(query.detail.as_deref())?;
    let as_of = parse_date("asOf", query.as_of, today_utc)?;
    filtered(
        snapshot,
        filter,
        Conversion::default(),
        move |reading, _| {
            let opts = SaasOpts {
                start: &start,
                end: &end,
                dims: &dims,
                coverage_min: COVERAGE_MIN_DEFAULT,
                top_n: TOP_N_DEFAULT,
                with_customer_matrix,
                as_of: Some(&as_of),
            };
            let report = saas_metrics_of(reading.journal(), reading.entries(), &opts)?;
            Ok(WireSaasReport::from(&report))
        },
    )
    .await
}

/// `GET /api/subscriptions` — recurring monthly/annual charges inferred from
/// the journal's expense history. Independent of the insights comparison period:
/// it always scans the trailing `lookback` months ending at `asOf`.
///
/// As recorded by default: each charge in the commodity it was billed in, and
/// each list's yearly cost totalled per commodity. The conversion params
/// filter the charges and convert them, each at its own date; a charge nothing
/// converts stays in its own commodity and is named in `meta.unpriced`.
pub(crate) async fn subscriptions(
    State(state): State<AppState>,
    Query(query): Query<SubscriptionsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireSubscriptionsReport>>, AppError> {
    let filter = filter.parse()?;
    let snapshot = state.snapshot();
    let (conversion, _) = parse_conversion(query.conversion())?;
    let as_of = parse_date("asOf", query.as_of, today_utc)?;
    let defaults = SubscriptionOpts::default();
    let exclude_desc = parse_csv(query.exclude_desc.as_deref(), DEFAULT_EXCLUDE_DESC);
    let lookback_months = query.lookback.unwrap_or(defaults.lookback_months).max(1);
    let min_monthly = query.min_monthly.unwrap_or(defaults.min_monthly).max(2);
    let min_annual = query.min_annual.unwrap_or(defaults.min_annual).max(2);
    let stale_months = query.stale_months.unwrap_or(defaults.stale_months).max(1);
    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let opts = SubscriptionOpts {
            as_of: &as_of,
            lookback_months,
            min_monthly,
            min_annual,
            stale_months,
            exclude_desc: &exclude_desc,
            ..SubscriptionOpts::default()
        };
        let converted = detect_subscriptions_converted(
            journal,
            reading.entries(),
            &*reading.snapshot().view.report_prices(journal)?,
            conversion,
            &opts,
        )?;
        Ok(WireSubscriptionsReport::from(&converted))
    })
    .await
}

/// `GET /api/holdings` — average-cost stock positions as of a date. `accounts`
/// is a comma-separated set of subtree roots; `mode` selects include vs. exclude.
/// Prices come from the journal's `P` directives (and cost-annotation fallbacks).
///
/// `gainSince=YYYY-MM-DD` (optional) changes the gain start. Absent or empty →
/// all-time average-cost gain, byte-identical to before. When set, each row's
/// `gain` = `marketValue − valueAtStart` and `gainPct` = `gain / valueAtStart ×
/// 100`, where `valueAtStart` is the position's market value at `gainSince`
/// (shares held then, priced as of then; `0` when not held, `null`-propagating
/// when held-but-unpriced then). `basis` stays the all-time average-cost basis;
/// `totals.gain`/`totals.gainPct` are windowed while `totals.basis` stays all-
/// time; `topGainers`/`topLosers` rank by the windowed `gainPct`. The JSON keys
/// are unchanged — only the meaning of `gain`/`gainPct` shifts.
///
/// The money is shown as the Holdings page's Commodities control asks
/// ([`holdings_conversion`]): as recorded, each row is in the currency its holding
/// is quoted in (`currency`), with `totalsByCurrency` beside `totals` (the
/// first currency's); with `valueIn`, everything converts, and a row quoted in
/// another currency splits its `gain` into `priceGain` and `currencyGain`. A
/// holding nothing converts stays in its own currency, named in
/// `meta.unpriced`. `commodities` is the control's offer.
pub(crate) async fn holdings(
    State(state): State<AppState>,
    Query(query): Query<HoldingsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireHoldingsReport>>, AppError> {
    let conversion = query.conversion()?;
    let return_income = crate::ui_prefs::return_income(&state);
    let snapshot = state.snapshot();
    let filter = filter.on_holdings(&snapshot).await?;
    let quotes = state.quotes_arc();
    // Quotes already cached (by a refresh before the box was cleared, or a
    // close fetch) are shown only while "Intraday values" is checked.
    let intraday = crate::ui_prefs::intraday_quotes(&state);
    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let want_live = parse_live(query.live.as_deref())? && intraday;
        let view = holdings_view(conversion);
        let kept = reading.whole_holdings(&HOLDINGS_WHOLE);
        let scope = with_selection(
            request_scope(
                query.accounts.as_deref(),
                query.mode.as_deref(),
                query.as_of.clone(),
                query.gain_since.clone(),
                return_income.clone(),
            )?,
            query.symbols.as_deref(),
        );
        let scope = within_filter(scope, &kept);
        let live = want_live
            .then(|| Live::new(&quotes, journal, &scope.as_of))
            .flatten();
        let prices = Live::prices(live.as_ref(), journal);
        let shown = shown_holdings(
            &journal.transactions,
            &prices,
            &journal.accounts,
            &journal.commodity_tags,
            &live_report_prices(journal, &prices)?,
            &scope,
            &view,
        )
        .map_err(holdings_error)?;
        let report = &shown.report;
        let live_at = live.as_ref().and_then(|live| {
            live.newest(
                report
                    .holdings
                    .iter()
                    .map(|holding| holding.symbol.as_str()),
            )
        });
        let mut wire = WireHoldingsReport::from(&shown);
        wire.warnings
            .extend(ticker_warnings(&quotes, journal, report));
        let accounts = offered_accounts(std::mem::take(&mut wire.accounts), &kept);
        Ok(WireHoldingsReport {
            live_at,
            accounts,
            ..wire
        })
    })
    .await
}

/// One lot held, as `GET /api/holdings/lots` serves it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHeldLot {
    account: String,
    /// The lot subaccount, `assets:broker:{2026-01-15, $50}`.
    lot_account: String,
    commodity: String,
    date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    units: WireDec,
    /// The per-unit cost basis, in `costCommodity`.
    unit_cost: WireDec,
    cost_commodity: String,
    /// `units × unitCost`.
    cost: WireDec,
    /// Gains realised so far by disposals from this lot, in `costCommodity`.
    realised: Option<WireDec>,
    /// What `price`, `value`, `basis` and `unrealised` are in: the lot's
    /// holding's row currency on `/api/holdings` for the same view.
    currency: String,
    /// The commodity's price in `currency` on `asOf`, as `/api/holdings`
    /// priced it.
    price: Option<WireHoldingPrice>,
    /// `units × price`, when priced.
    value: Option<WireDec>,
    /// `cost` in `currency`: as written when the lot was bought in it, else
    /// converted at the rate on the lot's date. `null` when no rate then.
    basis: Option<WireDec>,
    /// `value − basis`, when both are known.
    unrealised: Option<WireDec>,
}

/// Gains realised in one account, in one commodity.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRealisedGain {
    account: String,
    commodity: String,
    gain: WireDec,
    gain_commodity: String,
}

/// `GET /api/holdings/lots`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireHoldingsLots {
    as_of: String,
    base: String,
    lots: Vec<WireHeldLot>,
    realised: Vec<WireRealisedGain>,
}

/// `GET /api/holdings/lots?asOf=&accounts=&mode=&valueIn=&only=&except=` —
/// every lot held on `asOf` in the scope, with its cost basis, the gain
/// realised from it, and its value and unrealised gain at `/api/holdings`'
/// prices for the same view ([`holdings_conversion`]); and the gains realised per
/// account (hledger 2's `holdings --lots`). Empty for a book that tracks no
/// lots.
///
/// Each lot is in its holding's row currency: as recorded, the one the
/// holding is quoted in; with `valueIn`, that one unless nothing converts.
/// A lot bought in another currency has its cost converted at the rate on
/// its date (`basis`), as `/api/holdings` converts a basis. A lot of a
/// holding `only`/`except` leaves out is left out too.
pub(crate) async fn holdings_lots(
    State(state): State<AppState>,
    Query(query): Query<HoldingsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireHoldingsLots>>, AppError> {
    let conversion = query.conversion()?;
    let return_income = crate::ui_prefs::return_income(&state);
    let snapshot = state.snapshot();
    let filter = filter.on_holdings(&snapshot).await?;
    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let view = holdings_view(conversion);
        let kept = reading.whole_holdings(&HOLDINGS_WHOLE);
        let scope = request_scope(
            query.accounts.as_deref(),
            query.mode.as_deref(),
            query.as_of.clone(),
            None,
            return_income.clone(),
        )?;
        let scope = within_filter(scope, &kept);
        let report_prices = live_report_prices(journal, &journal.prices)?;
        let shown = shown_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &report_prices,
            &scope,
            &view,
        )
        .map_err(holdings_error)?;
        let report = &shown.report;
        let rows: BTreeMap<&str, &ledgeline_core::holdings::Holding> = report
            .holdings
            .iter()
            .map(|holding| (holding.symbol.as_str(), holding))
            .collect();
        let filtered = view.filter != ledgeline_core::reports::CommodityFilter::All;
        let overflow = |_| AppError::Internal("lot arithmetic overflowed".to_string());
        let mut lots = Vec::new();
        for lot in
            ledgeline_core::lots::holdings::held_lots(journal, &scope.as_of).map_err(overflow)?
        {
            if !scope.includes(&lot.account) || !scope.counts(&lot.account, &lot.commodity.0) {
                continue;
            }
            let row = rows.get(lot.commodity.0.as_str()).copied();
            if row.is_none() && filtered {
                continue; // its holding is one the view leaves out
            }
            let currency = row.map_or_else(
                || lot.unit_cost.commodity.clone(),
                |row| Commodity(row.currency.clone()),
            );
            let price = row.and_then(|row| row.price.as_ref());
            let value = price.and_then(|price| lot.units.mul(price.qty).ok());
            let basis = if lot.unit_cost.commodity == currency {
                Some(lot.cost)
            } else {
                report_prices
                    .rate(&lot.unit_cost.commodity, &currency, &lot.date)
                    .map_err(ReportError::from)?
                    .and_then(|(rate, _)| lot.cost.mul(rate).ok())
            };
            let unrealised = value
                .zip(basis)
                .and_then(|(value, basis)| value.sub(basis).ok());
            lots.push(WireHeldLot {
                account: lot.account,
                lot_account: lot.lot_account,
                commodity: lot.commodity.0,
                date: lot.date,
                label: lot.label,
                units: lot.units.into(),
                unit_cost: lot.unit_cost.quantity.into(),
                cost_commodity: lot.unit_cost.commodity.0,
                cost: lot.cost.into(),
                realised: lot.realised.map(|gain| gain.quantity.into()),
                currency: currency.0,
                price: price.map(WireHoldingPrice::from),
                value: value.map(WireDec::from),
                basis: basis.map(WireDec::from),
                unrealised: unrealised.map(WireDec::from),
            });
        }
        let realised = ledgeline_core::lots::holdings::realised_gains(
            &journal.transactions,
            None,
            &scope.as_of,
        )
        .map_err(overflow)?
        .into_iter()
        .filter(|gain| {
            scope.includes(&gain.account) && scope.counts(&gain.account, &gain.commodity.0)
        })
        .map(|gain| WireRealisedGain {
            account: gain.account,
            commodity: gain.commodity.0,
            gain: gain.gain.quantity.into(),
            gain_commodity: gain.gain.commodity.0,
        })
        .collect();
        Ok(WireHoldingsLots {
            as_of: scope.as_of.clone(),
            base: report.base.clone(),
            lots,
            realised,
        })
    })
    .await
}

/// `GET /api/holdings/series` — portfolio market value (and basis) at each of the
/// last `count` period boundaries ending at `asOf`, or at every boundary from
/// `since` (see [`series_window`]). Same scope — and same view
/// ([`holdings_conversion`]) — as `/api/holdings`. A chart is drawn in one currency:
/// as recorded the first of `/api/holdings`' `totalsByCurrency`, under a Show
/// in everything that converts; `notShown` names the currencies left out.
pub(crate) async fn holdings_series_report(
    State(state): State<AppState>,
    Query(query): Query<HoldingsSeriesQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireHoldingsSeries>>, AppError> {
    let conversion = query.conversion()?;
    let return_income = crate::ui_prefs::return_income(&state);
    let snapshot = state.snapshot();
    let filter = filter.on_holdings(&snapshot).await?;
    let quotes = state.quotes_arc();
    // Quotes already cached (by a refresh before the box was cleared, or a
    // close fetch) are shown only while "Intraday values" is checked.
    let intraday = crate::ui_prefs::intraday_quotes(&state);
    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let want_live = parse_live(query.live.as_deref())? && intraday;
        let anchor = parse_anchor(query.anchor.as_deref())?;
        let request = stocks_series_request(reading, conversion, &query, return_income.clone())?;
        let scope = &request.scope;
        let live = want_live
            .then(|| Live::new(&quotes, journal, &scope.as_of))
            .flatten();
        let prices = Live::prices(live.as_ref(), journal);
        let report_prices = live_report_prices(journal, &prices)?;
        let series_over = |window: &SeriesWindow| {
            shown_stocks_series(journal, &prices, &report_prices, &request, window)
                .map(|(series, _)| series)
        };
        let shown = series_over(&request.window)?;
        let (anchor, return_anchor) = anchor_for(
            anchor,
            &scope.as_of,
            &shown.series,
            || {
                first_holding_date_with(
                    &journal.transactions,
                    &journal.accounts,
                    &journal.commodity_tags,
                    scope,
                )
            },
            |window| Ok(series_over(window)?.series),
        )?;
        let live_at = match &live {
            None => None,
            Some(live) => {
                // Held at `asOf` = still open then: its last-held date IS `asOf`.
                let held = last_held_dates_with(
                    &journal.transactions,
                    &journal.accounts,
                    &journal.commodity_tags,
                    scope,
                )?;
                live.newest(
                    held.iter()
                        .filter(|(_, last)| **last == scope.as_of)
                        .map(|(symbol, _)| symbol.as_str()),
                )
            }
        };
        Ok(WireHoldingsSeries {
            anchor,
            return_anchor,
            live_at,
            ..WireHoldingsSeries::from(&shown)
        })
    })
    .await
}

/// The Stocks tab's series request, resolved from its query: scope, view and
/// window. Shared by `/api/holdings/series` and `/api/holdings/benchmarks`, so
/// the benchmark overlay is always computed for exactly the window, and over
/// exactly the holdings, the base chart was.
pub(crate) struct StocksSeriesRequest {
    pub(crate) scope: HoldingsScope,
    pub(crate) view: HoldingsView,
    pub(crate) window: SeriesWindow,
}

/// Resolve a [`StocksSeriesRequest`] from its query, over what `reading`'s
/// filter leaves.
pub(crate) fn stocks_series_request(
    reading: &Reading,
    conversion: &Conversion,
    query: &HoldingsSeriesQuery,
    return_income: ReturnIncome,
) -> Result<StocksSeriesRequest, AppError> {
    let journal = reading.journal();
    let view = holdings_view(conversion);
    let scope = with_selection(
        request_scope(
            query.accounts.as_deref(),
            query.mode.as_deref(),
            query.as_of.clone(),
            // The trend tracks market value/basis only — no per-point gain window.
            None,
            return_income,
        )?,
        query.symbols.as_deref(),
    );
    let scope = within_filter(scope, &reading.whole_holdings(&HOLDINGS_WHOLE));
    let window = series_window(
        &scope,
        query.interval.as_deref(),
        query.count,
        query.since.as_deref(),
        || {
            Ok(first_holding_date_with(
                &journal.transactions,
                &journal.accounts,
                &journal.commodity_tags,
                &scope,
            ))
        },
    )?;
    Ok(StocksSeriesRequest {
        scope,
        view,
        window,
    })
}

/// The Stocks tab's chart over `window` as `request` shows it, with the flows
/// behind it (for a benchmark), valued with `prices`.
pub(crate) fn shown_stocks_series(
    journal: &Journal,
    prices: &(impl PriceSet + ?Sized),
    report_prices: &ReportPrices,
    request: &StocksSeriesRequest,
    window: &SeriesWindow,
) -> Result<(ShownSeries, HoldingsFlows), AppError> {
    shown_holdings_series(
        &journal.transactions,
        prices,
        &journal.accounts,
        &journal.commodity_tags,
        report_prices,
        &request.scope,
        &request.view,
        window,
    )
    .map_err(holdings_error)
}

/// [`report_prices`] over `prices`, the journal's `P` directives with any
/// live quotes laid over them: the rates a Holdings view converts with.
pub(crate) fn live_report_prices(
    journal: &Journal,
    prices: &(impl PriceSet + ?Sized),
) -> Result<ReportPrices, AppError> {
    Ok(
        ReportPrices::new(&journal.transactions, prices, &journal.commodity_aliases)
            .map_err(ReportError::from)?
            .with_money(Money::of(journal)),
    )
}

impl HoldingsQuery {
    /// This query's [`holdings_conversion`].
    pub(crate) fn conversion(&self) -> Result<Conversion, AppError> {
        holdings_conversion(
            self.value.as_deref(),
            self.value_in.as_deref(),
            self.at_cost.as_deref(),
            self.only.as_deref(),
            self.except.as_deref(),
        )
    }
}

impl HoldingsSeriesQuery {
    /// This query's [`holdings_conversion`].
    pub(crate) fn conversion(&self) -> Result<Conversion, AppError> {
        holdings_conversion(
            self.value.as_deref(),
            self.value_in.as_deref(),
            self.at_cost.as_deref(),
            self.only.as_deref(),
            self.except.as_deref(),
        )
    }
}

/// `GET /api/holdings/other` — the assets you own that are neither securities
/// nor cash: a house, a car, a partnership interest.
///
/// Same scope, same `asOf`/`gainSince` and view ([`holdings_conversion`]) as
/// `/api/holdings`, so the page's one scope bar and one Commodities control
/// drive both tabs — but the view is read over THIS tab's rows: each row is
/// in the currency its balance is in (a `1 HOUSE` row in the currency of its
/// price), and a `valueIn` must convert one of them. What differs is the KEY:
/// rows here are accounts, not commodities — see `holdings::other` for why
/// that cannot be a filter over the stock engine.
pub(crate) async fn other_holdings_report(
    State(state): State<AppState>,
    Query(query): Query<HoldingsQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireOtherHoldingsReport>>, AppError> {
    let conversion = query.conversion()?;
    let return_income = crate::ui_prefs::return_income(&state);
    let snapshot = state.snapshot();
    let filter = filter.on_holdings(&snapshot).await?;
    let quotes = state.quotes_arc();
    // Quotes already cached (by a refresh before the box was cleared, or a
    // close fetch) are shown only while "Intraday values" is checked.
    let intraday = crate::ui_prefs::intraday_quotes(&state);
    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let want_live = parse_live(query.live.as_deref())? && intraday;
        let view = holdings_view(conversion);
        let kept = reading.whole_holdings(&HOLDINGS_WHOLE);
        let scope = with_selection(
            request_scope(
                query.accounts.as_deref(),
                query.mode.as_deref(),
                query.as_of.clone(),
                query.gain_since.clone(),
                return_income.clone(),
            )?,
            query.rows.as_deref(),
        );
        let scope = within_filter(scope, &kept);
        let live = want_live
            .then(|| Live::new(&quotes, journal, &scope.as_of))
            .flatten();
        let prices = Live::prices(live.as_ref(), journal);
        let shown = shown_other_holdings(
            &journal.transactions,
            &prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope,
            &view,
        )
        .map_err(holdings_error)?;
        let live_at = live.as_ref().and_then(|live| {
            live.newest(shown.report.holdings.iter().flat_map(|row| {
                row.commodities
                    .iter()
                    .map(|(commodity, _)| commodity.0.as_str())
            }))
        });
        let mut wire = WireOtherHoldingsReport::from(&shown);
        let accounts = offered_accounts(std::mem::take(&mut wire.accounts), &kept);
        Ok(WireOtherHoldingsReport {
            live_at,
            accounts,
            ..wire
        })
    })
    .await
}

/// `GET /api/holdings/other/series` — total Other-holdings value (and cost) at
/// each of the last `count` period boundaries ending at `asOf`, in one
/// currency as `/api/holdings/series` draws the Stocks one (`notShown`).
///
/// Returns a `WireHoldingsSeries`, the same shape `/api/holdings/series` does,
/// so one decoder and one chart component serve both tabs.
pub(crate) async fn other_holdings_series_report(
    State(state): State<AppState>,
    Query(query): Query<HoldingsSeriesQuery>,
    Query(filter): Query<FilterQuery>,
) -> Result<Json<Answer<WireHoldingsSeries>>, AppError> {
    let conversion = query.conversion()?;
    let return_income = crate::ui_prefs::return_income(&state);
    let snapshot = state.snapshot();
    let filter = filter.on_holdings(&snapshot).await?;
    let quotes = state.quotes_arc();
    // Quotes already cached (by a refresh before the box was cleared, or a
    // close fetch) are shown only while "Intraday values" is checked.
    let intraday = crate::ui_prefs::intraday_quotes(&state);
    filtered(snapshot, filter, conversion, move |reading, conversion| {
        let journal = reading.journal();
        let want_live = parse_live(query.live.as_deref())? && intraday;
        let anchor = parse_anchor(query.anchor.as_deref())?;
        let view = holdings_view(conversion);
        let kept = reading.whole_holdings(&HOLDINGS_WHOLE);
        let scope = with_selection(
            request_scope(
                query.accounts.as_deref(),
                query.mode.as_deref(),
                query.as_of.clone(),
                // The trend tracks value/cost only — no per-point change window.
                None,
                return_income.clone(),
            )?,
            query.rows.as_deref(),
        );
        let scope = within_filter(scope, &kept);
        let live = want_live
            .then(|| Live::new(&quotes, journal, &scope.as_of))
            .flatten();
        let prices = Live::prices(live.as_ref(), journal);
        // Built once for `since=inception` and the live check; the shown
        // series builds its own.
        let inputs = OtherInputs::build_with(
            &journal.transactions,
            &prices,
            &journal.accounts,
            &journal.commodity_tags,
        )?;
        let window = series_window(
            &scope,
            query.interval.as_deref(),
            query.count,
            query.since.as_deref(),
            || Ok(inputs.first_holding_date(&scope)?),
        )?;
        let series_over = |window: &SeriesWindow| {
            shown_other_holdings_series(
                &journal.transactions,
                &prices,
                &journal.accounts,
                &journal.commodity_tags,
                &scope,
                &view,
                window,
            )
            .map_err(holdings_error)
        };
        let shown = series_over(&window)?;
        let (anchor, return_anchor) = anchor_for(
            anchor,
            &scope.as_of,
            &shown.series,
            || inputs.first_holding_date(&scope).ok().flatten(),
            |window| Ok(series_over(window)?.series),
        )?;
        let live_at = match &live {
            None => None,
            Some(live) => {
                let held = inputs.held_commodities(&scope)?;
                live.newest(held.iter().map(|commodity| commodity.0.as_str()))
            }
        };
        Ok(WireHoldingsSeries {
            anchor,
            return_anchor,
            live_at,
            ..WireHoldingsSeries::from(&shown)
        })
    })
    .await
}

// ===========================================================================
// Live quotes and the y-axis anchor
// ===========================================================================

/// Parse `live`: `1`/`true` on, `0`/`false`/absent/empty off, anything else a
/// `400` like every other malformed param here.
fn parse_live(raw: Option<&str>) -> Result<bool, AppError> {
    match raw.map(str::trim) {
        None | Some("" | "0" | "false") => Ok(false),
        Some("1" | "true") => Ok(true),
        Some(other) => Err(AppError::BadRequest(format!(
            "unknown live '{other}' (expected 1|0)"
        ))),
    }
}

/// Parse `anchor`: `1yr|5yr|all`, absent/empty = no anchor.
fn parse_anchor(raw: Option<&str>) -> Result<Option<AnchorHorizon>, AppError> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(None),
        Some(value) => AnchorHorizon::parse(value).map(Some).ok_or_else(|| {
            AppError::BadRequest(format!("unknown anchor '{value}' (expected 1yr|5yr|all)"))
        }),
    }
}

/// The `anchor` and `returnAnchor` ranges for a series already computed as
/// `shown`: a second series over the horizon ([`anchor_window`]), same scope,
/// filter and prices, unioned with `shown` — values by [`anchor_range`],
/// returns rebased to `shown`'s start by [`return_anchor_range`]. `inception`
/// is only asked for `anchor=all`; with nothing ever held there is no horizon
/// and each range is `shown`'s alone.
fn anchor_for(
    horizon: Option<AnchorHorizon>,
    as_of: &str,
    shown: &HoldingsSeries,
    inception: impl FnOnce() -> Option<String>,
    series_over: impl FnOnce(&SeriesWindow) -> Result<HoldingsSeries, AppError>,
) -> Result<(Option<WireValueRange>, Option<WireReturnRange>), AppError> {
    let Some(horizon) = horizon else {
        return Ok((None, None));
    };
    let extra = horizon
        .start(as_of, inception)
        .map(|start| series_over(&anchor_window(&start, as_of)))
        .transpose()?;
    let range = anchor_range(
        extra
            .iter()
            .map(|series| series.points.as_slice())
            .chain(std::iter::once(shown.points.as_slice())),
    );
    let horizon_points = extra
        .as_ref()
        .map_or(&[][..], |series| series.points.as_slice());
    let returns = return_anchor_range(horizon_points, &shown.points);
    Ok((
        range.map(WireValueRange::from),
        returns.map(WireReturnRange::from),
    ))
}

/// What `live=1` adds to one request: the journal's prices plus
/// today's cached quotes as same-day directives, and each quoted symbol's
/// trade time for `liveAt`. Built only when `asOf` is someone's today
/// ([`could_be_today`]) and the cache holds a usable quote of that date —
/// otherwise the request is exactly the non-live one. Reads memory only; never the network, never a file.
struct Live {
    prices: PriceStack,
    times: BTreeMap<String, i64>,
}

impl Live {
    fn new(cache: &crate::intraday::QuoteCache, journal: &Journal, as_of: &str) -> Option<Self> {
        if !could_be_today(as_of, &today_utc()) {
            return None;
        }
        let cached = crate::intraday::cached_quotes(cache, journal);
        let quotes: Vec<_> = cached.iter().map(|(quote, _)| quote.clone()).collect();
        let codes = ledgeline_core::holdings::CurrencyCodes::from_tags(&journal.commodity_tags);
        let live = ledgeline_core::holdings::live_price_directives(
            &journal.prices,
            &quotes,
            as_of,
            &codes,
        );
        if live.is_empty() {
            return None;
        }
        let times = cached
            .into_iter()
            .filter(|(quote, _)| live.iter().any(|price| price.commodity.0 == quote.symbol))
            .map(|(quote, time)| (quote.symbol, time))
            .collect();
        let prices =
            PriceStack::new(vec![PriceLayer::all(journal.prices.clone())]).with_directives(&live);
        Some(Self { prices, times })
    }

    /// The prices a request values with: the live set when there is one.
    fn prices(live: Option<&Self>, journal: &Journal) -> PriceStack {
        live.map_or_else(
            || PriceStack::new(vec![PriceLayer::all(journal.prices.clone())]),
            |live| live.prices.clone(),
        )
    }

    /// The newest quote time among `held` — `liveAt`.
    fn newest<'a>(&self, held: impl Iterator<Item = &'a str>) -> Option<i64> {
        held.filter_map(|symbol| self.times.get(symbol).copied())
            .max()
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn bare() -> Commodity {
        Commodity(String::new())
    }

    fn commodities<const N: usize>(symbols: [&str; N]) -> BTreeSet<Commodity> {
        symbols
            .into_iter()
            .map(|symbol| Commodity(symbol.to_string()))
            .collect()
    }

    fn conversion_of(query: ConversionQuery<'_>) -> Conversion {
        parse_conversion(query).expect("parses").0
    }

    /// Bare numbers are the commodity `""`, so a list entry that is present
    /// but empty names it: `only=` keeps the bare amounts alone, `except=`
    /// drops them, and `only=$,` keeps both. They used to be dropped as
    /// blanks, which read `only=` as everything and lost the bare amounts
    /// from `only=$,`.
    #[test]
    fn an_empty_list_entry_is_the_bare_number_commodity() {
        let only = |raw| {
            conversion_of(ConversionQuery {
                only: Some(raw),
                ..ConversionQuery::default()
            })
            .filter
        };
        assert_eq!(only(""), CommodityFilter::Only(BTreeSet::from([bare()])));
        assert_eq!(only("$,"), CommodityFilter::Only(commodities(["$", ""])));
        assert_eq!(only(" $ , "), CommodityFilter::Only(commodities(["$", ""])));
        assert_eq!(only("$"), CommodityFilter::Only(commodities(["$"])));
        let except = conversion_of(ConversionQuery {
            except: Some(""),
            ..ConversionQuery::default()
        });
        assert_eq!(
            except.filter,
            CommodityFilter::Except(BTreeSet::from([bare()]))
        );
        assert_eq!(
            conversion_of(ConversionQuery::default()).filter,
            CommodityFilter::All,
            "absent lists filter nothing"
        );
    }

    /// A `valueIn` that is present but empty shows everything in bare
    /// numbers; only an absent one leaves the report unconverted.
    #[test]
    fn an_empty_value_in_is_the_bare_number_commodity() {
        let empty = conversion_of(ConversionQuery {
            value_in: Some(""),
            ..ConversionQuery::default()
        });
        assert_eq!(empty.show_in, ShowIn::In(bare()));
        let padded = conversion_of(ConversionQuery {
            value_in: Some("  "),
            ..ConversionQuery::default()
        });
        assert_eq!(padded.show_in, ShowIn::In(bare()));
        assert_eq!(
            conversion_of(ConversionQuery::default()).show_in,
            ShowIn::AsRecorded
        );
    }

    /// The forms `hledger 1.52` itself accepts for `-b`/`-e`, all normalizing to
    /// the same fixed-width ISO date the report engine's lexical ordering needs.
    #[test]
    fn accepts_and_normalizes_every_hledger_date_spelling() {
        for raw in [
            "2026-07-01",
            "2026-7-1",
            "2026/7/1",
            "2026/07/01",
            "2026.7.1",
            "2026-07-1",
            "2026-7-01",
        ] {
            assert_eq!(
                normalize_iso_date(raw).as_deref(),
                Ok("2026-07-01"),
                "{raw} should normalize to 2026-07-01"
            );
        }
    }

    /// Month/day boundaries and the leap-year rule, including the century cases.
    #[test]
    fn accepts_real_calendar_boundaries() {
        for raw in [
            "2024-02-29", // leap year
            "2000-02-29", // 400-divisible century IS a leap year
            "2026-01-31",
            "2026-12-31",
            "0001-01-01",
            "9999-12-31",
        ] {
            assert!(
                normalize_iso_date(raw).is_ok(),
                "{raw} is a real date and must be accepted"
            );
        }
    }

    /// RPT-4: every one of these used to flow straight into a `&str` comparison.
    #[test]
    fn rejects_malformed_dates() {
        for raw in [
            "",             // sorted below every real date → an empty report
            "garbage",      // sorted above every real date → the all-time total
            "2026",         // too few components
            "2026-07",      // too few components
            "2026-07-01-1", // too many components
            "07-01",        // yearless: needs a `Y` directive, meaningless in a URL
            "26-07-01",     // two-digit year (hledger rejects it too)
            "12026-01-01",  // five-digit year would break the fixed-width slices
            "2026-007-01",  // over-wide month
            "2026-07-001",  // over-wide day
            "2026--7-1",    // empty component
            "2026-x7-01",   // non-digit
            "2026-+7-01",   // signed component
            " 2026-07-01",  // untrimmed
            "2026-07-01 ",  // untrimmed
            "-2026-07-01",  // leading separator (a negative year)
        ] {
            assert!(
                normalize_iso_date(raw).is_err(),
                "{raw:?} is not a date and must be rejected"
            );
        }
    }

    /// Shaped like a date, but not a date. hledger rejects all of these.
    #[test]
    fn rejects_impossible_calendar_dates() {
        for raw in [
            "2026-02-30",
            "2026-02-29", // 2026 is not a leap year
            "2023-02-29",
            "1900-02-29", // century, not 400-divisible → not a leap year
            "2026-04-31",
            "2026-13-01",
            "2026-00-01",
            "2026-01-00",
            "2026-01-32",
        ] {
            assert!(
                normalize_iso_date(raw).is_err(),
                "{raw} is not a real date and must be rejected"
            );
        }
    }

    /// The `400` body names the parameter, echoes the value, and says why —
    /// enough to fix the request without reading the source.
    #[test]
    fn rejection_message_names_the_field_and_the_reason() {
        let error = checked_date("asOf", "2026-02-30").expect_err("not a date");
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        let message = error.to_string();
        assert!(message.contains("asOf"), "{message}");
        assert!(message.contains("2026-02-30"), "{message}");
        assert!(message.contains("no day 30"), "{message}");

        let message = checked_date("end", "nope")
            .expect_err("not a date")
            .to_string();
        assert!(message.contains("YYYY-MM-DD"), "{message}");
    }

    /// The window the three bucketed reports share validates its four params
    /// exactly as the handlers used to, and rejects each of them.
    #[test]
    fn window_resolves_defaults_and_rejects_each_bad_param() {
        let window = Window::resolve(Some("2026-6-30".to_string()), None, None, None)
            .expect("a valid window");
        assert_eq!(window.end, "2026-06-30");
        assert_eq!(window.interval, Interval::Monthly);
        assert_eq!(window.count, DEFAULT_COUNT);
        assert_eq!(window.depth, DEFAULT_DEPTH);

        for (end, interval, count) in [
            (Some("2026-02-30".to_string()), None, None),
            (None, Some("hourly"), None),
            (None, None, Some(0)),
            (None, None, Some(MAX_BUCKETS + 1)),
        ] {
            let error = Window::resolve(end, interval, count, None).expect_err("must be rejected");
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{error}");
        }
    }

    /// `total` is the one-column grain, every other spelling is
    /// `parse_interval`'s, and absent is the caller's default.
    #[test]
    fn parse_grain_reads_total_as_no_interval() {
        assert_eq!(
            parse_grain(Some("total"), Some(Interval::Monthly)),
            Ok(None)
        );
        assert_eq!(
            parse_grain(Some("quarterly"), None),
            Ok(Some(Interval::Quarterly))
        );
        assert_eq!(parse_grain(None, None), Ok(None));
        assert_eq!(
            parse_grain(None, Some(Interval::Monthly)),
            Ok(Some(Interval::Monthly))
        );
        assert!(parse_grain(Some("Total"), None).is_err());
        assert!(parse_grain(Some(""), None).is_err());
    }

    /// A backwards range and one with more than `MAX_BUCKETS` columns are
    /// refused; the Total grain is never too many columns.
    #[test]
    fn check_range_rejects_backwards_and_oversized_windows() {
        assert!(check_range("2026-01-01", "2026-01-01", Some(Interval::Daily)).is_ok());
        assert!(check_range("2026-01-02", "2026-01-01", None).is_err());
        assert!(check_range("1900-01-01", "2026-12-31", None).is_ok());
        assert!(check_range("1900-01-01", "2026-12-31", Some(Interval::Monthly)).is_err());
        // 100 years of months is exactly the cap.
        assert!(check_range("1927-01-01", "2026-12-31", Some(Interval::Monthly)).is_ok());
    }

    /// An absent param keeps its default; an explicit malformed one is a `400`.
    #[test]
    fn parse_date_defaults_only_when_absent() {
        assert_eq!(
            parse_date("asOf", None, || "2026-06-30".to_string()),
            Ok("2026-06-30".to_string())
        );
        assert_eq!(
            parse_date("asOf", Some("2026-6-30".to_string()), String::new),
            Ok("2026-06-30".to_string())
        );
        // An explicit empty value is NOT "absent": it used to sort below every
        // real date and serve an empty report with a 200.
        assert!(parse_date("asOf", Some(String::new()), String::new).is_err());
    }

    /// `gainSince` keeps its documented empty-means-all-time sentinel, but a
    /// non-empty value still has to be a real date.
    #[test]
    fn parse_opt_date_keeps_the_empty_sentinel() {
        assert_eq!(parse_opt_date("gainSince", None), Ok(None));
        assert_eq!(parse_opt_date("gainSince", Some(String::new())), Ok(None));
        assert_eq!(
            parse_opt_date("gainSince", Some("2026-1-2".to_string())),
            Ok(Some("2026-01-02".to_string()))
        );
        assert!(parse_opt_date("gainSince", Some("2026-02-30".to_string())).is_err());
    }

    /// `changeMin` keeps hledger's digit-group separators but no longer swallows
    /// a value it cannot read.
    #[test]
    fn parse_change_min_rejects_instead_of_defaulting() {
        assert_eq!(parse_change_min(None), Ok(DEFAULT_CHANGE_MIN));
        assert_eq!(parse_change_min(Some("")), Ok(DEFAULT_CHANGE_MIN));
        assert_eq!(parse_change_min(Some("25.50")), Ok(Dec::new(2550, 2)));
        // `,` is a digit-group separator when the decimal mark is `.`, so this
        // is a well-formed 1000 — NOT the $10.00 the finding predicted.
        assert_eq!(parse_change_min(Some("1,000")), Ok(Dec::new(1000, 0)));
        for raw in ["zzz", "$10", "10%", "1.0.0.x"] {
            assert!(
                parse_change_min(Some(raw)).is_err(),
                "{raw} must be a 400, not a silent $10.00"
            );
        }
    }
}
