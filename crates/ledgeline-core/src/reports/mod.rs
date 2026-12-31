//! Native report engine — a faithful port of the golden-validated TypeScript
//! reports under `web/src/lib/{domain,reports}`.
//!
//! This module consumes a parsed [`crate::model::Journal`] (its
//! `transactions`/`prices`/`accounts`) and produces balance-sheet, income-
//! statement, cash-flow and net-worth reports whose numbers reproduce hledger's
//! CLI output exactly (verified against `fixtures/golden/` in
//! `tests/reports_golden.rs`).
//!
//! Design mirrors the TS layering:
//! - [`mixed_amount`] — `MixedAmount = BTreeMap<Commodity, Dec>` with the
//!   `maAdd`/`maNeg` semantics from `domain/money.ts` (zero commodities dropped).
//! - [`accounts`] / [`account_types`] — root categorization and hledger's
//!   declared/inferred account-type resolution (incl. the Cash-name heuristic).
//! - [`aggregate`] — `accountTotals`/`rollUp`/`atDepth` over postings.
//! - [`periods`] — pure string/integer bucket date math (never `Date`).
//! - [`prices`] — the `PriceDb` and market-price valuation.
//! - [`balance_sheet`], [`income_statement`], [`cash_flow`], [`net_worth`].
//!
//! Money arithmetic stays exact-decimal (`Dec`); every fallible `Dec` op is
//! surfaced through [`ReportError`] rather than unwrapped.

pub mod account_class;
pub mod account_groups;
pub mod account_periods;
pub mod account_report;
pub mod account_types;
pub mod accounts;
pub mod aggregate;
pub mod balance_sheet;
pub mod budget;
pub mod budget_summary;
pub mod cash_flow;
pub mod cash_flow_statement;
pub mod conversion;
pub mod flows;
pub mod income_statement;
pub mod insights;
pub mod kpi;
pub mod mixed_amount;
pub mod net_worth;
pub mod outline;
pub mod periods;
pub mod prices;
pub mod reference;
pub mod saas;
mod sections;
mod statement_shape;
pub mod subscriptions;
pub mod type_words;
pub mod types;

// `pub(crate)`, not private: `crate::projections` builds the same fixtures
// (a transaction, a USD amount) and a third copy of them is a third set of
// defaults to keep in step.
#[cfg(test)]
pub(crate) mod test_support;

use crate::decimal::DecError;
use thiserror::Error;

pub use account_class::{AccountClass, account_classes, infer_bs_term};
pub use account_groups::{
    AccountGroups, BS_GROUP_TAG, BS_TERM_TAG, BsTerm, CASH_GROUP, GroupSource, INVESTMENTS_GROUP,
    IS_GROUP_TAG, REST_OF_BOOKS_GROUP, RETAINED_EARNINGS_GROUP, STARTING_BALANCES_GROUP,
    VALUATION_ADJUSTMENT_GROUP, account_groups, account_groups_from, bs_terms, declared_bs_terms,
    declared_groups, declared_groups_from, group_rank, parse_bs_term_tag, resolve_bs_term,
};
pub use account_periods::{AccountPeriodsOpts, BalanceMode, account_periods};
pub use account_report::{
    AccountReport, AccountReportOpts, AccountReportRow, AccountReportSection, AccountSection,
    Reading, account_report, account_report_converted,
};
pub use account_types::{
    ACCOUNT_TYPE_TAG, AccountDecl, AccountType, AccountTypes, accepted_type_tags, account_decls,
    account_decls_from, cash_predicate, declared_types, entered_negated, is_account_type,
    is_group_type, listed_account_type, parse_account_type_tag, resolve_account_type,
    resolve_group_type, signed_entry,
};
pub use accounts::{RootCategory, account_matches, categorize};
pub use aggregate::{PostingFilter, account_totals, at_depth, effective_date, roll_up};
pub use balance_sheet::{
    BalanceSheetColumns, BalanceSheetReport, BsColumnGroup, BsColumnRow, BsColumnSection,
    BsColumnSubsection, BsGroup, BsOpts, BsRow, BsSection, BsSectionKind, BsSubsection, Valuation,
    balance_sheet, balance_sheet_columns, balance_sheet_columns_converted, balance_sheet_converted,
    balance_sheet_grouped, pivot_balance_sheets,
};
pub use budget::{
    BudgetCell, BudgetGaps, BudgetOpts, BudgetReport, BudgetRow, GapRow, Goals, RangeGoals,
    UNBUDGETED, budget_gaps, budget_gaps_converted, budget_report, budget_report_converted,
    first_date, range_goals,
};
pub use budget_summary::{
    BarLabel, BudgetBar, BudgetHealth, BudgetLine, BudgetSection, BudgetSectionKind, BudgetSummary,
    Elapsed, GapTotals, LabelKind, annualised, budget_summary, gap_totals,
};
pub use cash_flow::{cash_flow, cash_flow_range, is_cash_like};
pub use cash_flow_statement::{
    CF_GROUP_TAG, CF_SECTION_TAG, CashFlowStatement, CfCashLine, CfCashRow, CfLine, CfLineSource,
    CfOpts, CfRole, CfRow, CfSection, CfSectionKind, CfTags, cash_flow_statement,
    cash_flow_statement_converted, cf_role_resolver, declared_cf_sections, is_closing_entry,
    parse_cf_section_tag,
};
pub use conversion::{
    CommodityFilter, CommodityTally, Conversion, Converted, Converter, Money, NetWorthFigure,
    ReportCommodities, ReportPrices, ShowIn, main_money,
};
pub use flows::{
    FlowGraph, FlowLink, FlowNode, FlowOpts, FlowReport, FlowSide, income_statement_flows,
    income_statement_flows_converted,
};
pub use income_statement::{
    Amounts, Columns, DateRange, IS_SECTION_TAG, IncomeStatementReport, IsGroup, IsOpts, IsRow,
    IsSection, IsSectionKind, IsSubtotal, IsSubtotalKind, UnplacedBudget, account_sections,
    account_sections_from, compared_windows, income_statement, income_statement_columns,
    income_statement_columns_converted, income_statement_converted, income_statement_grouped,
    parse_is_section_tag,
};
pub use insights::{
    ChangeKind, ChangeRow, CostOfLiving, InsightsOpts, InsightsPeriod, InsightsReport,
    InvestmentPerf, MetricDelta, MoverRow, PayeeRow, PerfPoint, RecognitionMonth, TopTxn, insights,
    insights_converted, split_period,
};
pub use kpi::{
    DIMENSION_KEYS_DEFAULT, KPI_TAG, KpiRole, any_kpi_declared, declared_dimension_tags,
    declared_kpi_roles, expected_type, kpi_resolver, nearest_dimension, parse_kpi_tag,
    role_is_declared,
};
pub use mixed_amount::MixedAmount;
pub use net_worth::{NetWorthOpts, net_worth, net_worth_converted};
pub use periods::{
    BucketSpan, Interval, PeriodInfo, add_days, add_months, bucket_as_of, bucket_end, bucket_key,
    bucket_label, bucket_span, bucket_start, compare_iso, days_between, iso_from_days,
    last_n_buckets, next_bucket, period_info, range_buckets,
};
pub use prices::{PriceDb, ValuationMeta, infer_market_prices, value_at};
pub use reference::{AccountHistory, ReferenceOpts, ReferencePeriod, account_reference};
pub use saas::{
    BillingCustomers, Bridge, BridgeCustomers, COVERAGE_MIN_DEFAULT, CUSTOMER_ID_TAG, CUSTOMER_TAG,
    CustomerMove, CustomerRow, CustomerShare, HiddenReason, RunwayBasis, SaasAvailability,
    SaasMonth, SaasOpts, SaasPeriodMetrics, SaasReport, SegmentBreakdown, SegmentRow,
    TOP_N_DEFAULT, UNASSIGNED, saas_metrics, saas_metrics_of,
};
pub use statement_shape::StatementShape;
pub use subscriptions::{
    Cadence, CommodityCost, DEFAULT_EXCLUDE_DESC, Subscription, SubscriptionOpts,
    SubscriptionsReport, detect_subscriptions, detect_subscriptions_converted,
};
pub use type_words::{NameHint, languages_text, name_hint};
pub use types::{
    FromCost, PeriodReport, PeriodRow, ReportMeta, ReportRow, RowKind, Section, SectionedReport,
};

/// Errors surfaced by the report engine.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum ReportError {
    /// Exact-decimal arithmetic failed (overflow); mirrors the parser's use of
    /// [`DecError`]. Unreachable for any realistic journal, but never unwrapped.
    #[error(transparent)]
    Decimal(#[from] DecError),
    /// A bucket key that no interval recognizes (mirrors the TS `RangeError`
    /// from `bucketStart`/`bucketEnd`).
    #[error("unrecognized bucket key: '{0}'")]
    InvalidBucketKey(String),
    /// A `~` rule's balance assignment that hledger refuses once the rule
    /// generates a transaction ([`crate::assignments`]), with hledger's
    /// message.
    #[error("{0}")]
    BalanceAssignment(String),
    /// A report asked to show its amounts in a commodity that no price or
    /// cost connects to anything the report holds.
    #[error(
        "cannot show this report in '{}': no price directive or cost connects any commodity on it to it",
        .0.0
    )]
    Unconvertible(crate::model::Commodity),
}

impl From<crate::parse::ParseError> for ReportError {
    /// Resolving a `~` rule's balance assignments
    /// ([`crate::assignments::resolve_occurrences`]) fails only on a refused
    /// assignment or on overflow.
    fn from(error: crate::parse::ParseError) -> Self {
        match error {
            crate::parse::ParseError::Decimal(error) => Self::Decimal(error),
            other => Self::BalanceAssignment(other.to_string()),
        }
    }
}
