// Native (ledgeline-engine) wire → domain decoder. THE ONLY FILE outside the
// engine that knows the native /api/* JSON field names. It mirrors normalize.ts:
// permissive raw mirrors + pure builders that emit frozen domain objects, with
// Dec built from {mantissa: string, places} decoded via BigInt — the engine
// string-encodes the mantissa because COMPUTED values (e.g. marketValue =
// shares × price, non-normalized) can exceed the JS safe-integer range, which a
// JSON number would silently lose. Nothing here touches Svelte/DOM, so the whole
// module is unit-testable under node.
//
// Wire contract (see crates/ledgeline-server/src/reports_api.rs):
//   - Dec          → {mantissa: <string>, places}  (value = mantissa / 10^places; BigInt-decoded)
//   - MixedAmount  → {"<commodity>": Dec, …}  (zero commodities already dropped)
//   - nulls kept (basis/price/gain/…); camelCase keys map 1:1 onto the domain types.
//
// The Raw* interfaces below mirror 28 Rust `Wire*` structs BY HAND — there is no
// codegen across this seam. What keeps the two halves honest is
// fixtures/native/v1/*.json (regenerate with `just snapshot-native`): the engine
// asserts its live responses against those bytes in
// crates/ledgeline-server/tests/native_wire_golden.rs, and nativeDecode.test.ts
// decodes the same files. Renaming a field on either side fails both suites.
//
// Corollary, and the reason decodeDec/decodeMixed both THROW on an absent value:
// a field this decoder cannot find must never become 0. Every money field in the
// reports path runs through decodeMixed, and "absent" silently rendering $0.00
// was a live bug class.

import {isBudgetPeriod} from "#lib/budget/types.js";
import {CONF_SECTIONS, DEPTH_COMMANDS} from "#lib/settings/hledgerConfTypes.js";
import type {ConfOrigin, ConfSection, DepthCommand, DepthSpec, HledgerConf} from "#lib/settings/hledgerConfTypes.js";
import type {AccountReference, BudgetFile, BudgetGoal, BudgetListing, BudgetRule, CreatedBudgetFile, RulePeriod} from "#lib/budget/types.js";
import type {AccountClass, AccountClasses, AccountType} from "#lib/domain/accountClass.js";
import {toNumber, type Dec, type MixedAmount} from "#lib/domain/money.js";
import type {ISODate} from "#lib/domain/types.js";
import type {
    ClosedPosition,
    CurrencyTotals,
    Holding,
    HoldingsPoint,
    HoldingsReport,
    HoldingsSeries,
    HoldingsWarning,
    OtherHolding,
    OtherHoldingsReport,
    OtherHoldingsTotals,
    OtherHoldingsWarning,
    ShownParts,
} from "#lib/holdings/types.js";
import {
    AUTO_PRICES_OUTCOMES,
    type AutoPricesOutcome,
    type AutoPricesStatus,
    type PriceOutcome,
    type PriceRate,
    type PriceResult,
    type PriceRoute,
    type PricesFile,
    type PricesStatus,
    type PricesUpdateResponse,
    type IntradayResponse,
} from "#lib/holdings/pricesTypes.js";
import {CATEGORY_DIMENSIONS, LOOKUP_PREFS, PIE_DIMENSIONS} from "#lib/holdings/profileTypes.js";
import {
    AUTO_SYNC_HOURS_DEFAULT,
    COLUMN_KEYS,
    INSIGHTS_TABS,
    JOURNAL_AMOUNTS,
    JOURNAL_AMOUNTS_DEFAULT,
    JOURNAL_ROWS,
    JOURNAL_ROWS_DEFAULT,
    MANUAL_REMIND_DAYS_DEFAULT,
    RECOGNITION_ROWS,
    RECOGNITION_ROWS_DEFAULT,
    RECEIVABLE_MATCHINGS,
    RECEIVABLE_MATCHING_DEFAULT,
    SETTLEMENT_LOOKBACK_DEFAULT,
    SETTLEMENT_LEAD_DEFAULT,
    RETURN_INCOME_DEFAULT,
    SETTLEMENT_TOLERANCE_DEFAULT,
    SYNC_KEEP_DAYS_DEFAULT,
    SYNC_SOURCE_DIR_DEFAULT,
    THEME_IDS,
    UI_PREFS_STORAGES,
} from "#lib/settings/uiPrefs.js";
import type {ColumnConfig, UiPrefs, UiPrefsIssue, UiPrefsState} from "#lib/settings/uiPrefs.js";
import {chosenIn, type CommodityChoice} from "#lib/components/commodityChoice.js";
import {COMMODITY_VIEWS, opensInMainMoney, unchosenChoices, type CommodityChoices, type CommodityView} from "#lib/reports/ui/params.js";
import {CHECK_PREF_DEFAULT, CHECK_PREFS} from "#ui/update/update.js";
import type {BenchmarkCatalog, BenchmarkLine, BenchmarksResponse} from "#lib/holdings/benchmarks.js";
import type {Breakdown, CategoryWeight, HoldingsProfiles, SymbolProfile, YahooStatus} from "#lib/holdings/profileTypes.js";
import type {
    AliasEffect,
    AliasEntry,
    AliasFile,
    AliasListing,
    AliasLock,
    AliasMove,
    AliasRefusal,
    AliasRename,
    BalanceCheck,
    CandidateSignals,
    CandidatesRefresh,
    CliParity,
    CommitResult,
    CorrectedPeriod,
    ConfRefusalReason,
    ConfWritten,
    Conflict,
    ConvertNote,
    DryRunResult,
    FieldDiff,
    HledgerStatus,
    HledgerUnavailableReason,
    IdMatches,
    BookFill,
    FillCounts,
    FoundDetail,
    FoundEntry,
    FoundPage,
    ImportCapabilities,
    JournalTarget,
    MovedAlias,
    OrderingReport,
    Prefs,
    ProposedTxn,
    SimilarEntry,
    SimilarPage,
    Arrival,
    ArrivalSum,
    ArrivalPart,
    ArrivalTally,
    BookBalance,
    BookSource,
    SourceExample,
    SourceKind,
    QbAccountListFit,
    QbCommitResult,
    QbDateFormat,
    QbEntries,
    QbKeepAccount,
    QbKeepDeclared,
    QbKeepPlan,
    QbListType,
    QbNameMode,
    QbTag,
    QbTypeSource,
    QbFileOrdering,
    QbConflict,
    QbIdMatches,
    QbOrdering,
    QbPreview,
    QbReviewCounts,
    QbSample,
    RulesCandidate,
    RulesRevisions,
    SortMove,
    SortResult,
    StagedFile,
    StageDefaults,
    StagePreview,
    StatementChoice,
    StatementMeta,
    StatusChange,
} from "#lib/imports/importTypes.js";
import type {
    IfLayout,
    OpaqueReason,
    PreviewUnavailable,
    RulesControl,
    RulesDocument,
    RulesDraft,
    RulesFieldsPref,
    RulesIndex,
    RulesItem,
    RulesMatcher,
    RulesMatcherGroup,
    RulesPref,
    RulesPreview,
    RulesSettings,
    RulesSourcePref,
    RulesWarning,
} from "#lib/imports/types.js";
import type {AutoRuleForm} from "#lib/autoRules/ruleForm.js";
import {
    COMMENT_STYLES,
    FORECAST_ORIGIN_KINDS,
    GROWTH_UNITS,
    ITEM_KINDS,
    LINE_ROLES,
    LINE_SOURCES,
    SCENARIO_INTERVALS,
    UNUSUAL_KINDS,
} from "#lib/projections/types.js";
import type {
    AssetRow,
    AutoRule,
    BalanceSeries,
    Comparison,
    EventPosting,
    FixedPiece,
    LayoutItem,
    RenderedEntry,
    ScenarioComment,
    DefaultChange,
    ForecastDefaults,
    ForecastEntry,
    ForecastJournal,
    ForecastOrigin,
    Growth,
    LineSection,
    Projection,
    ProjectionFile,
    ProjectionIndex,
    Runway,
    Scenario,
    ScenarioAmount,
    ScenarioEvent,
    ScenarioFile,
    ScenarioLine,
    ScenarioPeriod,
    UnusualAmount,
    LineRate,
} from "#lib/projections/types.js";
import type {
    Cadence,
    CommodityCost,
    ChangeKind,
    ChangeRow,
    CostOfLiving,
    InsightsPeriod,
    InsightsReport,
    InvestmentPerf,
    MetricDelta,
    MoverRow,
    PayeeRow,
    PerfPoint,
    Subscription,
    SubscriptionsReport,
    TopTxn,
} from "#lib/reports/insightsTypes.js";
import {BRIDGE_CATEGORIES, CUSTOMERS_HIDDEN_REASONS, RUNWAY_BASES} from "#lib/reports/saasTypes.js";
import type {
    BillingCustomers,
    Bridge,
    BridgeCustomer,
    BridgeCustomers,
    CustomerMatrixRow,
    PeriodMetrics,
    SaasAvailable,
    SaasMonth,
    SaasReport,
    SegmentBreakdown,
    SegmentRow,
    TopCustomer,
} from "#lib/reports/saasTypes.js";
import type {
    Amounts,
    BalanceSheetColumns,
    BalanceSheetReport,
    BsColumnGroup,
    BsColumnRow,
    BsColumnSection,
    BsColumnSubsection,
    BsGroup,
    BsRow,
    BsSection,
    BsSectionKind,
    BsSubsection,
    BsTerm,
    BsValuation,
    BudgetBar,
    BudgetCell,
    BudgetGaps,
    BudgetHealth,
    BudgetLabelKind,
    BudgetReport,
    BudgetRow,
    BudgetSummary,
    CashFlowStatement,
    CfCashLine,
    CfColumns,
    CfLine,
    CfSection,
    CfSectionKind,
    DateRange,
    FlowGraph,
    FlowLink,
    FlowNode,
    FlowReport,
    FlowSide,
    OutlineFields,
    OutlineKind,
    GapRow,
    GroupSource,
    IncomeStatementReport,
    IsBucket,
    PeriodInfo,
    IsGroup,
    IsRow,
    IsSection,
    IsSectionKind,
    IsSubtotal,
    IsSubtotalKind,
    UnplacedBudget,
    PeriodReport,
    PeriodRow,
    PeriodRowKind,
    AccountReading,
    AccountReport,
    AccountSectionKind,
    PriceFromCost,
    ReportCommodities,
    ReportMeta,
    ReportRow,
    Section,
    SectionedReport,
} from "#lib/reports/types.js";
import {ACCOUNT_READINGS, ACCOUNT_SECTION_KINDS} from "#lib/reports/types.js";
import {ApiShapeError} from "./client";
import {decodeCsvStagedTxn, decodeQbStagedTxn, decodeStagedRecords, decodeStagedTxns} from "./importReviewDecode";
import {decodeRow} from "./journalViewDecode";
import {type CommodityStyles, normalizeCommodityStyles} from "./normalize";

// ---------------------------------------------------------------------------
// Permissive raw mirrors (INTERNAL — nothing outside lib/api imports these).
// Every field is optional; the decoders validate what they read.
// ---------------------------------------------------------------------------

interface RawDec {
    // String-encoded significand (decoded via BigInt): computed values can
    // exceed the JS safe-integer range, so the engine sends it as a string.
    mantissa?: string;
    places?: number;
}

type RawMixed = Record<string, RawDec | undefined>;

interface RawReportRow {
    account?: string;
    depth?: number;
    own?: RawMixed;
    inclusive?: RawMixed;
}

interface RawSection {
    title?: string;
    rows?: RawReportRow[];
    total?: RawMixed;
}

interface RawSectionedReport {
    asOf?: string;
    from?: string;
    to?: string;
    sections?: RawSection[];
    grandTotal?: RawMixed;
}

/** An outline row of a balance sheet group; `A` is one figure or one per column. */
interface RawBsRow<A> {
    kind?: string;
    label?: string;
    account?: string;
    level?: number;
    amount?: A;
}

interface RawBsGroup {
    name?: string;
    source?: string;
    // `null` = unclassified (the untagged journal); ABSENT is a broken contract.
    term?: string | null;
    rows?: RawBsRow<RawMixed>[];
    total?: RawMixed;
}

interface RawBsSubsection {
    term?: string;
    heading?: string;
    label?: string;
    total?: RawMixed;
}

interface RawBsSection {
    kind?: string;
    title?: string;
    groups?: RawBsGroup[];
    subsections?: RawBsSubsection[];
    total?: RawMixed;
}

/** The multi-column balance sheet: `RawBalanceSheetReport`'s tree with every figure an array. */
interface RawBsColumnGroup {
    name?: string;
    source?: string;
    term?: string | null;
    rows?: RawBsRow<RawMixed[]>[];
    total?: RawMixed[];
}

interface RawBsColumnSubsection {
    term?: string;
    heading?: string;
    label?: string;
    total?: RawMixed[];
}

interface RawBsColumnSection {
    kind?: string;
    title?: string;
    groups?: RawBsColumnGroup[];
    subsections?: RawBsColumnSubsection[];
    total?: RawMixed[];
}

interface RawBalanceSheetColumns {
    columns?: RawIsBucket[];
    base?: string | null;
    value?: string;
    sections?: RawBsColumnSection[];
    netWorth?: RawMixed[];
    check?: RawMixed[];
    balanced?: boolean[];
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

interface RawBalanceSheetReport {
    asOf?: string;
    base?: string | null;
    value?: string;
    sections?: RawBsSection[];
    netWorth?: RawMixed;
    check?: RawMixed;
    balanced?: boolean;
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

/** `{current, prior?, values?}` — `prior` is ABSENT, not null, when `compare=none`; `values` only in interval mode. */
interface RawAmounts {
    current?: RawMixed;
    prior?: RawMixed | null;
    values?: RawMixed[] | null;
}

interface RawIsRow {
    kind?: string;
    label?: string;
    level?: number;
    account?: string;
    depth?: number;
    amounts?: RawAmounts;
    budget?: RawMixed | null;
}

interface RawIsGroup {
    name?: string;
    source?: string;
    rows?: RawIsRow[];
    total?: RawAmounts;
    budget?: RawMixed | null;
}

interface RawIsSubtotal {
    kind?: string;
    label?: string;
    total?: RawAmounts;
    budget?: RawMixed | null;
}

interface RawIsSection {
    kind?: string;
    title?: string;
    groups?: RawIsGroup[];
    total?: RawAmounts;
    trailing?: RawIsSubtotal[];
    budget?: RawMixed | null;
    budgetUnplaced?: {account?: string; label?: string}[];
}

interface RawDateRange {
    from?: string;
    to?: string;
}

interface RawIsBucket extends RawDateRange {
    key?: string;
    label?: unknown;
}

interface RawIncomeStatementReport {
    from?: string;
    to?: string;
    prior?: RawDateRange | null;
    buckets?: RawIsBucket[] | null;
    base?: string | null;
    value?: string;
    sections?: RawIsSection[];
    netIncome?: RawAmounts;
    netIncomeBudget?: RawMixed | null;
    multiStep?: boolean;
    maxDepth?: number;
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

interface RawFlowNode {
    key?: string;
    label?: string;
    side?: string;
    account?: string | null;
    total?: RawDec;
}

interface RawFlowLink {
    source?: string;
    target?: string;
    value?: RawDec;
}

interface RawFlowGraph {
    nodes?: RawFlowNode[];
    links?: RawFlowLink[];
    total?: RawDec;
    sectionTotal?: RawDec;
}

interface RawFlowReport {
    from?: string;
    to?: string;
    base?: string | null;
    inflows?: RawFlowGraph;
    outflows?: RawFlowGraph;
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
    notDrawn?: unknown;
}

interface RawPeriodRow {
    account?: string;
    depth?: number;
    values?: RawMixed[];
    kind?: unknown;
    total?: RawMixed | null;
}

interface RawReportMeta {
    unpriced?: unknown[];
    fromCosts?: unknown;
}

interface RawPriceFromCost {
    commodity?: unknown;
    target?: unknown;
    date?: unknown;
    price?: RawDec;
}

interface RawReportCommodities {
    present?: unknown;
    showIn?: unknown;
    hasCosts?: unknown;
}

interface RawPeriodReport {
    buckets?: unknown[];
    periods?: unknown;
    rows?: RawPeriodRow[];
    totals?: RawMixed[];
    grandTotal?: RawMixed | null;
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

interface RawBudgetCell {
    actual?: RawMixed;
    // `null` = no goal (e.g. <unbudgeted>); an object (possibly {}) = budgeted.
    goal?: RawMixed | null;
}

interface RawBudgetRow {
    account?: string;
    depth?: number;
    cells?: RawBudgetCell[];
}

interface RawBudgetBar {
    account?: string;
    income?: boolean;
    actual?: RawMixed;
    goal?: RawMixed;
    pace?: RawMixed;
    remaining?: RawMixed;
    health?: string | null;
    label?: {kind?: string; amount?: RawMixed | null};
}

interface RawBudgetSection {
    kind?: string;
    overall?: RawBudgetBar;
    bars?: RawBudgetBar[];
}

interface RawBudgetSummary {
    from?: string;
    to?: string;
    asOf?: string;
    elapsedDays?: number;
    spanDays?: number;
    sections?: RawBudgetSection[];
}

interface RawBudgetReport {
    buckets?: unknown[];
    periods?: unknown;
    rows?: RawBudgetRow[];
    totals?: RawBudgetCell[];
    summary?: RawBudgetSummary;
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

// Projections. EVERY optional field on these is `null` on the wire
// and never absent — `projections_api.rs` says so at the top of the file and
// means it, because a scenario is a round-trip shape and "the key is missing"
// versus "the key is null" is the distinction a hand-written decoder gets
// wrong. So every `| null` below is decoded through a nullable-but-not-absent
// guard, never through a `?? default`.

interface RawScenarioAmount {
    commodity?: string;
    quantity?: RawDec;
    /** DISPLAY precision, which is NOT `quantity.places`; the growth curve is wrong without it. */
    precision?: number;
    /** The cost and lot as written, omitted when there are none. Opaque to the client. */
    annotation?: string;
}

interface RawScenarioPeriod {
    raw?: string;
    simple?: string | null;
    base?: string | null;
    from?: string | null;
    to?: string | null;
}

interface RawGrowth {
    rate?: RawDec;
    unit?: string;
}

interface RawScenarioLine {
    section?: string;
    id?: string;
    group?: string;
    role?: string;
    account?: string;
    amount?: RawScenarioAmount;
    period?: RawScenarioPeriod;
    growth?: RawGrowth | null;
    opening?: RawScenarioAmount | null;
    note?: string;
    counter?: string | null;
    gains?: string | null;
    source?: string;
    comment?: string;
    ruleComment?: string;
}

interface RawEventPosting {
    account?: string;
    amount?: RawScenarioAmount;
    comment?: string;
}

interface RawScenarioEvent {
    id?: string;
    date?: string;
    description?: string;
    postings?: RawEventPosting[];
    counter?: string | null;
    comment?: string;
}

interface RawLayoutItem {
    kind?: string;
    key?: string;
    origin?: number | null;
    disabled?: boolean;
    attached?: string;
    raw?: string;
}

interface RawScenarioComment {
    key?: string;
    style?: string;
    raw?: string;
    text?: string;
}

interface RawFixedPiece {
    key?: string;
    raw?: string;
}

interface RawScenario {
    name?: string;
    created?: string | null;
    updated?: string | null;
    lines?: RawScenarioLine[];
    events?: RawScenarioEvent[];
    cash?: string | null;
    autoRules?: RawAutoRule[];
    accountTypes?: Record<string, string>;
    declarations?: string;
    layout?: RawLayoutItem[];
    comments?: RawScenarioComment[];
    fixed?: RawFixedPiece[];
}

interface RawAutoRule {
    raw?: unknown;
    query?: unknown;
    unsupported?: string | null;
    form?: RawAutoRuleForm | null;
    block?: unknown;
    key?: unknown;
}

export interface RawAutoRuleForm {
    matchAccount?: unknown;
    matchAnywhere?: boolean;
    extraQuery?: unknown;
    postings?: {account?: unknown; kind?: string; percent?: RawDec | null; amount?: RawScenarioAmount | null}[];
    counter?: string | null;
    comment?: unknown;
    forecastOnly?: boolean;
}

interface RawProjectionFile {
    id?: string;
    label?: string;
    name?: string | null;
    created?: string | null;
    updated?: string | null;
    isProjection?: boolean;
    sizeBytes?: number;
    writable?: boolean;
    isDefault?: boolean;
}

interface RawProjectionIndex {
    rootLabel?: string;
    editable?: boolean;
    truncated?: boolean;
    files?: RawProjectionFile[];
    directories?: unknown[];
    warnings?: unknown[];
}

interface RawScenarioFile {
    id?: string;
    label?: string;
    revision?: string;
    writable?: boolean;
    isDefault?: boolean;
    scenario?: RawScenario;
}

interface RawDefaultChange {
    changed?: {id?: string; before?: string; after?: string; isDefault?: boolean}[];
}

interface RawBalanceSeries {
    opening?: RawMixed;
    values?: RawMixed[];
    history?: RawMixed[];
}

interface RawRunway {
    bucket?: number;
    label?: string;
    date?: string;
    periods?: number;
}

interface RawAssetRow {
    group?: string;
    account?: string;
    journalOpening?: RawMixed;
    opening?: RawMixed;
    growth?: RawMixed;
}

interface RawForecastDefaults {
    cash?: string;
    gains?: string;
    lines?: Record<string, unknown>;
    events?: Record<string, unknown>;
}

interface RawProjection {
    buckets?: unknown[];
    lookback?: unknown[];
    actualsEnd?: string;
    projectedFrom?: number;
    cash?: RawBalanceSeries;
    runway?: RawRunway | null;
    assets?: RawAssetRow[];
    warnings?: unknown[];
    balanceSheet?: RawBalanceSheetColumns;
    incomeStatement?: unknown;
    cashFlow?: unknown;
    defaults?: RawForecastDefaults;
    unusual?: RawUnusualAmount[];
    rates?: RawLineRate[];
    accounts?: unknown;
    journal?: RawForecastJournal | null;
    compare?: RawComparison | null;
}

interface RawUnusualAmount {
    account?: string;
    commodity?: string;
    kind?: string;
    projected?: RawDec;
    usual?: RawDec;
    months?: number;
    groups?: unknown[];
}

interface RawLineRate {
    group?: string;
    line?: string;
    firesPerYear?: number;
    perMonth?: RawDec;
}

interface RawComparison {
    from?: string;
    actualsEnd?: string;
    columns?: number;
    cash?: {opening?: unknown; actual?: unknown[]; projected?: unknown[]};
    balanceSheet?: RawBalanceSheetColumns;
    incomeStatement?: unknown;
    cashFlow?: unknown;
    accounts?: unknown;
    journal?: RawForecastJournal | null;
    warnings?: unknown[];
}

interface RawForecastJournal {
    total?: number;
    entries?: unknown[];
    truncated?: boolean;
}

interface RawForecastEntry {
    origin?: {kind?: string; key?: string};
    txn?: unknown;
    haystack?: unknown;
}

interface RawHoldingPrice {
    qty?: RawDec;
    date?: string;
    source?: string;
}

interface RawHolding {
    symbol?: string;
    name?: string;
    accounts?: unknown[];
    shares?: RawDec;
    basis?: RawDec | null;
    firstBasisDate?: string | null;
    price?: RawHoldingPrice | null;
    marketValue?: RawDec | null;
    gain?: RawDec | null;
    gainPct?: number | null;
    realised?: RawDec | null;
    currency?: string;
    priceGain?: RawDec | null;
    currencyGain?: RawDec | null;
}

interface RawHoldingsTotals {
    marketValue?: RawDec;
    basis?: RawDec | null;
    gain?: RawDec | null;
    gainPct?: number | null;
    realised?: RawDec | null;
    priceGain?: RawDec | null;
    currencyGain?: RawDec | null;
}

interface RawClosedPosition {
    symbol?: string;
    name?: string;
    realised?: RawDec | null;
    currency?: string;
}

/** One currency's totals on a holdings report (`WireCurrencyTotals`). */
interface RawCurrencyTotals<T> {
    currency?: string;
    totals?: T;
}

interface RawWarning {
    symbol?: string;
    kind?: string;
    message?: string;
}

interface RawHoldingsReport {
    asOf?: string;
    base?: string;
    holdings?: RawHolding[];
    closed?: RawClosedPosition[];
    accounts?: unknown[];
    totals?: RawHoldingsTotals;
    topGainers?: RawHolding[];
    topLosers?: RawHolding[];
    warnings?: RawWarning[];
    liveAt?: unknown;
    totalsByCurrency?: unknown;
    commodities?: RawReportCommodities | null;
    meta?: RawReportMeta | null;
}

interface RawOtherHolding {
    account?: string;
    name?: string;
    commodities?: RawMixed;
    value?: RawDec | null;
    cost?: RawDec | null;
    change?: RawDec | null;
    changePct?: number | null;
    currency?: string;
}

interface RawOtherHoldingsTotals {
    value?: RawDec;
    cost?: RawDec | null;
    change?: RawDec | null;
    changePct?: number | null;
}

/** The Other tab's warning is ACCOUNT-keyed, where the stock tab's is symbol-keyed. */
interface RawOtherWarning {
    account?: string;
    kind?: string;
    message?: string;
}

interface RawOtherHoldingsReport {
    asOf?: string;
    base?: string;
    holdings?: RawOtherHolding[];
    accounts?: unknown[];
    totals?: RawOtherHoldingsTotals;
    warnings?: RawOtherWarning[];
    liveAt?: unknown;
    totalsByCurrency?: unknown;
    commodities?: RawReportCommodities | null;
    meta?: RawReportMeta | null;
}

interface RawHoldingsPoint {
    date?: string;
    bucket?: string;
    label?: string;
    marketValue?: RawDec;
    basis?: RawDec | null;
    flow?: RawDec;
    returnPct?: unknown;
}

interface RawHoldingsSeries {
    base?: string;
    points?: RawHoldingsPoint[];
    hasBasis?: boolean;
    anchor?: unknown;
    returnAnchor?: unknown;
    liveAt?: unknown;
    notShown?: unknown;
}

interface RawMetricDelta {
    current?: RawMixed;
    previous?: RawMixed;
    delta?: RawMixed;
    pct?: number | null;
}

interface RawCostOfLiving {
    currentTotal?: RawMixed;
    previousTotal?: RawMixed;
    monthsCurrent?: number;
    monthsPrevious?: number;
}

interface RawPerfPoint {
    gain?: RawDec | null;
    gainPct?: number | null;
}

interface RawInvestmentPerf {
    current?: RawPerfPoint;
    previous?: RawPerfPoint;
}

interface RawInsightsPeriod {
    start?: string;
    mid?: string;
    end?: string;
    prevStart?: string;
    prevEnd?: string;
    currStart?: string;
    currEnd?: string;
}

interface RawChangeRow {
    account?: string;
    current?: RawDec;
    previous?: RawDec;
    delta?: RawDec;
    pct?: number | null;
    kind?: string;
}

interface RawMoverRow {
    symbol?: string;
    name?: string;
    gain?: RawDec | null;
    gainPct?: number | null;
    startEstimated?: boolean;
}

interface RawSubscription {
    payee?: string;
    commodity?: string;
    cadence?: string;
    typicalAmount?: RawDec;
    annualizedCost?: RawDec;
    occurrences?: number;
    firstSeen?: string;
    lastSeen?: string;
    nextExpected?: string;
    accounts?: unknown[];
    manual?: boolean;
}

interface RawCommodityCost {
    commodity?: string;
    perYear?: RawDec;
}

interface RawSubscriptionsReport {
    asOf?: string;
    lookbackStart?: string;
    monthly?: RawSubscription[];
    annual?: RawSubscription[];
    monthlyTotals?: RawCommodityCost[];
    annualTotals?: RawCommodityCost[];
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

interface RawTopTxn {
    index?: number;
    date?: string;
    description?: string;
    amount?: RawDec;
    recognition?: {month?: unknown; count?: unknown};
}

interface RawPayeeRow {
    payee?: string;
    current?: RawDec;
    previous?: RawDec | null;
    delta?: RawDec | null;
    pct?: number | null;
}

interface RawInsightsReport {
    period?: RawInsightsPeriod;
    base?: string;
    journalStart?: string | null;
    revenue?: RawMetricDelta;
    expenses?: RawMetricDelta;
    netWorth?: RawMetricDelta;
    costOfLiving?: RawCostOfLiving;
    investment?: RawInvestmentPerf;
    cashBalance?: RawMetricDelta;
    expenseChanges?: RawChangeRow[];
    revenueChanges?: RawChangeRow[];
    movers?: RawMoverRow[];
    topTxns?: RawTopTxn[];
    topPayees?: RawPayeeRow[];
    hasHoldings?: boolean;
    notShown?: string[];
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

// --- Startup metrics (/api/saas) --------------------------------------------
// Every `Option` is OMITTED when `None` (serde `skip_serializing_if`), so an
// absent optional key is the fact "no such figure" and decodes to null. The
// unconditional keys (the months' money, each half's revenue/netBurn, every
// `available` flag) stay strict: an absent one is a broken contract.

type RawBridge = Record<"new" | "expansion" | "contraction" | "churn" | "reactivation" | "other", RawDec | undefined> & {
    newLogos?: number;
    churnedLogos?: number;
    reactivatedLogos?: number;
};

interface RawSaasAvailable {
    recurring?: boolean;
    customers?: boolean;
    business?: boolean;
    cogs?: boolean;
    dimensions?: unknown[];
    customersHiddenReason?: string;
    coveragePct?: number;
    inferredCustomers?: boolean;
    billingCustomers?: boolean;
    closedThrough?: string;
}

interface RawSaasMonth {
    month?: string;
    partial?: boolean;
    open?: boolean;
    mrr?: RawDec;
    usage?: RawDec;
    unattributed?: RawDec;
    customers?: number;
    bridge?: RawBridge;
    revenue?: RawDec;
    cogs?: RawDec;
    netBurn?: RawDec;
    netBurnAdjusted?: RawDec;
    cashEnd?: RawDec;
    sm?: RawDec;
    rnd?: RawDec;
    ga?: RawDec;
    deferredEnd?: RawDec;
    arEnd?: RawDec;
    apEnd?: RawDec;
}

type RawPeriodMetrics = Record<string, unknown>;

interface RawSegmentRow {
    value?: string;
    mrrCurr?: RawDec;
    mrrPrev?: RawDec;
    customersCurr?: number;
    arpa?: RawDec;
    nrrPct?: number;
    bridge?: RawBridge;
}

interface RawBridgeCustomer {
    customer?: string;
    name?: string;
    segment?: string;
    amount?: RawDec;
    inferred?: boolean;
}

interface RawSaasReport {
    period?: RawInsightsPeriod;
    base?: string;
    available?: RawSaasAvailable;
    months?: RawSaasMonth[];
    current?: RawPeriodMetrics;
    previous?: RawPeriodMetrics;
    segments?: {key?: string; rows?: RawSegmentRow[]}[];
    bridgeCustomers?: Record<string, RawBridgeCustomer[] | undefined>;
    topCustomers?: {customer?: string; name?: string; mrr?: RawDec; pct?: number}[];
    customerMatrix?: {customer?: string; name?: string; segment?: string; values?: RawDec[]}[];
    unvalued?: Record<string, RawDec>;
}

// --- CSV import rules (rules_api.rs) ---------------------------------------
// Unlike the report bodies above, most keys here are `skip_serializing_if =
// "Option::is_none"`: an absent setting is a FACT ("the file does not say"), not
// a missing field, so these decode to null instead of throwing. The strictness
// lives where the wire is unconditional — a document's id/revision/newline/items
// and each item's kind tag — which is what the golden decode test leans on.

interface RawRulesPref {
    value?: unknown;
    itemId?: number;
}

interface RawRulesSource {
    value?: string;
    executesShellCommand?: boolean;
    itemId?: number;
}

interface RawRulesFieldsPref {
    names?: unknown[];
    itemId?: number;
}

interface RawRulesSettings {
    source?: RawRulesSource;
    archive?: RawRulesPref;
    encoding?: RawRulesPref;
    separator?: RawRulesPref;
    decimalMark?: RawRulesPref;
    dateFormat?: RawRulesPref;
    timezone?: RawRulesPref;
    newestFirst?: RawRulesPref;
    intraDayReversed?: RawRulesPref;
    skip?: RawRulesPref;
    balanceType?: RawRulesPref;
    account1?: RawRulesPref;
    account2?: RawRulesPref;
    currency?: RawRulesPref;
    fields?: RawRulesFieldsPref;
}

interface RawRulesMatcher {
    field?: string;
    pattern?: string;
}

interface RawRulesMatcherGroup {
    matchers?: RawRulesMatcher[];
}

interface RawRulesAssignment {
    field?: string;
    value?: string;
}

/** One item, flattened: `#[serde(flatten)]` puts the `kind` tag beside id/line/lines. */
interface RawRulesItem {
    id?: number;
    line?: number;
    lines?: number;
    kind?: string;
    // trivia / opaque
    text?: string;
    truncated?: boolean;
    // directive
    name?: string;
    value?: string;
    // include
    target?: string;
    // fields
    names?: unknown[];
    // assignment
    field?: string;
    // ifBlock
    layout?: string;
    groups?: RawRulesMatcherGroup[];
    assignments?: RawRulesAssignment[];
    control?: string;
    // opaque
    reason?: string;
    label?: string;
}

interface RawRulesWarning {
    itemId?: number;
    line?: number;
    message?: string;
}

interface RawRulesDoc {
    id?: string;
    label?: string;
    revision?: string;
    editable?: boolean;
    newline?: string;
    settings?: RawRulesSettings;
    items?: RawRulesItem[];
    warnings?: RawRulesWarning[];
}

interface RawRulesFile {
    id?: string;
    label?: string;
    revision?: string;
    sizeBytes?: number;
    parsed?: boolean;
    account1?: string;
    account2?: string;
    ifBlockCount?: number;
    editableBlockCount?: number;
    opaqueItemCount?: number;
    warnings?: unknown[];
}

interface RawRulesIndex {
    rootLabel?: string;
    editable?: boolean;
    truncated?: boolean;
    files?: RawRulesFile[];
    warnings?: unknown[];
}

interface RawRulesPreview {
    available?: boolean;
    reason?: string;
    dataLabel?: string;
    separator?: string;
    header?: unknown[];
    rows?: unknown[];
    columns?: number;
    truncated?: boolean;
}

interface RawRulesColumnGuess {
    index?: number;
    field?: string;
    confidence?: number;
}

interface RawRulesDraft {
    doc?: RawRulesDoc;
    preview?: RawRulesPreview;
    columns?: RawRulesColumnGuess[];
    warnings?: unknown[];
}

// --- New Transactions import flow (import_api.rs) ---------------------------
// Same posture as the
// rules wire above: an OMITTED optional key is the fact "there is none", so it
// decodes to null; the unconditional keys (a stage id, a dry run's `ok`, a
// commit's `csvWritten`) are demanded.

interface RawHledgerStatus {
    available?: boolean;
    version?: string;
    reason?: string;
    message?: string;
}

interface RawJournalTarget {
    id?: string;
    label?: string;
    txnCount?: number;
    lastTxnDate?: string | null;
    isRoot?: boolean;
    writable?: boolean;
}

interface RawImportCapabilities {
    engine?: unknown;
    hledger?: RawHledgerStatus;
    formats?: unknown[];
    journals?: RawJournalTarget[];
    aliases?: RawAlias[];
    editable?: boolean;
}

interface RawAlias {
    journalId?: string;
    index?: number;
    line?: number;
    pattern?: string;
    replacement?: string;
    regex?: boolean;
    forwarded?: boolean;
    refusal?: string;
    refusalMessage?: string;
    editable?: boolean;
    lock?: string;
    lockMessage?: string;
}

interface RawAliasFile {
    journalId?: string;
    label?: string;
    revision?: string;
    writable?: boolean;
    aliases?: RawAlias[];
}

interface RawAliasListing {
    editable?: boolean;
    files?: RawAliasFile[];
}

interface RawAliasEffect {
    forwarded?: number;
    renames?: {from?: string; to?: string}[];
    cli?: RawCliParity;
}

interface RawCliParity {
    matches?: boolean;
    differences?: {from?: string; to?: string}[];
    confPath?: string | null;
    confOutside?: boolean;
    confHijackedBy?: string | null;
    confUnforwarded?: number;
    additions?: unknown[];
    refusals?: RawConfRefusal[];
    revision?: string;
    writable?: boolean;
}

interface RawConfRefusal {
    pattern?: string;
    replacement?: string;
    reason?: string;
    message?: string;
}

interface RawConfWritten {
    confPath?: string;
    created?: boolean;
    added?: unknown[];
    revision?: string;
}

/** One `ConvertNote`, flattened: the `kind` tag sits beside that variant's own fields. */
interface RawConvertNote {
    kind?: string;
    name?: string;
    of?: number;
    count?: number;
    label?: string;
    delimiter?: string;
    lines?: number;
    expected?: string;
    computed?: string;
    receipts?: {label?: unknown; reason?: unknown}[];
    more?: number;
    notReceipts?: number;
}

interface RawStagePreview {
    header?: unknown[];
    rows?: unknown[];
    rowCount?: number;
    truncated?: boolean;
}

interface RawStatementMeta {
    accountHint?: string;
    currency?: string;
    ledgerBalance?: string;
    balanceAsOf?: string;
}

interface RawProposedTxn {
    date?: string;
    description?: string;
    postings?: unknown[];
}

interface RawCandidateSignals {
    txns?: number;
    postings?: number;
    amountlessPostings?: number;
    bareCommodityAmounts?: number;
    unknownAccounts?: number;
    emptyDescriptions?: number;
    columnCountMatches?: boolean;
    headerMatchesSource?: boolean;
}

interface RawRulesCandidate {
    id?: string;
    label?: string;
    score?: number;
    signals?: RawCandidateSignals;
    sample?: RawProposedTxn[];
    account1?: string | null;
    account2?: string | null;
}

interface RawStageDefaults {
    csvPath?: string;
    uploadCsvPath?: string;
    journalId?: string | null;
}

interface RawStagedFile {
    stageId?: string;
    format?: string;
    preview?: RawStagePreview;
    statement?: RawStatementMeta | null;
    statements?: RawStatementChoice[];
    statementIndex?: number;
    notes?: RawConvertNote[];
    candidates?: RawRulesCandidate[];
    candidatesRevision?: string | null;
    defaults?: RawStageDefaults;
}

interface RawStatementChoice {
    accountHint?: string;
    accountType?: string;
    currency?: string;
    ledgerBalance?: string;
    transactions?: number;
}

interface RawSkippedRows {
    olderThan?: string;
    count?: number;
}

interface RawBalanceCheck {
    statement?: string;
    computed?: string;
    matches?: boolean;
    difference?: string | null;
    date?: string;
    note?: string | null;
}

interface RawStatusChange {
    id?: string;
    from?: string;
    to?: string;
    applied?: boolean;
}

interface RawFieldDiff {
    field?: string;
    existing?: string;
    incoming?: string;
}

interface RawConflict {
    id?: string;
    // Absent from an engine that predates it.
    index?: number;
    diffs?: RawFieldDiff[];
}

interface RawIdMatches {
    new?: number;
    unchanged?: number;
    statusChanged?: RawStatusChange[];
    statusChangedTotal?: number;
    conflicting?: RawConflict[];
    conflictingTotal?: number;
    // Absent from an engine that predates filling in missing details.
    fill?: unknown;
}

interface RawDryRun {
    ok?: boolean;
    entries?: string;
    count?: number;
    status?: string;
    skipped?: RawSkippedRows | null;
    balance?: RawBalanceCheck | null;
    aliases?: RawAliasEffect | null;
    // See WireProposal's doc comment in
    // import_api.rs: additive, and always present on a SUCCESSFUL preview, so it
    // is required rather than optional here. Not `cliParity`, which is a
    // different "cli" entirely and lives under `aliases`.
    cliCommand?: string;
    // See WireIdMatches's doc comment:
    // additive, opt-in, and nullable like `balance`/`skipped` above rather than
    // required like `cliCommand` — every rules file written before this feature
    // existed has nothing to say here, and null is that fact, not an absence.
    idMatches?: RawIdMatches | null;
    // The staged transactions as review cards, the
    // raw records behind them, and the overrides applied. Decoded by
    // `importReviewDecode.ts`; absent from an engine that predates review.
    txns?: unknown;
    records?: unknown;
    overrides?: number;
    cliNote?: string | null;
    rulesRevision?: string | null;
    // The file's own check numbers and memos, against what the rules made.
    arrival?: unknown;
    corrected?: unknown;
    refused?: string | null;
    // Additive and nullable: why id matching / the review queue is off for a
    // proposal the engine could not read back. See WireProposal.
    idMatchingUnavailable?: string | null;
    reviewUnavailable?: string | null;
    stderr?: string;
}

interface RawSortMove {
    date?: string;
    description?: string;
    fromLine?: number;
    toLine?: number;
}

interface RawOrdering {
    inOrder?: boolean;
    moves?: RawSortMove[];
    sorted?: number;
}

interface RawCommitResult {
    csvWritten?: string;
    journalWritten?: string | null;
    imported?: number;
    ordering?: RawOrdering;
    // Same nullable convention as the dry
    // run's copy; `statusChanged[].applied` here reports what was actually
    // written rather than what a commit would write.
    idMatches?: RawIdMatches | null;
    // Review overrides applied, existing transactions edited.
    overrides?: number;
    journalEdited?: number;
    arrival?: unknown;
    corrected?: unknown;
    arrivalFailed?: string | null;
}

interface RawSortResult {
    moved?: number;
}

// --- QuickBooks Online Journal import (qb_journal_api.rs) ---
// `WireQbIdMatches` reuses the CSV path's `conflicting`/`diffs` shape
// byte-for-byte (`RawConflict`/`RawFieldDiff` above), so only the outer
// object — which drops `statusChanged`/`statusChangedTotal` — is new here.

interface RawQbConflict extends RawConflict {
    date?: string;
    description?: string;
    updatable?: boolean;
}

interface RawQbIdMatches {
    new?: number;
    unchanged?: number;
    conflicting?: RawQbConflict[];
    conflictingTotal?: number;
}

interface RawQbDateFormat {
    format?: string;
    ambiguous?: boolean;
}

interface RawQbSample {
    id?: string;
    date?: string;
    description?: string;
    postings?: unknown[];
}

interface RawQbPreview {
    stageId?: string;
    // The naming mode and the Account List. Absent from an engine that
    // predates keeping QuickBooks names, which only ever renamed.
    mode?: string;
    defaultMode?: string;
    canKeep?: boolean;
    accountList?: unknown;
    keep?: unknown;
    listTypes?: unknown;
    // The whole-book source. Absent from an engine older than QIF
    // import, which only ever staged QuickBooks.
    source?: string;
    sourceLabel?: string;
    transactionCount?: number;
    postingCount?: number;
    dateFormat?: RawQbDateFormat;
    unmappedAccounts?: unknown[];
    // Absent from an engine that predates suggestions.
    suggestedAccounts?: unknown;
    sample?: RawQbSample[];
    idMatches?: RawQbIdMatches | null;
    review?: {all?: number; unknown?: number} | null;
    // Absent from an engine that refused a file with an unreadable record.
    problemCount?: number;
    problems?: unknown;
    // Absent from an engine that predates reconciled marks.
    reconciled?: unknown;
    reconciledNotes?: unknown;
    // Absent from an engine that predates the mapping screen.
    sources?: unknown;
    arrival?: unknown;
    // Absent from an engine that predates filling in missing details.
    fill?: unknown;
    // Null while a name has no account.
    similar?: number | null;
    // Absent from an engine that doesn't try the import first.
    refused?: string | null;
}

interface RawQbFileOrdering {
    journalId?: string;
    inOrder?: boolean;
    moves?: RawSortMove[];
}

interface RawQbOrdering {
    inOrder?: boolean;
    files?: RawQbFileOrdering[];
    sorted?: number;
}

interface RawQbCommitResult {
    imported?: number;
    updated?: number;
    // Absent from an engine that predates per-row choices.
    updatedIds?: unknown[];
    idMatches?: RawQbIdMatches;
    ordering?: RawQbOrdering;
    problemCount?: number;
    problems?: unknown;
    reconciled?: unknown;
    reconciledNotes?: unknown;
    arrival?: unknown;
    arrivalFailed?: string | null;
    balances?: unknown;
    overrides?: number;
    journalEdited?: number;
    filled?: unknown;
    // Absent from an engine that doesn't look for entries held already.
    same?: number;
    leftOut?: unknown;
}

interface RawPrefs {
    hledgerPath?: string | null;
}

/** `WireUiPrefs` (ui_prefs.rs). `prefs` is keyed exactly as `UiPrefs`. */
interface RawUiPrefsState {
    prefs?: Record<string, unknown> | null;
    storage?: string;
    localKeys?: unknown[];
    issues?: unknown[];
}

interface RawUiPrefsIssue {
    file?: unknown;
    key?: unknown;
    message?: unknown;
}

interface RawJournalInfo {
    // Both nullable on the wire: the engine says so when it could derive
    // neither a title nor a main file, rather than inventing one.
    title?: string | null;
    file?: string | null;
    // Symbol → hledger `astyle`.
    commodityStyles?: unknown;
    // The whole-journal display metadata.
    reportStyles?: unknown;
    dominantCommodity?: unknown;
    // The posted commodities that are money; absent from older engines.
    money?: unknown;
    txnCount?: unknown;
    firstDate?: unknown;
    lastDate?: unknown;
    accounts?: unknown;
    generation?: unknown;
    // Issue #157: files read from outside the main folder; absent from older engines.
    outsideFiles?: unknown;
    // Why the last re-read failed; absent when it didn't.
    reloadError?: unknown;
    // Account → closed date; absent from older engines.
    closedAccounts?: unknown;
    // Some account was matched to a statement; absent when none was.
    reconciled?: unknown;
}

// ---------------------------------------------------------------------------
// Scalar decoders (shared)
// ---------------------------------------------------------------------------

/** Shallow-freeze an array without losing its mutable-typed contract (as normalize.ts). */
function frozen<T>(items: T[]): T[] {
    return Object.freeze(items) as T[];
}

/**
 * {mantissa, places} → frozen Dec, guarding the JS safe-integer range like
 * normalize.ts. Exported for the review decoders, whose recurring fill
 * carries an edit-wire amount.
 */
export function decodeDec(raw: RawDec | undefined, context: string): Dec {
    if (raw === undefined || raw === null || typeof raw.mantissa !== "string" || typeof raw.places !== "number") {
        throw new ApiShapeError(`${context}: missing mantissa/places`);
    }
    // BigInt handles any magnitude; just validate it's an integer literal.
    if (!/^-?\d+$/.test(raw.mantissa)) {
        throw new ApiShapeError(`${context}: mantissa ${JSON.stringify(raw.mantissa)} is not an integer`);
    }
    if (!Number.isSafeInteger(raw.places) || raw.places < 0) {
        throw new ApiShapeError(`${context}: invalid places ${raw.places}`);
    }
    return Object.freeze({m: BigInt(raw.mantissa), p: raw.places});
}

/** A nullable Dec: null/undefined (a refused/absent value) stays null; anything else must decode. */
function decodeOptDec(raw: RawDec | null | undefined, context: string): Dec | null {
    return raw === null || raw === undefined ? null : decodeDec(raw, context);
}

/**
 * {"<commodity>": Dec, …} → a plain Map (domain MixedAmount). Zero commodities
 * are already dropped server-side, so `{}` is a legitimate empty amount.
 *
 * STRICT, exactly like decodeDec: a missing field throws rather than decoding to
 * an empty Map. This used to return `new Map()` for
 * undefined, and since every money field in the reports path comes through here
 * — section `total`, `grandTotal`, period `values`/`totals`, budget `actual` —
 * a renamed or dropped Rust field rendered `$0.00` (`format.ts` fmtBase) or `0`
 * (`ReportTable.svelte`) with nothing raising anywhere. An empty amount and an
 * amount the server never sent are not the same fact, and only one of them is
 * safe to show a human as a balance.
 *
 * All 13 `WireMixed` fields in `reports_api.rs` are plain `BTreeMap` fields with
 * no `skip_serializing_if`, so every one of them is ALWAYS on the wire. The one
 * nullable case (`BudgetCell.goal: Option<WireMixed>`) serializes as `null`, not
 * as an absent key, and has [`decodeOptMixed`].
 */
function decodeMixed(raw: RawMixed | undefined, context: string): MixedAmount {
    if (raw === undefined || raw === null) {
        throw new ApiShapeError(`${context}: missing amount (expected an object of commodity → decimal, {} if empty)`);
    }
    if (typeof raw !== "object") throw new ApiShapeError(`${context}: expected an object of commodity → decimal`);
    const out: MixedAmount = new Map();
    for (const [commodity, value] of Object.entries(raw)) {
        out.set(commodity, decodeDec(value, `${context} "${commodity}"`));
    }
    return out;
}

/**
 * A nullable MixedAmount: `null` (a deliberate "no such amount") stays null;
 * anything else must decode. Mirrors decodeOptDec. Only `BudgetCell.goal` is
 * nullable — `null` = the account has no goal at all (`<unbudgeted>`), `{}` = it
 * is budgeted but has no goal in THIS bucket. Those two render differently, so
 * the distinction has to survive decoding.
 */
function decodeOptMixed(raw: RawMixed | null | undefined, context: string): MixedAmount | null {
    return raw === null || raw === undefined ? null : decodeMixed(raw, context);
}

/** A JSON array of strings, or [] when absent. */
function decodeStrings(raw: unknown[] | undefined, context: string): string[] {
    if (raw === undefined) return [];
    return raw.map((value, i) => {
        if (typeof value !== "string") throw new ApiShapeError(`${context}[${i}]: expected a string`);
        return value;
    });
}

/**
 * `{unpriced}`, the meta block every valued report carries.
 *
 * The BLOCK is optional (serde omits it on the reports that declare it
 * `Option`), but `unpriced` inside a block that IS present is required. All
 * four `WireReportMeta` sites are one plain `Vec<String>` with no
 * `skip_serializing_if`, so the key is always on the wire, and defaulting it to
 * `[]` made a renamed Rust field indistinguishable from a fully-priced journal.
 * The rename sweep in nativeDecode.test.ts had to tolerate exactly that on
 * `incomestatement-grouped`.
 */
function decodeReportMeta(raw: RawReportMeta, context: string): ReportMeta {
    if (!Array.isArray(raw.unpriced)) throw new ApiShapeError(`${context}: expected an unpriced array`);
    return Object.freeze({
        unpriced: frozen(decodeStrings(raw.unpriced, `${context}.unpriced`)),
        fromCosts: decodeFromCosts(raw.fromCosts, `${context}.fromCosts`),
    });
}

/**
 * `meta.fromCosts`: every price a figure was valued at that came from a cost
 * rather than a `P` line. ABSENT reads as none, unlike `unpriced`: the key is
 * newer than the block, and an engine from before it values from `P` lines
 * only, so "none came from a cost" is the true reading of its silence. A
 * present entry is checked in full, since the banner names its commodity and
 * date.
 */
function decodeFromCosts(raw: unknown, context: string): PriceFromCost[] {
    if (raw === undefined) return frozen([]);
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return frozen(
        raw.map((entry: unknown, i) => {
            const at = `${context}[${i}]`;
            if (typeof entry !== "object" || entry === null) throw new ApiShapeError(`${at}: expected an object`);
            const price = entry as RawPriceFromCost;
            const date = str(price.date, `${at} date`);
            if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) throw new ApiShapeError(`${at} date: expected YYYY-MM-DD, got ${JSON.stringify(date)}`);
            return Object.freeze({
                commodity: str(price.commodity, `${at} commodity`),
                target: str(price.target, `${at} target`),
                date: date as ISODate,
                price: decodeDec(price.price, `${at} price`),
            });
        })
    );
}

/**
 * The Commodities control's block (`{present, showIn, hasCosts}`), beside
 * `meta`. The BLOCK may be absent: Projections' reports and an engine from
 * before the control send none, and the control then does not show, which is
 * what a single-unit book sees too. Every member of a block that IS sent is
 * required, for `decodeReportMeta`'s reason.
 */
function decodeReportCommodities(raw: RawReportCommodities | null | undefined, context: string): ReportCommodities | undefined {
    if (raw === undefined || raw === null) return undefined;
    if (typeof raw !== "object") throw new ApiShapeError(`${context}: expected an object`);
    if (!Array.isArray(raw.present) || !Array.isArray(raw.showIn)) throw new ApiShapeError(`${context}: expected present and showIn arrays`);
    return Object.freeze({
        present: frozen(decodeStrings(raw.present, `${context}.present`)),
        showIn: frozen(decodeStrings(raw.showIn, `${context}.showIn`)),
        hasCosts: decodeBoolean(raw.hasCosts as boolean | undefined, `${context}.hasCosts`),
    });
}

/**
 * `meta` and the Commodities control's block from a body that is not a
 * report's: Home's journal summary, chart and cash balances, which send the
 * block as `commodityOptions` because their `commodities` is a selector list.
 * Each is undefined when absent (an engine from before them), and checked in
 * full when present, as on the reports.
 */
export function decodeCommodityBlocks(meta: unknown, block: unknown, context: string): {meta?: ReportMeta; commodityOptions?: ReportCommodities} {
    if (meta !== undefined && (typeof meta !== "object" || meta === null)) throw new ApiShapeError(`${context} meta: expected an object`);
    const commodityOptions = decodeReportCommodities(block as RawReportCommodities | null | undefined, `${context} commodityOptions`);
    return {
        ...(meta === undefined ? {} : {meta: decodeReportMeta(meta as RawReportMeta, `${context} meta`)}),
        ...(commodityOptions === undefined ? {} : {commodityOptions}),
    };
}

// ---------------------------------------------------------------------------
// SectionedReport (balance sheet / income statement)
// ---------------------------------------------------------------------------

function decodeReportRow(raw: RawReportRow | undefined, context: string): ReportRow {
    if (raw === undefined || typeof raw.account !== "string" || typeof raw.depth !== "number") {
        throw new ApiShapeError(`${context}: missing account/depth`);
    }
    return Object.freeze({
        account: raw.account,
        depth: raw.depth,
        own: decodeMixed(raw.own, `${context} own`),
        inclusive: decodeMixed(raw.inclusive, `${context} inclusive`),
    });
}

function decodeSection(raw: RawSection | undefined, context: string): Section {
    if (raw === undefined || typeof raw.title !== "string" || !Array.isArray(raw.rows)) {
        throw new ApiShapeError(`${context}: missing title/rows`);
    }
    return Object.freeze({
        title: raw.title,
        rows: frozen(raw.rows.map((row, i) => decodeReportRow(row, `${context} row #${i}`))),
        total: decodeMixed(raw.total, `${context} total`),
    });
}

export function decodeSectionedReport(raw: unknown): SectionedReport {
    const report = raw as RawSectionedReport;
    if (typeof report !== "object" || report === null || !Array.isArray(report.sections)) {
        throw new ApiShapeError("sectioned report: expected a sections array");
    }
    const out: SectionedReport = {
        sections: frozen(report.sections.map((section, i) => decodeSection(section, `section #${i}`))),
        grandTotal: decodeMixed(report.grandTotal, "report grandTotal"),
    };
    if (typeof report.asOf === "string") out.asOf = report.asOf;
    if (typeof report.from === "string") out.from = report.from;
    if (typeof report.to === "string") out.to = report.to;
    return Object.freeze(out);
}

// ---------------------------------------------------------------------------
// BalanceSheetReport (grouped, market-valued)
// ---------------------------------------------------------------------------

const BS_SECTION_KINDS: readonly BsSectionKind[] = ["assets", "liabilities", "equity"];
/** Shared by both statements — one resolver on the Rust side, one vocabulary here. */
const GROUP_SOURCES: readonly GroupSource[] = ["tag", "type", "commodity", "segment", "computed"];
const BS_VALUATIONS: readonly BsValuation[] = ["market", "cost", "none"];
const BS_TERMS: readonly BsTerm[] = ["current", "noncurrent"];

/** One balance sheet outline row, its figure decoded by `amount`. */
function decodeBsRow<R, A>(raw: RawBsRow<R> | undefined, context: string, amount: (figure: R | undefined) => A): BsRow<A> {
    if (raw === undefined || typeof raw.account !== "string") throw new ApiShapeError(`${context}: missing account`);
    return Object.freeze({...decodeOutlineFields(raw, context), account: raw.account, amount: amount(raw.amount)});
}

/**
 * A closed enum off the wire.
 *
 * THROWS on an unknown member rather than falling back, exactly like
 * `decodeChangeKind`/`decodeCadence`: `source` drives a badge and `kind` drives
 * which of the three boxes a section lands in, so an invented default would put
 * real balances under the wrong heading.
 */
function decodeEnum<T extends string>(allowed: readonly T[], raw: string | undefined, context: string): T {
    const found = allowed.find((member) => member === raw);
    if (found === undefined) throw new ApiShapeError(`${context}: expected one of ${allowed.join("/")}, got ${JSON.stringify(raw)}`);
    return found;
}

/** A REQUIRED boolean. Absent is a broken contract, not a `false` (DRY-3). */
function decodeBoolean(raw: boolean | undefined, context: string): boolean {
    if (typeof raw !== "boolean") throw new ApiShapeError(`${context}: expected a boolean, got ${JSON.stringify(raw)}`);
    return raw;
}

/**
 * A closed enum that may be NULL but may not be ABSENT.
 *
 * `null` is a real answer here — "this group is not classified as current or
 * non-current" — and the engine says it explicitly, which is why an absent key
 * throws instead of collapsing into it. The two are indistinguishable on screen
 * (both render a box with no bands), so a renamed Rust field would look exactly
 * like an untagged journal and nothing would ever report the loss.
 */
function decodeNullableEnum<T extends string>(allowed: readonly T[], raw: string | null | undefined, context: string): T | null {
    if (raw === null) return null;
    if (raw === undefined) throw new ApiShapeError(`${context}: expected one of ${allowed.join("/")} or null, got nothing`);
    return decodeEnum(allowed, raw, context);
}

/**
 * A STRING that may be NULL but may not be ABSENT — `decodeNullableEnum` with
 * the closed vocabulary swapped for free text.
 *
 * `base` on the two grouped statements is the caller: `Option<Commodity>` on
 * the Rust side with no `skip_serializing_if`, so the key is ALWAYS on the
 * wire and `null` is a real answer — "this journal has no base commodity" —
 * that the UI renders differently (there is no dominant figure to promote).
 * Collapsing an absent key into that answer would make a renamed Rust field
 * indistinguishable from an honest no-base journal under version skew, which
 * is exactly the silent loss `term`/`check`/`balanced` all throw on. (`optStr`
 * is the deliberate opposite half: it reads absence itself as the fact, for
 * keys serde is allowed to omit.)
 */
function decodeNullableStr(raw: string | null | undefined, context: string): string | null {
    if (raw === null) return null;
    if (raw === undefined) throw new ApiShapeError(`${context}: expected a string or null, got nothing`);
    if (typeof raw !== "string") throw new ApiShapeError(`${context}: expected a string or null, got ${JSON.stringify(raw)}`);
    return raw;
}

function decodeBsGroup(raw: RawBsGroup | undefined, context: string): BsGroup {
    // `rows` is demanded even though a computed group's is always `[]`: absent
    // and empty are different facts, and only one of them is safe to render as
    // "this group has no accounts" (DRY-3, the same reasoning as decodeMixed).
    if (raw === undefined || typeof raw.name !== "string" || !Array.isArray(raw.rows)) {
        throw new ApiShapeError(`${context}: missing name/rows`);
    }
    return Object.freeze({
        name: raw.name,
        source: decodeEnum(GROUP_SOURCES, raw.source, `${context} source`),
        term: decodeNullableEnum(BS_TERMS, raw.term, `${context} term`),
        rows: frozen(raw.rows.map((row, i) => decodeBsRow(row, `${context} row #${i}`, (figure) => decodeMixed(figure, `${context} row #${i} amount`)))),
        total: decodeMixed(raw.total, `${context} total`),
    });
}

/**
 * One current/non-current band. `heading` and `label` are required STRINGS off
 * the wire and are never reconstructed here — see `BsSubsection`: the term→prose
 * mapping living in both the view and the workbook builder is the duplication
 * this field exists to prevent.
 */
function decodeBsSubsection(raw: RawBsSubsection | undefined, context: string): BsSubsection {
    if (raw === undefined || typeof raw.heading !== "string" || typeof raw.label !== "string") {
        throw new ApiShapeError(`${context}: missing heading/label`);
    }
    return Object.freeze({
        term: decodeEnum(BS_TERMS, raw.term, `${context} term`),
        heading: raw.heading,
        label: raw.label,
        total: decodeMixed(raw.total, `${context} total`),
    });
}

function decodeBsSection(raw: RawBsSection | undefined, context: string): BsSection {
    // `subsections` is demanded even though it is `[]` on every untagged journal
    // and on every equity section, for the reason `rows` is demanded one
    // function up: an absent array would render as "this journal classifies
    // nothing", which is indistinguishable from the honest untagged case and is
    // therefore the one failure nothing downstream could ever notice.
    if (raw === undefined || typeof raw.title !== "string" || !Array.isArray(raw.groups) || !Array.isArray(raw.subsections)) {
        throw new ApiShapeError(`${context}: missing title/groups/subsections`);
    }
    return Object.freeze({
        kind: decodeEnum(BS_SECTION_KINDS, raw.kind, `${context} kind`),
        title: raw.title,
        groups: frozen(raw.groups.map((group, i) => decodeBsGroup(group, `${context} group #${i}`))),
        subsections: frozen(raw.subsections.map((subsection, i) => decodeBsSubsection(subsection, `${context} subsection #${i}`))),
        total: decodeMixed(raw.total, `${context} total`),
    });
}

/**
 * `GET /api/reports/balancesheet/grouped` → the three-box balance sheet.
 *
 * `base` is `Option<Commodity>` on the Rust side and arrives as `null` for a
 * journal with no base commodity — a fact the UI has to render differently
 * (there is no dominant figure to promote), so it is kept as null rather than
 * coerced to "". The KEY itself is always sent, so its absence throws — see
 * `decodeNullableStr`.
 *
 * `kind: "balanceSheet"` is added HERE and is not on the wire: this report and
 * `SectionedReport` both carry a `sections` array, and the page picks its
 * renderer and its export builder off that tag.
 */
export function decodeBalanceSheetReport(raw: unknown): BalanceSheetReport {
    const report = raw as RawBalanceSheetReport;
    if (typeof report !== "object" || report === null || typeof report.asOf !== "string" || !Array.isArray(report.sections)) {
        throw new ApiShapeError("balance sheet: expected asOf and a sections array");
    }
    const out: BalanceSheetReport = {
        kind: "balanceSheet",
        asOf: report.asOf as ISODate,
        base: decodeNullableStr(report.base, "balance sheet base"),
        value: decodeEnum(BS_VALUATIONS, report.value, "balance sheet value"),
        sections: frozen(report.sections.map((section, i) => decodeBsSection(section, `balance sheet section #${i}`))),
        netWorth: decodeMixed(report.netWorth, "balance sheet netWorth"),
        // `{}` is the balanced case and IS sent; absent is a broken contract.
        // Defaulting it to empty would turn "the engine stopped answering the
        // integrity question" into "the journal balances", which is the one
        // wrong answer this field must never give.
        check: decodeMixed(report.check, "balance sheet check"),
        // Likewise required, and for the same reason: the engine derives it from
        // the precisions the journal writes, so it is not something the client
        // can reconstruct. Defaulting a missing one to `true` would silently
        // suppress a real imbalance.
        balanced: decodeBoolean(report.balanced, "balance sheet balanced"),
    };
    // Omitted (`skip_serializing_if = "Option::is_none"`) when nothing is unpriced.
    if (report.meta !== undefined && report.meta !== null) {
        out.meta = decodeReportMeta(report.meta, "balance sheet meta");
    }
    const commodities = decodeReportCommodities(report.commodities, "balance sheet commodities");
    if (commodities !== undefined) out.commodities = commodities;
    return Object.freeze(out);
}

// ---------------------------------------------------------------------------
// BalanceSheetColumns (the multi-column balance sheet)
// ---------------------------------------------------------------------------

/**
 * One figure per column, EXACTLY `columns` of them. A short array would shift
 * every figure after the gap one column left, under the wrong date, which is
 * the silent misreading this check exists to refuse.
 */
function decodeColumnFigures(raw: RawMixed[] | undefined, context: string, columns: number): MixedAmount[] {
    if (!Array.isArray(raw) || raw.length !== columns) throw new ApiShapeError(`${context}: expected ${columns} column figures`);
    return frozen(raw.map((value, i) => decodeMixed(value, `${context}[${i}]`)));
}

function decodeBsColumnRow(raw: RawBsRow<RawMixed[]> | undefined, context: string, columns: number): BsColumnRow {
    return decodeBsRow(raw, context, (figures) => decodeColumnFigures(figures, `${context} amount`, columns));
}

function decodeBsColumnGroup(raw: RawBsColumnGroup | undefined, context: string, columns: number): BsColumnGroup {
    // `rows` demanded even when empty, for `decodeBsGroup`'s reason.
    if (raw === undefined || typeof raw.name !== "string" || !Array.isArray(raw.rows)) throw new ApiShapeError(`${context}: missing name/rows`);
    return Object.freeze({
        name: raw.name,
        source: decodeEnum(GROUP_SOURCES, raw.source, `${context} source`),
        term: decodeNullableEnum(BS_TERMS, raw.term, `${context} term`),
        rows: frozen(raw.rows.map((row, i) => decodeBsColumnRow(row, `${context} row #${i}`, columns))),
        total: decodeColumnFigures(raw.total, `${context} total`, columns),
    });
}

function decodeBsColumnSubsection(raw: RawBsColumnSubsection | undefined, context: string, columns: number): BsColumnSubsection {
    if (raw === undefined || typeof raw.heading !== "string" || typeof raw.label !== "string") throw new ApiShapeError(`${context}: missing heading/label`);
    return Object.freeze({
        term: decodeEnum(BS_TERMS, raw.term, `${context} term`),
        heading: raw.heading,
        label: raw.label,
        total: decodeColumnFigures(raw.total, `${context} total`, columns),
    });
}

function decodeBsColumnSection(raw: RawBsColumnSection | undefined, context: string, columns: number): BsColumnSection {
    // `subsections` demanded for `decodeBsSection`'s reason.
    if (raw === undefined || typeof raw.title !== "string" || !Array.isArray(raw.groups) || !Array.isArray(raw.subsections)) {
        throw new ApiShapeError(`${context}: missing title/groups/subsections`);
    }
    return Object.freeze({
        kind: decodeEnum(BS_SECTION_KINDS, raw.kind, `${context} kind`),
        title: raw.title,
        groups: frozen(raw.groups.map((group, i) => decodeBsColumnGroup(group, `${context} group #${i}`, columns))),
        subsections: frozen(raw.subsections.map((band, i) => decodeBsColumnSubsection(band, `${context} subsection #${i}`, columns))),
        total: decodeColumnFigures(raw.total, `${context} total`, columns),
    });
}

/**
 * The multi-column balance sheet (`WireBalanceSheetColumns`).
 *
 * `columns` is read FIRST and is the length every figure array is held to, the
 * way `decodeAmounts` holds interval `values` to the bucket count.
 * `kind: "balanceSheetColumns"` is added here, never on the wire.
 */
export function decodeBalanceSheetColumns(raw: unknown): BalanceSheetColumns {
    const report = raw as RawBalanceSheetColumns;
    if (typeof report !== "object" || report === null || !Array.isArray(report.sections) || !Array.isArray(report.balanced)) {
        throw new ApiShapeError("balance sheet columns: expected sections and balanced arrays");
    }
    const columns = decodeIsBuckets(report.columns, "balance sheet columns") ?? [];
    const n = columns.length;
    if (report.balanced.length !== n || report.balanced.some((verdict) => typeof verdict !== "boolean")) {
        throw new ApiShapeError(`balance sheet columns balanced: expected ${n} verdicts`);
    }
    const out: BalanceSheetColumns = {
        kind: "balanceSheetColumns",
        columns,
        base: decodeNullableStr(report.base, "balance sheet columns base"),
        value: decodeEnum(BS_VALUATIONS, report.value, "balance sheet columns value"),
        sections: frozen(report.sections.map((section, i) => decodeBsColumnSection(section, `balance sheet columns section #${i}`, n))),
        netWorth: decodeColumnFigures(report.netWorth, "balance sheet columns netWorth", n),
        // Required for `decodeBalanceSheetReport`'s reason: absent is a broken
        // contract, never "it balances".
        check: decodeColumnFigures(report.check, "balance sheet columns check", n),
        balanced: frozen([...report.balanced]),
    };
    if (report.meta !== undefined && report.meta !== null) out.meta = decodeReportMeta(report.meta, "balance sheet columns meta");
    const commodities = decodeReportCommodities(report.commodities, "balance sheet columns commodities");
    if (commodities !== undefined) out.commodities = commodities;
    return Object.freeze(out);
}

// ---------------------------------------------------------------------------
// IncomeStatementReport (grouped, adaptive GAAP)
// ---------------------------------------------------------------------------

const IS_SECTION_KINDS: readonly IsSectionKind[] = ["revenue", "cogs", "opex", "depreciation", "interest", "tax", "other"];
const IS_SUBTOTAL_KINDS: readonly IsSubtotalKind[] = ["grossProfit", "ebitda", "operatingIncome", "pretaxIncome"];

/** `maxDepth`: required, a non-negative integer — the P&L's Depth slider is sized by it. */
function decodeIsMaxDepth(raw: number | undefined): number {
    if (typeof raw !== "number" || !Number.isInteger(raw) || raw < 0) throw new ApiShapeError("income statement maxDepth: expected a non-negative integer");
    return raw;
}

/**
 * Which figures every `Amounts` in an income statement must carry, read once
 * off the report's two switches: `prior` (a window → every figure has a prior)
 * and `buckets` (columns → every figure has exactly that many `values`).
 */
interface AmountsMode {
    comparing: boolean;
    /** The bucket count in interval mode, or null in Total mode. */
    columns: number | null;
    /** The Budget column is on (`netIncomeBudget` sent): every figure's `budget` key must be too. */
    budgeted: boolean;
}

/**
 * A Budget-column figure, checked against the report's mode the
 * way `prior` is: with the column on the key MUST be present (`null` = no goal
 * here); without it, it must be absent, since there would be no column.
 */
function decodeBudget(raw: RawMixed | null | undefined, context: string, mode: AmountsMode): MixedAmount | null {
    if (!mode.budgeted) {
        if (raw !== undefined) throw new ApiShapeError(`${context}: sent a budget figure on a report with no Budget column`);
        return null;
    }
    if (raw === undefined) throw new ApiShapeError(`${context}: missing (expected a figure or null)`);
    return raw === null ? null : decodeMixed(raw, context);
}

/** A section's footnote list: required with the Budget column, absent without. */
function decodeBudgetUnplaced(raw: RawIsSection["budgetUnplaced"], context: string, mode: AmountsMode): UnplacedBudget[] {
    if (!mode.budgeted) {
        if (raw !== undefined) throw new ApiShapeError(`${context}: sent on a report with no Budget column`);
        return frozen([]);
    }
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return frozen(
        raw.map((goal, i) => Object.freeze({account: str(goal?.account, `${context} #${i} account`), label: str(goal?.label, `${context} #${i} label`)}))
    );
}

/**
 * `{current, prior?, values?}`, checked against the REPORT's mode.
 *
 * That cross-check is the whole point of taking `comparing` as an argument.
 * `prior` is an optional key, and an optional key is exactly where a renamed
 * Rust field disappears without trace: the column would simply stop rendering,
 * which reads as "this report has no comparison" rather than as a bug. So:
 *
 *   - comparing (`report.prior` is a window) → `prior` MUST decode. Absent throws.
 *   - not comparing → `prior` must be absent. `null` is tolerated as absent,
 *     because that is what serde emits for an `Option` without
 *     `skip_serializing_if` and it means the identical thing; an actual amount
 *     throws, since there would be no window to label the column with.
 *
 * `values` is the same discipline for interval mode: with `buckets` on the
 * report it MUST be an array of exactly that many figures (a short one would
 * silently shift every column after the gap); without, it must be absent.
 *
 * `current` is unconditionally required via `decodeMixed`, so a missing figure
 * can never become `$0.00` (DRY-3).
 */
function decodeAmounts(raw: RawAmounts | undefined, context: string, mode: AmountsMode): Amounts {
    if (raw === undefined || raw === null || typeof raw !== "object") {
        throw new ApiShapeError(`${context}: missing amounts (expected {current, prior?, values?})`);
    }
    const out: Amounts = {current: decodeMixed(raw.current, `${context} current`)};
    if (mode.comparing) {
        out.prior = decodeMixed(raw.prior ?? undefined, `${context} prior`);
    } else if (raw.prior !== undefined && raw.prior !== null) {
        throw new ApiShapeError(`${context} prior: sent a prior figure on a report with no prior period`);
    }
    if (mode.columns !== null) {
        if (!Array.isArray(raw.values) || raw.values.length !== mode.columns) {
            throw new ApiShapeError(`${context} values: expected ${mode.columns} bucket figures`);
        }
        out.values = frozen(raw.values.map((value, i) => decodeMixed(value, `${context} values[${i}]`)));
    } else if (raw.values !== undefined && raw.values !== null) {
        throw new ApiShapeError(`${context} values: sent bucket figures on a report with no buckets`);
    }
    return Object.freeze(out);
}

function decodeIsRow(raw: RawIsRow | undefined, context: string, mode: AmountsMode): IsRow {
    if (raw === undefined || typeof raw.account !== "string" || typeof raw.depth !== "number") {
        throw new ApiShapeError(`${context}: missing account/depth`);
    }
    return Object.freeze({
        ...decodeOutlineFields(raw, context),
        account: raw.account,
        depth: raw.depth,
        amounts: decodeAmounts(raw.amounts, `${context} amounts`, mode),
        budget: decodeBudget(raw.budget, `${context} budget`, mode),
    });
}

function decodeIsGroup(raw: RawIsGroup | undefined, context: string, mode: AmountsMode): IsGroup {
    // `rows` demanded even when empty, for the reason `decodeBsGroup` gives:
    // absent and empty are different facts and only one is safe to render.
    if (raw === undefined || typeof raw.name !== "string" || !Array.isArray(raw.rows)) {
        throw new ApiShapeError(`${context}: missing name/rows`);
    }
    return Object.freeze({
        name: raw.name,
        source: decodeEnum(GROUP_SOURCES, raw.source, `${context} source`),
        rows: frozen(raw.rows.map((row, i) => decodeIsRow(row, `${context} row #${i}`, mode))),
        total: decodeAmounts(raw.total, `${context} total`, mode),
        budget: decodeBudget(raw.budget, `${context} budget`, mode),
    });
}

function decodeIsSubtotal(raw: RawIsSubtotal | undefined, context: string, mode: AmountsMode): IsSubtotal {
    if (raw === undefined || typeof raw.label !== "string") throw new ApiShapeError(`${context}: missing label`);
    return Object.freeze({
        kind: decodeEnum(IS_SUBTOTAL_KINDS, raw.kind, `${context} kind`),
        label: raw.label,
        total: decodeAmounts(raw.total, `${context} total`, mode),
        budget: decodeBudget(raw.budget, `${context} budget`, mode),
    });
}

function decodeIsSection(raw: RawIsSection | undefined, context: string, mode: AmountsMode): IsSection {
    // `trailing` is required for the same reason `rows` is: "this box has no
    // ladder line under it" is a real answer the engine computes from its
    // guards, and it must not be reachable by the field going missing.
    if (raw === undefined || typeof raw.title !== "string" || !Array.isArray(raw.groups) || !Array.isArray(raw.trailing)) {
        throw new ApiShapeError(`${context}: missing title/groups/trailing`);
    }
    return Object.freeze({
        kind: decodeEnum(IS_SECTION_KINDS, raw.kind, `${context} kind`),
        title: raw.title,
        groups: frozen(raw.groups.map((group, i) => decodeIsGroup(group, `${context} group #${i}`, mode))),
        total: decodeAmounts(raw.total, `${context} total`, mode),
        trailing: frozen(raw.trailing.map((subtotal, i) => decodeIsSubtotal(subtotal, `${context} subtotal #${i}`, mode))),
        budget: decodeBudget(raw.budget, `${context} budget`, mode),
        budgetUnplaced: decodeBudgetUnplaced(raw.budgetUnplaced, `${context} budgetUnplaced`, mode),
    });
}

/** `{from, to}` — the window the prior figures cover. Both dates required. */
function decodeDateRange(raw: RawDateRange, context: string): DateRange {
    if (typeof raw.from !== "string" || typeof raw.to !== "string") {
        throw new ApiShapeError(`${context}: expected {from, to} ISO dates`);
    }
    return Object.freeze({from: raw.from as ISODate, to: raw.to as ISODate});
}

/**
 * Interval mode's columns: absent or null in Total mode, otherwise a NON-empty
 * array of `{key, from, to}`. Empty is refused rather than read as Total mode,
 * because the engine omits the key for that — an empty array is a different
 * fact it never sends.
 */
function decodeIsBuckets(raw: RawIsBucket[] | null | undefined, context: string): IsBucket[] | null {
    if (raw === undefined || raw === null) return null;
    if (!Array.isArray(raw) || raw.length === 0) throw new ApiShapeError(`${context}: expected a non-empty bucket array`);
    return frozen(
        raw.map((bucket, i) => {
            if (typeof bucket?.key !== "string") throw new ApiShapeError(`${context} #${i}: missing key`);
            return Object.freeze({key: bucket.key, label: str(bucket.label, `${context} #${i} label`), ...decodeDateRange(bucket, `${context} #${i}`)});
        })
    );
}

/**
 * `GET /api/reports/incomestatement/grouped` → the grouped income statement.
 *
 * `kind: "incomeStatement"` is added HERE and is not on the wire. Three report
 * types now carry a `sections` array, so this tag is what lets the page pick a
 * renderer and a workbook builder at all (FE-1).
 *
 * `prior` does double duty: it is the window the comparison column covers AND
 * the switch that says every `Amounts` in the tree must carry one. Reading it
 * first, and passing it down, is what turns an optional key into a checked one
 * — see `decodeAmounts`. `buckets` is the second switch, for interval mode, and
 * is checked the same way; the two never appear together.
 */
export function decodeIncomeStatementReport(raw: unknown): IncomeStatementReport {
    const report = raw as RawIncomeStatementReport;
    if (typeof report !== "object" || report === null || typeof report.from !== "string" || typeof report.to !== "string" || !Array.isArray(report.sections)) {
        throw new ApiShapeError("income statement: expected from, to and a sections array");
    }
    // Null for `compare=none` and interval mode; a window for `compare=previous`.
    // ABSENT throws: the engine always writes this key (it is the switch), so a
    // missing one is a renamed field, not a report that does not compare.
    if (report.prior === undefined) throw new ApiShapeError("income statement prior: expected a window or null, got nothing");
    const prior = report.prior === null ? null : decodeDateRange(report.prior, "income statement prior");
    const buckets = decodeIsBuckets(report.buckets, "income statement buckets");
    if (prior !== null && buckets !== null) {
        throw new ApiShapeError("income statement: an interval statement cannot also carry a prior window");
    }
    // The third switch: `netIncomeBudget` is present (a figure or null) exactly
    // when the Budget column was asked for.
    const mode: AmountsMode = {comparing: prior !== null, columns: buckets?.length ?? null, budgeted: report.netIncomeBudget !== undefined};
    const out: IncomeStatementReport = {
        kind: "incomeStatement",
        from: report.from as ISODate,
        to: report.to as ISODate,
        prior,
        buckets,
        // Null is the no-base answer; absent throws (see `decodeNullableStr`).
        base: decodeNullableStr(report.base, "income statement base"),
        value: decodeEnum(BS_VALUATIONS, report.value, "income statement value"),
        sections: frozen(report.sections.map((section, i) => decodeIsSection(section, `income statement section #${i}`, mode))),
        netIncome: decodeAmounts(report.netIncome, "income statement netIncome", mode),
        budgeted: mode.budgeted,
        netIncomeBudget: decodeBudget(report.netIncomeBudget, "income statement netIncomeBudget", mode),
        // Required, not defaulted: it decides whether `opex` reads "Expenses" or
        // "Operating expenses", so a missing one would silently relabel a box.
        multiStep: decodeBoolean(report.multiStep, "income statement multiStep"),
        maxDepth: decodeIsMaxDepth(report.maxDepth),
    };
    // Omitted (`skip_serializing_if = "Option::is_none"`) when nothing is unpriced.
    if (report.meta !== undefined && report.meta !== null) {
        out.meta = decodeReportMeta(report.meta, "income statement meta");
    }
    const commodities = decodeReportCommodities(report.commodities, "income statement commodities");
    if (commodities !== undefined) out.commodities = commodities;
    return Object.freeze(out);
}

// ---------------------------------------------------------------------------
// Statement of cash flows
// ---------------------------------------------------------------------------

interface RawCfColumns {
    values?: RawMixed[];
    total?: RawMixed;
}

/** Outline fields on a statement row. */
interface RawOutlineFields {
    kind?: string;
    label?: string;
    level?: number;
}

interface RawCfLine {
    name?: string;
    source?: string;
    label?: string;
    account?: string | null;
    total?: RawCfColumns;
    rows?: (RawOutlineFields & {account?: string; amounts?: RawCfColumns})[];
}

interface RawCfSection {
    kind?: string;
    title?: string;
    lines?: RawCfLine[];
    total?: RawCfColumns;
}

interface RawCfCashLine {
    name?: string;
    source?: string;
    label?: string;
    account?: string | null;
    beginning?: RawCfColumns;
    ending?: RawCfColumns;
    rows?: (RawOutlineFields & {account?: string; beginning?: RawCfColumns; ending?: RawCfColumns})[];
}

interface RawCashFlowStatement {
    from?: string;
    to?: string;
    buckets?: RawIsBucket[] | null;
    netIncome?: RawCfColumns;
    sections?: RawCfSection[];
    exchange?: RawCfColumns;
    fromStarting?: RawCfColumns;
    fromRest?: RawCfColumns;
    netChange?: RawCfColumns;
    cash?: RawCfCashLine[];
    beginningCash?: RawCfColumns;
    endingCash?: RawCfColumns;
    reconciles?: boolean;
    maxDepth?: number;
    base?: string | null;
    meta?: RawReportMeta | null;
    commodities?: RawReportCommodities | null;
}

// Outline fields, shared by the P&L, Cash Flow and Balance Sheet rows.
const OUTLINE_KINDS: readonly OutlineKind[] = ["heading", "account", "other", "total"];

/** `{kind, label, level}` of an outline row, every one demanded. */
function decodeOutlineFields(raw: RawOutlineFields, context: string): OutlineFields {
    const level = num(raw.level, `${context} level`);
    if (!Number.isInteger(level) || level < 0) throw new ApiShapeError(`${context} level: expected a whole number ≥ 0`);
    return {kind: decodeEnum(OUTLINE_KINDS, raw.kind, `${context} kind`), label: str(raw.label, `${context} label`), level};
}

const CF_SECTION_KINDS: readonly CfSectionKind[] = ["operating", "investing", "financing"];
const CF_LINE_SOURCES: readonly CfLine["source"][] = ["group", "account"];

/** One figure per column (exactly `columns` of them) and the Total. */
function decodeCfColumns(raw: RawCfColumns | undefined, context: string, columns: number): CfColumns {
    if (raw === undefined || raw === null || !Array.isArray(raw.values)) throw new ApiShapeError(`${context}: expected {values, total}`);
    if (raw.values.length !== columns) throw new ApiShapeError(`${context}: ${raw.values.length} values for ${columns} columns`);
    return Object.freeze({
        values: frozen(raw.values.map((value, i) => decodeMixed(value, `${context} values[${i}]`))),
        total: decodeMixed(raw.total, `${context} total`),
    });
}

function decodeCfArray<T>(raw: T[] | undefined, context: string): T[] {
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return raw;
}

/**
 * `GET /api/reports/cashflow` → the statement of cash flows.
 *
 * `kind: "cashFlow"` is added HERE, as for the other statements, so the page
 * can pick a renderer and a workbook builder (FE-1). Every figure must carry
 * exactly one value per bucket, which is checked rather than trusted: a short
 * array would shift every later column under the wrong heading.
 */
export function decodeCashFlowStatement(raw: unknown): CashFlowStatement {
    const report = raw as RawCashFlowStatement;
    if (typeof report !== "object" || report === null || typeof report.from !== "string" || typeof report.to !== "string") {
        throw new ApiShapeError("cash flow: expected from and to");
    }
    const buckets = decodeIsBuckets(report.buckets, "cash flow buckets");
    if (buckets === null) throw new ApiShapeError("cash flow buckets: expected at least one column");
    const n = buckets.length;
    const columns = (value: RawCfColumns | undefined, context: string) => decodeCfColumns(value, context, n);
    return Object.freeze({
        kind: "cashFlow",
        from: report.from as ISODate,
        to: report.to as ISODate,
        buckets,
        netIncome: columns(report.netIncome, "cash flow netIncome"),
        sections: frozen(
            decodeCfArray(report.sections, "cash flow sections").map((section, i): CfSection => {
                const at = `cash flow section #${i}`;
                return Object.freeze({
                    kind: decodeEnum(CF_SECTION_KINDS, section.kind, `${at} kind`),
                    title: str(section.title, `${at} title`),
                    lines: frozen(
                        decodeCfArray(section.lines, `${at} lines`).map((line, j): CfLine =>
                            Object.freeze({
                                name: str(line.name, `${at} line #${j} name`),
                                source: decodeEnum(CF_LINE_SOURCES, line.source, `${at} line #${j} source`),
                                label: str(line.label, `${at} line #${j} label`),
                                account: decodeNullableStr(line.account, `${at} line #${j} account`),
                                total: columns(line.total, `${at} line #${j} total`),
                                rows: frozen(
                                    decodeCfArray(line.rows, `${at} line #${j} rows`).map((row, k) =>
                                        Object.freeze({
                                            ...decodeOutlineFields(row, `${at} line #${j} row #${k}`),
                                            account: str(row.account, `${at} line #${j} row #${k} account`),
                                            amounts: columns(row.amounts, `${at} line #${j} row #${k} amounts`),
                                        })
                                    )
                                ),
                            })
                        )
                    ),
                    total: columns(section.total, `${at} total`),
                });
            })
        ),
        exchange: columns(report.exchange, "cash flow exchange"),
        // Absent without a filter.
        ...(report.fromStarting === undefined ? {} : {fromStarting: columns(report.fromStarting, "cash flow fromStarting")}),
        ...(report.fromRest === undefined ? {} : {fromRest: columns(report.fromRest, "cash flow fromRest")}),
        netChange: columns(report.netChange, "cash flow netChange"),
        cash: frozen(
            decodeCfArray(report.cash, "cash flow cash").map((line, i): CfCashLine => {
                const at = `cash flow cash line #${i}`;
                return Object.freeze({
                    name: str(line.name, `${at} name`),
                    source: decodeEnum(CF_LINE_SOURCES, line.source, `${at} source`),
                    label: str(line.label, `${at} label`),
                    account: decodeNullableStr(line.account, `${at} account`),
                    beginning: columns(line.beginning, `${at} beginning`),
                    ending: columns(line.ending, `${at} ending`),
                    rows: frozen(
                        decodeCfArray(line.rows, `${at} rows`).map((row, k) =>
                            Object.freeze({
                                ...decodeOutlineFields(row, `${at} row #${k}`),
                                account: str(row.account, `${at} row #${k} account`),
                                beginning: columns(row.beginning, `${at} row #${k} beginning`),
                                ending: columns(row.ending, `${at} row #${k} ending`),
                            })
                        )
                    ),
                });
            })
        ),
        beginningCash: columns(report.beginningCash, "cash flow beginningCash"),
        endingCash: columns(report.endingCash, "cash flow endingCash"),
        reconciles: decodeBoolean(report.reconciles, "cash flow reconciles"),
        maxDepth: num(report.maxDepth, "cash flow maxDepth"),
        // Reports only; a projection's statement sends none of the three.
        ...(report.base === undefined ? {} : {base: decodeNullableStr(report.base, "cash flow base")}),
        ...(report.meta === undefined || report.meta === null ? {} : {meta: decodeReportMeta(report.meta, "cash flow meta")}),
        ...withCommodities(decodeReportCommodities(report.commodities, "cash flow commodities")),
    });
}

// ---------------------------------------------------------------------------
// FlowReport (the income statement's two Sankey diagrams)
// ---------------------------------------------------------------------------

const FLOW_SIDES: readonly FlowSide[] = ["source", "target"];

function decodeFlowNode(raw: RawFlowNode | undefined, context: string): FlowNode {
    if (raw === undefined || typeof raw.key !== "string" || typeof raw.label !== "string") {
        throw new ApiShapeError(`${context}: missing key/label`);
    }
    return Object.freeze({
        key: raw.key,
        label: raw.label,
        // Which column the node lands in. An invented default would put a
        // revenue line where the accounts it fed belong.
        side: decodeEnum(FLOW_SIDES, raw.side, `${context} side`),
        // Null is the real answer for a statement line; absent throws, because
        // that reading decides whether the node takes a palette colour at all.
        account: decodeNullableStr(raw.account, `${context} account`),
        total: decodeDec(raw.total, `${context} total`),
    });
}

function decodeFlowLink(raw: RawFlowLink | undefined, context: string): FlowLink {
    if (raw === undefined || typeof raw.source !== "string" || typeof raw.target !== "string") {
        throw new ApiShapeError(`${context}: missing source/target`);
    }
    return Object.freeze({source: raw.source, target: raw.target, value: decodeDec(raw.value, `${context} value`)});
}

/**
 * One diagram. `nodes` and `links` are demanded even when empty, for the reason
 * `decodeBsGroup` gives: a journal with no priced side really does send `[]`,
 * and that is a different fact from a key this decoder could not find.
 *
 * `total` and `sectionTotal` are separate required figures rather than one with
 * the other inferred: the panel prints "Showing X of Y" when they differ, and a
 * client that had to read agreement out of an absent key could not tell that
 * from a renamed one.
 */
function decodeFlowGraph(raw: RawFlowGraph | undefined, context: string): FlowGraph {
    if (raw === undefined || raw === null || !Array.isArray(raw.nodes) || !Array.isArray(raw.links)) {
        throw new ApiShapeError(`${context}: missing nodes/links`);
    }
    return Object.freeze({
        nodes: frozen(raw.nodes.map((node, i) => decodeFlowNode(node, `${context} node #${i}`))),
        links: frozen(raw.links.map((link, i) => decodeFlowLink(link, `${context} link #${i}`))),
        total: decodeDec(raw.total, `${context} total`),
        sectionTotal: decodeDec(raw.sectionTotal, `${context} sectionTotal`),
    });
}

/**
 * `GET /api/reports/incomestatement/flows` → the two money-flow graphs.
 *
 * No `kind` tag, unlike the three `sections`-carrying reports: this one has its
 * own store and never joins the `AnyReport` union, so nothing has to tell it
 * apart from anything.
 */
export function decodeFlowReport(raw: unknown): FlowReport {
    const report = raw as RawFlowReport;
    if (typeof report !== "object" || report === null || typeof report.from !== "string" || typeof report.to !== "string") {
        throw new ApiShapeError("flow report: expected from and to");
    }
    const out: FlowReport = {
        from: report.from as ISODate,
        to: report.to as ISODate,
        // Null is the no-base answer, and it is the one that makes both graphs
        // empty; absent throws (see `decodeNullableStr`).
        base: decodeNullableStr(report.base, "flow report base"),
        inflows: decodeFlowGraph(report.inflows, "flow report inflows"),
        outflows: decodeFlowGraph(report.outflows, "flow report outflows"),
    };
    if (report.meta !== undefined && report.meta !== null) {
        out.meta = decodeReportMeta(report.meta, "flow report meta");
    }
    const commodities = decodeReportCommodities(report.commodities, "flow report commodities");
    if (commodities !== undefined) out.commodities = commodities;
    // Absent reads as none: an engine from before the key drew a valued
    // report, whose left-out commodities are `meta.unpriced`.
    if (report.notDrawn !== undefined) {
        if (!Array.isArray(report.notDrawn)) throw new ApiShapeError("flow report notDrawn: expected an array");
        const notDrawn = decodeStrings(report.notDrawn, "flow report notDrawn");
        if (notDrawn.length > 0) out.notDrawn = frozen(notDrawn);
    }
    return Object.freeze(out);
}

// ---------------------------------------------------------------------------
// PeriodReport (cash flow / net worth)
// ---------------------------------------------------------------------------

const PERIOD_ROW_KINDS: readonly PeriodRowKind[] = ["asset", "liability", "mixed"];

function decodePeriodRow(raw: RawPeriodRow | undefined, context: string, totalled: boolean): PeriodRow {
    if (raw === undefined || typeof raw.account !== "string" || typeof raw.depth !== "number" || !Array.isArray(raw.values)) {
        throw new ApiShapeError(`${context}: missing account/depth/values`);
    }
    const row: PeriodRow = {
        account: raw.account,
        depth: raw.depth,
        values: frozen(raw.values.map((value, i) => decodeMixed(value, `${context} values[${i}]`))),
    };
    // Absent on every period report but net worth. Present, it must be one of
    // the three sides: a side the chart does not know would be stacked on
    // neither, and that is a wire change to fail loudly on, not to guess at.
    if (raw.kind !== undefined) {
        row.kind = decodeEnum(PERIOD_ROW_KINDS, str(raw.kind, `${context} kind`), `${context} kind`);
    }
    // Cash flow's Total column: required on every row when the report carries a
    // grand total, refused on every row when it does not — a row missing its
    // total would otherwise print a blank cell that reads as "no change".
    if (totalled) {
        row.total = decodeMixed(raw.total ?? undefined, `${context} total`);
    } else if (raw.total !== undefined && raw.total !== null) {
        throw new ApiShapeError(`${context} total: sent a row total on a report with no grand total`);
    }
    return Object.freeze(row);
}

/**
 * A period report's `periods`: one `{key, label, start, end}` per bucket. REQUIRED
 * and length-checked — a header row with a missing label is the kind of quiet
 * gap DRY-3 exists to catch.
 */
function decodePeriods(raw: unknown, count: number, context: string): PeriodInfo[] {
    if (!Array.isArray(raw) || raw.length !== count) throw new ApiShapeError(`${context}: expected one entry per bucket`);
    return frozen(
        raw.map((entry: unknown, i) => {
            const p = (entry ?? {}) as {key?: unknown; label?: unknown; start?: unknown; end?: unknown};
            const where = `${context}[${i}]`;
            return Object.freeze({
                key: str(p.key, `${where} key`),
                label: str(p.label, `${where} label`),
                start: str(p.start, `${where} start`),
                end: str(p.end, `${where} end`),
            });
        })
    );
}

export function decodePeriodReport(raw: unknown): PeriodReport {
    const report = raw as RawPeriodReport;
    if (typeof report !== "object" || report === null || !Array.isArray(report.buckets) || !Array.isArray(report.rows) || !Array.isArray(report.totals)) {
        throw new ApiShapeError("period report: expected buckets/rows/totals arrays");
    }
    // `grandTotal` is the switch for the Total column, exactly as `prior` is on
    // the income statement: read first, then required of every row.
    const totalled = report.grandTotal !== undefined && report.grandTotal !== null;
    const out: PeriodReport = {
        buckets: frozen(decodeStrings(report.buckets, "report buckets")),
        periods: decodePeriods(report.periods, report.buckets.length, "report periods"),
        rows: frozen(report.rows.map((row, i) => decodePeriodRow(row, `period row #${i}`, totalled))),
        totals: frozen(report.totals.map((total, i) => decodeMixed(total, `report totals[${i}]`))),
    };
    if (totalled) out.grandTotal = decodeMixed(report.grandTotal ?? undefined, "report grandTotal");
    if (report.meta !== undefined && report.meta !== null) {
        out.meta = decodeReportMeta(report.meta, "report meta");
    }
    const commodities = decodeReportCommodities(report.commodities, "report commodities");
    if (commodities !== undefined) out.commodities = commodities;
    return Object.freeze(out);
}

// ---------------------------------------------------------------------------
// AccountReport (Reports › Accounts and the Projections Accounts tab)
// ---------------------------------------------------------------------------

interface RawAccountReport {
    buckets?: unknown;
    periods?: unknown;
    sections?: unknown;
    commodities?: RawReportCommodities | null;
    meta?: RawReportMeta;
}

interface RawAccountSection {
    section?: unknown;
    reading?: unknown;
    rows?: unknown;
    totals?: unknown;
    summary?: unknown;
}

interface RawAccountRow {
    account?: unknown;
    depth?: unknown;
    values?: unknown;
    summary?: unknown;
}

/** Every per-period array must hold one figure per bucket — a short one would shift every column after it. */
function decodeColumns(raw: unknown, width: number, context: string): MixedAmount[] {
    if (!Array.isArray(raw) || raw.length !== width) throw new ApiShapeError(`${context}: expected ${width} figures`);
    return frozen(raw.map((value, i) => decodeMixed(value as RawMixed, `${context}[${i}]`)));
}

/** `{commodities}` when there is a block, `{}` when not: an optional key spread into a frozen literal. */
function withCommodities(commodities: ReportCommodities | undefined): {commodities?: ReportCommodities} {
    return commodities === undefined ? {} : {commodities};
}

export function decodeAccountReport(raw: unknown): AccountReport {
    const report = raw as RawAccountReport;
    if (typeof report !== "object" || report === null || !Array.isArray(report.buckets) || !Array.isArray(report.sections)) {
        throw new ApiShapeError("account report: expected buckets and sections arrays");
    }
    const width = report.buckets.length;
    return Object.freeze({
        kind: "accounts" as const,
        buckets: frozen(decodeStrings(report.buckets, "account report buckets")),
        periods: decodePeriods(report.periods as RawPeriodReport["periods"], width, "account report periods"),
        sections: frozen(
            (report.sections as RawAccountSection[]).map((section, s) => {
                const at = `account report section #${s}`;
                if (typeof section !== "object" || section === null || !Array.isArray(section.rows)) throw new ApiShapeError(`${at}: expected rows`);
                const kind = str(section.section, `${at} section`);
                if (!(ACCOUNT_SECTION_KINDS as readonly string[]).includes(kind)) throw new ApiShapeError(`${at}: unknown section ${kind}`);
                const reading = str(section.reading, `${at} reading`);
                if (!(ACCOUNT_READINGS as readonly string[]).includes(reading)) throw new ApiShapeError(`${at}: unknown reading ${reading}`);
                return Object.freeze({
                    section: kind as AccountSectionKind,
                    reading: reading as AccountReading,
                    rows: frozen(
                        (section.rows as RawAccountRow[]).map((row, r) => {
                            const where = `${at} row #${r}`;
                            if (typeof row !== "object" || row === null) throw new ApiShapeError(`${where}: expected an object`);
                            return Object.freeze({
                                account: str(row.account, `${where} account`),
                                depth: decodeCount(row.depth as number, `${where} depth`),
                                values: decodeColumns(row.values, width, `${where} values`),
                                summary: decodeMixed(row.summary as RawMixed, `${where} summary`),
                            });
                        })
                    ),
                    totals: decodeColumns(section.totals, width, `${at} totals`),
                    summary: decodeMixed(section.summary as RawMixed, `${at} summary`),
                });
            })
        ),
        // Absent on Projections' report, which lists no commodities.
        ...withCommodities(decodeReportCommodities(report.commodities, "account report commodities")),
        ...(report.meta === undefined ? {} : {meta: decodeReportMeta(report.meta, "account report meta")}),
    });
}

// ---------------------------------------------------------------------------
// BudgetReport (actuals vs. periodic-rule goals)
// ---------------------------------------------------------------------------

function decodeBudgetCell(raw: RawBudgetCell | undefined, context: string): BudgetCell {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing cell`);
    return Object.freeze({
        actual: decodeMixed(raw.actual, `${context} actual`),
        // null (no goal) stays null; an object (incl. {} = budgeted-but-zero) decodes to a Map.
        goal: decodeOptMixed(raw.goal, `${context} goal`),
    });
}

function decodeBudgetRow(raw: RawBudgetRow | undefined, context: string): BudgetRow {
    if (raw === undefined || typeof raw.account !== "string" || typeof raw.depth !== "number" || !Array.isArray(raw.cells)) {
        throw new ApiShapeError(`${context}: missing account/depth/cells`);
    }
    return Object.freeze({
        account: raw.account,
        depth: raw.depth,
        cells: frozen(raw.cells.map((cell, i) => decodeBudgetCell(cell, `${context} cells[${i}]`))),
    });
}

const BUDGET_HEALTHS: readonly BudgetHealth[] = ["healthy", "behind", "over"];
const BUDGET_LABEL_KINDS: readonly BudgetLabelKind[] = [
    "onPlan",
    "behindPace",
    "aboveTarget",
    "toGo",
    "over",
    "aheadOfPace",
    "left",
    "unpriced",
    "unconverted",
];

function oneOf<T extends string>(value: unknown, allowed: readonly T[], context: string): T {
    const found = allowed.find((candidate) => candidate === value);
    if (found === undefined) throw new ApiShapeError(`${context}: expected one of ${allowed.join("|")}, got ${JSON.stringify(value)}`);
    return found;
}

function decodeBudgetBar(raw: RawBudgetBar | undefined, context: string): BudgetBar {
    if (typeof raw !== "object" || raw === null || typeof raw.income !== "boolean" || typeof raw.label !== "object" || raw.label === null) {
        throw new ApiShapeError(`${context}: expected a bar with income and label`);
    }
    return Object.freeze({
        account: str(raw.account, `${context} account`),
        income: raw.income,
        actual: decodeMixed(raw.actual, `${context} actual`),
        goal: decodeMixed(raw.goal, `${context} goal`),
        pace: decodeMixed(raw.pace, `${context} pace`),
        remaining: decodeMixed(raw.remaining, `${context} remaining`),
        health: raw.health === null ? null : oneOf(raw.health, BUDGET_HEALTHS, `${context} health`),
        label: Object.freeze({
            kind: oneOf(raw.label.kind, BUDGET_LABEL_KINDS, `${context} label kind`),
            amount: decodeOptMixed(raw.label.amount, `${context} label amount`),
        }),
    });
}

function decodeBudgetSummary(raw: RawBudgetSummary | undefined): BudgetSummary {
    if (typeof raw !== "object" || raw === null || !Array.isArray(raw.sections)) throw new ApiShapeError("budget summary: expected a sections array");
    return Object.freeze({
        from: str(raw.from, "budget summary from"),
        to: str(raw.to, "budget summary to"),
        asOf: str(raw.asOf, "budget summary asOf"),
        elapsedDays: num(raw.elapsedDays, "budget summary elapsedDays"),
        spanDays: num(raw.spanDays, "budget summary spanDays"),
        sections: frozen(
            raw.sections.map((section, i) => {
                const context = `budget summary sections[${i}]`;
                if (!Array.isArray(section.bars)) throw new ApiShapeError(`${context}: expected a bars array`);
                return Object.freeze({
                    kind: oneOf(section.kind, ["revenue", "expense"] as const, `${context} kind`),
                    overall: decodeBudgetBar(section.overall, `${context} overall`),
                    bars: frozen(section.bars.map((bar, j) => decodeBudgetBar(bar, `${context} bars[${j}]`))),
                });
            })
        ),
    });
}

export function decodeBudgetReport(raw: unknown): BudgetReport {
    const report = raw as RawBudgetReport;
    if (typeof report !== "object" || report === null || !Array.isArray(report.buckets) || !Array.isArray(report.rows) || !Array.isArray(report.totals)) {
        throw new ApiShapeError("budget report: expected buckets/rows/totals arrays");
    }
    const commodities = decodeReportCommodities(report.commodities, "budget commodities");
    return Object.freeze({
        kind: "budget" as const,
        buckets: frozen(decodeStrings(report.buckets, "budget buckets")),
        periods: decodePeriods(report.periods, report.buckets.length, "budget periods"),
        rows: frozen(report.rows.map((row, i) => decodeBudgetRow(row, `budget row #${i}`))),
        totals: frozen(report.totals.map((total, i) => decodeBudgetCell(total, `budget totals[${i}]`))),
        summary: decodeBudgetSummary(report.summary),
        ...(report.meta === undefined || report.meta === null ? {} : {meta: decodeReportMeta(report.meta, "budget meta")}),
        ...(commodities === undefined ? {} : {commodities}),
    });
}

// ---------------------------------------------------------------------------
// Projections: a scenario (the seed, and what a file will load into) and the
// projection running one forward produces.
//
// Two rules apply to everything below and to nothing above it:
//
//  1. NO FIELD HERE IS OPTIONAL-BY-ABSENCE. `projections_api.rs` serializes
//     every `Option` as `null`, so an absent key is always a broken contract —
//     `decodeNullableStr` / `decodeNullableEnum` / `decodeNullable` throw on one
//     where a `?? null` would have absorbed it. This is what lets the rename
//     sweep in nativeDecode.test.ts reach fields whose golden value is null.
//  2. AN AMOUNT'S SIGN IS THE JOURNAL'S, AND IS NOT TOUCHED HERE. A revenue
//     line arrives negative and stays negative; `projections/scenarioModel.ts`
//     owns the one flip that turns it into the magnitude the table shows.
// ---------------------------------------------------------------------------

/** A value that may be `null` but may not be ABSENT — the object-valued sibling of `decodeNullableStr`. */
function decodeNullable<Raw, T>(raw: Raw | null | undefined, context: string, read: (value: Raw, context: string) => T): T | null {
    if (raw === null) return null;
    if (raw === undefined) throw new ApiShapeError(`${context}: expected an object or null, got nothing`);
    return read(raw, context);
}

/** A required non-negative integer (a precision, a bucket index, a period count). */
function decodeCount(value: unknown, context: string): number {
    const n = num(value, context);
    if (!Number.isSafeInteger(n) || n < 0) throw new ApiShapeError(`${context}: expected a non-negative whole number, got ${JSON.stringify(value)}`);
    return n;
}

function decodeScenarioAmount(raw: RawScenarioAmount | undefined, context: string): ScenarioAmount {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing amount`);
    return Object.freeze({
        commodity: str(raw.commodity, `${context} commodity`),
        quantity: decodeDec(raw.quantity, `${context} quantity`),
        // Demanded, not defaulted to the quantity's own places: the engine
        // rounds a growing amount back to THIS at every step, so a client that
        // guessed it would send back a different growth curve than the one it
        // was shown.
        precision: decodeCount(raw.precision, `${context} precision`),
        // Kept as sent and sent back the same, so the run and the save price
        // the amount as the file does. Absent is "no cost or lot".
        ...(raw.annotation === undefined ? {} : {annotation: str(raw.annotation, `${context} annotation`)}),
    });
}

function decodeScenarioPeriod(raw: RawScenarioPeriod | undefined, context: string): ScenarioPeriod {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing period`);
    return Object.freeze({
        // The round-trip field, and the only one the server reads back.
        raw: str(raw.raw, `${context} raw`),
        // `null` is a real answer — "this period is not a bare fixed interval" —
        // and the engine says it explicitly, so an absent key is not it.
        simple: decodeNullableEnum(SCENARIO_INTERVALS, raw.simple, `${context} simple`),
        base: decodeNullableStr(raw.base, `${context} base`),
        from: decodeNullableStr(raw.from, `${context} from`),
        to: decodeNullableStr(raw.to, `${context} to`),
    });
}

function decodeGrowth(raw: RawGrowth, context: string): Growth {
    return Object.freeze({
        // A FRACTION (0.03), never a percentage. The `%` belongs to the file
        // format and the UI.
        rate: decodeDec(raw.rate, `${context} rate`),
        unit: decodeEnum(GROWTH_UNITS, raw.unit, `${context} unit`),
    });
}

function decodeScenarioLine(raw: RawScenarioLine | undefined, context: string): ScenarioLine {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing line`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        group: str(raw.group, `${context} group`),
        // Required, never defaulted to "flow": the two roles project entirely
        // different numbers, and a body that lost the key would silently model
        // a compounding balance as a per-period outflow.
        role: decodeEnum(LINE_ROLES, raw.role, `${context} role`),
        account: str(raw.account, `${context} account`),
        amount: decodeScenarioAmount(raw.amount, `${context} amount`),
        period: decodeScenarioPeriod(raw.period, `${context} period`),
        growth: decodeNullable(raw.growth, `${context} growth`, decodeGrowth),
        // Nullable but never ABSENT, like every other optional on this wire.
        opening: decodeNullable(raw.opening, `${context} opening`, decodeScenarioAmount),
        note: str(raw.note, `${context} note`),
        // Nullable, never absent, like every optional on this wire.
        counter: decodeNullableStr(raw.counter, `${context} counter`),
        gains: decodeNullableStr(raw.gains, `${context} gains`),
        source: decodeEnum(LINE_SOURCES, raw.source, `${context} source`),
        // Required, `""` for none, so a rename cannot silently
        // turn into a save that strips every comment.
        comment: str(raw.comment, `${context} comment`),
        ruleComment: str(raw.ruleComment, `${context} ruleComment`),
        // The engine's placement, pinned to what it placed. Optional (not
        // nullable-required like the rest of this wire): the table previews a
        // section itself when it is missing, so an older body still renders.
        ...(raw.section === undefined ? {} : {resolved: decodeResolved(raw, context)}),
    });
}

const LINE_SECTIONS: readonly LineSection[] = ["income", "expense", "asset", "oneoff"];

function decodeResolved(raw: RawScenarioLine, context: string): ScenarioLine["resolved"] {
    return Object.freeze({
        role: decodeEnum(LINE_ROLES, raw.role, `${context} role`),
        account: str(raw.account, `${context} account`),
        raw: str(raw.period?.raw, `${context} period raw`),
        section: decodeEnum(LINE_SECTIONS, raw.section, `${context} section`),
    });
}

function decodeEventPosting(raw: RawEventPosting | undefined, context: string): EventPosting {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing posting`);
    return Object.freeze({
        account: str(raw.account, `${context} account`),
        amount: decodeScenarioAmount(raw.amount, `${context} amount`),
        comment: str(raw.comment, `${context} comment`),
    });
}

function decodeScenarioEvent(raw: RawScenarioEvent | undefined, context: string): ScenarioEvent {
    if (raw === undefined || raw === null || !Array.isArray(raw.postings)) throw new ApiShapeError(`${context}: missing id/date/postings`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        date: str(raw.date, `${context} date`),
        description: str(raw.description, `${context} description`),
        postings: frozen(raw.postings.map((posting, i) => decodeEventPosting(posting, `${context} postings[${i}]`))),
        counter: decodeNullableStr(raw.counter, `${context} counter`),
        comment: str(raw.comment, `${context} comment`),
    });
}

/**
 * `GET /api/projections/seed`, and a loaded scenario file.
 *
 * `name` is `""` on a seed — naming it is the Save As dialog's job — which is a
 * real answer and not a missing one, so it is still a REQUIRED string.
 */
export function decodeScenario(raw: unknown): Scenario {
    const scenario = raw as RawScenario;
    if (typeof scenario !== "object" || scenario === null || !Array.isArray(scenario.lines) || !Array.isArray(scenario.events)) {
        throw new ApiShapeError("scenario: expected lines and events arrays");
    }
    return Object.freeze({
        name: str(scenario.name, "scenario name"),
        created: decodeNullableStr(scenario.created, "scenario created"),
        updated: decodeNullableStr(scenario.updated, "scenario updated"),
        lines: frozen(scenario.lines.map((line, i) => decodeScenarioLine(line, `scenario line #${i}`))),
        events: frozen(scenario.events.map((event, i) => decodeScenarioEvent(event, `scenario event #${i}`))),
        cash: decodeNullableStr(scenario.cash, "scenario cash"),
        autoRules: decodeAutoRules(scenario.autoRules),
        accountTypes: decodeScenarioAccountTypes(scenario.accountTypes),
        declarations: str(scenario.declarations, "scenario declarations"),
        layout: decodeScenarioLayout(scenario.layout),
        comments: decodeScenarioComments(scenario.comments),
        fixed: decodeFixedPieces(scenario.fixed),
    });
}

/**
 * The file's pieces in order — always an array on the wire, so an
 * absent one is a broken contract.
 *
 * Decoded faithfully, disabled items and all: a disabled entry stays in
 * `lines`/`events`/`autoRules` with its flag here. What the table
 * holds is `scenarioModel.activeScenario` of this, applied where the store
 * adopts a scenario, so the table can never show one as live or save it
 * uncommented.
 */
function decodeScenarioLayout(raw: RawScenario["layout"]): LayoutItem[] {
    if (!Array.isArray(raw)) throw new ApiShapeError("scenario layout: expected an array");
    return frozen(
        raw.map((item, i) => {
            const at = `scenario layout[${i}]`;
            if (typeof item !== "object" || item === null) throw new ApiShapeError(`${at}: expected an object`);
            return Object.freeze({
                kind: decodeEnum(ITEM_KINDS, item.kind, `${at} kind`),
                key: str(item.key, `${at} key`),
                // Nullable (a new entry's), never absent.
                origin: item.origin === null ? null : decodeCount(item.origin, `${at} origin`),
                disabled: flag(item.disabled, `${at} disabled`),
                attached: str(item.attached, `${at} attached`),
                raw: str(item.raw, `${at} raw`),
            });
        })
    );
}

/** The free-standing comment pieces — always an array on the wire. */
function decodeScenarioComments(raw: RawScenario["comments"]): ScenarioComment[] {
    if (!Array.isArray(raw)) throw new ApiShapeError("scenario comments: expected an array");
    return frozen(
        raw.map((comment, i) => {
            const at = `scenario comments[${i}]`;
            if (typeof comment !== "object" || comment === null) throw new ApiShapeError(`${at}: expected an object`);
            return Object.freeze({
                key: str(comment.key, `${at} key`),
                style: decodeEnum(COMMENT_STYLES, comment.style, `${at} style`),
                raw: str(comment.raw, `${at} raw`),
                text: str(comment.text, `${at} text`),
            });
        })
    );
}

/** The file text the scenario does not model — always an array on the wire. */
function decodeFixedPieces(raw: RawScenario["fixed"]): FixedPiece[] {
    if (!Array.isArray(raw)) throw new ApiShapeError("scenario fixed: expected an array");
    return frozen(
        raw.map((fixed, i) => {
            const at = `scenario fixed[${i}]`;
            if (typeof fixed !== "object" || fixed === null) throw new ApiShapeError(`${at}: expected an object`);
            return Object.freeze({key: str(fixed.key, `${at} key`), raw: str(fixed.raw, `${at} raw`)});
        })
    );
}

/**
 * `POST /api/projections/render` — one entry's exact text, as a save would
 * write it. A refusal arrives as a 400 with the writer's own
 * sentence, through the client's error path, never here.
 */
export function decodeRenderedEntry(raw: unknown): RenderedEntry {
    const body = raw as {text?: unknown};
    if (typeof body !== "object" || body === null) throw new ApiShapeError("rendered entry: expected an object");
    return Object.freeze({text: str(body.text, "rendered entry text")});
}

/** The scenario file's own account types — always an object on the wire (empty for a seed), so an absent one is a broken contract. */
/** A JSON object of string values; absent reads as empty. */
function decodeStringRecord(raw: unknown, what: string): Readonly<Record<string, string>> {
    if (raw === undefined || raw === null) return Object.freeze({});
    if (typeof raw !== "object" || Array.isArray(raw)) throw new ApiShapeError(`${what}: expected an object`);
    const entries = Object.entries(raw as Record<string, unknown>).map(([key, value]) => [key, str(value, `${what}[${key}]`)] as const);
    return Object.freeze(Object.fromEntries(entries));
}

function decodeScenarioAccountTypes(raw: RawScenario["accountTypes"]): Readonly<Record<string, AccountType>> {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError("scenario accountTypes: expected an object");
    return Object.freeze(
        Object.fromEntries(Object.entries(raw).map(([account, type]) => [account, decodeEnum(ACCOUNT_TYPES, type, `scenario accountTypes ${account}`)]))
    );
}

/** A scenario's `= QUERY` rules — always an array on the wire, so an absent one is a broken contract. */
function decodeAutoRules(raw: RawScenario["autoRules"]): AutoRule[] {
    if (!Array.isArray(raw)) throw new ApiShapeError("scenario autoRules: expected an array");
    return frozen(
        raw.map((rule, i) => {
            const at = `scenario autoRules[${i}]`;
            if (typeof rule !== "object" || rule === null) throw new ApiShapeError(`${at}: expected an object`);
            return Object.freeze({
                raw: str(rule.raw, `${at} raw`),
                query: str(rule.query, `${at} query`),
                unsupported: decodeNullableStr(rule.unsupported, `${at} unsupported`),
                form: decodeNullable(rule.form, `${at} form`, decodeAutoRuleForm),
                block: rule.block === null ? null : decodeCount(rule.block, `${at} block`),
                key: str(rule.key, `${at} key`),
            });
        })
    );
}

const RULE_POSTING_KINDS = ["percent", "fixed"] as const;

/** A rule's form: every field present, the posting's unused number `null`. Shared with Settings › Automatic postings. */
export function decodeAutoRuleForm(raw: RawAutoRuleForm, context: string): AutoRuleForm {
    if (typeof raw !== "object" || !Array.isArray(raw.postings)) throw new ApiShapeError(`${context}: expected postings`);
    return Object.freeze({
        matchAccount: str(raw.matchAccount, `${context} matchAccount`),
        matchAnywhere: decodeBoolean(raw.matchAnywhere, `${context} matchAnywhere`),
        extraQuery: str(raw.extraQuery, `${context} extraQuery`),
        postings: frozen(
            raw.postings.map((posting, i) => {
                const where = `${context} postings[${i}]`;
                const kind = decodeEnum(RULE_POSTING_KINDS, posting.kind, `${where} kind`);
                const percent = decodeNullable(posting.percent, `${where} percent`, decodeDec);
                const amount = decodeNullable(posting.amount, `${where} amount`, decodeScenarioAmount);
                if ((kind === "percent") !== (percent !== null) || (kind === "fixed") !== (amount !== null)) {
                    throw new ApiShapeError(`${where}: a ${kind} posting carries exactly its own number`);
                }
                return Object.freeze({account: str(posting.account, `${where} account`), kind, percent, amount});
            })
        ),
        counter: decodeNullableStr(raw.counter, `${context} counter`),
        comment: str(raw.comment, `${context} comment`),
        forecastOnly: decodeBoolean(raw.forecastOnly, `${context} forecastOnly`),
    });
}

function decodeBalanceSeries(raw: RawBalanceSeries | undefined, context: string): BalanceSeries {
    if (raw === undefined || raw === null || !Array.isArray(raw.values)) throw new ApiShapeError(`${context}: missing opening/values`);
    // The actuals before the forecast: always an array, so an absent one is a broken contract.
    if (!Array.isArray(raw.history)) throw new ApiShapeError(`${context}: missing history`);
    return Object.freeze({
        // A real figure from the journal, not `values[-1]` of an earlier window.
        opening: decodeMixed(raw.opening, `${context} opening`),
        values: frozen(raw.values.map((value, i) => decodeMixed(value, `${context} values[${i}]`))),
        history: frozen(raw.history.map((value, i) => decodeMixed(value, `${context} history[${i}]`))),
    });
}

function decodeRunway(raw: RawRunway, context: string): Runway {
    return Object.freeze({
        bucket: decodeCount(raw.bucket, `${context} bucket`),
        // Carried beside the index so the sentence above the chart never has to
        // index back into `buckets` and hope the two agree.
        label: str(raw.label, `${context} label`),
        date: str(raw.date, `${context} date`),
        periods: decodeCount(raw.periods, `${context} periods`),
    });
}

/**
 * One asset row's attribution.
 *
 * `journalOpening` is DEMANDED rather than defaulted to `opening`: the two are
 * equal on every row without an override, so a decoder that fell back would be
 * indistinguishable from a correct one until the first user typed over a
 * balance — at which point the table would show the override as the ledger's own
 * figure, which is exactly the failure the Balance column exists to prevent.
 */
function decodeAssetRow(raw: RawAssetRow | undefined, context: string): AssetRow {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing asset row`);
    return Object.freeze({
        // The SOURCE RULE, which is what the table already has on the row it is
        // rendering — not the logical `id`, which two segments would share.
        group: str(raw.group, `${context} group`),
        account: str(raw.account, `${context} account`),
        journalOpening: decodeMixed(raw.journalOpening, `${context} journalOpening`),
        opening: decodeMixed(raw.opening, `${context} opening`),
        growth: decodeMixed(raw.growth, `${context} growth`),
    });
}

/** `group`/`id` → account, every value a string. */
function decodeAccountMap(raw: Record<string, unknown> | undefined, context: string): ReadonlyMap<string, string> {
    if (raw === undefined || raw === null || typeof raw !== "object" || Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an object`);
    return new Map(Object.entries(raw).map(([key, value]) => [key, str(value, `${context}.${key}`)]));
}

function decodeForecastDefaults(raw: RawForecastDefaults | undefined): ForecastDefaults {
    if (raw === undefined || raw === null) throw new ApiShapeError("projection defaults: missing");
    return Object.freeze({
        cash: str(raw.cash, "projection defaults cash"),
        gains: str(raw.gains, "projection defaults gains"),
        lines: decodeAccountMap(raw.lines, "projection defaults lines"),
        events: decodeAccountMap(raw.events, "projection defaults events"),
    });
}

/** One account the engine flagged as far from its recent history. */
function decodeUnusualAmount(raw: RawUnusualAmount | undefined, context: string): UnusualAmount {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    const kind = str(raw.kind, `${context} kind`);
    if (!(UNUSUAL_KINDS as readonly string[]).includes(kind)) throw new ApiShapeError(`${context}: unknown kind ${JSON.stringify(kind)}`);
    if (!Array.isArray(raw.groups)) throw new ApiShapeError(`${context} groups: expected an array`);
    return Object.freeze({
        account: str(raw.account, `${context} account`),
        commodity: str(raw.commodity, `${context} commodity`),
        kind: kind as UnusualAmount["kind"],
        projected: decodeDec(raw.projected, `${context} projected`),
        usual: decodeDec(raw.usual, `${context} usual`),
        months: decodeCount(raw.months, `${context} months`),
        groups: frozen(decodeStrings(raw.groups, `${context} groups`)),
    });
}

/** One recurring line's rate. */
function decodeLineRate(raw: RawLineRate | undefined, context: string): LineRate {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    return Object.freeze({
        group: str(raw.group, `${context} group`),
        line: str(raw.line, `${context} line`),
        firesPerYear: decodeCount(raw.firesPerYear, `${context} firesPerYear`),
        perMonth: decodeDec(raw.perMonth, `${context} perMonth`),
    });
}

function decodeForecastOrigin(raw: RawForecastEntry["origin"], context: string): ForecastOrigin {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing origin`);
    const kind = str(raw.kind, `${context} kind`);
    if (!(FORECAST_ORIGIN_KINDS as readonly string[]).includes(kind)) throw new ApiShapeError(`${context}: unknown kind ${JSON.stringify(kind)}`);
    return Object.freeze({kind: kind as ForecastOrigin["kind"], key: str(raw.key, `${context} key`)});
}

/**
 * The generated transactions. Each `txn` is the journal view's own row, so it
 * goes through the journal view's decoder; its `flags` are always `[]`.
 */
function decodeForecastJournal(raw: RawForecastJournal, context: string): ForecastJournal {
    if (!Array.isArray(raw.entries)) throw new ApiShapeError(`${context} entries: expected an array`);
    const entries = raw.entries.map((value, i): ForecastEntry => {
        const entry = value as RawForecastEntry;
        const at = `${context} entries[${i}]`;
        if (typeof entry !== "object" || entry === null) throw new ApiShapeError(`${at}: expected an object`);
        return Object.freeze({
            origin: decodeForecastOrigin(entry.origin, `${at} origin`),
            txn: decodeRow(entry.txn, `${at} txn`).txn,
            haystack: str(entry.haystack, `${at} haystack`),
        });
    });
    const total = decodeCount(raw.total, `${context} total`);
    if (entries.length > total) throw new ApiShapeError(`${context}: ${entries.length} entries but a total of ${total}`);
    return Object.freeze({total, entries: frozen(entries), truncated: flag(raw.truncated, `${context} truncated`)});
}

/**
 * `POST /api/projections/run`.
 *
 * The three statements go through the Reports tab's OWN decoders — the same
 * engine functions produced them — so a projected statement is checked exactly
 * as strictly as a real one. `projectedFrom` is held to the statements' column
 * count, because a divider past the last column would label nothing as
 * projected.
 */
export function decodeProjection(raw: unknown): Projection {
    const projection = raw as RawProjection;
    if (typeof projection !== "object" || projection === null || !Array.isArray(projection.buckets) || !Array.isArray(projection.warnings)) {
        throw new ApiShapeError("projection: expected buckets and warnings arrays");
    }
    // Always an array, `[]` when the scenario holds no asset rows — so an
    // ABSENT key is a broken contract, not "no assets". A `?? []` here would
    // blank the Balance column of every row against an engine whose key had
    // been renamed, and the table would show nothing rather than say so.
    if (!Array.isArray(projection.assets)) throw new ApiShapeError("projection assets: expected an array");
    // Likewise always sent, `[]` at `lookback: 0`.
    if (!Array.isArray(projection.lookback)) throw new ApiShapeError("projection lookback: expected an array");
    // Always sent, `[]` when nothing looks out of line.
    if (!Array.isArray(projection.unusual)) throw new ApiShapeError("projection unusual: expected an array");
    if (!Array.isArray(projection.rates)) throw new ApiShapeError("projection rates: expected an array");
    const balanceSheet = decodeBalanceSheetColumns(projection.balanceSheet);
    const projectedFrom = decodeCount(projection.projectedFrom, "projection projectedFrom");
    if (projectedFrom > balanceSheet.columns.length) {
        throw new ApiShapeError(`projection projectedFrom: ${projectedFrom} is past the ${balanceSheet.columns.length} statement columns`);
    }
    return Object.freeze({
        buckets: frozen(decodeStrings(projection.buckets, "projection buckets")),
        lookback: frozen(decodeStrings(projection.lookback, "projection lookback")),
        actualsEnd: str(projection.actualsEnd, "projection actualsEnd") as ISODate,
        projectedFrom,
        cash: decodeBalanceSeries(projection.cash, "projection cash"),
        runway: decodeNullable(projection.runway, "projection runway", decodeRunway),
        assets: frozen(projection.assets.map((row, i) => decodeAssetRow(row, `projection assets[${i}]`))),
        // Never empty silently: a dropped line always says so here.
        warnings: frozen(decodeStrings(projection.warnings, "projection warnings")),
        balanceSheet,
        incomeStatement: decodeIncomeStatementReport(projection.incomeStatement),
        cashFlow: decodeCashFlowStatement(projection.cashFlow),
        defaults: decodeForecastDefaults(projection.defaults),
        unusual: frozen(projection.unusual.map((entry, i) => decodeUnusualAmount(entry, `projection unusual[${i}]`))),
        rates: frozen(projection.rates.map((entry, i) => decodeLineRate(entry, `projection rates[${i}]`))),
        // Null unless the run asked; ABSENT is still a broken contract.
        accounts: decodeNullable(projection.accounts, "projection accounts", (value) => decodeAccountReport(value)),
        journal: decodeNullable(projection.journal, "projection journal", decodeForecastJournal),
        // Null unless asked; absent is a broken contract.
        compare: decodeNullable(projection.compare, "projection compare", decodeComparison),
    });
}

/**
 * The `compare` block. Every statement must hold exactly `2 × columns`
 * columns and each cash series `columns` figures: a block that came back
 * short would put actual figures under the "as projected" heading.
 */
function decodeComparison(raw: RawComparison): Comparison {
    if (typeof raw !== "object") throw new ApiShapeError("projection compare: expected an object");
    const context = "projection compare";
    const columns = decodeCount(raw.columns, `${context} columns`);
    if (columns < 1) throw new ApiShapeError(`${context} columns: expected at least 1`);
    const cash = raw.cash;
    if (cash === undefined || cash === null || !Array.isArray(cash.actual) || !Array.isArray(cash.projected)) {
        throw new ApiShapeError(`${context} cash: missing actual/projected`);
    }
    const series = (values: unknown[], name: string): MixedAmount[] => {
        if (values.length !== columns) throw new ApiShapeError(`${context} cash ${name}: ${values.length} figures for ${columns} columns`);
        return frozen(values.map((value, i) => decodeMixed(value as RawMixed, `${context} cash ${name}[${i}]`)));
    };
    const width = (count: number, name: string): void => {
        if (count !== 2 * columns) throw new ApiShapeError(`${context} ${name}: ${count} columns, expected ${2 * columns}`);
    };
    const balanceSheet = decodeBalanceSheetColumns(raw.balanceSheet);
    width(balanceSheet.columns.length, "balanceSheet");
    const incomeStatement = decodeIncomeStatementReport(raw.incomeStatement);
    width(incomeStatement.buckets?.length ?? 0, "incomeStatement");
    const cashFlow = decodeCashFlowStatement(raw.cashFlow);
    width(cashFlow.buckets.length, "cashFlow");
    const accounts = decodeNullable(raw.accounts, `${context} accounts`, (value) => decodeAccountReport(value));
    if (accounts !== null) width(accounts.buckets.length, "accounts");
    if (!Array.isArray(raw.warnings)) throw new ApiShapeError(`${context} warnings: expected an array`);
    return Object.freeze({
        from: str(raw.from, `${context} from`) as ISODate,
        actualsEnd: str(raw.actualsEnd, `${context} actualsEnd`) as ISODate,
        columns,
        cash: Object.freeze({
            opening: decodeMixed(cash.opening as RawMixed, `${context} cash opening`),
            actual: series(cash.actual, "actual"),
            projected: series(cash.projected, "projected"),
        }),
        balanceSheet,
        incomeStatement,
        cashFlow,
        accounts,
        journal: decodeNullable(raw.journal, `${context} journal`, decodeForecastJournal),
        warnings: frozen(decodeStrings(raw.warnings, `${context} warnings`)),
    });
}

/**
 * `GET /api/projections` — the scenario picker's file list.
 *
 * `writable` is demanded rather than defaulted, and that is deliberate: it
 * carries the rule ("a projection is never saved over a plan of record"), and
 * a decoder that read an absent key as `true` would offer Save over the user's
 * main journal and let the engine be the one to say no.
 */
export function decodeProjectionIndex(raw: unknown): ProjectionIndex {
    const index = raw as RawProjectionIndex;
    if (typeof index !== "object" || index === null || !Array.isArray(index.files)) {
        throw new ApiShapeError("projection index: expected a files array");
    }
    // Feature detection: an engine that knows the marker sends
    // `isDefault` on every file, so one file without it is an older engine.
    // Once any file has it, every file must — a half-present key is a broken
    // contract, not an old engine.
    const defaultSupported = index.files.some((file) => typeof file === "object" && file !== null && file.isDefault !== undefined);
    return Object.freeze({
        rootLabel: str(index.rootLabel, "projection index rootLabel"),
        editable: flag(index.editable, "projection index editable"),
        truncated: flag(index.truncated, "projection index truncated"),
        files: frozen(index.files.map((file, i) => decodeProjectionFile(file, `projection file #${i}`, defaultSupported))),
        directories: frozen(decodeStrings(index.directories, "projection index directories")),
        warnings: frozen(decodeStrings(index.warnings, "projection index warnings")),
        defaultSupported,
    });
}

function decodeProjectionFile(raw: RawProjectionFile | undefined, context: string, defaultSupported: boolean): ProjectionFile {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing file`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        label: str(raw.label, `${context} label`),
        name: decodeNullableStr(raw.name, `${context} name`),
        created: decodeNullableStr(raw.created, `${context} created`),
        updated: decodeNullableStr(raw.updated, `${context} updated`),
        isProjection: flag(raw.isProjection, `${context} isProjection`),
        sizeBytes: decodeCount(raw.sizeBytes, `${context} sizeBytes`),
        writable: flag(raw.writable, `${context} writable`),
        isDefault: defaultSupported ? flag(raw.isDefault, `${context} isDefault`) : false,
    });
}

/**
 * `GET`/`PUT /api/projections/{*id}` — one file, read as a scenario.
 *
 * The `revision` is the optimistic-concurrency token and is REQUIRED: a decoder
 * that let it default to `""` would turn every subsequent save into a create,
 * and a create is `O_EXCL`, so the user's next Save would fail with "a file
 * already exists there" about the file they were already editing.
 */
export function decodeScenarioFile(raw: unknown): ScenarioFile {
    const file = raw as RawScenarioFile;
    if (typeof file !== "object" || file === null) throw new ApiShapeError("scenario file: expected an object");
    return Object.freeze({
        id: str(file.id, "scenario file id"),
        label: str(file.label, "scenario file label"),
        revision: str(file.revision, "scenario file revision"),
        writable: flag(file.writable, "scenario file writable"),
        // Absent from an engine that predates the marker, which has
        // no default to report.
        isDefault: file.isDefault === undefined ? false : flag(file.isDefault, "scenario file isDefault"),
        scenario: decodeScenario(file.scenario),
    });
}

/**
 * `PUT /api/projections/default` — every file the star rewrote.
 *
 * `before` is required: it is what lets a client holding that file's revision
 * move it forward without touching its unsaved edits, and a defaulted
 * `""` would never match and so silently turn every star into "changed on disk".
 */
export function decodeDefaultChange(raw: unknown): DefaultChange {
    const body = raw as RawDefaultChange;
    if (typeof body !== "object" || body === null || !Array.isArray(body.changed)) {
        throw new ApiShapeError("default change: expected a changed array");
    }
    return Object.freeze({
        changed: frozen(
            body.changed.map((file, i) => {
                const context = `default change #${i}`;
                if (typeof file !== "object" || file === null) throw new ApiShapeError(`${context}: expected an object`);
                return Object.freeze({
                    id: str(file.id, `${context} id`),
                    before: str(file.before, `${context} before`),
                    after: str(file.after, `${context} after`),
                    isDefault: flag(file.isDefault, `${context} isDefault`),
                });
            })
        ),
    });
}

/** A required boolean. Absent is a broken contract here, never `false`. */
function flag(value: unknown, context: string): boolean {
    if (typeof value !== "boolean") throw new ApiShapeError(`${context}: expected a boolean`);
    return value;
}

// ---------------------------------------------------------------------------
// HoldingsReport + HoldingsSeries
// ---------------------------------------------------------------------------

function decodeHoldingPrice(raw: RawHoldingPrice, context: string): NonNullable<Holding["price"]> {
    if (typeof raw.date !== "string") throw new ApiShapeError(`${context}: missing date`);
    if (raw.source !== "directive" && raw.source !== "cost") {
        throw new ApiShapeError(`${context}: unknown price source ${JSON.stringify(raw.source)}`);
    }
    return Object.freeze({qty: decodeDec(raw.qty, `${context} qty`), date: raw.date, source: raw.source});
}

function decodeHolding(raw: RawHolding | undefined, context: string): Holding {
    if (raw === undefined || typeof raw.symbol !== "string" || typeof raw.name !== "string") {
        throw new ApiShapeError(`${context}: missing symbol/name`);
    }
    return Object.freeze({
        symbol: raw.symbol,
        name: raw.name,
        accounts: frozen(decodeStrings(raw.accounts, `${context} accounts`)),
        shares: decodeDec(raw.shares, `${context} shares`),
        basis: decodeOptDec(raw.basis, `${context} basis`),
        firstBasisDate: typeof raw.firstBasisDate === "string" ? (raw.firstBasisDate as ISODate) : null,
        price: raw.price === null || raw.price === undefined ? null : decodeHoldingPrice(raw.price, `${context} price`),
        marketValue: decodeOptDec(raw.marketValue, `${context} marketValue`),
        gain: decodeOptDec(raw.gain, `${context} gain`),
        gainPct: typeof raw.gainPct === "number" ? raw.gainPct : null,
        // Absent on an engine from before basis parity: unknown.
        realised: decodeOptDec(raw.realised, `${context} realised`),
        // Demanded: a row formatted in the wrong currency is a wrong figure.
        currency: str(raw.currency, `${context} currency`),
        // Absent where nothing was converted (`skip_serializing_if`).
        priceGain: decodeOptDec(raw.priceGain, `${context} priceGain`),
        currencyGain: decodeOptDec(raw.currencyGain, `${context} currencyGain`),
    });
}

function decodeClosedPosition(raw: RawClosedPosition | undefined, context: string): ClosedPosition {
    if (raw === undefined || typeof raw.symbol !== "string" || typeof raw.name !== "string") {
        throw new ApiShapeError(`${context}: missing symbol/name`);
    }
    return Object.freeze({
        symbol: raw.symbol,
        name: raw.name,
        realised: decodeOptDec(raw.realised, `${context} realised`),
        currency: str(raw.currency, `${context} currency`),
    });
}

function decodeWarning(raw: RawWarning | undefined, context: string): HoldingsWarning {
    if (raw === undefined || typeof raw.symbol !== "string" || typeof raw.message !== "string") {
        throw new ApiShapeError(`${context}: missing symbol/message`);
    }
    if (raw.kind !== "missing-basis" && raw.kind !== "negative-shares" && raw.kind !== "unpriced" && raw.kind !== "ticker-mismatch") {
        throw new ApiShapeError(`${context}: unknown warning kind ${JSON.stringify(raw.kind)}`);
    }
    return Object.freeze({symbol: raw.symbol, kind: raw.kind, message: raw.message});
}

function decodeHoldingsTotals(raw: RawHoldingsTotals | undefined, context: string): HoldingsReport["totals"] {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing totals`);
    return Object.freeze({
        marketValue: decodeDec(raw.marketValue, `${context} marketValue`),
        basis: decodeOptDec(raw.basis, `${context} basis`),
        gain: decodeOptDec(raw.gain, `${context} gain`),
        gainPct: typeof raw.gainPct === "number" ? raw.gainPct : null,
        // Absent on an engine from before basis parity: unknown.
        realised: decodeOptDec(raw.realised, `${context} realised`),
        // Absent unless some row's gain is split (`skip_serializing_if`).
        priceGain: decodeOptDec(raw.priceGain, `${context} priceGain`),
        currencyGain: decodeOptDec(raw.currencyGain, `${context} currencyGain`),
    });
}

/**
 * `totalsByCurrency`, demanded: the page's per-currency totals and the
 * chart's "not shown" line read it, and a renamed key would quietly show a
 * multi-currency book as if it were in one.
 */
function decodeTotalsByCurrency<R, T>(raw: unknown, context: string, totals: (raw: R | undefined, context: string) => T): readonly CurrencyTotals<T>[] {
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return frozen(
        raw.map((entry: RawCurrencyTotals<R> | undefined, i) => {
            const at = `${context}[${i}]`;
            if (typeof entry !== "object" || entry === null) throw new ApiShapeError(`${at}: expected an object`);
            return Object.freeze({currency: str(entry.currency, `${at} currency`), totals: totals(entry.totals, `${at} totals`)});
        })
    );
}

/**
 * A holdings report's `meta`, demanded in full: unlike the reports
 * `decodeReportMeta` also serves, every holdings route converts, so
 * `fromCosts` is always on its wire.
 */
function decodeHoldingsMeta(raw: RawReportMeta | null | undefined, context: string): ReportMeta {
    if (raw === undefined || raw === null || typeof raw !== "object") throw new ApiShapeError(`${context}: missing`);
    if (!Array.isArray(raw.fromCosts)) throw new ApiShapeError(`${context}: expected a fromCosts array`);
    return decodeReportMeta(raw, context);
}

/** The view block every holdings route sends: totals per currency, the Commodities offer, and the meta. */
function decodeShownParts<R, T>(
    report: {totalsByCurrency?: unknown; commodities?: RawReportCommodities | null; meta?: RawReportMeta | null},
    context: string,
    totals: (raw: R | undefined, context: string) => T
): ShownParts<T> {
    const commodities = decodeReportCommodities(report.commodities, `${context} commodities`);
    if (commodities === undefined) throw new ApiShapeError(`${context} commodities: missing`);
    return {
        totalsByCurrency: decodeTotalsByCurrency(report.totalsByCurrency, `${context} totalsByCurrency`, totals),
        commodities,
        meta: decodeHoldingsMeta(report.meta, `${context} meta`),
    };
}

export function decodeHoldingsReport(raw: unknown): HoldingsReport {
    const report = raw as RawHoldingsReport;
    if (
        typeof report !== "object" ||
        report === null ||
        typeof report.asOf !== "string" ||
        typeof report.base !== "string" ||
        !Array.isArray(report.holdings) ||
        // Demanded, not defaulted to []: this is the scope chooser's whole option
        // list, and an absent key would empty the account picker while the report
        // beside it rendered perfectly (DRY-3).
        !Array.isArray(report.accounts)
    ) {
        throw new ApiShapeError("holdings report: expected asOf/base/holdings/accounts");
    }
    return Object.freeze({
        asOf: report.asOf as ISODate,
        base: report.base,
        holdings: frozen(report.holdings.map((holding, i) => decodeHolding(holding, `holding #${i}`))),
        closed: frozen((report.closed ?? []).map((position, i) => decodeClosedPosition(position, `closed #${i}`))),
        accounts: frozen(decodeStrings(report.accounts, "holdings accounts")),
        totals: decodeHoldingsTotals(report.totals, "holdings totals"),
        topGainers: frozen((report.topGainers ?? []).map((holding, i) => decodeHolding(holding, `topGainer #${i}`))),
        topLosers: frozen((report.topLosers ?? []).map((holding, i) => decodeHolding(holding, `topLoser #${i}`))),
        warnings: frozen((report.warnings ?? []).map((warning, i) => decodeWarning(warning, `warning #${i}`))),
        liveAt: decodeLiveAt(report.liveAt, "holdings report liveAt"),
        ...decodeShownParts(report, "holdings report", decodeHoldingsTotals),
    });
}

// ---------------------------------------------------------------------------
// OtherHoldingsReport — the non-stock, non-cash assets.
//
// A separate decoder rather than a variant of `decodeHolding`: the two reports
// share not one field name. This one is account-keyed and carries the balance
// as-written (`commodities`), where the stock report is symbol-keyed and carries
// `shares`/`price`/`basis`. Its SERIES, by contrast, IS the stock series byte
// for byte, so there is no `decodeOtherHoldingsSeries` — callers pass the
// response straight to `decodeHoldingsSeries`, and a second decoder would only
// create somewhere for the two to drift.
// ---------------------------------------------------------------------------

function decodeOtherHolding(raw: RawOtherHolding | undefined, context: string): OtherHolding {
    if (raw === undefined || typeof raw.account !== "string" || typeof raw.name !== "string") {
        throw new ApiShapeError(`${context}: missing account/name`);
    }
    return Object.freeze({
        account: raw.account,
        name: raw.name,
        // Demanded, never defaulted to an empty Map: an account that holds
        // nothing is not a row at all (membership requires a non-zero balance),
        // so an empty `commodities` here would mean the engine stopped sending
        // the balance — and the Holding cell would silently read as a
        // currency-only asset (DRY-3, the same reasoning as decodeMixed).
        commodities: decodeMixed(raw.commodities, `${context} commodities`),
        value: decodeOptDec(raw.value, `${context} value`),
        cost: decodeOptDec(raw.cost, `${context} cost`),
        change: decodeOptDec(raw.change, `${context} change`),
        changePct: typeof raw.changePct === "number" ? raw.changePct : null,
        currency: str(raw.currency, `${context} currency`),
    });
}

function decodeOtherWarning(raw: RawOtherWarning | undefined, context: string): OtherHoldingsWarning {
    if (raw === undefined || typeof raw.account !== "string" || typeof raw.message !== "string") {
        throw new ApiShapeError(`${context}: missing account/message`);
    }
    // Throwing on a new kind is the same call `decodeWarning` makes: a warning
    // we cannot classify is not a warning we should render.
    if (raw.kind !== "unpriced" && raw.kind !== "unpriced-cost") {
        throw new ApiShapeError(`${context}: unknown warning kind ${JSON.stringify(raw.kind)}`);
    }
    return Object.freeze({account: raw.account, kind: raw.kind, message: raw.message});
}

function decodeOtherHoldingsTotals(raw: RawOtherHoldingsTotals | undefined, context: string): OtherHoldingsTotals {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing totals`);
    return Object.freeze({
        // `value` alone is unconditional on the wire: it sums the rows that HAVE
        // a value, so an all-unpriced report still totals to zero rather than to
        // nothing. The other three are refusals the UI renders as an em-dash.
        value: decodeDec(raw.value, `${context} value`),
        cost: decodeOptDec(raw.cost, `${context} cost`),
        change: decodeOptDec(raw.change, `${context} change`),
        changePct: typeof raw.changePct === "number" ? raw.changePct : null,
    });
}

/** `GET /api/holdings/other` → the Other tab's table + totals. */
export function decodeOtherHoldingsReport(raw: unknown): OtherHoldingsReport {
    const report = raw as RawOtherHoldingsReport;
    if (
        typeof report !== "object" ||
        report === null ||
        typeof report.asOf !== "string" ||
        typeof report.base !== "string" ||
        !Array.isArray(report.holdings) ||
        // Demanded, not defaulted to []: this is the scope chooser's whole option
        // list, and an absent key would empty the account picker while the report
        // beside it rendered perfectly — "this journal tracks no other assets",
        // said by a field that went missing (DRY-3).
        !Array.isArray(report.accounts) ||
        // Demanded for the same reason, and specifically because the golden has
        // NO unpriced row: `?? []` would make renaming this key indistinguishable
        // from the honest empty case, which is exactly the hole the rename sweep
        // exists to close. "Nothing is unpriced" must be the engine saying so.
        !Array.isArray(report.warnings)
    ) {
        throw new ApiShapeError("other holdings report: expected asOf/base/holdings/accounts/warnings");
    }
    return Object.freeze({
        asOf: report.asOf as ISODate,
        base: report.base,
        holdings: frozen(report.holdings.map((holding, i) => decodeOtherHolding(holding, `other holding #${i}`))),
        accounts: frozen(decodeStrings(report.accounts, "other holdings accounts")),
        totals: decodeOtherHoldingsTotals(report.totals, "other holdings totals"),
        warnings: frozen(report.warnings.map((warning, i) => decodeOtherWarning(warning, `other holdings warning #${i}`))),
        liveAt: decodeLiveAt(report.liveAt, "other holdings report liveAt"),
        ...decodeShownParts(report, "other holdings report", decodeOtherHoldingsTotals),
    });
}

function decodeHoldingsPoint(raw: RawHoldingsPoint | undefined, context: string): HoldingsPoint {
    if (raw === undefined || typeof raw.date !== "string" || typeof raw.bucket !== "string" || typeof raw.label !== "string") {
        throw new ApiShapeError(`${context}: missing date/bucket/label`);
    }
    return Object.freeze({
        date: raw.date as ISODate,
        bucket: raw.bucket,
        label: raw.label,
        marketValue: decodeDec(raw.marketValue, `${context} marketValue`),
        basis: decodeOptDec(raw.basis, `${context} basis`),
        flow: decodeDec(raw.flow, `${context} flow`),
        returnPct: decodeReturnPct(raw.returnPct, `${context} returnPct`),
    });
}

// Additions to the holdings wire. Both keys are ALWAYS present —
// the engine sends `null` when there is nothing to report — and a missing key
// is a shape error, not a quiet null: the golden sweep can only notice a
// renamed key that decodes differently, and these are `null` in every golden.
// A value that is present must be the right shape too: a misread anchor would
// place the axis wrong without a word.

/** A key that must be on the wire, even when its value is null. */
function present(raw: unknown, context: string): unknown {
    if (raw === undefined) throw new ApiShapeError(`${context}: missing`);
    return raw;
}

/** `liveAt`: unix seconds of the newest intraday quote used, or null. */
function decodeLiveAt(raw: unknown, context: string): number | null {
    const value = present(raw, context);
    if (value === null) return null;
    if (typeof value !== "number" || !Number.isFinite(value)) throw new ApiShapeError(`${context}: expected unix seconds or null`);
    return value;
}

/** `anchor`: the y-axis horizon's unpadded min/max (wire Decs), or null. */
function decodeAnchor(raw: unknown, context: string): HoldingsSeries["anchor"] {
    const value = present(raw, context);
    if (value === null) return null;
    if (typeof value !== "object") throw new ApiShapeError(`${context}: expected {min, max} or null`);
    const {min, max} = value as {min?: RawDec; max?: RawDec};
    return Object.freeze({min: toNumber(decodeDec(min, `${context} min`)), max: toNumber(decodeDec(max, `${context} max`))});
}

// The return additions: the same always-present rule. A return is a plain
// JSON number (a fraction, 0.123 = +12.3 %), never a Dec — it only ever places
// a line on a percent axis, like `gainPct` only ever labels one.

/** `returnPct` (a series or benchmark point): a finite fraction, or null before anything is held. */
function decodeReturnPct(raw: unknown, context: string): number | null {
    const value = present(raw, context);
    if (value === null) return null;
    if (typeof value !== "number" || !Number.isFinite(value)) throw new ApiShapeError(`${context}: expected a fraction or null`);
    return value;
}

/** `returnAnchor`: the Performance axis horizon's unpadded min/max (fractions), or null. */
function decodeReturnAnchor(raw: unknown, context: string): HoldingsSeries["returnAnchor"] {
    const value = present(raw, context);
    if (value === null) return null;
    if (typeof value !== "object") throw new ApiShapeError(`${context}: expected {min, max} or null`);
    const {min, max} = value as {min?: unknown; max?: unknown};
    if (typeof min !== "number" || !Number.isFinite(min) || typeof max !== "number" || !Number.isFinite(max)) {
        throw new ApiShapeError(`${context}: expected numeric min/max`);
    }
    return Object.freeze({min, max});
}

export function decodeHoldingsSeries(raw: unknown): HoldingsSeries {
    const series = raw as RawHoldingsSeries;
    if (typeof series !== "object" || series === null || typeof series.base !== "string" || !Array.isArray(series.points)) {
        throw new ApiShapeError("holdings series: expected base/points");
    }
    return Object.freeze({
        base: series.base,
        points: frozen(series.points.map((point, i) => decodeHoldingsPoint(point, `series point #${i}`))),
        hasBasis: series.hasBasis === true,
        anchor: decodeAnchor(series.anchor, "holdings series anchor"),
        returnAnchor: decodeReturnAnchor(series.returnAnchor, "holdings series returnAnchor"),
        liveAt: decodeLiveAt(series.liveAt, "holdings series liveAt"),
        // Absent when the chart leaves nothing out (`skip_serializing_if`).
        notShown: series.notShown === undefined ? frozen([]) : frozen(decodeStrings(series.notShown as unknown[], "holdings series notShown")),
    });
}

// ---------------------------------------------------------------------------
// Benchmarks (`/api/holdings/benchmarks`, WireBenchmarks in benchmarks_api.rs)
//
// Never quietly defaulted: every field the engine always sends is required,
// because a benchmark drawn from a zero-filled misread would be a confident
// wrong comparison.
// ---------------------------------------------------------------------------

interface RawBenchmarkPoint {
    date?: unknown;
    value?: unknown;
    returnPct?: unknown;
}

interface RawBenchmarkLine {
    symbol?: unknown;
    label?: unknown;
    slot?: unknown;
    points?: unknown;
    stale?: unknown;
    error?: string | null;
}

function decodeBenchmarkLine(raw: RawBenchmarkLine | undefined, context: string): BenchmarkLine {
    if (typeof raw !== "object" || raw === null || !Array.isArray(raw.points)) throw new ApiShapeError(`${context}: expected symbol/points`);
    const points = (raw.points as RawBenchmarkPoint[]).map((point, i) =>
        Object.freeze({
            date: str(point?.date, `${context} point #${i} date`) as ISODate,
            // A gap is an explicit null; anything else must be a real number.
            value: point?.value === null ? null : num(point?.value, `${context} point #${i} value`),
            returnPct: decodeReturnPct(point?.returnPct, `${context} point #${i} returnPct`),
        })
    );
    return Object.freeze({
        symbol: str(raw.symbol, `${context} symbol`),
        label: str(raw.label, `${context} label`),
        slot: num(raw.slot, `${context} slot`),
        points: frozen(points),
        stale: flag(raw.stale, `${context} stale`),
        error: decodeNullableStr(raw.error, `${context} error`),
    });
}

export function decodeBenchmarks(raw: unknown): BenchmarksResponse {
    const body = raw as {benchmarks?: unknown} | null;
    if (typeof body !== "object" || body === null || !Array.isArray(body.benchmarks)) throw new ApiShapeError("benchmarks: expected a benchmarks array");
    return Object.freeze({
        benchmarks: frozen((body.benchmarks as RawBenchmarkLine[]).map((line, i) => decodeBenchmarkLine(line, `benchmark #${i}`))),
    });
}

/** `GET /api/holdings/benchmarks/catalog` → the engine's benchmark catalog, in slot order. */
export function decodeBenchmarkCatalog(raw: unknown): BenchmarkCatalog {
    const body = raw as {benchmarks?: unknown} | null;
    if (typeof body !== "object" || body === null || !Array.isArray(body.benchmarks)) throw new ApiShapeError("benchmark catalog: expected a benchmarks array");
    return frozen(
        (body.benchmarks as {symbol?: unknown; label?: unknown}[]).map((entry, i) =>
            Object.freeze({symbol: str(entry?.symbol, `benchmark catalog #${i} symbol`), label: str(entry?.label, `benchmark catalog #${i} label`)})
        )
    );
}

// ---------------------------------------------------------------------------
// InsightsReport (period-over-period dashboard)
// ---------------------------------------------------------------------------

function decodeMetricDelta(raw: RawMetricDelta | undefined, context: string): MetricDelta {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing metric`);
    return Object.freeze({
        current: decodeMixed(raw.current, `${context} current`),
        previous: decodeMixed(raw.previous, `${context} previous`),
        delta: decodeMixed(raw.delta, `${context} delta`),
        pct: typeof raw.pct === "number" ? raw.pct : null,
    });
}

function decodePerfPoint(raw: RawPerfPoint | undefined, context: string): PerfPoint {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing perf point`);
    return Object.freeze({
        gain: decodeOptDec(raw.gain, `${context} gain`),
        gainPct: typeof raw.gainPct === "number" ? raw.gainPct : null,
    });
}

function decodeCostOfLiving(raw: RawCostOfLiving | undefined, context: string): CostOfLiving {
    if (raw === undefined || raw === null || typeof raw.monthsCurrent !== "number" || typeof raw.monthsPrevious !== "number") {
        throw new ApiShapeError(`${context}: missing month counts`);
    }
    return Object.freeze({
        currentTotal: decodeMixed(raw.currentTotal, `${context} currentTotal`),
        previousTotal: decodeMixed(raw.previousTotal, `${context} previousTotal`),
        monthsCurrent: raw.monthsCurrent,
        monthsPrevious: raw.monthsPrevious,
    });
}

function decodeInvestmentPerf(raw: RawInvestmentPerf | undefined, context: string): InvestmentPerf {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing investment`);
    return Object.freeze({
        current: decodePerfPoint(raw.current, `${context} current`),
        previous: decodePerfPoint(raw.previous, `${context} previous`),
    });
}

function decodeInsightsPeriod(raw: RawInsightsPeriod | undefined, context: string): InsightsPeriod {
    const iso = (value: string | undefined, name: string): ISODate => {
        if (typeof value !== "string") throw new ApiShapeError(`${context}: missing ${name}`);
        return value as ISODate;
    };
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing period`);
    return Object.freeze({
        start: iso(raw.start, "start"),
        mid: iso(raw.mid, "mid"),
        end: iso(raw.end, "end"),
        prevStart: iso(raw.prevStart, "prevStart"),
        prevEnd: iso(raw.prevEnd, "prevEnd"),
        currStart: iso(raw.currStart, "currStart"),
        currEnd: iso(raw.currEnd, "currEnd"),
    });
}

function decodeChangeKind(raw: string | undefined, context: string): ChangeKind {
    if (raw === "changed" || raw === "ended") return raw;
    throw new ApiShapeError(`${context}: unknown change kind ${JSON.stringify(raw)}`);
}

function decodeChangeRow(raw: RawChangeRow | undefined, context: string): ChangeRow {
    if (raw === undefined || typeof raw.account !== "string") throw new ApiShapeError(`${context}: missing account`);
    return Object.freeze({
        account: raw.account,
        current: decodeDec(raw.current, `${context} current`),
        previous: decodeDec(raw.previous, `${context} previous`),
        delta: decodeDec(raw.delta, `${context} delta`),
        pct: typeof raw.pct === "number" ? raw.pct : null,
        kind: decodeChangeKind(raw.kind, context),
    });
}

function decodeMoverRow(raw: RawMoverRow | undefined, context: string): MoverRow {
    if (raw === undefined || typeof raw.symbol !== "string" || typeof raw.name !== "string") {
        throw new ApiShapeError(`${context}: missing symbol/name`);
    }
    return Object.freeze({
        symbol: raw.symbol,
        name: raw.name,
        gain: decodeOptDec(raw.gain, `${context} gain`),
        gainPct: typeof raw.gainPct === "number" ? raw.gainPct : null,
        startEstimated: raw.startEstimated === true,
    });
}

function decodeTopTxn(raw: RawTopTxn | undefined, context: string): TopTxn {
    if (raw === undefined || typeof raw.index !== "number" || typeof raw.date !== "string" || typeof raw.description !== "string") {
        throw new ApiShapeError(`${context}: missing index/date/description`);
    }
    return Object.freeze({
        index: raw.index,
        date: raw.date as ISODate,
        description: raw.description,
        amount: decodeDec(raw.amount, `${context} amount`),
        recognition: decodeTopRecognition(raw.recognition, `${context} recognition`),
    });
}

/** A Top Payees row; `previous`/`delta`/`pct` are null for a payee new this period. */
function decodePayeeRow(raw: RawPayeeRow | undefined, context: string): PayeeRow {
    if (raw === undefined || raw === null || typeof raw.payee !== "string") throw new ApiShapeError(`${context}: missing payee`);
    return Object.freeze({
        payee: raw.payee,
        current: decodeDec(raw.current, `${context} current`),
        previous: decodeOptDec(raw.previous, `${context} previous`),
        delta: decodeOptDec(raw.delta, `${context} delta`),
        pct: typeof raw.pct === "number" ? raw.pct : null,
    });
}

/** Additive: `{month: "YYYY-MM", count}` on a line standing for a month of recognition entries. */
function decodeTopRecognition(raw: RawTopTxn["recognition"], context: string): {month: string; count: number} | null {
    if (raw === undefined) return null;
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    const {month, count} = raw;
    if (typeof month !== "string" || !/^\d{4}-\d{2}$/.test(month)) throw new ApiShapeError(`${context}: month must be YYYY-MM`);
    if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 1) throw new ApiShapeError(`${context}: invalid count`);
    return Object.freeze({month, count});
}

// ---------------------------------------------------------------------------
// SubscriptionsReport (recurring monthly / annual charges)
// ---------------------------------------------------------------------------

function decodeCadence(raw: string | undefined, context: string): Cadence {
    if (raw === "monthly" || raw === "annual") return raw;
    throw new ApiShapeError(`${context}: unknown cadence ${JSON.stringify(raw)}`);
}

function decodeSubscription(raw: RawSubscription | undefined, context: string): Subscription {
    if (
        raw === undefined ||
        typeof raw.payee !== "string" ||
        typeof raw.occurrences !== "number" ||
        typeof raw.firstSeen !== "string" ||
        typeof raw.lastSeen !== "string" ||
        typeof raw.nextExpected !== "string"
    ) {
        throw new ApiShapeError(`${context}: missing payee/occurrences/dates`);
    }
    return Object.freeze({
        payee: raw.payee,
        commodity: str(raw.commodity, `${context} commodity`),
        cadence: decodeCadence(raw.cadence, context),
        typicalAmount: decodeDec(raw.typicalAmount, `${context} typicalAmount`),
        annualizedCost: decodeDec(raw.annualizedCost, `${context} annualizedCost`),
        occurrences: raw.occurrences,
        firstSeen: raw.firstSeen as ISODate,
        lastSeen: raw.lastSeen as ISODate,
        nextExpected: raw.nextExpected as ISODate,
        accounts: frozen(decodeStrings(raw.accounts, `${context} accounts`)),
        manual: raw.manual === true,
    });
}

/** A list's yearly cost per commodity. Required: the box headers quote it, and an absent list would read as nothing spent. */
function decodeCommodityCosts(raw: RawCommodityCost[] | undefined, context: string): CommodityCost[] {
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return frozen(
        raw.map((cost, i) =>
            Object.freeze({
                commodity: str(cost.commodity, `${context}[${i}] commodity`),
                perYear: decodeDec(cost.perYear, `${context}[${i}] perYear`),
            })
        )
    );
}

export function decodeSubscriptionsReport(raw: unknown): SubscriptionsReport {
    const report = raw as RawSubscriptionsReport;
    if (typeof report !== "object" || report === null || typeof report.asOf !== "string" || typeof report.lookbackStart !== "string") {
        throw new ApiShapeError("subscriptions report: expected asOf/lookbackStart");
    }
    const commodities = decodeReportCommodities(report.commodities, "subscriptions commodities");
    return Object.freeze({
        asOf: report.asOf as ISODate,
        lookbackStart: report.lookbackStart as ISODate,
        monthly: frozen((report.monthly ?? []).map((row, i) => decodeSubscription(row, `subscriptions monthly[${i}]`))),
        annual: frozen((report.annual ?? []).map((row, i) => decodeSubscription(row, `subscriptions annual[${i}]`))),
        monthlyTotals: decodeCommodityCosts(report.monthlyTotals, "subscriptions monthlyTotals"),
        annualTotals: decodeCommodityCosts(report.annualTotals, "subscriptions annualTotals"),
        ...(report.meta === undefined || report.meta === null ? {} : {meta: decodeReportMeta(report.meta, "subscriptions meta")}),
        ...(commodities === undefined ? {} : {commodities}),
    });
}

export function decodeInsightsReport(raw: unknown): InsightsReport {
    const report = raw as RawInsightsReport;
    if (typeof report !== "object" || report === null || typeof report.base !== "string") {
        throw new ApiShapeError("insights report: expected a base commodity");
    }
    const commodities = decodeReportCommodities(report.commodities, "insights commodities");
    return Object.freeze({
        period: decodeInsightsPeriod(report.period, "insights period"),
        base: report.base,
        journalStart: typeof report.journalStart === "string" ? (report.journalStart as ISODate) : null,
        revenue: decodeMetricDelta(report.revenue, "insights revenue"),
        expenses: decodeMetricDelta(report.expenses, "insights expenses"),
        netWorth: decodeMetricDelta(report.netWorth, "insights netWorth"),
        costOfLiving: decodeCostOfLiving(report.costOfLiving, "insights costOfLiving"),
        investment: decodeInvestmentPerf(report.investment, "insights investment"),
        cashBalance: decodeMetricDelta(report.cashBalance, "insights cashBalance"),
        expenseChanges: frozen((report.expenseChanges ?? []).map((row, i) => decodeChangeRow(row, `insights expenseChanges[${i}]`))),
        revenueChanges: frozen((report.revenueChanges ?? []).map((row, i) => decodeChangeRow(row, `insights revenueChanges[${i}]`))),
        movers: frozen((report.movers ?? []).map((row, i) => decodeMoverRow(row, `insights movers[${i}]`))),
        topTxns: frozen((report.topTxns ?? []).map((row, i) => decodeTopTxn(row, `insights topTxns[${i}]`))),
        topPayees: frozen((report.topPayees ?? []).map((row, i) => decodePayeeRow(row, `insights topPayees[${i}]`))),
        hasHoldings: decodeBoolean(report.hasHoldings, "insights hasHoldings"),
        notShown: frozen((report.notShown ?? []).map((commodity, i) => str(commodity, `insights notShown[${i}]`))),
        ...(report.meta === undefined || report.meta === null ? {} : {meta: decodeReportMeta(report.meta, "insights meta")}),
        ...(commodities === undefined ? {} : {commodities}),
    });
}

// ---------------------------------------------------------------------------
// SaasReport (startup metrics)
// ---------------------------------------------------------------------------

/** An omitted-when-None Dec: absent is "no such figure". */
function optSaasDec(raw: unknown, context: string): Dec | null {
    return raw === undefined || raw === null ? null : decodeDec(raw as RawDec, context);
}

function decodeBridge(raw: RawBridge | undefined, context: string): Bridge {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing bridge`);
    return Object.freeze({
        new: decodeDec(raw.new, `${context} new`),
        expansion: decodeDec(raw.expansion, `${context} expansion`),
        contraction: decodeDec(raw.contraction, `${context} contraction`),
        churn: decodeDec(raw.churn, `${context} churn`),
        reactivation: decodeDec(raw.reactivation, `${context} reactivation`),
        other: decodeDec(raw.other, `${context} other`),
        newLogos: decodeCount(raw.newLogos, `${context} newLogos`),
        churnedLogos: decodeCount(raw.churnedLogos, `${context} churnedLogos`),
        reactivatedLogos: decodeCount(raw.reactivatedLogos, `${context} reactivatedLogos`),
    });
}

function optBridge(raw: RawBridge | undefined, context: string): Bridge | null {
    return raw === undefined || raw === null ? null : decodeBridge(raw, context);
}

function optCount(raw: unknown, context: string): number | null {
    return raw === undefined || raw === null ? null : decodeCount(raw, context);
}

function decodeSaasAvailable(raw: RawSaasAvailable | undefined, context: string): SaasAvailable {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing available`);
    if (!Array.isArray(raw.dimensions)) throw new ApiShapeError(`${context}: expected a dimensions array`);
    return Object.freeze({
        recurring: decodeBoolean(raw.recurring, `${context} recurring`),
        customers: decodeBoolean(raw.customers, `${context} customers`),
        business: decodeBoolean(raw.business, `${context} business`),
        cogs: decodeBoolean(raw.cogs, `${context} cogs`),
        dimensions: frozen(decodeStrings(raw.dimensions, `${context} dimensions`)),
        customersHiddenReason:
            raw.customersHiddenReason === undefined
                ? null
                : decodeEnum(CUSTOMERS_HIDDEN_REASONS, raw.customersHiddenReason, `${context} customersHiddenReason`),
        coveragePct: optNum(raw.coveragePct, `${context} coveragePct`),
        inferredCustomers: decodeBoolean(raw.inferredCustomers, `${context} inferredCustomers`),
        billingCustomers: decodeBoolean(raw.billingCustomers, `${context} billingCustomers`),
        closedThrough: decodeOptMonth(raw.closedThrough, `${context} closedThrough`),
    });
}

function decodeSaasMonth(raw: RawSaasMonth | undefined, context: string): SaasMonth {
    if (raw === undefined || raw === null || typeof raw.month !== "string") throw new ApiShapeError(`${context}: missing month`);
    return Object.freeze({
        month: raw.month,
        partial: decodeBoolean(raw.partial, `${context} partial`),
        // Omitted when false; anything present must be a boolean.
        open: raw.open === undefined ? false : decodeBoolean(raw.open, `${context} open`),
        mrr: decodeDec(raw.mrr, `${context} mrr`),
        usage: decodeDec(raw.usage, `${context} usage`),
        unattributed: decodeDec(raw.unattributed, `${context} unattributed`),
        customers: optCount(raw.customers, `${context} customers`),
        bridge: optBridge(raw.bridge, `${context} bridge`),
        revenue: decodeDec(raw.revenue, `${context} revenue`),
        cogs: optSaasDec(raw.cogs, `${context} cogs`),
        netBurn: decodeDec(raw.netBurn, `${context} netBurn`),
        netBurnAdjusted: optSaasDec(raw.netBurnAdjusted, `${context} netBurnAdjusted`),
        cashEnd: decodeDec(raw.cashEnd, `${context} cashEnd`),
        sm: decodeDec(raw.sm, `${context} sm`),
        rnd: decodeDec(raw.rnd, `${context} rnd`),
        ga: decodeDec(raw.ga, `${context} ga`),
        deferredEnd: optSaasDec(raw.deferredEnd, `${context} deferredEnd`),
        arEnd: optSaasDec(raw.arEnd, `${context} arEnd`),
        apEnd: optSaasDec(raw.apEnd, `${context} apEnd`),
    });
}

function decodePeriodMetrics(raw: RawPeriodMetrics | undefined, context: string): PeriodMetrics {
    if (raw === undefined || raw === null || typeof raw !== "object") throw new ApiShapeError(`${context}: missing period metrics`);
    const money = (key: string): Dec | null => optSaasDec(raw[key], `${context} ${key}`);
    const number = (key: string): number | null => optNum(raw[key], `${context} ${key}`);
    return Object.freeze({
        month: optStr(raw.month, `${context} month`),
        months: decodeCount(raw.months, `${context} months`),
        mrr: money("mrr"),
        arr: money("arr"),
        usage: money("usage"),
        mrrGrowthPct: number("mrrGrowthPct"),
        cmgrPct: number("cmgrPct"),
        netNewArr: money("netNewArr"),
        bridge: optBridge(raw.bridge as RawBridge | undefined, `${context} bridge`),
        customers: optCount(raw.customers, `${context} customers`),
        customerGrowthPct: number("customerGrowthPct"),
        logoChurnPct: number("logoChurnPct"),
        arpa: money("arpa"),
        acv: money("acv"),
        nrrPct: number("nrrPct"),
        grrPct: number("grrPct"),
        quickRatio: number("quickRatio"),
        top1Pct: number("top1Pct"),
        top5Pct: number("top5Pct"),
        top10Pct: number("top10Pct"),
        revenue: decodeDec(raw.revenue as RawDec | undefined, `${context} revenue`),
        grossProfit: money("grossProfit"),
        grossMarginPct: number("grossMarginPct"),
        netBurn: decodeDec(raw.netBurn as RawDec | undefined, `${context} netBurn`),
        netBurnAvg3: money("netBurnAvg3"),
        netBurnAdjusted: money("netBurnAdjusted"),
        netBurnAdjustedAvg3: money("netBurnAdjustedAvg3"),
        cash: money("cash"),
        runwayBasis: raw.runwayBasis === undefined ? null : decodeEnum(RUNWAY_BASES, raw.runwayBasis as string, `${context} runwayBasis`),
        runwayMonths: number("runwayMonths"),
        cashOutDate: optStr(raw.cashOutDate, `${context} cashOutDate`) as ISODate | null,
        burnMultiple: number("burnMultiple"),
        burnMultipleBasis:
            raw.burnMultipleBasis === undefined ? null : decodeEnum(RUNWAY_BASES, raw.burnMultipleBasis as string, `${context} burnMultipleBasis`),
        ruleOf40: number("ruleOf40"),
        sm: money("sm"),
        rnd: money("rnd"),
        ga: money("ga"),
        smPct: number("smPct"),
        rndPct: number("rndPct"),
        gaPct: number("gaPct"),
        cac: money("cac"),
        cacPaybackMonths: number("cacPaybackMonths"),
        deferredRevenue: money("deferredRevenue"),
        billings: money("billings"),
        dsoDays: number("dsoDays"),
        dpoDays: number("dpoDays"),
        billingCustomers: decodeBillingCustomers(raw.billingCustomers, `${context} billingCustomers`),
    });
}

/** An optional `YYYY-MM`: absent is "none"; anything present must be a month. */
function decodeOptMonth(raw: unknown, context: string): string | null {
    if (raw === undefined || raw === null) return null;
    if (typeof raw !== "string" || !/^\d{4}-\d{2}$/.test(raw)) throw new ApiShapeError(`${context}: expected YYYY-MM, got ${JSON.stringify(raw)}`);
    return raw;
}

function decodeBillingCustomers(raw: unknown, context: string): BillingCustomers | null {
    if (raw === undefined || raw === null) return null;
    if (typeof raw !== "object") throw new ApiShapeError(`${context}: expected an object`);
    const b = raw as Record<string, unknown>;
    return Object.freeze({
        customers: decodeCount(b.customers, `${context} customers`),
        customerGrowthPct: optNum(b.customerGrowthPct, `${context} customerGrowthPct`),
        newLogos: decodeCount(b.newLogos, `${context} newLogos`),
        lapsedLogos: decodeCount(b.lapsedLogos, `${context} lapsedLogos`),
        logoChurnPct: optNum(b.logoChurnPct, `${context} logoChurnPct`),
        acv: optSaasDec(b.acv, `${context} acv`),
        windowShort: decodeBoolean(b.windowShort as boolean | undefined, `${context} windowShort`),
        inferred: decodeBoolean(b.inferred as boolean | undefined, `${context} inferred`),
    });
}

function decodeSegmentRow(raw: RawSegmentRow | undefined, context: string): SegmentRow {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing segment row`);
    return Object.freeze({
        value: str(raw.value, `${context} value`),
        mrrCurr: decodeDec(raw.mrrCurr, `${context} mrrCurr`),
        mrrPrev: decodeDec(raw.mrrPrev, `${context} mrrPrev`),
        customersCurr: optCount(raw.customersCurr, `${context} customersCurr`),
        arpa: optSaasDec(raw.arpa, `${context} arpa`),
        nrrPct: optNum(raw.nrrPct, `${context} nrrPct`),
        bridge: optBridge(raw.bridge, `${context} bridge`),
    });
}

function decodeBridgeCustomer(raw: RawBridgeCustomer | undefined, context: string): BridgeCustomer {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing customer`);
    return Object.freeze({
        customer: str(raw.customer, `${context} customer`),
        name: str(raw.name, `${context} name`),
        segment: optStr(raw.segment, `${context} segment`),
        amount: decodeDec(raw.amount, `${context} amount`),
        inferred: decodeBoolean(raw.inferred, `${context} inferred`),
    });
}

function decodeBridgeCustomers(raw: RawSaasReport["bridgeCustomers"], context: string): BridgeCustomers | null {
    if (raw === undefined || raw === null) return null;
    const out = {} as BridgeCustomers;
    for (const category of BRIDGE_CATEGORIES) {
        const rows = raw[category];
        if (!Array.isArray(rows)) throw new ApiShapeError(`${context}: expected a ${category} array`);
        out[category] = frozen(rows.map((row, i) => decodeBridgeCustomer(row, `${context} ${category}[${i}]`)));
    }
    return Object.freeze(out);
}

/** `GET /api/saas` → the startup metrics for an Insights span. */
export function decodeSaasReport(raw: unknown): SaasReport {
    const report = raw as RawSaasReport;
    if (typeof report !== "object" || report === null || typeof report.base !== "string") {
        throw new ApiShapeError("saas report: expected a base commodity");
    }
    if (!Array.isArray(report.months)) throw new ApiShapeError("saas report: expected a months array");
    const months = frozen(report.months.map((month, i) => decodeSaasMonth(month, `saas months[${i}]`)));
    const segments: SegmentBreakdown[] = (report.segments ?? []).map((segment, i) =>
        Object.freeze({
            key: str(segment?.key, `saas segments[${i}] key`),
            rows: frozen((segment?.rows ?? []).map((row, j) => decodeSegmentRow(row, `saas segments[${i}] rows[${j}]`))),
        })
    );
    const topCustomers: TopCustomer[] = (report.topCustomers ?? []).map((row, i) =>
        Object.freeze({
            customer: str(row?.customer, `saas topCustomers[${i}] customer`),
            name: str(row?.name, `saas topCustomers[${i}] name`),
            mrr: decodeDec(row?.mrr, `saas topCustomers[${i}] mrr`),
            pct: num(row?.pct, `saas topCustomers[${i}] pct`),
        })
    );
    const customerMatrix: CustomerMatrixRow[] | null =
        report.customerMatrix === undefined
            ? null
            : report.customerMatrix.map((row, i) => {
                  const context = `saas customerMatrix[${i}]`;
                  if (!Array.isArray(row?.values) || row.values.length !== months.length) {
                      throw new ApiShapeError(`${context}: expected ${months.length} monthly values`);
                  }
                  return Object.freeze({
                      customer: str(row.customer, `${context} customer`),
                      name: str(row.name, `${context} name`),
                      segment: optStr(row.segment, `${context} segment`),
                      values: frozen(row.values.map((value, j) => decodeDec(value, `${context} values[${j}]`))),
                  });
              });
    const unvalued = new Map<string, Dec>();
    for (const [commodity, value] of Object.entries(report.unvalued ?? {})) unvalued.set(commodity, decodeDec(value, `saas unvalued "${commodity}"`));
    return Object.freeze({
        period: decodeInsightsPeriod(report.period, "saas period"),
        base: report.base,
        available: decodeSaasAvailable(report.available, "saas available"),
        months,
        current: decodePeriodMetrics(report.current, "saas current"),
        previous: decodePeriodMetrics(report.previous, "saas previous"),
        segments: frozen(segments),
        bridgeCustomers: decodeBridgeCustomers(report.bridgeCustomers, "saas bridgeCustomers"),
        topCustomers: frozen(topCustomers),
        customerMatrix: customerMatrix === null ? null : frozen(customerMatrix),
        unvalued,
    });
}

// ---------------------------------------------------------------------------
// CSV import rules: index, document, preview
// ---------------------------------------------------------------------------

function str(value: unknown, context: string): string {
    if (typeof value !== "string") throw new ApiShapeError(`${context}: expected a string`);
    return value;
}

function num(value: unknown, context: string): number {
    if (typeof value !== "number" || !Number.isFinite(value)) throw new ApiShapeError(`${context}: expected a number`);
    return value;
}

/** A `{value, itemId}` entry, or null when the file does not say. `read` narrows the value's own type. */
function decodePref<T>(raw: RawRulesPref | undefined, context: string, read: (value: unknown, context: string) => T): RulesPref<T> | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({value: read(raw.value, `${context} value`), itemId: num(raw.itemId, `${context} itemId`)});
}

/** A valueless directive: presence IS the meaning, so the engine sends `true`. */
function decodeFlagPref(raw: RawRulesPref | undefined, context: string): RulesPref<boolean> | null {
    return decodePref(raw, context, (value, where) => {
        if (typeof value !== "boolean") throw new ApiShapeError(`${where}: expected a boolean`);
        return value;
    });
}

function decodeSourcePref(raw: RawRulesSource | undefined, context: string): RulesSourcePref | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({
        value: str(raw.value, `${context} value`),
        // Absent would mean "we do not know whether hledger shells out", and the
        // safe reading of not-knowing is not `false` — but the field is
        // unconditional on the wire, so demand it rather than guess.
        executesShellCommand: typeof raw.executesShellCommand === "boolean" ? raw.executesShellCommand : true,
        itemId: num(raw.itemId, `${context} itemId`),
    });
}

function decodeFieldsPref(raw: RawRulesFieldsPref | undefined, context: string): RulesFieldsPref | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({names: frozen(decodeStrings(raw.names, `${context} names`)), itemId: num(raw.itemId, `${context} itemId`)});
}

function decodeRulesSettings(raw: RawRulesSettings | undefined, context: string): RulesSettings {
    const settings = raw ?? {};
    return Object.freeze({
        source: decodeSourcePref(settings.source, `${context} source`),
        archive: decodeFlagPref(settings.archive, `${context} archive`),
        encoding: decodePref(settings.encoding, `${context} encoding`, str),
        separator: decodePref(settings.separator, `${context} separator`, str),
        decimalMark: decodePref(settings.decimalMark, `${context} decimalMark`, str),
        dateFormat: decodePref(settings.dateFormat, `${context} dateFormat`, str),
        timezone: decodePref(settings.timezone, `${context} timezone`, str),
        newestFirst: decodeFlagPref(settings.newestFirst, `${context} newestFirst`),
        intraDayReversed: decodeFlagPref(settings.intraDayReversed, `${context} intraDayReversed`),
        skip: decodePref(settings.skip, `${context} skip`, num),
        balanceType: decodePref(settings.balanceType, `${context} balanceType`, str),
        account1: decodePref(settings.account1, `${context} account1`, str),
        account2: decodePref(settings.account2, `${context} account2`, str),
        currency: decodePref(settings.currency, `${context} currency`, str),
        fields: decodeFieldsPref(settings.fields, `${context} fields`),
    });
}

const OPAQUE_REASONS: readonly OpaqueReason[] = [
    "ifTable",
    "combinedMatcher",
    "matchGroup",
    "commentLikeMatcher",
    "controlFlowInBlock",
    "unparsedBlockBody",
    "unparsedDirective",
    "eachRow",
    "unclassified",
];

function decodeOpaqueReason(raw: string | undefined, context: string): OpaqueReason {
    const found = OPAQUE_REASONS.find((reason) => reason === raw);
    if (found === undefined) throw new ApiShapeError(`${context}: unknown opaque reason ${JSON.stringify(raw)}`);
    return found;
}

function decodeLayout(raw: string | undefined, context: string): IfLayout {
    if (raw === "inline" || raw === "stacked") return raw;
    throw new ApiShapeError(`${context}: unknown if-block layout ${JSON.stringify(raw)}`);
}

/**
 * `skip`, `end`, or nothing.
 *
 * Absent is a VALUE here rather than a missing field — the engine omits the key
 * for a block that only sets fields — so unlike `decodeLayout` this returns
 * `null` instead of throwing. An unknown non-empty word still throws: it would
 * mean the engine grew a third control word, and quietly rendering that block as
 * "sets fields only" would hide an instruction to drop rows.
 */
function decodeControl(raw: string | undefined, context: string): RulesControl | null {
    if (raw === undefined) return null;
    if (raw === "skip" || raw === "end") return raw;
    throw new ApiShapeError(`${context}: unknown if-block control ${JSON.stringify(raw)}`);
}

function decodeMatcher(raw: RawRulesMatcher | undefined, context: string): RulesMatcher {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing matcher`);
    // An absent `field` is a WHOLE-RECORD matcher, not a missing one — the
    // engine omits the key for `MatchScope::WholeRecord`.
    return Object.freeze({field: raw.field === undefined ? null : str(raw.field, `${context} field`), pattern: str(raw.pattern, `${context} pattern`)});
}

/**
 * One OR-branch, whose matchers are AND-ed.
 *
 * The nesting IS the AND — the engine writes the `&` and never sends one — so a
 * group that is not an object with a `matchers` array is a wire shape this
 * decoder cannot represent, and inventing a flat reading of it would silently
 * turn an AND into an OR: a rule that matched two things at once would start
 * matching either of them.
 */
function decodeMatcherGroup(raw: RawRulesMatcherGroup | undefined, context: string): RulesMatcherGroup {
    if (raw === undefined || raw === null || !Array.isArray(raw.matchers)) {
        throw new ApiShapeError(`${context}: a matcher group needs a matchers array`);
    }
    return Object.freeze({matchers: frozen(raw.matchers.map((matcher, i) => decodeMatcher(matcher, `${context} matchers[${i}]`)))});
}

/**
 * One item, by its `kind` tag.
 *
 * An unknown tag THROWS rather than degrading to a carry-through: the editor's
 * contract is that every item comes back in the save request, and an item whose
 * shape this decoder invented would be echoed as an id it has no right to claim.
 * Refusing to open the document is the honest failure.
 */
function decodeRulesItem(raw: RawRulesItem | undefined, context: string): RulesItem {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing item`);
    const base = {id: num(raw.id, `${context} id`), line: num(raw.line, `${context} line`), lines: num(raw.lines, `${context} lines`)};
    switch (raw.kind) {
        case "trivia":
            return Object.freeze({...base, kind: "trivia" as const, text: str(raw.text, `${context} text`), truncated: raw.truncated === true});
        case "directive":
            return Object.freeze({...base, kind: "directive" as const, name: str(raw.name, `${context} name`), value: str(raw.value, `${context} value`)});
        case "include":
            return Object.freeze({...base, kind: "include" as const, target: str(raw.target, `${context} target`)});
        case "fields":
            return Object.freeze({...base, kind: "fields" as const, names: frozen(decodeStrings(raw.names, `${context} names`))});
        case "assignment":
            return Object.freeze({...base, kind: "assignment" as const, field: str(raw.field, `${context} field`), value: str(raw.value, `${context} value`)});
        case "ifBlock":
            if (!Array.isArray(raw.groups) || !Array.isArray(raw.assignments)) {
                throw new ApiShapeError(`${context}: an ifBlock needs groups and assignments arrays`);
            }
            return Object.freeze({
                ...base,
                kind: "ifBlock" as const,
                layout: decodeLayout(raw.layout, context),
                groups: frozen(raw.groups.map((group, i) => decodeMatcherGroup(group, `${context} groups[${i}]`))),
                assignments: frozen(
                    raw.assignments.map((assignment, i) =>
                        Object.freeze({
                            field: str(assignment?.field, `${context} assignments[${i}] field`),
                            value: str(assignment?.value, `${context} assignments[${i}] value`),
                        })
                    )
                ),
                control: decodeControl(raw.control, context),
            });
        case "opaque":
            return Object.freeze({
                ...base,
                kind: "opaque" as const,
                reason: decodeOpaqueReason(raw.reason, context),
                label: str(raw.label, `${context} label`),
                text: str(raw.text, `${context} text`),
                truncated: raw.truncated === true,
            });
        default:
            throw new ApiShapeError(`${context}: unknown item kind ${JSON.stringify(raw.kind)}`);
    }
}

function decodeRulesWarning(raw: RawRulesWarning | undefined, context: string): RulesWarning {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing warning`);
    return Object.freeze({
        itemId: raw.itemId === undefined ? null : num(raw.itemId, `${context} itemId`),
        line: num(raw.line, `${context} line`),
        message: str(raw.message, `${context} message`),
    });
}

/** `GET /api/rules` → the discovery listing. */
export function decodeRulesIndex(raw: unknown): RulesIndex {
    const index = raw as RawRulesIndex;
    if (typeof index !== "object" || index === null || !Array.isArray(index.files)) {
        throw new ApiShapeError("rules index: expected a files array");
    }
    return Object.freeze({
        rootLabel: str(index.rootLabel, "rules index rootLabel"),
        editable: index.editable === true,
        truncated: index.truncated === true,
        files: frozen(
            index.files.map((file, i) => {
                const context = `rules file #${i}`;
                return Object.freeze({
                    id: str(file?.id, `${context} id`),
                    label: str(file?.label, `${context} label`),
                    revision: str(file?.revision, `${context} revision`),
                    sizeBytes: num(file?.sizeBytes, `${context} sizeBytes`),
                    parsed: file?.parsed === true,
                    // account1/account2 are omitted for a file that declares
                    // neither, which is a different fact from "declares an empty one".
                    account1: file?.account1 === undefined ? null : str(file.account1, `${context} account1`),
                    account2: file?.account2 === undefined ? null : str(file.account2, `${context} account2`),
                    ifBlockCount: num(file?.ifBlockCount, `${context} ifBlockCount`),
                    editableBlockCount: num(file?.editableBlockCount, `${context} editableBlockCount`),
                    opaqueItemCount: num(file?.opaqueItemCount, `${context} opaqueItemCount`),
                    warnings: frozen(decodeStrings(file?.warnings, `${context} warnings`)),
                });
            })
        ),
        warnings: frozen(decodeStrings(index.warnings, "rules index warnings")),
    });
}

/** `GET /api/rules/{*id}` (and the body a save answers with) → one parsed document. */
export function decodeRulesDoc(raw: unknown): RulesDocument {
    const doc = raw as RawRulesDoc;
    if (typeof doc !== "object" || doc === null || !Array.isArray(doc.items)) {
        throw new ApiShapeError("rules document: expected an items array");
    }
    if (doc.newline !== "lf" && doc.newline !== "crlf") {
        throw new ApiShapeError(`rules document: unknown newline ${JSON.stringify(doc.newline)}`);
    }
    return Object.freeze({
        id: str(doc.id, "rules document id"),
        label: str(doc.label, "rules document label"),
        revision: str(doc.revision, "rules document revision"),
        editable: doc.editable === true,
        newline: doc.newline,
        settings: decodeRulesSettings(doc.settings, "rules settings"),
        items: frozen(doc.items.map((item, i) => decodeRulesItem(item, `rules item #${i}`))),
        warnings: frozen((doc.warnings ?? []).map((warning, i) => decodeRulesWarning(warning, `rules warning #${i}`))),
    });
}

const PREVIEW_REASONS: readonly PreviewUnavailable[] = [
    "noDataFile",
    "sourceIsCommand",
    "sourceOutsideRoot",
    "notRegularFile",
    "unreadable",
    "notUtf8",
    "empty",
];

/**
 * `GET /api/rules-preview/{*id}` → the first few rows of the described data file.
 *
 * An unavailable preview is a VALUE, not an error: "your `source` is a shell
 * command we will not run" is information the mapping panel shows.
 */
export function decodeRulesPreview(raw: unknown): RulesPreview {
    const preview = raw as RawRulesPreview;
    if (typeof preview !== "object" || preview === null || !Array.isArray(preview.rows)) {
        throw new ApiShapeError("rules preview: expected a rows array");
    }
    const reason = PREVIEW_REASONS.find((candidate) => candidate === preview.reason) ?? null;
    if (preview.reason !== undefined && reason === null) {
        throw new ApiShapeError(`rules preview: unknown reason ${JSON.stringify(preview.reason)}`);
    }
    return Object.freeze({
        available: preview.available === true,
        reason,
        dataLabel: preview.dataLabel === undefined ? null : str(preview.dataLabel, "rules preview dataLabel"),
        separator: str(preview.separator, "rules preview separator"),
        header: preview.header === undefined ? null : frozen(decodeStrings(preview.header, "rules preview header")),
        rows: frozen(
            preview.rows.map((row, i) => {
                if (!Array.isArray(row)) throw new ApiShapeError(`rules preview rows[${i}]: expected an array`);
                return frozen(decodeStrings(row, `rules preview rows[${i}]`));
            })
        ),
        columns: num(preview.columns, "rules preview columns"),
        truncated: preview.truncated === true,
    });
}

/**
 * `POST /api/rules-create` → a drafted rules file, its preview and its guesses.
 *
 * `doc` and `preview` go through the SAME two decoders the read routes use —
 * the engine sends the same two shapes on purpose, so a create screen renders
 * through what already exists. Only `columns` is new, and it is the part a
 * saved document has no need of: how sure each mapping was.
 */
export function decodeRulesDraft(raw: unknown): RulesDraft {
    const draft = raw as RawRulesDraft;
    if (typeof draft !== "object" || draft === null) throw new ApiShapeError("rules draft: expected an object");
    return Object.freeze({
        doc: decodeRulesDoc(draft.doc),
        preview: decodeRulesPreview(draft.preview),
        columns: frozen(
            (draft.columns ?? []).map((column, i) =>
                Object.freeze({
                    index: num(column?.index, `rules draft column #${i} index`),
                    // An ABSENT field is the engine declining to map the column,
                    // which is a real answer it makes deliberately — never a
                    // key that went missing.
                    field: column?.field === undefined ? null : str(column.field, `rules draft column #${i} field`),
                    confidence: num(column?.confidence, `rules draft column #${i} confidence`),
                })
            )
        ),
        warnings: frozen(decodeStrings(draft.warnings, "rules draft warnings")),
    });
}

// ---------------------------------------------------------------------------
// New Transactions: capabilities, stage, dry run, commit, sort, prefs
// ---------------------------------------------------------------------------

/** An optional string key: absent or explicitly null is the fact "there is none". */
function optStr(value: unknown, context: string): string | null {
    return value === undefined || value === null ? null : str(value, context);
}

/** An optional number key. Same null-is-a-fact reading as [`optStr`]. */
function optNum(value: unknown, context: string): number | null {
    return value === undefined || value === null ? null : num(value, context);
}

/** An optional boolean key; anything present must actually BE a boolean. */
function optBool(value: unknown, context: string): boolean | null {
    if (value === undefined || value === null) return null;
    if (typeof value !== "boolean") throw new ApiShapeError(`${context}: expected a boolean`);
    return value;
}

/** A rectangular table of strings — a preview's rows. */
function decodeRows(raw: unknown[], context: string): string[][] {
    return raw.map((row, i) => {
        if (!Array.isArray(row)) throw new ApiShapeError(`${context}[${i}]: expected an array`);
        return frozen(decodeStrings(row, `${context}[${i}]`));
    });
}

const HLEDGER_REASONS: readonly HledgerUnavailableReason[] = ["notFound", "tooOld", "unrunnable", "timedOut"];

/**
 * Whether the engine can run hledger.
 *
 * The unknown-`reason` case decodes to null rather than throwing, unlike every
 * other tagged union in this file. This response is precisely the one a broken
 * install depends on: refusing to decode it because a future engine grew a fifth
 * reason would replace an actionable banner ("hledger 1.31 is older than 1.40")
 * with a generic decode failure, which is the opposite of the point. `message`
 * is the engine's own sentence and always survives.
 */
function decodeHledgerStatus(raw: RawHledgerStatus | undefined, context: string): HledgerStatus {
    const status = raw ?? {};
    return Object.freeze({
        available: status.available === true,
        version: optStr(status.version, `${context} version`),
        reason: HLEDGER_REASONS.find((candidate) => candidate === status.reason) ?? null,
        message: optStr(status.message, `${context} message`),
    });
}

function decodeJournalTarget(raw: RawJournalTarget | undefined, context: string): JournalTarget {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing journal target`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        label: str(raw.label, `${context} label`),
        txnCount: num(raw.txnCount, `${context} txnCount`),
        lastTxnDate: optStr(raw.lastTxnDate, `${context} lastTxnDate`),
        isRoot: raw.isRoot === true,
        // Absent must NOT read as writable: offering an unwritable target as
        // writable is how an import lands on a symlink outside the include root.
        writable: raw.writable === true,
    });
}

/** `GET /api/import/capabilities` → what the New Transactions screen may offer. */
export function decodeImportCapabilities(raw: unknown): ImportCapabilities {
    const caps = raw as RawImportCapabilities;
    if (typeof caps !== "object" || caps === null || !Array.isArray(caps.journals)) {
        throw new ApiShapeError("import capabilities: expected a journals array");
    }
    return Object.freeze({
        // An engine from before the native one only ran hledger.
        engine: caps.engine === "native" ? "native" : "hledger",
        hledger: decodeHledgerStatus(caps.hledger, "import capabilities hledger"),
        formats: frozen(decodeStrings(caps.formats, "import capabilities formats")),
        journals: frozen(caps.journals.map((target, i) => decodeJournalTarget(target, `import capabilities journals[${i}]`))),
        // Absent reads as "this journal declares none", which is true of almost
        // every journal and is exactly what an older engine meant by omitting it.
        aliases: frozen((caps.aliases ?? []).map((alias, i) => decodeAlias(alias, `import capabilities aliases[${i}]`))),
        editable: caps.editable === true,
    });
}

/** Values the engine may send; anything else reads as "no reason given". */
const ALIAS_REFUSALS: readonly AliasRefusal[] = ["scoped", "empty", "control", "tooLong", "limit", "stale"];
const ALIAS_LOCKS: readonly AliasLock[] = ["commentLike", "empty", "delimiter", "control", "tooLong"];

function decodeAlias(raw: RawAlias | undefined, context: string): AliasEntry {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing alias`);
    return Object.freeze({
        journalId: str(raw.journalId, `${context} journalId`),
        index: num(raw.index, `${context} index`),
        line: num(raw.line, `${context} line`),
        pattern: str(raw.pattern, `${context} pattern`),
        replacement: str(raw.replacement, `${context} replacement`),
        regex: raw.regex === true,
        // Absent must NOT read as forwarded: claiming hledger saw a mapping it
        // did not is the one wrong answer this whole surface exists to prevent.
        forwarded: raw.forwarded === true,
        refusal: ALIAS_REFUSALS.find((candidate) => candidate === raw.refusal) ?? null,
        refusalMessage: optStr(raw.refusalMessage, `${context} refusalMessage`),
        // Same argument, the other way: absent reads as NOT editable, so an
        // engine that stops modelling a shape cannot have it rewritten anyway.
        editable: raw.editable === true,
        lock: ALIAS_LOCKS.find((candidate) => candidate === raw.lock) ?? null,
        lockMessage: optStr(raw.lockMessage, `${context} lockMessage`),
    });
}

function decodeAliasFile(raw: RawAliasFile | undefined, context: string): AliasFile {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing file`);
    return Object.freeze({
        journalId: str(raw.journalId, `${context} journalId`),
        label: str(raw.label, `${context} label`),
        revision: str(raw.revision, `${context} revision`),
        writable: raw.writable === true,
        aliases: frozen((raw.aliases ?? []).map((alias, i) => decodeAlias(alias, `${context} aliases[${i}]`))),
    });
}

/** `GET /api/aliases` → every alias the open journal declares. */
export function decodeAliasListing(raw: unknown): AliasListing {
    const listing = raw as RawAliasListing;
    if (typeof listing !== "object" || listing === null || !Array.isArray(listing.files)) {
        throw new ApiShapeError("alias listing: expected a files array");
    }
    return Object.freeze({
        editable: listing.editable === true,
        files: frozen(listing.files.map((file, i) => decodeAliasFile(file, `alias listing files[${i}]`))),
    });
}

/** `PUT /api/aliases/{*id}` → the file it just wrote, at its new revision. */
export function decodeAliasFileResponse(raw: unknown): AliasFile {
    return decodeAliasFile(raw as RawAliasFile, "alias save");
}

interface RawAliasMove {
    moved?: {name?: unknown; account?: unknown}[];
    kept?: {name?: unknown; account?: unknown; message?: unknown}[];
}

/** `GET`/`POST /api/import/original-names` → which alias names move onto their accounts, and which stay. */
export function decodeAliasMove(raw: unknown): AliasMove {
    const move = raw as RawAliasMove | null;
    if (!Array.isArray(move?.moved) || !Array.isArray(move.kept)) throw new ApiShapeError("alias move: expected moved and kept arrays");
    const named = (alias: {name?: unknown; account?: unknown}, context: string): MovedAlias => ({
        name: str(alias.name, `${context} name`),
        account: str(alias.account, `${context} account`),
    });
    return Object.freeze({
        moved: frozen(move.moved.map((alias, i) => named(alias, `alias move moved[${i}]`))),
        kept: frozen(move.kept.map((alias, i) => ({...named(alias, `alias move kept[${i}]`), message: str(alias.message, `alias move kept[${i}] message`)}))),
    });
}

// The account editor's decoders are shared with Ledgeline Reporter.
export {
    decodeAccountFileResponse,
    decodeAccountFilesResponse,
    decodeAccountListing,
    decodeCreatedAccountsFile,
    decodeRenamePreview,
} from "#ui/accounts/decode.js";

/**
 * What the journal's aliases did to a dry run, or null when none is in force.
 *
 * Null and `{forwarded: 0, renames: []}` are different facts — "no alias
 * applies to this journal" versus "aliases applied and changed nothing here" —
 * and the screen says different things about them, so the absence is preserved
 * rather than normalised into an empty object.
 */
function decodeAliasEffect(raw: RawAliasEffect | null | undefined, context: string): AliasEffect | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({
        forwarded: num(raw.forwarded, `${context} forwarded`),
        renames: decodeRenames(raw.renames, `${context} renames`),
        cli: decodeCliParity(raw.cli, `${context} cli`),
    });
}

function decodeRenames(raw: {from?: string; to?: string}[] | undefined, context: string): readonly AliasRename[] {
    return frozen(
        (raw ?? []).map((rename, i) => Object.freeze({from: str(rename?.from, `${context}[${i}] from`), to: str(rename?.to, `${context}[${i}] to`)}))
    );
}

/**
 * Whether a command-line `hledger import` would agree with this one.
 *
 * An ABSENT `cli` decodes to "it matches", not to a thrown shape error. This is
 * an advisory section — the same call {@link decodeConvertNote} makes — and an
 * engine older than this build genuinely has nothing to say about parity, so the
 * quiet reading is the honest one. Claiming a divergence because a field was
 * missing would put a scary notice on a correct import.
 */
function decodeCliParity(raw: RawCliParity | null | undefined, context: string): CliParity {
    if (raw === undefined || raw === null) {
        return Object.freeze({
            matches: true,
            differences: frozen([]),
            confPath: null,
            confOutside: false,
            confHijackedBy: null,
            confUnforwarded: 0,
            additions: frozen([]),
            refusals: frozen([]),
            revision: "",
            writable: false,
        });
    }
    return Object.freeze({
        matches: raw.matches === true,
        differences: decodeRenames(raw.differences, `${context} differences`),
        confPath: raw.confPath ?? null,
        confOutside: raw.confOutside === true,
        confHijackedBy: raw.confHijackedBy ?? null,
        // Absent (an older engine) reads as 0, the quiet reading, for the reason above.
        confUnforwarded: raw.confUnforwarded === undefined ? 0 : num(raw.confUnforwarded, `${context} confUnforwarded`),
        additions: frozen(decodeStrings(raw.additions, `${context} additions`)),
        refusals: frozen(
            (raw.refusals ?? []).map((refusal, i) =>
                Object.freeze({
                    pattern: str(refusal?.pattern, `${context} refusals[${i}] pattern`),
                    replacement: str(refusal?.replacement, `${context} refusals[${i}] replacement`),
                    // An unknown reason decodes to null rather than throwing: the
                    // MESSAGE is the engine's own sentence and is what the screen
                    // shows, so a newer engine's new reason code must not cost the
                    // user the explanation that came with it.
                    reason: confRefusalReason(refusal?.reason),
                    message: str(refusal?.message, `${context} refusals[${i}] message`),
                })
            )
        ),
        revision: raw.revision ?? "",
        writable: raw.writable === true,
    });
}

const CONF_REFUSAL_REASONS: readonly string[] = [
    "comment",
    "replacementWhitespace",
    "replacementBackslash",
    "patternBracket",
    "patternBackslash",
    "patternSlash",
];

function confRefusalReason(raw: string | undefined): ConfRefusalReason | null {
    return raw !== undefined && CONF_REFUSAL_REASONS.includes(raw) ? (raw as ConfRefusalReason) : null;
}

/** `POST /api/import/hledger-conf` — what the one-click command-line-parity fix wrote. */
export function decodeConfWritten(raw: unknown): ConfWritten {
    const written = raw as RawConfWritten;
    return Object.freeze({
        confPath: str(written?.confPath, "hledger.conf confPath"),
        created: written?.created === true,
        added: frozen(decodeStrings(written?.added, "hledger.conf added")),
        revision: str(written?.revision, "hledger.conf revision"),
    });
}

/**
 * One `ConvertNote`, or null when this build does not know its `kind`.
 *
 * Null rather than a throw: a note is advisory and carries no echo obligation,
 * so a newer engine's new variant must not cost the user the whole import. The
 * caller counts what it dropped (`StagedFile.unknownNoteCount`) so the screen can
 * still say something was said.
 */
function decodeConvertNote(raw: RawConvertNote | undefined, context: string): ConvertNote | null {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing note`);
    switch (raw.kind) {
        case "sheetChosen":
            return Object.freeze({kind: "sheetChosen" as const, name: str(raw.name, `${context} name`), of: num(raw.of, `${context} of`)});
        case "statementChosen":
            return Object.freeze({kind: "statementChosen" as const, of: num(raw.of, `${context} of`)});
        case "datesFromSerial":
            return Object.freeze({kind: "datesFromSerial" as const, count: num(raw.count, `${context} count`)});
        case "encodingGuessed":
            return Object.freeze({kind: "encodingGuessed" as const, label: str(raw.label, `${context} label`)});
        case "delimiterSniffed":
            return Object.freeze({kind: "delimiterSniffed" as const, delimiter: str(raw.delimiter, `${context} delimiter`)});
        case "preambleSkipped":
            return Object.freeze({kind: "preambleSkipped" as const, lines: num(raw.lines, `${context} lines`)});
        case "trailerSkipped":
            return Object.freeze({kind: "trailerSkipped" as const, lines: num(raw.lines, `${context} lines`)});
        case "blankRowsDropped":
            return Object.freeze({kind: "blankRowsDropped" as const, count: num(raw.count, `${context} count`)});
        case "raggedRows":
            return Object.freeze({kind: "raggedRows" as const, count: num(raw.count, `${context} count`)});
        case "balanceMismatch":
            return Object.freeze({
                kind: "balanceMismatch" as const,
                expected: str(raw.expected, `${context} expected`),
                computed: str(raw.computed, `${context} computed`),
            });
        case "receiptsSkipped": {
            if (!Array.isArray(raw.receipts)) throw new ApiShapeError(`${context} receipts: expected an array`);
            const receipts = raw.receipts.map((receipt, i) =>
                Object.freeze({
                    label: str(receipt?.label, `${context} receipts[${i}] label`),
                    reason: str(receipt?.reason, `${context} receipts[${i}] reason`),
                })
            );
            return Object.freeze({
                kind: "receiptsSkipped" as const,
                receipts: frozen(receipts),
                more: num(raw.more, `${context} more`),
                notReceipts: num(raw.notReceipts, `${context} notReceipts`),
            });
        }
        default:
            return null;
    }
}

function decodeStagePreview(raw: RawStagePreview | undefined, context: string): StagePreview {
    if (raw === undefined || raw === null || !Array.isArray(raw.rows)) throw new ApiShapeError(`${context}: expected a rows array`);
    return Object.freeze({
        // An absent header is a headerless file, which is a different fact from
        // a header of zero columns — hence null rather than [].
        header: raw.header === undefined || raw.header === null ? null : frozen(decodeStrings(raw.header, `${context} header`)),
        rows: frozen(decodeRows(raw.rows, `${context} rows`)),
        rowCount: num(raw.rowCount, `${context} rowCount`),
        truncated: raw.truncated === true,
    });
}

function decodeStatementMeta(raw: RawStatementMeta | null | undefined, context: string): StatementMeta | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({
        accountHint: optStr(raw.accountHint, `${context} accountHint`),
        currency: optStr(raw.currency, `${context} currency`),
        // Verbatim decimal text. Never Number()'d here or anywhere downstream.
        ledgerBalance: optStr(raw.ledgerBalance, `${context} ledgerBalance`),
        balanceAsOf: optStr(raw.balanceAsOf, `${context} balanceAsOf`),
    });
}

function decodeStatementChoice(raw: RawStatementChoice | undefined, context: string): StatementChoice {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing statement`);
    return Object.freeze({
        accountHint: optStr(raw.accountHint, `${context} accountHint`),
        accountType: optStr(raw.accountType, `${context} accountType`),
        currency: optStr(raw.currency, `${context} currency`),
        ledgerBalance: optStr(raw.ledgerBalance, `${context} ledgerBalance`),
        transactions: num(raw.transactions, `${context} transactions`),
    });
}

function decodeProposedTxn(raw: RawProposedTxn | undefined, context: string): ProposedTxn {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing transaction`);
    return Object.freeze({
        date: str(raw.date, `${context} date`),
        description: str(raw.description, `${context} description`),
        postings: frozen(decodeStrings(raw.postings, `${context} postings`)),
    });
}

/** The five counts the contract carries are required; the three `Signals` extras are optional. */
function decodeSignals(raw: RawCandidateSignals | undefined, context: string): CandidateSignals {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing signals`);
    return Object.freeze({
        txns: num(raw.txns, `${context} txns`),
        postings: num(raw.postings, `${context} postings`),
        amountlessPostings: num(raw.amountlessPostings, `${context} amountlessPostings`),
        bareCommodityAmounts: num(raw.bareCommodityAmounts, `${context} bareCommodityAmounts`),
        unknownAccounts: num(raw.unknownAccounts, `${context} unknownAccounts`),
        emptyDescriptions: optNum(raw.emptyDescriptions, `${context} emptyDescriptions`),
        columnCountMatches: optBool(raw.columnCountMatches, `${context} columnCountMatches`),
        headerMatchesSource: optBool(raw.headerMatchesSource, `${context} headerMatchesSource`),
    });
}

function decodeCandidate(raw: RawRulesCandidate | undefined, context: string): RulesCandidate {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing candidate`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        label: str(raw.label, `${context} label`),
        score: num(raw.score, `${context} score`),
        signals: decodeSignals(raw.signals, `${context} signals`),
        sample: frozen((raw.sample ?? []).map((txn, i) => decodeProposedTxn(txn, `${context} sample[${i}]`))),
        // `account1`/`account2` are `skip_serializing_if = "Option::is_none"` on
        // the engine, so an absent key means the rules file declares none —
        // exactly what `optStr` reads as null. It is what the balance-assertion
        // account defaults to, and having it HERE is what removed a second
        // `/api/rules` fetch joined onto this list by id.
        account1: optStr(raw.account1, `${context} account1`),
        account2: optStr(raw.account2, `${context} account2`),
    });
}

function decodeStageDefaults(raw: RawStageDefaults | undefined, context: string): StageDefaults {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing defaults`);
    const csvPath = str(raw.csvPath, `${context} csvPath`);
    return Object.freeze({
        csvPath,
        // Absent from an older engine, where `csvPath` is the best name there is.
        uploadCsvPath: raw.uploadCsvPath === undefined ? csvPath : str(raw.uploadCsvPath, `${context} uploadCsvPath`),
        journalId: optStr(raw.journalId, `${context} journalId`),
    });
}

/** `POST /api/import/stage` → the converted file, its preview, and the rules files that fit it. */
export function decodeStagedFile(raw: unknown): StagedFile {
    const staged = raw as RawStagedFile;
    if (typeof staged !== "object" || staged === null || !Array.isArray(staged.candidates)) {
        throw new ApiShapeError("staged file: expected a candidates array");
    }
    const rawNotes = staged.notes ?? [];
    const notes = rawNotes.map((note, i) => decodeConvertNote(note, `staged file notes[${i}]`));
    return Object.freeze({
        stageId: str(staged.stageId, "staged file stageId"),
        format: str(staged.format, "staged file format"),
        preview: decodeStagePreview(staged.preview, "staged file preview"),
        statement: decodeStatementMeta(staged.statement, "staged file statement"),
        // Absent from an engine older than multi-account uploads, which only
        // ever staged one statement: nothing to choose between.
        statements: frozen((staged.statements ?? []).map((choice, i) => decodeStatementChoice(choice, `staged file statements[${i}]`))),
        statementIndex: staged.statementIndex === undefined ? 0 : num(staged.statementIndex, "staged file statementIndex"),
        notes: frozen(notes.filter((note): note is ConvertNote => note !== null)),
        unknownNoteCount: notes.filter((note) => note === null).length,
        candidates: frozen(staged.candidates.map((candidate, i) => decodeCandidate(candidate, `staged file candidates[${i}]`))),
        // Absent from an engine that cannot rank the cards again: they then
        // stay as staged, which is what they always did.
        candidatesRevision: optStr(staged.candidatesRevision, "staged file candidatesRevision"),
        defaults: decodeStageDefaults(staged.defaults, "staged file defaults"),
    });
}

function decodeStatusChange(raw: RawStatusChange | undefined, context: string): StatusChange {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing status change`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        from: str(raw.from, `${context} from`),
        to: str(raw.to, `${context} to`),
        applied: raw.applied === true,
    });
}

function decodeFieldDiff(raw: RawFieldDiff | undefined, context: string): FieldDiff {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing field diff`);
    return Object.freeze({
        field: str(raw.field, `${context} field`),
        existing: str(raw.existing, `${context} existing`),
        incoming: str(raw.incoming, `${context} incoming`),
    });
}

function decodeConflict(raw: RawConflict | undefined, context: string): Conflict {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing conflict`);
    const index = optNum(raw.index, `${context} index`);
    if (index !== null && (!Number.isSafeInteger(index) || index < 1)) throw new ApiShapeError(`${context}: invalid index ${index}`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        index,
        diffs: frozen((raw.diffs ?? []).map((diff, i) => decodeFieldDiff(diff, `${context} diffs[${i}]`))),
    });
}

function decodeQbConflict(raw: RawQbConflict | undefined, context: string): QbConflict {
    const base = decodeConflict(raw, context);
    return Object.freeze({
        ...base,
        date: optStr(raw?.date, `${context} date`) ?? "",
        description: optStr(raw?.description, `${context} description`) ?? "",
        // Absent from an older engine, which had no per-row choice to offer.
        updatable: raw?.updatable === true,
    });
}

/**
 * Nullable like `balance`/`skipped`, not required like `cliCommand`: every
 * rules file written before this field existed has nothing to say here, and
 * null is that fact rather than a decode failure.
 */
function decodeIdMatches(raw: RawIdMatches | null | undefined, context: string): IdMatches | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({
        new: num(raw.new, `${context} new`),
        unchanged: num(raw.unchanged, `${context} unchanged`),
        statusChanged: frozen((raw.statusChanged ?? []).map((change, i) => decodeStatusChange(change, `${context} statusChanged[${i}]`))),
        statusChangedTotal: num(raw.statusChangedTotal, `${context} statusChangedTotal`),
        conflicting: frozen((raw.conflicting ?? []).map((conflict, i) => decodeConflict(conflict, `${context} conflicting[${i}]`))),
        conflictingTotal: num(raw.conflictingTotal, `${context} conflictingTotal`),
        fill: decodeRowFill(raw.fill, `${context} fill`),
    });
}

function decodeFillCounts(raw: Readonly<Record<string, unknown>>, context: string): FillCounts {
    return {
        entries: num(raw.entries, `${context} entries`),
        notes: num(raw.notes, `${context} notes`),
        checkNumbers: num(raw.checkNumbers, `${context} checkNumbers`),
        classes: num(raw.classes, `${context} classes`),
        tags: num(raw.tags, `${context} tags`),
        kept: num(raw.kept, `${context} kept`),
        notEditable: num(raw.notEditable, `${context} notEditable`),
    };
}

const DETAIL_KINDS: readonly FoundDetail["kind"][] = ["note", "check-number", "class", "tag"];

function decodeFoundEntry(raw: unknown, context: string): FoundEntry {
    const entry = qbObject(raw, context);
    const details = (value: unknown, at: string): readonly FoundDetail[] =>
        frozen(
            qbArray(value, at).map((item, i) => {
                const detail = qbObject(item, `${at}[${i}]`);
                return Object.freeze({
                    kind: decodeEnum(DETAIL_KINDS, detail.kind as string, `${at}[${i}] kind`),
                    text: str(detail.text, `${at}[${i}] text`),
                    account: optStr(detail.account, `${at}[${i}] account`),
                });
            })
        );
    return Object.freeze({
        index: num(entry.index, `${context} index`),
        date: str(entry.date, `${context} date`),
        description: optStr(entry.description, `${context} description`) ?? "",
        added: details(entry.added, `${context} added`),
        kept: details(entry.kept, `${context} kept`),
        editable: entry.editable === true,
    });
}

function decodeRowFill(raw: unknown, context: string): IdMatches["fill"] {
    if (raw === undefined || raw === null) return null;
    const fill = qbObject(raw, context);
    return Object.freeze({
        ...decodeFillCounts(fill, context),
        list: frozen(qbArray(fill.list, `${context} list`).map((item, i) => decodeFoundEntry(item, `${context} list[${i}]`))),
    });
}

/** What filling in changes in a whole-book export's entries and accounts, or null when nothing says. */
function decodeBookFill(raw: unknown, context: string): BookFill | null {
    if (raw === undefined || raw === null) return null;
    const fill = qbObject(raw, context);
    return Object.freeze({
        ...decodeFillCounts(fill, context),
        accounts: num(fill.accounts, `${context} accounts`),
        marked: num(fill.marked, `${context} marked`),
        ...decodeQbReconciled(fill, context),
    });
}

/** `POST …/details` → one page of the entries that are missing something. */
export function decodeFoundPage(raw: unknown): FoundPage {
    const page = qbObject(raw, "details");
    return Object.freeze({
        total: num(page.total, "details total"),
        entries: frozen(qbArray(page.entries, "details entries").map((item, i) => decodeFoundEntry(item, `details entries[${i}]`))),
        accounts: frozen(
            qbArray(page.accounts, "details accounts").map((item, i) => {
                const at = `details accounts[${i}]`;
                const account = qbObject(item, at);
                return Object.freeze({
                    account: str(account.account, `${at} account`),
                    note: optStr(account.note, `${at} note`),
                    tags: frozen(decodeStrings(qbArray(account.tags, `${at} tags`), `${at} tags`)),
                });
            })
        ),
    });
}

const ALIKE = ["payee", "date", "amount", "transfer"] as const;

function decodeSimilar(raw: unknown, context: string): readonly SimilarEntry[] {
    return frozen(
        qbArray(raw, context).map((item, i) => {
            const at = `${context}[${i}]`;
            const entry = qbObject(item, at);
            const existing = qbObject(entry.existing, `${at} existing`);
            const side = (from: typeof entry, context: string) => ({
                date: str(from.date, `${context} date`),
                description: optStr(from.description, `${context} description`) ?? "",
                amount: str(from.amount, `${context} amount`),
            });
            return Object.freeze({
                id: str(entry.id, `${at} id`),
                ...side(entry, at),
                account: str(entry.account, `${at} account`),
                existing: Object.freeze({index: num(existing.index, `${at} existing index`), ...side(existing, `${at} existing`)}),
                same: frozen(qbArray(entry.same, `${at} same`).map((part, n) => decodeEnum(ALIKE, part as string, `${at} same[${n}]`))),
                replaces: entry.replaces === true,
                leftOut: entry.leftOut === true,
                ifSame: optStr(entry.ifSame, `${at} ifSame`) ?? "",
            });
        })
    );
}

/** `POST …/similar` → one page of the new entries that look like ones held already. */
export function decodeSimilarPage(raw: unknown): SimilarPage {
    const page = qbObject(raw, "similar");
    return Object.freeze({total: num(page.total, "similar total"), entries: decodeSimilar(page.entries, "similar entries")});
}

function decodeBalanceCheck(raw: RawBalanceCheck | null | undefined, context: string): BalanceCheck | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({
        statement: str(raw.statement, `${context} statement`),
        computed: str(raw.computed, `${context} computed`),
        // `matches` is the ENGINE's verdict. Nothing on this side re-derives
        // it from the two strings.
        matches: raw.matches === true,
        // Null when the engine could not subtract the two — a multi-commodity
        // balance has no single gap to report. The mismatch is still a fact.
        difference: optStr(raw.difference, `${context} difference`),
        date: optStr(raw.date, `${context} date`),
        note: optStr(raw.note, `${context} note`),
    });
}

/** `records.skippedByRules`: how many CSV records the rules file dropped, or null (absent from an older engine). */
function skippedByRules(records: unknown): number | null {
    if (typeof records !== "object" || records === null) return null;
    const value = (records as {skippedByRules?: unknown}).skippedByRules;
    return value === undefined || value === null ? null : num(value, "dry run records skippedByRules");
}

/**
 * `POST /api/import/rules-revision`: the dry run's rules token and the
 * candidate cards' token, each null when the engine has none for that stage
 * (or, for `rulesRevision`, for that rules file, or when none was asked about).
 * `candidatesRevision` is absent, and so null, from an engine that predates it.
 */
export function decodeRulesRevision(raw: unknown): RulesRevisions {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError("rules revision: expected an object");
    const answer = raw as {rulesRevision?: unknown; candidatesRevision?: unknown};
    return Object.freeze({
        rulesRevision: optStr(answer.rulesRevision, "rules revision"),
        candidatesRevision: optStr(answer.candidatesRevision, "rules revision candidatesRevision"),
    });
}

/**
 * `POST /api/import/candidates`: the stage's candidate cards ranked again, or
 * `candidates: null` when the `since` revision was still current and nothing
 * was ranked.
 */
export function decodeCandidatesRefresh(raw: unknown): CandidatesRefresh {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError("candidates: expected an object");
    const answer = raw as {candidates?: unknown; candidatesRevision?: unknown};
    let candidates: readonly RulesCandidate[] | null = null;
    if (answer.candidates !== null && answer.candidates !== undefined) {
        if (!Array.isArray(answer.candidates)) throw new ApiShapeError("candidates: expected a candidates array or null");
        candidates = frozen((answer.candidates as RawRulesCandidate[]).map((candidate, i) => decodeCandidate(candidate, `candidates[${i}]`)));
    }
    return Object.freeze({candidates, candidatesRevision: str(answer.candidatesRevision, "candidates candidatesRevision")});
}

/**
 * `POST /api/import/dry-run` → what hledger would write, or why it would not.
 *
 * `ok: false` is a VALUE, not a transport error: hledger's stderr is the most
 * useful thing on the screen (it echoes the offending CSV record), so it is
 * carried through to be rendered verbatim rather than thrown.
 */
export function decodeDryRun(raw: unknown): DryRunResult {
    const run = raw as RawDryRun;
    if (typeof run !== "object" || run === null || typeof run.ok !== "boolean") {
        throw new ApiShapeError("dry run: expected an ok flag");
    }
    const rulesRevision = optStr(run.rulesRevision, "dry run rulesRevision");
    if (!run.ok) return Object.freeze({ok: false as const, stderr: str(run.stderr, "dry run stderr"), rulesRevision});
    const txns = decodeStagedTxns(run.txns, "dry run txns", decodeCsvStagedTxn);
    return Object.freeze({
        ok: true as const,
        entries: str(run.entries, "dry run entries"),
        count: num(run.count, "dry run count"),
        status: str(run.status, "dry run status"),
        skipped:
            run.skipped === undefined || run.skipped === null
                ? null
                : Object.freeze({olderThan: str(run.skipped.olderThan, "dry run skipped olderThan"), count: num(run.skipped.count, "dry run skipped count")}),
        balance: decodeBalanceCheck(run.balance, "dry run balance"),
        aliases: decodeAliasEffect(run.aliases, "dry run aliases"),
        cliCommand: str(run.cliCommand, "dry run cliCommand"),
        idMatches: decodeIdMatches(run.idMatches, "dry run idMatches"),
        txns,
        records: decodeStagedRecords(run.records, "dry run records", txns.length),
        overrides: optNum(run.overrides, "dry run overrides") ?? 0,
        cliNote: optStr(run.cliNote, "dry run cliNote"),
        rulesRevision,
        idMatchingUnavailable: optStr(run.idMatchingUnavailable, "dry run idMatchingUnavailable"),
        reviewUnavailable: optStr(run.reviewUnavailable, "dry run reviewUnavailable"),
        skippedByRules: skippedByRules(run.records),
        arrival: decodeArrival(run.arrival, "dry run arrival"),
        corrected: decodeCorrected(run.corrected, "dry run corrected"),
        refused: optStr(run.refused, "dry run refused"),
    });
}

/** The reconciled periods an import corrects. Absent from an engine that doesn't say. */
function decodeCorrected(raw: unknown, context: string): readonly CorrectedPeriod[] {
    return frozen(
        qbArray(raw, context).map((item, i) => {
            const at = `${context}[${i}]`;
            const period = qbObject(item, at);
            return Object.freeze({
                account: str(period.account, `${at} account`),
                date: str(period.date, `${at} date`),
                message: str(period.message, `${at} message`),
            });
        })
    );
}

function decodeSortMove(raw: RawSortMove | undefined, context: string): SortMove {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing move`);
    return Object.freeze({
        date: str(raw.date, `${context} date`),
        description: str(raw.description, `${context} description`),
        fromLine: num(raw.fromLine, `${context} fromLine`),
        toLine: num(raw.toLine, `${context} toLine`),
    });
}

/** Absent ordering = nothing was imported (the Save-CSV-only path), which is vacuously in order. */
function decodeOrdering(raw: RawOrdering | null | undefined, context: string): OrderingReport {
    if (raw === undefined || raw === null) return Object.freeze({inOrder: true, moves: frozen([]), sorted: 0});
    return Object.freeze({
        inOrder: raw.inOrder === true,
        moves: frozen((raw.moves ?? []).map((move, i) => decodeSortMove(move, `${context} moves[${i}]`))),
        // Absent from an engine older than `autoSortJournal`: nothing was sorted.
        sorted: optNum(raw.sorted, `${context} sorted`) ?? 0,
    });
}

/** `POST /api/import/commit` → what was written. */
export function decodeCommitResult(raw: unknown): CommitResult {
    const result = raw as RawCommitResult;
    if (typeof result !== "object" || result === null) throw new ApiShapeError("commit result: expected an object");
    return Object.freeze({
        csvWritten: str(result.csvWritten, "commit result csvWritten"),
        // Null on the Save-CSV-only path: no rules file was chosen, so no
        // `hledger import` ran and no journal was touched.
        journalWritten: optStr(result.journalWritten, "commit result journalWritten"),
        imported: optNum(result.imported, "commit result imported") ?? 0,
        ordering: decodeOrdering(result.ordering, "commit result ordering"),
        idMatches: decodeIdMatches(result.idMatches, "commit result idMatches"),
        overrides: optNum(result.overrides, "commit result overrides") ?? 0,
        journalEdited: optNum(result.journalEdited, "commit result journalEdited") ?? 0,
        arrival: decodeArrival(result.arrival, "commit result arrival"),
        corrected: decodeCorrected(result.corrected, "commit result corrected"),
        arrivalFailed: optStr(result.arrivalFailed, "commit result arrivalFailed"),
    });
}

/** `POST /api/import/sort` → how many transactions the confirmed re-sort moved. */
export function decodeSortResult(raw: unknown): SortResult {
    const result = raw as RawSortResult;
    if (typeof result !== "object" || result === null) throw new ApiShapeError("sort result: expected an object");
    return Object.freeze({
        moved: num(result.moved, "sort result moved"),
    });
}

// ---------------------------------------------------------------------------
// QuickBooks Online Journal import (qb_journal_api.rs)
// ---------------------------------------------------------------------------

/**
 * `WireQbIdMatches` — REQUIRED, unlike {@link decodeIdMatches}'s nullable copy:
 * `WireQbCommit.idMatches` is unconditional on the wire (only the preview's is
 * `Option`, handled separately by `decodeOptQbIdMatches`), so an absent value
 * here is a broken contract rather than "an older engine has nothing to say".
 */
function decodeQbIdMatches(raw: RawQbIdMatches | undefined, context: string): QbIdMatches {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing idMatches`);
    return Object.freeze({
        new: num(raw.new, `${context} new`),
        unchanged: num(raw.unchanged, `${context} unchanged`),
        conflicting: frozen((raw.conflicting ?? []).map((conflict, i) => decodeQbConflict(conflict, `${context} conflicting[${i}]`))),
        conflictingTotal: num(raw.conflictingTotal, `${context} conflictingTotal`),
    });
}

/** The preview's copy: null while any account is unmapped (nothing was built, so nothing was classified). */
function decodeOptQbIdMatches(raw: RawQbIdMatches | null | undefined, context: string): QbIdMatches | null {
    return raw === null || raw === undefined ? null : decodeQbIdMatches(raw, context);
}

function decodeQbDateFormat(raw: RawQbDateFormat | undefined, context: string): QbDateFormat {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing dateFormat`);
    return Object.freeze({format: str(raw.format, `${context} format`), ambiguous: raw.ambiguous === true});
}

function decodeQbSample(raw: RawQbSample | undefined, context: string): QbSample {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing transaction`);
    return Object.freeze({
        id: str(raw.id, `${context} id`),
        date: str(raw.date, `${context} date`),
        description: str(raw.description, `${context} description`),
        postings: frozen(decodeStrings(raw.postings, `${context} postings`)),
    });
}

const QB_NAME_MODES: readonly QbNameMode[] = ["rename", "keep"];
const QB_TYPE_SOURCES: readonly QbTypeSource[] = ["list", "number", "sign", "children"];

function qbObject(raw: unknown, context: string): Record<string, unknown> {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an object`);
    return raw as Record<string, unknown>;
}

function qbArray(raw: unknown, context: string): unknown[] {
    if (raw === undefined || raw === null) return [];
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return raw;
}

function decodeQbTags(raw: unknown, context: string): readonly QbTag[] {
    return frozen(
        qbArray(raw, context).map((item, i) => {
            const tag = qbObject(item, `${context}[${i}]`);
            return Object.freeze({name: str(tag.name, `${context}[${i}] name`), value: str(tag.value, `${context}[${i}] value`)});
        })
    );
}

function decodeQbMode(raw: unknown, context: string): QbNameMode {
    return raw === undefined || raw === null ? "rename" : decodeEnum(QB_NAME_MODES, raw as string, context);
}

function decodeQbAccountList(raw: unknown, context: string): QbAccountListFit | null {
    if (raw === undefined || raw === null) return null;
    const list = qbObject(raw, context);
    return Object.freeze({
        fileName: str(list.fileName, `${context} fileName`),
        accounts: num(list.accounts, `${context} accounts`),
        unused: frozen(decodeStrings(qbArray(list.unused, `${context} unused`), `${context} unused`)),
        missing: frozen(decodeStrings(qbArray(list.missing, `${context} missing`), `${context} missing`)),
    });
}

function decodeQbKeepAccount(raw: unknown, context: string): QbKeepAccount {
    const account = qbObject(raw, context);
    return Object.freeze({
        source: str(account.source, `${context} source`),
        name: str(account.name, `${context} name`),
        parentOnly: account.parentOnly === true,
        type: optStr(account.type, `${context} type`),
        typeSource:
            account.typeSource === undefined || account.typeSource === null
                ? null
                : decodeEnum(QB_TYPE_SOURCES, account.typeSource as string, `${context} typeSource`),
        qbType: optStr(account.qbType, `${context} qbType`),
        detailType: optStr(account.detailType, `${context} detailType`),
        tags: decodeQbTags(account.tags, `${context} tags`),
        note: optStr(account.note, `${context} note`) ?? "",
    });
}

function decodeQbKeepDeclared(raw: unknown, context: string): QbKeepDeclared {
    const account = qbObject(raw, context);
    return Object.freeze({
        source: str(account.source, `${context} source`),
        name: str(account.name, `${context} name`),
        addTags: decodeQbTags(account.addTags, `${context} addTags`),
        differs: optStr(account.differs, `${context} differs`),
    });
}

function decodeQbKeep(raw: unknown, context: string): QbKeepPlan | null {
    if (raw === undefined || raw === null) return null;
    const keep = qbObject(raw, context);
    return Object.freeze({
        accounts: frozen(qbArray(keep.accounts, `${context} accounts`).map((item, i) => decodeQbKeepAccount(item, `${context} accounts[${i}]`))),
        declared: frozen(qbArray(keep.declared, `${context} declared`).map((item, i) => decodeQbKeepDeclared(item, `${context} declared[${i}]`))),
        aliased: optNum(keep.aliased, `${context} aliased`) ?? 0,
        sanitized: frozen(
            qbArray(keep.sanitized, `${context} sanitized`).map((item, i) => {
                const pair = qbObject(item, `${context} sanitized[${i}]`);
                return Object.freeze({from: str(pair.from, `${context} sanitized[${i}] from`), to: str(pair.to, `${context} sanitized[${i}] to`)});
            })
        ),
    });
}

function decodeQbListTypes(raw: unknown, context: string): Readonly<Record<string, QbListType>> {
    if (raw === undefined || raw === null) return Object.freeze({});
    const entries = Object.entries(qbObject(raw, context)).map(([source, item]) => {
        const listed = qbObject(item, `${context}[${source}]`);
        const decoded: QbListType = Object.freeze({
            type: str(listed.type, `${context}[${source}] type`),
            qbType: str(listed.qbType, `${context}[${source}] qbType`),
            detailType: optStr(listed.detailType, `${context}[${source}] detailType`),
            tags: decodeQbTags(listed.tags, `${context}[${source}] tags`),
            note: optStr(listed.note, `${context}[${source}] note`) ?? "",
        });
        return [source, decoded] as const;
    });
    return Object.freeze(Object.fromEntries(entries));
}

/** The records an export holds that can't be read: on the preview and on the commit's answer. */
function decodeQbProblems(raw: {problemCount?: number; problems?: unknown}, context: string): Pick<QbPreview, "problemCount" | "problems"> {
    return {
        problemCount: optNum(raw.problemCount, `${context} problemCount`) ?? 0,
        problems: frozen(
            (raw.problems === undefined ? [] : qbArray(raw.problems, `${context} problems`)).map((item, i) => {
                const problem = qbObject(item, `${context} problems[${i}]`);
                return Object.freeze({
                    // Absent from an engine that takes no fixes: the line is as good a name.
                    id: optStr(problem.id, `${context} problems[${i}] id`) ?? `line ${String(problem.line)}`,
                    line: num(problem.line, `${context} problems[${i}] line`),
                    account: optStr(problem.account, `${context} problems[${i}] account`),
                    text: str(problem.text, `${context} problems[${i}] text`),
                    reason: str(problem.reason, `${context} problems[${i}] reason`),
                    fix: problem.fix === "date" || problem.fix === "amount" ? problem.fix : null,
                    amount: optStr(problem.amount, `${context} problems[${i}] amount`),
                    reconciled: problem.reconciled === true,
                });
            })
        ),
    };
}

/** What an export says is reconciled: each account's, and the marks that are not kept. */
function decodeQbReconciled(raw: {reconciled?: unknown; reconciledNotes?: unknown}, context: string): Pick<QbPreview, "reconciled" | "reconciledNotes"> {
    const notes = raw.reconciledNotes === undefined ? [] : qbArray(raw.reconciledNotes, `${context} reconciledNotes`);
    return {
        reconciled: frozen(
            qbArray(raw.reconciled, `${context} reconciled`).map((item, i) => {
                const at = `${context} reconciled[${i}]`;
                const account = qbObject(item, at);
                return Object.freeze({
                    account: optStr(account.account, `${at} account`) ?? "",
                    sources: frozen(decodeStrings(qbArray(account.sources, `${at} sources`), `${at} sources`)),
                    through: optStr(account.through, `${at} through`),
                    balance: optStr(account.balance, `${at} balance`),
                    message: str(account.message, `${at} message`),
                });
            })
        ),
        reconciledNotes: frozen(decodeStrings(notes, `${context} reconciledNotes`)),
    };
}

const SOURCE_KINDS: readonly SourceKind[] = [
    "bank",
    "cash",
    "credit-card",
    "other-asset",
    "other-liability",
    "investment",
    "tracked",
    "income",
    "expense",
    "equity",
    "opening-balance",
    "adjustment",
    "transfers",
    "no-category",
];

function decodeBookSource(raw: unknown, context: string): BookSource {
    const source = qbObject(raw, context);
    const check = source.check === undefined || source.check === null ? null : qbObject(source.check, `${context} check`);
    const statement = source.statement === undefined || source.statement === null ? null : qbObject(source.statement, `${context} statement`);
    return Object.freeze({
        name: str(source.name, `${context} name`),
        role:
            source.role === undefined || source.role === null
                ? null
                : decodeEnum(["account", "transfer-target", "category", "derived"] as const, source.role as string, `${context} role`),
        kind: source.kind === undefined || source.kind === null ? null : decodeEnum(SOURCE_KINDS, source.kind as string, `${context} kind`),
        group: decodeEnum(["accounts", "check", "sure"] as const, source.group as string, `${context} group`),
        check: check === null ? null : Object.freeze({reason: str(check.reason, `${context} reason`), message: str(check.message, `${context} message`)}),
        description: optStr(source.description, `${context} description`),
        entries: num(source.entries, `${context} entries`),
        firstDate: optStr(source.firstDate, `${context} firstDate`) ?? "",
        lastDate: optStr(source.lastDate, `${context} lastDate`) ?? "",
        total: optStr(source.total, `${context} total`),
        account: optStr(source.account, `${context} account`),
        answeredBy: optStr(source.answeredBy, `${context} answeredBy`),
        statement:
            statement === null
                ? null
                : Object.freeze({date: str(statement.date, `${context} statement date`), balance: str(statement.balance, `${context} statement balance`)}),
    });
}

/** `GET …/examples?name=` → a few entries that use one name, newest first. */
export function decodeSourceExamples(raw: unknown): readonly SourceExample[] {
    const answer = qbObject(raw, "examples");
    return frozen(
        qbArray(answer.examples, "examples").map((item, i) => {
            const at = `examples[${i}]`;
            const example = qbObject(item, at);
            return Object.freeze({
                date: str(example.date, `${at} date`),
                payee: optStr(example.payee, `${at} payee`) ?? "",
                memo: optStr(example.memo, `${at} memo`),
                number: optStr(example.number, `${at} number`),
                amount: optStr(example.amount, `${at} amount`),
                others: frozen(decodeStrings(qbArray(example.others, `${at} others`), `${at} others`)),
            });
        })
    );
}

/** `GET …/problems?offset=` → one page of the records that can't be read. */
export function decodeQbProblemPage(raw: unknown): Pick<QbPreview, "problemCount" | "problems"> {
    return Object.freeze(decodeQbProblems(qbObject(raw, "problems"), "problems"));
}

const ARRIVAL_PARTS: readonly ArrivalPart[] = ["transaction", "note", "check-number", "class", "line"];

function decodeTally(raw: unknown, context: string): ArrivalTally {
    const tally = qbObject(raw, context);
    return Object.freeze({
        inFile: num(tally.inFile, `${context} inFile`),
        inBooks: num(tally.inBooks, `${context} inBooks`),
        joined: num(tally.joined, `${context} joined`),
        matched: optNum(tally.matched as number | undefined, `${context} matched`) ?? 0,
        skipped: num(tally.skipped, `${context} skipped`),
        missing: num(tally.missing, `${context} missing`),
    });
}

const ARRIVAL_WHYS = ["twice", "one-sided", "category", "left-out", "lost", "again", "other", "outside", "unsure"] as const;

function decodeArrivalSum(raw: unknown, at: string): ArrivalSum {
    const sum = qbObject(raw, at);
    return Object.freeze({
        names: frozen(decodeStrings(qbArray(sum.names, `${at} names`), `${at} names`)),
        account: str(sum.account, `${at} account`),
        inFile: str(sum.inFile, `${at} inFile`),
        inBooks: str(sum.inBooks, `${at} inBooks`),
        difference: optStr(sum.difference, `${at} difference`) ?? null,
        isKnown: sum.isKnown === true,
        records: frozen(
            qbArray(sum.records, `${at} records`).map((item, i) => {
                const here = `${at} records[${i}]`;
                const odd = qbObject(item, here);
                return Object.freeze({
                    line: optNum(odd.line as number | null | undefined, `${here} line`) ?? null,
                    date: optStr(odd.date, `${here} date`) ?? "",
                    payee: optStr(odd.payee, `${here} payee`) ?? "",
                    amount: str(odd.amount, `${here} amount`),
                    why: decodeEnum(ARRIVAL_WHYS, odd.why as string, `${here} why`),
                });
            })
        ),
        recordsTotal: num(sum.recordsTotal, `${at} recordsTotal`),
        fromStart: sum.fromStart === true,
        message: optStr(sum.message, `${at} message`) ?? "",
    });
}

/** The comparison of a file's own lines with the journal, or null when there is none. */
function decodeArrival(raw: unknown, context: string): Arrival | null {
    if (raw === undefined || raw === null) return null;
    const check = qbObject(raw, context);
    return Object.freeze({
        transactions: decodeTally(check.transactions, `${context} transactions`),
        notes: decodeTally(check.notes, `${context} notes`),
        checkNumbers: decodeTally(check.checkNumbers, `${context} checkNumbers`),
        classes: decodeTally(check.classes, `${context} classes`),
        missing: frozen(
            qbArray(check.missing, `${context} missing`).map((item, i) => {
                const at = `${context} missing[${i}]`;
                const missing = qbObject(item, at);
                return Object.freeze({
                    part: decodeEnum(ARRIVAL_PARTS, missing.part as string, `${at} part`),
                    line: num(missing.line, `${at} line`),
                    text: optStr(missing.text, `${at} text`) ?? "",
                    date: optStr(missing.date, `${at} date`) ?? "",
                    payee: optStr(missing.payee, `${at} payee`) ?? "",
                    earlier: missing.earlier === true,
                });
            })
        ),
        missingTotal: num(check.missingTotal, `${context} missingTotal`),
        missingEarlier: num(check.missingEarlier, `${context} missingEarlier`),
        leftOut: frozen(
            qbArray(check.leftOut, `${context} leftOut`).map((item, i) => {
                const at = `${context} leftOut[${i}]`;
                const left = qbObject(item, at);
                return Object.freeze({
                    section: str(left.section, `${at} section`),
                    code: optStr(left.code, `${at} code`) ?? "",
                    lines: frozen(qbArray(left.lines, `${at} lines`).map((line, n) => num(line as number, `${at} lines[${n}]`))),
                    reason: str(left.reason, `${at} reason`),
                });
            })
        ),
        balances: frozen(
            (check.balances === undefined ? [] : qbArray(check.balances, `${context} balances`)).map((sum, i) =>
                decodeArrivalSum(sum, `${context} balances[${i}]`)
            )
        ),
    });
}

function decodeBookBalance(raw: unknown, context: string): BookBalance {
    const balance = qbObject(raw, context);
    return Object.freeze({
        names: frozen(decodeStrings(qbArray(balance.names, `${context} names`), `${context} names`)),
        account: str(balance.account, `${context} account`),
        balance: str(balance.balance, `${context} balance`),
        cashOnly: balance.cashOnly === true,
    });
}

/** `POST /api/import/qb-journal/{stageId}/preview` → the parsed groups and which accounts are still unmapped. */
export function decodeQbPreview(raw: unknown): QbPreview {
    const preview = raw as RawQbPreview;
    if (typeof preview !== "object" || preview === null) throw new ApiShapeError("qb preview: expected an object");
    return Object.freeze({
        stageId: str(preview.stageId, "qb preview stageId"),
        mode: decodeQbMode(preview.mode, "qb preview mode"),
        defaultMode: decodeQbMode(preview.defaultMode, "qb preview defaultMode"),
        canKeep: preview.canKeep === true,
        accountList: decodeQbAccountList(preview.accountList, "qb preview accountList"),
        keep: decodeQbKeep(preview.keep, "qb preview keep"),
        listTypes: decodeQbListTypes(preview.listTypes, "qb preview listTypes"),
        source: optStr(preview.source, "qb preview source") ?? "quickbooks-journal",
        sourceLabel: optStr(preview.sourceLabel, "qb preview sourceLabel") ?? "QuickBooks",
        transactionCount: num(preview.transactionCount, "qb preview transactionCount"),
        postingCount: num(preview.postingCount, "qb preview postingCount"),
        dateFormat: decodeQbDateFormat(preview.dateFormat, "qb preview dateFormat"),
        unmappedAccounts: frozen(decodeStrings(preview.unmappedAccounts, "qb preview unmappedAccounts")),
        suggestedAccounts: decodeStringRecord(preview.suggestedAccounts, "qb preview suggestedAccounts"),
        sample: frozen((preview.sample ?? []).map((txn, i) => decodeQbSample(txn, `qb preview sample[${i}]`))),
        idMatches: decodeOptQbIdMatches(preview.idMatches, "qb preview idMatches"),
        review: decodeQbReviewCounts(preview.review, "qb preview review"),
        ...decodeQbProblems(preview, "qb preview"),
        ...decodeQbReconciled(preview, "qb preview"),
        sources: frozen(qbArray(preview.sources, "qb preview sources").map((item, i) => decodeBookSource(item, `qb preview sources[${i}]`))),
        arrival: decodeArrival(preview.arrival, "qb preview arrival"),
        fill: decodeBookFill(preview.fill, "qb preview fill"),
        similar: optNum(preview.similar, "qb preview similar") ?? 0,
        refused: optStr(preview.refused, "qb preview refused"),
    });
}

function decodeQbReviewCounts(raw: RawQbPreview["review"], context: string): QbReviewCounts | null {
    if (raw === undefined || raw === null) return null;
    return Object.freeze({all: num(raw.all, `${context} all`), unknown: num(raw.unknown, `${context} unknown`)});
}

/** `POST /api/import/qb-journal/{stageId}/entries` → one page of the built entries, as review cards. */
export function decodeQbEntries(raw: unknown): QbEntries {
    const page = raw as {total?: number; entries?: unknown};
    if (typeof page !== "object" || page === null) throw new ApiShapeError("qb entries: expected an object");
    return Object.freeze({total: num(page.total, "qb entries total"), entries: decodeStagedTxns(page.entries, "qb entries", decodeQbStagedTxn)});
}

function decodeQbFileOrdering(raw: RawQbFileOrdering | undefined, context: string): QbFileOrdering {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing file ordering`);
    return Object.freeze({
        journalId: str(raw.journalId, `${context} journalId`),
        inOrder: raw.inOrder === true,
        moves: frozen((raw.moves ?? []).map((move, i) => decodeSortMove(move, `${context} moves[${i}]`))),
    });
}

function decodeQbOrdering(raw: RawQbOrdering | undefined, context: string): QbOrdering {
    if (raw === undefined || raw === null) throw new ApiShapeError(`${context}: missing ordering`);
    return Object.freeze({
        inOrder: raw.inOrder === true,
        files: frozen((raw.files ?? []).map((file, i) => decodeQbFileOrdering(file, `${context} files[${i}]`))),
        sorted: optNum(raw.sorted, `${context} sorted`) ?? 0,
    });
}

/** `POST /api/import/qb-journal/commit` → what was written. */
export function decodeQbCommitResult(raw: unknown): QbCommitResult {
    const result = raw as RawQbCommitResult;
    if (typeof result !== "object" || result === null) throw new ApiShapeError("qb commit result: expected an object");
    return Object.freeze({
        imported: num(result.imported, "qb commit result imported"),
        updated: num(result.updated, "qb commit result updated"),
        updatedIds: frozen(result.updatedIds === undefined ? [] : decodeStrings(result.updatedIds, "qb commit result updatedIds")),
        idMatches: decodeQbIdMatches(result.idMatches, "qb commit result idMatches"),
        ordering: decodeQbOrdering(result.ordering, "qb commit result ordering"),
        ...decodeQbProblems(result, "qb commit result"),
        ...decodeQbReconciled(result, "qb commit result"),
        arrival: decodeArrival(result.arrival, "qb commit result arrival"),
        arrivalFailed: optStr(result.arrivalFailed, "qb commit result arrivalFailed"),
        balances: frozen(qbArray(result.balances, "qb commit result balances").map((item, i) => decodeBookBalance(item, `qb commit result balances[${i}]`))),
        overrides: optNum(result.overrides, "qb commit result overrides") ?? 0,
        journalEdited: optNum(result.journalEdited, "qb commit result journalEdited") ?? 0,
        filled: decodeBookFill(result.filled, "qb commit result filled"),
        same: optNum(result.same, "qb commit result same") ?? 0,
        leftOut: decodeSimilar(result.leftOut, "qb commit result leftOut"),
    });
}

// ---------------------------------------------------------------------------
// Journal identity (which ledger is on screen)
// ---------------------------------------------------------------------------

/** Why the journal could not be re-read after it changed on disk. */
export interface ReloadError {
    /** What is wrong, without the file and line. */
    message: string;
    /** The file it is in, from the journal's folder; null when the failure names none. */
    file: string | null;
    line: number | null;
}

/**
 * Which journal the engine has open, as the app bar labels it, plus the
 * whole-journal display metadata every screen needs without walking the
 * transactions. The engine computes all of it; see
 * `wire::journal_to_info` and `ledgeline_core::journal_meta`.
 */
export interface JournalInfo {
    /** Display title (the journal's first-line comment, else its folder name); null when the engine derived none. */
    title: string | null;
    /** The BARE filename of the main journal file — never a path. */
    file: string | null;
    /** Display styles the journal declares (`commodity`/`D` directives), by symbol; empty when none. */
    commodityStyles: CommodityStyles;
    /**
     * The style report TOTALS format with, per posted commodity: the first
     * posting's (declared) style with its precision raised to the widest amount
     * written. Absent commodity → fall back to `DEFAULT_AMOUNT_STYLE`.
     */
    reportStyles: CommodityStyles;
    /** The journal's most-posted commodity ("$" for an empty journal) — the one "which commodity" rule. */
    dominantCommodity: string;
    /**
     * The posted commodities that are money (currencies by glyph or code, and
     * symbols a `currency:` tag declares), as the engine tells them: what a
     * chart of one commodity leads with (`leadCommodity`). Empty from an older
     * engine, and then a chart draws the commodity most figures are in.
     */
    money: ReadonlySet<string>;
    txnCount: number;
    /** Earliest / latest primary transaction date; null exactly when `txnCount` is 0. */
    firstDate: ISODate | null;
    lastDate: ISODate | null;
    /** Every account the journal knows, as the engine classified it. */
    accounts: AccountClasses;
    /** This snapshot's identity (its ETag's opaque value). Compare for equality only. */
    generation: string;
    /**
     * Files the journal reads from OUTSIDE its main folder (issue #157), as the
     * journal wrote them relative to that folder (`../shared/rules.journal`),
     * the in-folder name of a symlink that leads out, or an absolute path.
     * Empty when everything is inside the folder (or the engine predates it).
     */
    outsideFiles: readonly string[];
    /** Some account has been matched to a statement, so a change is checked against it before it is saved. */
    reconciled: boolean;
    /** Why the engine couldn't re-read the changed journal, so this is still the one from before; null when it could. */
    reloadError: ReloadError | null;
    /**
     * Every account with an effective `closed:` date (its own or a
     * parent's), as account → YYYY-MM-DD. After the date the entry pickers
     * leave it out. Empty from an older engine.
     */
    closedAccounts: ReadonlyMap<string, string>;
}

const ACCOUNT_TYPES: readonly AccountType[] = ["asset", "liability", "equity", "revenue", "expense", "cash", "conversion", "gain"];
const TERMS: readonly BsTerm[] = ["current", "noncurrent"];

/** `/api/journal`'s `accounts` → a map. Strict: a classification is what every report filters on. */
function decodeAccountClasses(raw: unknown): AccountClasses {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError("journal info accounts: expected an object");
    const classes = new Map<string, AccountClass>();
    for (const [name, value] of Object.entries(raw)) {
        const context = `journal info account "${name}"`;
        if (typeof value !== "object" || value === null) throw new ApiShapeError(`${context}: expected an object`);
        const entry = value as {type?: unknown; typeDeclared?: unknown; term?: unknown; termGuessed?: unknown};
        const type = optStr(entry.type, `${context} type`);
        if (type !== null && !(ACCOUNT_TYPES as readonly string[]).includes(type)) throw new ApiShapeError(`${context}: unknown type ${type}`);
        const term = optStr(entry.term, `${context} term`);
        if (term !== null && !(TERMS as readonly string[]).includes(term)) throw new ApiShapeError(`${context}: unknown term ${term}`);
        classes.set(
            name,
            Object.freeze({
                type: type as AccountType | null,
                typeDeclared: optBool(entry.typeDeclared, `${context} typeDeclared`) === true,
                term: term as BsTerm | null,
                termGuessed: optBool(entry.termGuessed, `${context} termGuessed`) === true,
            })
        );
    }
    return classes;
}

/** `closedAccounts`: lenient like `outsideFiles`, since only the pickers read it. A non-date value is dropped. */
function decodeClosedAccounts(raw: unknown): ReadonlyMap<string, string> {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return new Map();
    return new Map(Object.entries(raw).filter((entry): entry is [string, string] => typeof entry[1] === "string" && /^\d{4}-\d{2}-\d{2}$/.test(entry[1])));
}

/**
 * `outsideFiles` and `money` are niceties (a quiet notice in Settings; which
 * commodity a chart leads with), so they are decoded leniently: absent (an
 * older engine) or not an array → none, and a non-string entry is dropped
 * rather than failing the whole journal load.
 */
function decodeLenientStrings(raw: unknown): readonly string[] {
    if (!Array.isArray(raw)) return Object.freeze([]);
    return Object.freeze(raw.filter((entry): entry is string => typeof entry === "string"));
}

/** Leniently: a banner that can't be worded is left out, never a failed load. */
function decodeReloadError(raw: unknown): ReloadError | null {
    const problem = raw as {message?: unknown; file?: unknown; line?: unknown} | null | undefined;
    if (typeof problem?.message !== "string") return null;
    return Object.freeze({
        message: problem.message,
        file: typeof problem.file === "string" ? problem.file : null,
        line: typeof problem.line === "number" ? problem.line : null,
    });
}

/**
 * `GET /api/journal` → which ledger this engine has open, and its metadata.
 *
 * `title`/`file` go through `optStr`, so absent and explicitly null decode to
 * the same fact — "the engine could not derive one". A non-string is still a
 * throw: a title that quietly became `"[object Object]"` would label the screen
 * with confident nonsense. The metadata is REQUIRED — the SPA requires the
 * engine, and a renamed field reading as "no styles, no accounts" is the
 * silent-$0.00 failure DRY-3 exists to stop.
 */
export function decodeJournalInfo(raw: unknown): JournalInfo {
    const info = raw as RawJournalInfo;
    // Arrays are `typeof "object"` too, and `[].title` is undefined — so a JSON
    // array body used to be absorbed as {title: null, file: null}, an answer no
    // engine ever gave, instead of the non-engine-server throw it is.
    if (typeof info !== "object" || info === null || Array.isArray(info)) throw new ApiShapeError("journal info: expected an object");
    return Object.freeze({
        title: optStr(info.title, "journal info title"),
        file: optStr(info.file, "journal info file"),
        commodityStyles: normalizeCommodityStyles(info.commodityStyles),
        reportStyles: normalizeCommodityStyles(info.reportStyles),
        dominantCommodity: str(info.dominantCommodity, "journal info dominantCommodity"),
        money: new Set(decodeLenientStrings(info.money)),
        txnCount: num(info.txnCount, "journal info txnCount"),
        firstDate: optStr(info.firstDate, "journal info firstDate"),
        lastDate: optStr(info.lastDate, "journal info lastDate"),
        accounts: decodeAccountClasses(info.accounts),
        generation: str(info.generation, "journal info generation"),
        outsideFiles: decodeLenientStrings(info.outsideFiles),
        reloadError: decodeReloadError(info.reloadError),
        closedAccounts: decodeClosedAccounts(info.closedAccounts),
        reconciled: info.reconciled === true,
    });
}

/** `GET`/`PUT /api/prefs` → the preferences store. */
export function decodePrefs(raw: unknown): Prefs {
    const prefs = raw as RawPrefs;
    if (typeof prefs !== "object" || prefs === null) throw new ApiShapeError("prefs: expected an object");
    return Object.freeze({
        // Only the known key: a `gitAutocommit` an older engine still reports
        // is dropped here, so the SPA never sends it back on a PUT.
        hledgerPath: optStr(prefs.hledgerPath, "prefs hledgerPath"),
    });
}

/** A REQUIRED whole number. */
function whole(value: unknown, context: string): number {
    const n = num(value, context);
    if (!Number.isInteger(n)) throw new ApiShapeError(`${context}: expected a whole number`);
    return n;
}

/**
 * `GET`/`PATCH /api/ui-prefs` → the effective UI preferences.
 *
 * Strict, like every decoder here: the engine always answers EVERY key, so an
 * absent or mistyped one is a broken contract rather than a default — a
 * renamed Rust key must not quietly reset someone's columns.
 */
export function decodeUiPrefsState(raw: unknown): UiPrefsState {
    const body = raw as RawUiPrefsState;
    if (typeof body !== "object" || body === null) throw new ApiShapeError("ui-prefs: expected an object");
    const prefs = body.prefs;
    if (typeof prefs !== "object" || prefs === null) throw new ApiShapeError("ui-prefs prefs: expected an object");
    const rawColumns = prefs.columns as Record<string, unknown> | null | undefined;
    if (typeof rawColumns !== "object" || rawColumns === null) throw new ApiShapeError("ui-prefs columns: expected an object");
    const columns = Object.fromEntries(
        COLUMN_KEYS.map((key) => [key, decodeBoolean(rawColumns[key] as boolean | undefined, `ui-prefs columns.${key}`)])
    ) as unknown as ColumnConfig;
    const bool = (key: keyof UiPrefs): boolean => decodeBoolean(prefs[key] as boolean | undefined, `ui-prefs ${key}`);
    const decoded: UiPrefs = {
        columns,
        insightsOpen: bool("insightsOpen"),
        insightsTab: decodeEnum(INSIGHTS_TABS, prefs.insightsTab as string | undefined, "ui-prefs insightsTab"),
        hideZeroBalances: bool("hideZeroBalances"),
        flowsInOpen: bool("flowsInOpen"),
        flowsOutOpen: bool("flowsOutOpen"),
        netWorthChartOpen: bool("netWorthChartOpen"),
        cashFlowChartOpen: bool("cashFlowChartOpen"),
        budgetGapsOpen: bool("budgetGapsOpen"),
        startupMoreOpen: bool("startupMoreOpen"),
        holdingsPieDimension: decodeEnum(PIE_DIMENSIONS, prefs.holdingsPieDimension as string | undefined, "ui-prefs holdingsPieDimension"),
        // Absent from an engine older than the consents: not yet asked, not checked.
        holdingsLookups:
            prefs.holdingsLookups === undefined ? "ask" : decodeEnum(LOOKUP_PREFS, prefs.holdingsLookups as string | undefined, "ui-prefs holdingsLookups"),
        intradayQuotes: prefs.intradayQuotes === undefined ? false : bool("intradayQuotes"),
        lastProjectionId: decodeNullableStr(prefs.lastProjectionId as string | null | undefined, "ui-prefs lastProjectionId"),
        benchmarks: (() => {
            if (!Array.isArray(prefs.benchmarks)) throw new ApiShapeError("ui-prefs benchmarks: expected an array");
            return decodeStrings(prefs.benchmarks, "ui-prefs benchmarks");
        })(),
        reviewRecentLimit: whole(prefs.reviewRecentLimit, "ui-prefs reviewRecentLimit"),
        reviewMaxDays: whole(prefs.reviewMaxDays, "ui-prefs reviewMaxDays"),
        reviewMarkers: bool("reviewMarkers"),
        matchWindow: whole(prefs.matchWindow, "ui-prefs matchWindow"),
        matchLookback: whole(prefs.matchLookback, "ui-prefs matchLookback"),
        matchTransitDays: whole(prefs.matchTransitDays, "ui-prefs matchTransitDays"),
        theme: decodeEnum(THEME_IDS, prefs.theme as string | undefined, "ui-prefs theme"),
        uiScale: whole(prefs.uiScale, "ui-prefs uiScale"),
        autoPrices: bool("autoPrices"),
        autoPricesWeeks: whole(prefs.autoPricesWeeks, "ui-prefs autoPricesWeeks"),
        // Defaulted when absent: an engine older than exchange rates ticks none.
        exchangeRates:
            prefs.exchangeRates === undefined
                ? []
                : (() => {
                      if (!Array.isArray(prefs.exchangeRates)) throw new ApiShapeError("ui-prefs exchangeRates: expected an array");
                      return decodeStrings(prefs.exchangeRates, "ui-prefs exchangeRates");
                  })(),
        // Bank sync. Defaulted when ABSENT — an engine from before
        // the sync keys must still load everyone's other settings — and strict
        // when present, like every key above.
        autoSync: prefs.autoSync === undefined ? false : bool("autoSync"),
        autoSyncEveryHours: prefs.autoSyncEveryHours === undefined ? AUTO_SYNC_HOURS_DEFAULT : whole(prefs.autoSyncEveryHours, "ui-prefs autoSyncEveryHours"),
        syncSourceDir: prefs.syncSourceDir === undefined ? SYNC_SOURCE_DIR_DEFAULT : str(prefs.syncSourceDir, "ui-prefs syncSourceDir"),
        syncKeepSourceDays: prefs.syncKeepSourceDays === undefined ? SYNC_KEEP_DAYS_DEFAULT : whole(prefs.syncKeepSourceDays, "ui-prefs syncKeepSourceDays"),
        manualRemindDays: prefs.manualRemindDays === undefined ? MANUAL_REMIND_DAYS_DEFAULT : whole(prefs.manualRemindDays, "ui-prefs manualRemindDays"),
        // Accrual recognition, defaulted when absent like the sync keys.
        autoRecognize: prefs.autoRecognize === undefined ? false : bool("autoRecognize"),
        recognitionRows:
            prefs.recognitionRows === undefined
                ? RECOGNITION_ROWS_DEFAULT
                : decodeEnum(RECOGNITION_ROWS, prefs.recognitionRows as string | undefined, "ui-prefs recognitionRows"),
        settlementLookbackDays:
            prefs.settlementLookbackDays === undefined ? SETTLEMENT_LOOKBACK_DEFAULT : whole(prefs.settlementLookbackDays, "ui-prefs settlementLookbackDays"),
        settlementToleranceBps:
            prefs.settlementToleranceBps === undefined ? SETTLEMENT_TOLERANCE_DEFAULT : whole(prefs.settlementToleranceBps, "ui-prefs settlementToleranceBps"),
        settlementLeadDays: prefs.settlementLeadDays === undefined ? SETTLEMENT_LEAD_DEFAULT : whole(prefs.settlementLeadDays, "ui-prefs settlementLeadDays"),
        receivableMatching:
            prefs.receivableMatching === undefined
                ? RECEIVABLE_MATCHING_DEFAULT
                : decodeEnum(RECEIVABLE_MATCHINGS, prefs.receivableMatching as string | undefined, "ui-prefs receivableMatching"),
        // Defaulted when ABSENT, like the keys above: an older
        // engine must still load everyone's other settings.
        returnIncomeAccounts:
            prefs.returnIncomeAccounts === undefined
                ? [...RETURN_INCOME_DEFAULT]
                : (() => {
                      if (!Array.isArray(prefs.returnIncomeAccounts)) throw new ApiShapeError("ui-prefs returnIncomeAccounts: expected an array");
                      return decodeStrings(prefs.returnIncomeAccounts, "ui-prefs returnIncomeAccounts");
                  })(),
        // Defaulted when absent, like the keys above.
        autoSortJournal: prefs.autoSortJournal === undefined ? false : bool("autoSortJournal"),
        // Defaulted when absent, like the keys above.
        importExplicitCosts: prefs.importExplicitCosts === undefined ? true : bool("importExplicitCosts"),
        reconcileMarksCleared: prefs.reconcileMarksCleared === undefined ? true : bool("reconcileMarksCleared"),
        // Defaulted when absent like the keys above. No skipped
        // version may come as null or "" (the engine's empty string).
        checkForUpdates:
            prefs.checkForUpdates === undefined
                ? CHECK_PREF_DEFAULT
                : decodeEnum(CHECK_PREFS, prefs.checkForUpdates as string | undefined, "ui-prefs checkForUpdates"),
        skippedUpdateVersion:
            prefs.skippedUpdateVersion === undefined || prefs.skippedUpdateVersion === null || prefs.skippedUpdateVersion === ""
                ? null
                : str(prefs.skippedUpdateVersion, "ui-prefs skippedUpdateVersion"),
        // Defaulted when absent like the keys above; no command may come as
        // null or "" (`$VISUAL`).
        externalEditor: prefs.externalEditor === undefined ? false : bool("externalEditor"),
        externalEditorCommand:
            prefs.externalEditorCommand === undefined || prefs.externalEditorCommand === null || prefs.externalEditorCommand === ""
                ? null
                : str(prefs.externalEditorCommand, "ui-prefs externalEditorCommand"),
        // Defaulted when absent like the keys above.
        journalRows:
            prefs.journalRows === undefined ? JOURNAL_ROWS_DEFAULT : decodeEnum(JOURNAL_ROWS, prefs.journalRows as string | undefined, "ui-prefs journalRows"),
        journalDetail: prefs.journalDetail === undefined ? false : bool("journalDetail"),
        journalAmounts:
            prefs.journalAmounts === undefined
                ? JOURNAL_AMOUNTS_DEFAULT
                : decodeEnum(JOURNAL_AMOUNTS, prefs.journalAmounts as string | undefined, "ui-prefs journalAmounts"),
        journalAutoRunning: prefs.journalAutoRunning === undefined ? false : bool("journalAutoRunning"),
        // Defaulted when absent like the keys above.
        lotsNoticeSeen: prefs.lotsNoticeSeen === undefined ? false : bool("lotsNoticeSeen"),
        // Defaulted when absent like the keys above.
        dismissedSuggestions:
            prefs.dismissedSuggestions === undefined
                ? []
                : (() => {
                      if (!Array.isArray(prefs.dismissedSuggestions)) throw new ApiShapeError("ui-prefs dismissedSuggestions: expected an array");
                      return decodeStrings(prefs.dismissedSuggestions, "ui-prefs dismissedSuggestions");
                  })(),
        // Defaulted when absent like the keys above.
        reportCommodities: prefs.reportCommodities === undefined ? unchosenChoices() : decodeCommodityChoices(prefs.reportCommodities),
    };
    if (!Array.isArray(body.issues)) throw new ApiShapeError("ui-prefs issues: expected an array");
    const issues = body.issues.map((rawIssue, i): UiPrefsIssue => {
        const issue = rawIssue as RawUiPrefsIssue;
        if (typeof issue !== "object" || issue === null) throw new ApiShapeError(`ui-prefs issues[${i}]: expected an object`);
        return Object.freeze({
            file: str(issue.file, `ui-prefs issues[${i}] file`),
            key: optStr(issue.key, `ui-prefs issues[${i}] key`),
            message: str(issue.message, `ui-prefs issues[${i}] message`),
        });
    });
    return Object.freeze({
        prefs: decoded,
        storage: decodeEnum(UI_PREFS_STORAGES, body.storage, "ui-prefs storage"),
        localKeys: (() => {
            if (!Array.isArray(body.localKeys)) throw new ApiShapeError("ui-prefs localKeys: expected an array");
            return Object.freeze(decodeStrings(body.localKeys, "ui-prefs localKeys"));
        })(),
        issues: Object.freeze(issues),
    });
}

/**
 * `reportCommodities`: one choice per Commodities tab, every tab sent (the
 * engine's spec has a member per tab, each with its default). Strict: a
 * choice holds `showIn` (a commodity or null), `atCost`, and exactly one of
 * `only`/`except`. A tab that opens in the main money reads as nothing chosen
 * (null) unless its choice says something (`chosenIn`).
 */
function decodeCommodityChoices(raw: unknown): CommodityChoices {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError("ui-prefs reportCommodities: expected an object");
    const record = raw as Record<string, unknown>;
    const choices = COMMODITY_VIEWS.map((tab): [CommodityView, CommodityChoice | null] => {
        const at = `ui-prefs reportCommodities.${tab}`;
        const entry = record[tab] as {showIn?: unknown; atCost?: unknown; only?: unknown; except?: unknown; asRecorded?: unknown} | null | undefined;
        if (entry === null && opensInMainMoney(tab)) return [tab, null];
        if (typeof entry !== "object" || entry === null) throw new ApiShapeError(`${at}: expected an object`);
        const showIn = decodeNullableStr(entry.showIn as string | null | undefined, `${at} showIn`);
        const atCost = decodeBoolean(entry.atCost as boolean | undefined, `${at} atCost`);
        const list = (value: unknown, name: string): string[] => {
            if (!Array.isArray(value)) throw new ApiShapeError(`${at} ${name}: expected an array`);
            return frozen(decodeStrings(value, `${at} ${name}`));
        };
        if ((entry.only === undefined) === (entry.except === undefined)) throw new ApiShapeError(`${at}: expected exactly one of only and except`);
        const choice: CommodityChoice =
            entry.only !== undefined ? {showIn, atCost, only: list(entry.only, "only")} : {showIn, atCost, except: list(entry.except, "except")};
        return [tab, opensInMainMoney(tab) ? chosenIn(Object.freeze(choice), entry.asRecorded) : Object.freeze(choice)];
    });
    return Object.freeze(Object.fromEntries(choices)) as unknown as CommodityChoices;
}

// ---------------------------------------------------------------------------
// Budget editor (`/api/budget/lines`, `/api/budget/file`, `/api/budget/reference`)
//
// The `~` periodic rules the budget report measures against, as the Budget tab
// lists and rewrites them. See `#lib/budget/types.ts` for what `amount` and
// `entry` are and why both are carried.
// ---------------------------------------------------------------------------

interface RawBudgetEntry {
    commodity?: string;
    value?: RawDec;
}

interface RawBudgetGoal {
    index?: number;
    line?: number;
    account?: string;
    unbalanced?: boolean;
    amount?: RawMixed;
    entry?: RawBudgetEntry;
    inverted?: boolean;
    annual?: RawMixed;
    locked?: string;
}

interface RawBudgetPeriod {
    raw?: string;
    simple?: string | null;
}

interface RawBudgetRule {
    block?: number;
    line?: number;
    period?: RawBudgetPeriod;
    description?: string;
    locked?: string;
    lines?: RawBudgetGoal[];
}

interface RawBudgetFile {
    journalId?: string;
    label?: string;
    revision?: string;
    writable?: boolean;
    rules?: RawBudgetRule[];
}

interface RawBudgetListing {
    editable?: boolean;
    defaultTarget?: string;
    canCreateFile?: boolean;
    createFileName?: string;
    files?: RawBudgetFile[];
    joinable?: Record<string, {journalId?: string; block?: number}>;
}

interface RawCreatedBudgetFile {
    journalId?: string;
    label?: string;
    includedAs?: string;
    mainJournalId?: string;
}

interface RawReferencePeriod {
    key?: string;
    label?: string;
    start?: string;
    end?: string;
    complete?: boolean;
    total?: RawMixed;
}

interface RawAccountReference {
    account?: string;
    interval?: string;
    inverted?: boolean;
    periods?: RawReferencePeriod[];
    average?: RawMixed;
    averagedPeriods?: number;
}

/**
 * One goal line.
 *
 * `amount` and `entry` are absent TOGETHER — a line with no written amount is
 * the leg hledger infers, and the engine reports neither for it rather than
 * inventing a box the user cannot type in. Decoding them as an independent pair
 * would let a half-present line through; requiring both or neither is what makes
 * `entry === null` mean exactly "not editable here", which `locked` also says.
 */
function decodeBudgetGoal(raw: RawBudgetGoal, context: string): BudgetGoal {
    const entry = raw.entry;
    return Object.freeze({
        index: num(raw.index, `${context} index`),
        line: num(raw.line, `${context} line`),
        account: str(raw.account, `${context} account`),
        unbalanced: raw.unbalanced === true,
        amount: raw.amount === undefined || raw.amount === null ? null : decodeMixed(raw.amount, `${context} amount`),
        entry:
            entry === undefined || entry === null
                ? null
                : Object.freeze({
                      commodity: str(entry.commodity, `${context} entry commodity`),
                      value: decodeDec(entry.value, `${context} entry value`),
                  }),
        inverted: raw.inverted === true,
        annual: raw.annual === undefined || raw.annual === null ? null : decodeMixed(raw.annual, `${context} annual`),
        locked: optStr(raw.locked, `${context} locked`),
    });
}

/**
 * A rule's recurrence.
 *
 * `raw` is required and `simple` is not, deliberately. Every rule has words in
 * its header, so an absent `raw` is a malformed body and throws; `simple` is
 * absent for every rule the editor cannot offer, which is an ordinary state and
 * decodes to null. An unrecognised `simple` is also null rather than a throw —
 * the engine and this file share a vocabulary, but a client that is a version
 * behind should degrade to "not offerable" rather than refuse the whole listing.
 */
function decodeRulePeriod(raw: RawBudgetPeriod | undefined, context: string): RulePeriod {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    const simple = raw.simple;
    return Object.freeze({
        raw: str(raw.raw, `${context} raw`),
        simple: typeof simple === "string" && isBudgetPeriod(simple) ? simple : null,
    });
}

function decodeBudgetRule(raw: RawBudgetRule, context: string): BudgetRule {
    return Object.freeze({
        block: num(raw.block, `${context} block`),
        line: num(raw.line, `${context} line`),
        period: decodeRulePeriod(raw.period, `${context} period`),
        description: str(raw.description, `${context} description`),
        locked: optStr(raw.locked, `${context} locked`),
        // The wire calls them `lines` (they are lines of a file); the domain
        // calls them goals (they are what the user set).
        goals: frozen((raw.lines ?? []).map((goal, i) => decodeBudgetGoal(goal, `${context} lines[${i}]`))),
    });
}

function decodeBudgetFile(raw: RawBudgetFile, context: string): BudgetFile {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    return Object.freeze({
        journalId: str(raw.journalId, `${context} journalId`),
        label: str(raw.label, `${context} label`),
        revision: str(raw.revision, `${context} revision`),
        writable: raw.writable === true,
        rules: frozen((raw.rules ?? []).map((rule, i) => decodeBudgetRule(rule, `${context} rules[${i}]`))),
    });
}

/** `GET /api/budget/lines` → every budget goal the open journal declares. */
export function decodeBudgetListing(raw: unknown): BudgetListing {
    const listing = raw as RawBudgetListing;
    if (typeof listing !== "object" || listing === null || !Array.isArray(listing.files)) {
        throw new ApiShapeError("budget listing: expected a files array");
    }
    return Object.freeze({
        editable: listing.editable === true,
        defaultTarget: optStr(listing.defaultTarget, "budget listing defaultTarget"),
        canCreateFile: listing.canCreateFile === true,
        // An engine that does not say has nothing to create, so the fallback name
        // is only ever shown beside a `canCreateFile` of false.
        createFileName: optStr(listing.createFileName, "budget listing createFileName") ?? "budget.journal",
        files: frozen(listing.files.map((file, i) => decodeBudgetFile(file, `budget listing files[${i}]`))),
        joinable: decodeJoinable(listing.joinable),
    });
}

/** The engine's join targets; an unrecognised period is dropped rather than refused, as `decodeRulePeriod` does. */
function decodeJoinable(raw: RawBudgetListing["joinable"]): BudgetListing["joinable"] {
    const out: BudgetListing["joinable"] = {};
    for (const [period, target] of Object.entries(raw ?? {})) {
        if (!isBudgetPeriod(period)) continue;
        out[period] = Object.freeze({
            journalId: str(target.journalId, `budget listing joinable ${period} journalId`),
            block: num(target.block, `budget listing joinable ${period} block`),
        });
    }
    return Object.freeze(out);
}

/** `PUT /api/budget/lines/{*id}` → the file it just wrote, at its new revision. */
export function decodeBudgetFileResponse(raw: unknown): BudgetFile {
    return decodeBudgetFile(raw as RawBudgetFile, "budget save");
}

/** `POST /api/budget/file` → the file it created and the include it wrote. */
export function decodeCreatedBudgetFile(raw: unknown): CreatedBudgetFile {
    const created = raw as RawCreatedBudgetFile;
    if (typeof created !== "object" || created === null) throw new ApiShapeError("budget file: expected an object");
    return Object.freeze({
        journalId: str(created.journalId, "budget file journalId"),
        label: str(created.label, "budget file label"),
        includedAs: str(created.includedAs, "budget file includedAs"),
        mainJournalId: str(created.mainJournalId, "budget file mainJournalId"),
    });
}

/** `GET /api/budget/reference` → one account's recent actuals, oldest first. */
export function decodeAccountReference(raw: unknown): AccountReference {
    const reference = raw as RawAccountReference;
    if (typeof reference !== "object" || reference === null || !Array.isArray(reference.periods)) {
        throw new ApiShapeError("budget reference: expected a periods array");
    }
    return Object.freeze({
        account: str(reference.account, "budget reference account"),
        interval: str(reference.interval, "budget reference interval"),
        inverted: reference.inverted === true,
        // An engine that says nothing has no average to report, which is
        // `averagedPeriods: 0` — never a confident zero. The two fields are read
        // independently for exactly that reason: an empty `average` with a
        // non-zero count is a real answer ("you spent nothing, twice").
        average: reference.average === undefined || reference.average === null ? new Map() : decodeMixed(reference.average, "budget reference average"),
        averagedPeriods: optNum(reference.averagedPeriods, "budget reference averagedPeriods") ?? 0,
        periods: frozen(
            reference.periods.map((period, i) => {
                const context = `budget reference periods[${i}]`;
                return Object.freeze({
                    key: str(period.key, `${context} key`),
                    label: str(period.label, `${context} label`),
                    start: str(period.start, `${context} start`),
                    end: str(period.end, `${context} end`),
                    // An engine that does not say is taken to mean the period is
                    // finished, which is the reading that does NOT put a "so far"
                    // caveat on a whole month.
                    complete: period.complete !== false,
                    total: decodeMixed(period.total, `${context} total`),
                });
            })
        ),
    });
}

// ---------------------------------------------------------------------------
// Stock price updates (`/api/prices/status`, `/api/prices/file`, `/api/prices/update`)
//
// The Holdings tab's "Update prices" button — see `#lib/holdings/pricesTypes.ts`.
// ---------------------------------------------------------------------------

interface RawPriceSymbol {
    symbol?: string;
    yahooTicker?: string;
}

interface RawPricesFile {
    journalId?: string;
    label?: string;
    writable?: boolean;
    priceCount?: number;
}

interface RawPriceRoute {
    symbol?: string;
    journalId?: string;
    create?: boolean;
}

interface RawPriceRate {
    commodity?: string;
    code?: string | null;
    ticked?: boolean;
    from?: string | null;
    to?: string | null;
    yahooTicker?: string | null;
    lastHeld?: string | null;
    due?: boolean;
    journalId?: string | null;
    create?: boolean;
    note?: string | null;
}

interface RawPricesStatus {
    editable?: boolean;
    quoteCommodity?: string;
    symbols?: RawPriceSymbol[];
    routes?: RawPriceRoute[];
    files?: RawPricesFile[];
    auto?: RawAutoPricesStatus;
    ratesIn?: string | null;
    rates?: RawPriceRate[];
}

interface RawAutoPricesStatus {
    enabled?: boolean;
    lastRun?: number | null;
    lastOutcome?: string | null;
    lastAdded?: number;
    backoffUntil?: number | null;
}

interface RawPriceResult {
    symbol?: string;
    yahooTicker?: string;
    outcome?: string;
    journalId?: string;
    date?: string;
    price?: RawDec;
    commodity?: string;
    name?: string;
    rate?: boolean;
    warning?: string;
}

interface RawPricesUpdateResponse {
    files?: RawPricesFile[];
    results?: RawPriceResult[];
    includedAs?: string;
}

const PRICE_OUTCOMES: PriceOutcome[] = ["updated", "duplicate", "not-found", "fetch-error", "refused"];

function priceOutcome(value: unknown, context: string): PriceOutcome {
    if (typeof value === "string" && (PRICE_OUTCOMES as string[]).includes(value)) return value as PriceOutcome;
    throw new ApiShapeError(`${context}: expected one of ${PRICE_OUTCOMES.join(", ")}, got ${JSON.stringify(value)}`);
}

/**
 * The updater's state. Lenient where strictness would cost more than it buys:
 * this feeds one quiet line beside the button, so an outcome a newer engine
 * added reads as "nothing to say" (null) rather than failing the whole status
 * and taking the button with it.
 */
function decodeAutoPricesStatus(raw: RawAutoPricesStatus | undefined): AutoPricesStatus {
    if (raw === undefined) return Object.freeze({enabled: false, lastRun: null, lastOutcome: null, lastAdded: 0, backoffUntil: null});
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError("prices status auto: expected an object");
    const outcome = raw.lastOutcome;
    return Object.freeze({
        enabled: raw.enabled === true,
        lastRun: optNum(raw.lastRun, "prices status auto lastRun"),
        lastOutcome: typeof outcome === "string" && (AUTO_PRICES_OUTCOMES as readonly string[]).includes(outcome) ? (outcome as AutoPricesOutcome) : null,
        lastAdded: optNum(raw.lastAdded, "prices status auto lastAdded") ?? 0,
        backoffUntil: optNum(raw.backoffUntil, "prices status auto backoffUntil"),
    });
}

function decodePricesFile(raw: RawPricesFile | undefined, context: string): PricesFile {
    if (raw === undefined) throw new ApiShapeError(`${context}: missing file`);
    return Object.freeze({
        journalId: str(raw.journalId, `${context} journalId`),
        label: str(raw.label, `${context} label`),
        writable: raw.writable === true,
        priceCount: num(raw.priceCount, `${context} priceCount`),
    });
}

function decodePriceRoute(raw: RawPriceRoute, context: string): PriceRoute {
    return Object.freeze({
        symbol: str(raw.symbol, `${context} symbol`),
        journalId: str(raw.journalId, `${context} journalId`),
        create: raw.create === true,
    });
}

function decodePriceRate(raw: RawPriceRate, context: string): PriceRate {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    return Object.freeze({
        commodity: str(raw.commodity, `${context} commodity`),
        code: optStr(raw.code, `${context} code`),
        ticked: raw.ticked === true,
        from: optStr(raw.from, `${context} from`),
        to: optStr(raw.to, `${context} to`),
        yahooTicker: optStr(raw.yahooTicker, `${context} yahooTicker`),
        lastHeld: optStr(raw.lastHeld, `${context} lastHeld`),
        due: raw.due === true,
        journalId: optStr(raw.journalId, `${context} journalId`),
        create: raw.create === true,
        note: optStr(raw.note, `${context} note`),
    });
}

/** `GET /api/prices/status` → which symbols need a quote and where each one's prices go. */
export function decodePricesStatus(raw: unknown): PricesStatus {
    const status = raw as RawPricesStatus;
    if (typeof status !== "object" || status === null || !Array.isArray(status.symbols) || !Array.isArray(status.routes) || !Array.isArray(status.files)) {
        throw new ApiShapeError("prices status: expected symbols, routes and files arrays");
    }
    return Object.freeze({
        editable: status.editable === true,
        quoteCommodity: str(status.quoteCommodity, "prices status quoteCommodity"),
        symbols: frozen(
            status.symbols.map((symbol, i) =>
                Object.freeze({
                    symbol: str(symbol.symbol, `prices status symbols[${i}] symbol`),
                    yahooTicker: str(symbol.yahooTicker, `prices status symbols[${i}] yahooTicker`),
                })
            )
        ),
        routes: frozen(status.routes.map((route, i) => decodePriceRoute(route, `prices status routes[${i}]`))),
        files: frozen(status.files.map((file, i) => decodePricesFile(file, `prices status files[${i}]`))),
        auto: decodeAutoPricesStatus(status.auto),
        // Absent from an engine older than exchange rates: none offered.
        ratesIn: optStr(status.ratesIn, "prices status ratesIn"),
        rates: (() => {
            if (status.rates === undefined) return frozen([]);
            if (!Array.isArray(status.rates)) throw new ApiShapeError("prices status rates: expected an array");
            return frozen(status.rates.map((rate, i) => decodePriceRate(rate, `prices status rates[${i}]`)));
        })(),
    });
}

function decodePriceResult(raw: RawPriceResult, context: string): PriceResult {
    return Object.freeze({
        symbol: str(raw.symbol, `${context} symbol`),
        yahooTicker: str(raw.yahooTicker, `${context} yahooTicker`),
        outcome: priceOutcome(raw.outcome, `${context} outcome`),
        journalId: optStr(raw.journalId, `${context} journalId`),
        date: optStr(raw.date, `${context} date`),
        price: decodeOptDec(raw.price, `${context} price`),
        commodity: optStr(raw.commodity, `${context} commodity`),
        name: optStr(raw.name, `${context} name`),
        rate: raw.rate === true,
        warning: optStr(raw.warning, `${context} warning`),
    });
}

/** `POST /api/prices/update` → every file written to, every symbol's outcome, and any `include` it added. */
export function decodePricesUpdateResponse(raw: unknown): PricesUpdateResponse {
    const response = raw as RawPricesUpdateResponse;
    if (typeof response !== "object" || response === null || !Array.isArray(response.results) || !Array.isArray(response.files)) {
        throw new ApiShapeError("prices update: expected files and results arrays");
    }
    return Object.freeze({
        files: frozen(response.files.map((file, i) => decodePricesFile(file, `prices update files[${i}]`))),
        results: frozen(response.results.map((result, i) => decodePriceResult(result, `prices update results[${i}]`))),
        includedAs: optStr(response.includedAs, "prices update includedAs"),
    });
}

/**
 * `POST /api/prices/intraday` → which quotes the engine now holds. Only
 * `rateLimited` and the presence of quotes steer the page, but every field is
 * checked: a quote the SPA cannot read is a reply it should not act on.
 */
export function decodeIntradayResponse(raw: unknown): IntradayResponse {
    const body = raw as {quotes?: unknown; skipped?: unknown; rateLimited?: unknown} | null;
    if (typeof body !== "object" || body === null || !Array.isArray(body.quotes)) throw new ApiShapeError("intraday: expected a quotes array");
    const quotes = (body.quotes as {symbol?: unknown; price?: unknown; time?: unknown; currency?: unknown}[]).map((quote, i) =>
        Object.freeze({
            symbol: str(quote?.symbol, `intraday quotes[${i}] symbol`),
            price: toNumber(decodeDec(quote?.price as RawDec | undefined, `intraday quotes[${i}] price`)),
            time: num(quote?.time, `intraday quotes[${i}] time`),
            // Yahoo does not always name one; the engine then trusts the quote.
            currency: quote?.currency === null ? null : str(quote?.currency, `intraday quotes[${i}] currency`),
        })
    );
    return Object.freeze({
        quotes: frozen(quotes),
        skipped: frozen(decodeStrings(Array.isArray(body.skipped) ? body.skipped : [], "intraday skipped")),
        rateLimited: body.rateLimited === true,
    });
}

// ---------------------------------------------------------------------------
// Holding classifications (`/api/holdings/profiles`)
//
// The Holdings pie's "by category" views. Weights are fractions (plain JSON
// numbers — display-only, never money), and every list sums to at most one.
// ---------------------------------------------------------------------------

interface RawCategoryWeight {
    label?: string;
    weight?: number;
}

interface RawSymbolProfile {
    symbol?: string;
    breakdown?: Partial<Record<string, RawCategoryWeight[]>>;
}

interface RawHoldingsProfiles {
    yahoo?: string;
    profiles?: RawSymbolProfile[];
}

const YAHOO_STATUSES: readonly YahooStatus[] = ["ok", "partial", "unavailable", "off"];

function decodeCategoryWeights(raw: RawCategoryWeight[] | undefined, context: string): readonly CategoryWeight[] {
    // An absent dimension is "nothing known", which is exactly what an empty
    // list already means — so an older engine missing a newer dimension still
    // decodes, it just offers fewer views.
    if (raw === undefined) return frozen([]);
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return frozen(
        raw.map((entry, i) => {
            const weight = num(entry.weight, `${context}[${i}] weight`);
            if (weight < 0 || weight > 1) throw new ApiShapeError(`${context}[${i}] weight: ${weight} is not a fraction`);
            return Object.freeze({label: str(entry.label, `${context}[${i}] label`), weight});
        })
    );
}

function decodeSymbolProfile(raw: RawSymbolProfile, context: string): SymbolProfile {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    const breakdown = raw.breakdown;
    if (typeof breakdown !== "object" || breakdown === null) throw new ApiShapeError(`${context}: expected a breakdown object`);
    const decoded = Object.fromEntries(
        CATEGORY_DIMENSIONS.map((dimension) => [dimension, decodeCategoryWeights(breakdown[dimension], `${context} breakdown.${dimension}`)])
    ) as Breakdown;
    return Object.freeze({
        symbol: str(raw.symbol, `${context} symbol`),
        breakdown: Object.freeze(decoded),
    });
}

/** `GET /api/holdings/profiles` → per-symbol classifications, keyed by symbol. */
export function decodeHoldingsProfiles(raw: unknown): HoldingsProfiles {
    const body = raw as RawHoldingsProfiles;
    if (typeof body !== "object" || body === null || !Array.isArray(body.profiles)) {
        throw new ApiShapeError("holdings profiles: expected a profiles array");
    }
    const yahoo = decodeEnum(YAHOO_STATUSES, body.yahoo, "holdings profiles yahoo");
    const profiles = body.profiles.map((profile, i) => decodeSymbolProfile(profile, `holdings profiles[${i}]`));
    return Object.freeze({yahoo, profiles: new Map(profiles.map((profile) => [profile.symbol, profile]))});
}

// ---------------------------------------------------------------------------
// Budget gaps (`/api/budget/gaps`)
//
// What the `~` rules do NOT measure, over the same window as the budget report
// — see `#lib/reports/types.ts`. Its own payload rather than a field on that
// report, because the section showing it opens collapsed and must not slow down
// a refetch nobody asked it for.
// ---------------------------------------------------------------------------

interface RawGapRow {
    account?: string;
    depth?: number;
    total?: RawMixed;
    magnitude?: RawMixed;
}

interface RawBudgetGaps {
    revenue?: RawGapRow[];
    expense?: RawGapRow[];
    from?: string;
    to?: string;
    revenueTotal?: RawMixed;
    expenseTotal?: RawMixed;
    headline?: RawMixed;
    meta?: RawReportMeta | null;
}

/**
 * One unbudgeted category.
 *
 * `total` goes through `decodeMixed`, which THROWS on an absent value rather
 * than decoding to an empty Map (DRY-3). Every row here is by construction
 * non-zero, so an empty total is not a state the engine can produce — which is
 * exactly why a missing one must not quietly render as `$0`.
 */
function decodeGapRow(raw: RawGapRow, context: string): GapRow {
    return Object.freeze({
        account: str(raw.account, `${context} account`),
        depth: num(raw.depth, `${context} depth`),
        total: decodeMixed(raw.total, `${context} total`),
        magnitude: decodeMixed(raw.magnitude, `${context} magnitude`),
    });
}

/** `GET /api/budget/gaps` → the income and expense no goal covers, largest first. */
export function decodeBudgetGaps(raw: unknown): BudgetGaps {
    const gaps = raw as RawBudgetGaps;
    if (typeof gaps !== "object" || gaps === null || !Array.isArray(gaps.revenue) || !Array.isArray(gaps.expense)) {
        throw new ApiShapeError("budget gaps: expected revenue and expense arrays");
    }
    return Object.freeze({
        revenue: frozen(gaps.revenue.map((row, i) => decodeGapRow(row, `budget gaps revenue[${i}]`))),
        expense: frozen(gaps.expense.map((row, i) => decodeGapRow(row, `budget gaps expense[${i}]`))),
        // Required, not defaulted: these label the figures, and a section headed
        // with the wrong span is worse than one that refuses to render.
        from: str(gaps.from, "budget gaps from"),
        to: str(gaps.to, "budget gaps to"),
        revenueTotal: decodeMixed(gaps.revenueTotal, "budget gaps revenueTotal"),
        expenseTotal: decodeMixed(gaps.expenseTotal, "budget gaps expenseTotal"),
        headline: decodeMixed(gaps.headline, "budget gaps headline"),
        ...(gaps.meta === undefined || gaps.meta === null ? {} : {meta: decodeReportMeta(gaps.meta, "budget gaps meta")}),
    });
}

// ---------------------------------------------------------------------------
// Settings › hledger config (`/api/hledger-conf`)
// ---------------------------------------------------------------------------

interface RawDepthSpec {
    all?: number | null;
    perRegex?: {regex?: string; depth?: number}[];
}

interface RawHledgerConf {
    handle?: string | null;
    origin?: string | null;
    createHandle?: string | null;
    editable?: boolean;
    readOnlyReason?: string | null;
    hijacked?: string | null;
    revision?: string;
    auto?: boolean;
    depth?: Record<string, RawDepthSpec>;
    effectiveDepth?: Record<string, RawDepthSpec>;
    warnings?: {code?: string; message?: string}[];
}

const CONF_ORIGINS: readonly ConfOrigin[] = ["ledger", "home", "xdg"];

function decodeDepthSpec(raw: RawDepthSpec | undefined, context: string): DepthSpec {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected a depth object`);
    return Object.freeze({
        all: optNum(raw.all, `${context} all`),
        perRegex: frozen(
            (raw.perRegex ?? []).map((entry, i) =>
                Object.freeze({regex: str(entry.regex, `${context} perRegex[${i}] regex`), depth: num(entry.depth, `${context} perRegex[${i}] depth`)})
            )
        ),
    });
}

/** Every key of `keys` decoded out of `raw` — REQUIRED, so a renamed section fails loudly rather than reading as "unset". */
function decodeDepthTable<K extends string>(
    raw: Record<string, RawDepthSpec> | undefined,
    keys: readonly K[],
    context: string
): Readonly<Record<K, DepthSpec>> {
    if (typeof raw !== "object" || raw === null) throw new ApiShapeError(`${context}: expected an object`);
    return Object.freeze(Object.fromEntries(keys.map((key) => [key, decodeDepthSpec(raw[key], `${context} ${key}`)])) as Record<K, DepthSpec>);
}

/** `GET`/`PUT /api/hledger-conf` → the config file in force and what Ledgeline reads from it. */
export function decodeHledgerConf(raw: unknown): HledgerConf {
    const conf = raw as RawHledgerConf;
    if (typeof conf !== "object" || conf === null) throw new ApiShapeError("hledger conf: expected an object");
    const origin = optStr(conf.origin, "hledger conf origin");
    if (origin !== null && !(CONF_ORIGINS as string[]).includes(origin)) throw new ApiShapeError(`hledger conf origin: unknown ${JSON.stringify(origin)}`);
    if (typeof conf.editable !== "boolean" || typeof conf.auto !== "boolean") throw new ApiShapeError("hledger conf: expected editable and auto booleans");
    return Object.freeze({
        handle: optStr(conf.handle, "hledger conf handle"),
        origin: origin as ConfOrigin | null,
        createHandle: optStr(conf.createHandle, "hledger conf createHandle"),
        editable: conf.editable,
        readOnlyReason: optStr(conf.readOnlyReason, "hledger conf readOnlyReason"),
        hijacked: optStr(conf.hijacked, "hledger conf hijacked"),
        revision: str(conf.revision, "hledger conf revision"),
        auto: conf.auto,
        depth: decodeDepthTable<ConfSection>(conf.depth, CONF_SECTIONS, "hledger conf depth"),
        effectiveDepth: decodeDepthTable<DepthCommand>(conf.effectiveDepth, DEPTH_COMMANDS, "hledger conf effectiveDepth"),
        warnings: frozen(
            (conf.warnings ?? []).map((warning, i) =>
                Object.freeze({
                    code: str(warning.code, `hledger conf warnings[${i}] code`),
                    message: str(warning.message, `hledger conf warnings[${i}] message`),
                })
            )
        ),
    });
}
