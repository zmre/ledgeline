// Report engine result shapes. Pure TS: no Svelte/DOM imports —
// this module ports to Rust in a later phase.
//
// Sign conventions (matching hledger's bs/is presentation, verified against
// fixtures/golden/): sections whose accounts are negative internally
// (liabilities, revenues) are presented sign-flipped, so a healthy report
// shows positive numbers everywhere. Grand totals are nets:
//   balance sheet:     grandTotal = assets − liabilities(displayed)
//   income statement:  grandTotal = revenues(displayed) − expenses
// PeriodReport values (cash flow, net worth) keep natural signs.

import type {BsTerm} from "../domain/accountClass";
import type {Dec, MixedAmount} from "../domain/money";
import type {ISODate} from "../domain/types";

export interface ReportRow {
    account: string;
    /** Number of `:`-separated segments in `account`. */
    depth: number;
    /** Direct total of postings to exactly this (clamped) account name. */
    own: MixedAmount;
    /** Rolled-up total including all sub-accounts. */
    inclusive: MixedAmount;
}

export interface Section {
    title: string;
    rows: ReportRow[];
    total: MixedAmount;
}

/**
 * The flat `hledger bs`/`is` lookalike. No longer rendered by either tab — both
 * moved to their own grouped shapes below — but still the type the hledger
 * parity goldens decode into, so it stays exactly as it is.
 *
 * `asOf` for point-in-time, `from`/`to` for ranges (all inclusive).
 */
export interface SectionedReport {
    asOf?: ISODate;
    from?: ISODate;
    to?: ISODate;
    sections: Section[];
    grandTotal: MixedAmount;
}

/** Extra result info (contract extension). */
export interface ReportMeta {
    /** Commodities skipped during valuation because no direct price to the target existed (sorted, deduped). */
    unpriced: string[];
    /**
     * The prices a figure was valued at that came from a cost (`@`/`@@`)
     * rather than a `P` line: a purchase price that may be stale. Empty when
     * nothing used one.
     */
    fromCosts: PriceFromCost[];
}

/** A price inferred from a cost: one `commodity` was worth `price` `target` on `date`, the transaction's date. */
export interface PriceFromCost {
    commodity: string;
    target: string;
    date: ISODate;
    /** Per unit of `commodity`, in `target`. */
    price: Dec;
}

/**
 * The commodities a report holds and what they can be shown in: the
 * Commodities control's choices. It sits beside `meta` on the balance sheet,
 * its columns, the P&L, its flows and Accounts.
 */
export interface ReportCommodities {
    /** Every commodity in the UNFILTERED, UNCONVERTED report, most used first. The control shows only with two or more. */
    present: string[];
    /** The commodities the included ones can be shown in (`valueIn` targets), most used first. */
    showIn: string[];
    /** Some included amount carries a cost, so "At cost" is offered. */
    hasCosts: boolean;
}

// --- Grouped balance sheet --------------
// The market-valued, three-box balance sheet. Structurally distinct from
// `SectionedReport` (which still backs the income statement and the hledger
// parity golden): every line here is ONE number in `base`, accounts are bucketed
// into named GROUPS, and the report carries its own integrity check.
//
// `kind` is added by the decoder, not by the engine — the wire has no such
// field. It exists because `SectionedReport` and `BalanceSheetReport` both have
// a `sections` array, so shape alone cannot tell them apart, and FE-1 was
// exactly that mistake made once already.

/** Which of the three boxes a section is. Fixed set, always all three, in this order. */
export type BsSectionKind = "assets" | "liabilities" | "equity";

/**
 * How a group got its name — the resolution step that matched, first-wins:
 * an explicit grouping tag (`bsgroup:` / `isgroup:`), the account's effective
 * type, the presence of a non-base commodity, a path segment, or a synthetic
 * line the engine computed (Retained earnings / Valuation adjustment).
 *
 * ONE vocabulary for both statements, because there is one resolver behind them
 * (`account_groups.rs`, widened to take a configurable tag name). Two copies
 * would let the balance sheet's badge and the income statement's disagree about
 * what "segment" means, which is the kind of drift the wire has no way to catch.
 */
export type GroupSource = "tag" | "type" | "commodity" | "segment" | "computed";

/**
 * Outline fields, carried by every statement row the engine lays out
 * (P&L, Cash Flow, Balance Sheet). The engine decides structure and labels;
 * the UI only indents by `level`, hides amounts on headings, and shows
 * `account` (the full path) on hover.
 *
 * - `heading`: a grouping row; print the label, no amount.
 * - `account`: an account, or a depth-clipped ancestor standing for its subtree.
 * - `other`: a heading account's own postings, labelled "<label> (other)".
 * - `total`: "Total <heading>", closing a heading's children. Only the P&L
 *   sends one, and only for a budgeted heading with the Budget column on:
 *   it carries the heading's subtree and its goal.
 */
export type OutlineKind = "heading" | "account" | "other" | "total";

export interface OutlineFields {
    kind: OutlineKind;
    /** What to print: own `name:` tag, else a humanized last segment. */
    label: string;
    /** Indent within the line; 0 = directly under the line's heading. */
    level: number;
}

/** Which valuation produced the figures. Mirrors the `value=` query parameter. */
export type BsValuation = "market" | "cost" | "none";

/**
 * Where a group sits on the standard current / non-current axis.
 *
 * A CODE, not prose, and for the same reason `IsSectionKind` is one: it mirrors
 * the `bsterm:` tag, and a classification that decides which subtotal a balance
 * lands under must never be a match against English words
 * ([[account-type-not-name]]). The prose a reader sees — "Current", "Total
 * non-current assets" — is `BsSubsection`'s, supplied by the engine. Defined
 * once, beside the per-account classification that carries it too.
 */
export type {BsTerm};

/**
 * One current/non-current band inside a section: what to head it with, what to
 * call its subtotal, and the engine's subtotal.
 *
 * `heading` and `label` are ENGINE-SUPPLIED strings, deliberately, even though
 * both are derivable from `term` plus the section title. Deriving them would put
 * the same term→prose mapping in the view AND in the xlsx export, which is the
 * duplication (DRY-3) that has already bitten this repo — and the one place the
 * two copies would first disagree is the moment a section is renamed.
 *
 * `total` is likewise the engine's, summed over MEMBERS. Never re-add the group
 * lines to make one: they are rounded for display and their exact sum is what
 * this field already is.
 */
export interface BsSubsection {
    term: BsTerm;
    /** The subheading printed above the band's first group, e.g. "Non-current". */
    heading: string;
    /** The band's subtotal label, e.g. "Total non-current assets". */
    label: string;
    total: MixedAmount;
}

/**
 * One outline row of a balance sheet group. `amount` is the sum of
 * the accounts the row stands for; on a `heading` it is the subtree's sum and
 * is NOT displayed (the group's total covers it).
 */
export interface BsRow<A = MixedAmount> extends OutlineFields {
    /** The full account path: the hover text and the journal drill-down. */
    account: string;
    amount: A;
}

/** One named bucket of accounts within a section, with its own subtotal. */
export interface BsGroup {
    name: string;
    source: GroupSource;
    /**
     * Which band this group belongs to, or null when nothing in the journal
     * claims one — the adaptive default, and the case that must render exactly
     * as it did before the axis existed.
     *
     * Guaranteed by the engine when the group's section has `subsections`: every
     * group carries a non-null term, and groups sharing a term are CONTIGUOUS,
     * current first. That ordering is what lets one pass over the groups decide
     * where a heading opens and a subtotal closes.
     */
    term: BsTerm | null;
    /**
     * The group's outline, in display order, laid out and labelled by
     * the engine. EMPTY for a computed group — "Retained earnings" summarizes
     * accounts that are not on the balance sheet at all, so it has a total and
     * no rows.
     */
    rows: BsRow[];
    /** Summed over MEMBERS, not over displayed rows, so it is depth-independent (RPT-1/RPT-4). */
    total: MixedAmount;
}

/** One of the three boxes. `total` sums its groups' members. */
export interface BsSection {
    kind: BsSectionKind;
    title: string;
    groups: BsGroup[];
    /**
     * The current/non-current bands to print inside this box, in visual order.
     *
     * EMPTY is the adaptive default and the common case: a journal that carries
     * no `bsterm:` tag gets no subheadings, no band subtotals, and a box
     * identical to the one it got before the axis existed. Always empty on the
     * equity section — equity is not split by term.
     *
     * A term listed here always has at least one group, so a heading can never
     * be printed over nothing.
     */
    subsections: BsSubsection[];
    total: MixedAmount;
}

/** The grouped, valued balance sheet: three sections, a net worth, and an integrity check. */
export interface BalanceSheetReport {
    /** Decoder-applied discriminator (see the note above); never on the wire. */
    kind: "balanceSheet";
    asOf: ISODate;
    /** The commodity every line is valued in, or null when the journal has no base commodity. */
    base: string | null;
    value: BsValuation;
    sections: BsSection[];
    /** assets − liabilities. */
    netWorth: MixedAmount;
    /**
     * assets − liabilities − equity, EXACTLY: the engine computes it from `Dec`
     * values and never rounds it. It must be shown, never swallowed.
     *
     * It is NOT the verdict — read `balanced` for that. A journal holding
     * fractional lots leaves real residue here with nothing wrong: a priced
     * posting is worth `quantity × price` at cost, and that product carries more
     * decimal places than the cash leg paying for it can be written to.
     */
    check: MixedAmount;
    /**
     * Whether `check` is arithmetic dust rather than an imbalance — true when
     * every commodity's residual is strictly under `max(10^-p, 0.01)`, where `p`
     * is the widest precision the journal writes for that commodity. The
     * one-hundredth floor is deliberate product policy: the balance sheet
     * ignores imbalances below one cent.
     *
     * The engine decides this once and every consumer must render its ✓/✗ from
     * it. Re-deriving it locally (`maIsZero(check)`) is what made a valid
     * journal report "should be zero, but it is $0.00227970".
     */
    balanced: boolean;
    /** Present only when something noteworthy happened (commodities with no price to `base`). */
    meta?: ReportMeta;
    /** What the Commodities control offers; absent from an engine that does not list it. */
    commodities?: ReportCommodities;
}

// --- Multi-column balance sheet -----------
// The SAME tree as `BalanceSheetReport` — same keys at every level — with every
// figure an array, one entry per column. The engine pivots the columns
// (`pivot_balance_sheets`), so a group that has a balance only in later columns
// reads as an empty amount in the earlier ones rather than being missing, and
// every consumer shows the same rows in the same order.

/** One outline row across every column: one amount per column. */
export type BsColumnRow = BsRow<MixedAmount[]>;

/** One group across every column. Keyed, like `BsGroup`, by section, term and name. */
export interface BsColumnGroup {
    name: string;
    source: GroupSource;
    term: BsTerm | null;
    rows: BsColumnRow[];
    total: MixedAmount[];
}

/** One current/non-current band across every column. */
export interface BsColumnSubsection {
    term: BsTerm;
    heading: string;
    label: string;
    total: MixedAmount[];
}

/** One of the three boxes across every column. */
export interface BsColumnSection {
    kind: BsSectionKind;
    title: string;
    groups: BsColumnGroup[];
    subsections: BsColumnSubsection[];
    total: MixedAmount[];
}

/** A balance sheet at the end of each of several periods, side by side. */
export interface BalanceSheetColumns {
    /** Decoder-applied discriminator, as on `BalanceSheetReport`; never on the wire. */
    kind: "balanceSheetColumns";
    /** One per column, oldest → newest. Each column is the sheet as of its `to`. */
    columns: IsBucket[];
    base: string | null;
    value: BsValuation;
    sections: BsColumnSection[];
    netWorth: MixedAmount[];
    check: MixedAmount[];
    /** The engine's verdict per column — never re-derived from `check`. */
    balanced: boolean[];
    meta?: ReportMeta;
    commodities?: ReportCommodities;
}

// --- Grouped income statement --------
// The market-valued, adaptive-GAAP income statement. Same redesign as the
// balance sheet one section up, and deliberately the same shapes where they
// mean the same thing (`GroupSource`, `ReportMeta`, the decoder-applied `kind`).
//
// Three things make it structurally different from `BsSection`:
//
//   1. Every figure is an `Amounts`, not a `MixedAmount` — the report carries a
//      prior period beside the current one.
//   2. A section can trail SUBTOTALS (Gross profit, EBITDA, …), which print
//      between the boxes rather than inside them.
//   3. Rows carry one figure, not the `own`/`inclusive` pair, and arrive as
//      the engine's readable outline: headings, labels and indent
//      are decided in Rust, so nothing here compresses chains.
//
// `kind` is added by the decoder and is not on the wire. THREE report types now
// carry a `sections` array (this one, `SectionedReport`, `BalanceSheetReport`),
// so shape alone has never been further from telling them apart — FE-1's
// failure mode, two shapes on.

/** An inclusive date window. Used for the prior comparison period's own dates. */
export interface DateRange {
    from: ISODate;
    to: ISODate;
}

/**
 * One interval-mode column: its bucket key, its header label (the
 * engine's `bucket_label`), and the inclusive dates it covers — the first
 * clamped to the report's `from` and the last to its `to`, so a mid-month range
 * does not quietly include the rest of its first month.
 */
export interface IsBucket extends DateRange {
    key: string;
    label: string;
}

/**
 * One period-report column's display facts, served beside its key:
 * the engine's label ("Jul 2026", "Q3 2026") and the bucket's own, UNCLAMPED
 * bounds. A Total report's `{from}..{to}` key spans exactly that range.
 */
export interface PeriodInfo {
    key: string;
    label: string;
    start: ISODate;
    end: ISODate;
}

/**
 * One figure, with the comparison period's beside it.
 *
 * `prior` is OPTIONAL, and absent — not null, and never a zero — when the report
 * is not comparing. A zero would be a claim about a period that was never
 * computed; `report.prior` (the window) says definitively which case a report is
 * in, and the decoder cross-checks every `Amounts` against it.
 *
 * The prior/current join happens in RUST, over the union of section/group/
 * account keys, so a line present in only one period arrives with an explicit
 * empty amount on the other side rather than being dropped. Doing that join
 * here would be exactly the sort of key-matching that silently loses rows.
 */
export interface Amounts {
    /**
     * This line over the report's whole `[from, to]`, as displayed. In interval
     * mode that is the Total column: the SUM of `values`, each bucket valued at
     * its own end — deliberately not one whole-range valuation.
     */
    current: MixedAmount;
    /** The prior window's figure. Absent unless `IncomeStatementReport.prior` is set. */
    prior?: MixedAmount;
    /**
     * Interval mode only: one figure per `IncomeStatementReport.buckets` entry,
     * oldest → newest. Absent exactly when `buckets` is null, cross-checked by
     * the decoder the way `prior` is.
     */
    values?: MixedAmount[];
}

/**
 * Which box a section is. Closed, coded vocabulary — it mirrors the `issection:`
 * tag, which is a CODE rather than prose for the reason recorded in
 * [[account-type-not-name]]: a classification that decides membership must never
 * match English words, because the failure mode is a section that reads zero.
 *
 * Not every kind appears in every report: a section with no members is omitted
 * entirely, so an untagged personal journal yields exactly `revenue` + `opex`.
 */
export type IsSectionKind = "revenue" | "cogs" | "opex" | "depreciation" | "interest" | "tax" | "other";

/**
 * A rung of the GAAP subtotal ladder. Each is emitted only when the sections it
 * needs exist, so a journal that never asked for one never sees it.
 *
 * EBITDA sits above D&A and Operating income below it, which makes every rung a
 * running total of everything printed above it — no line is ever the sum of
 * things both above and below it.
 */
export type IsSubtotalKind = "grossProfit" | "ebitda" | "operatingIncome" | "pretaxIncome";

/**
 * One outline row inside a group. `amounts` is the figure of the
 * members the row stands for: a heading's or a depth-clipped account's whole
 * subtree within the group, an `other` row's own postings. Headings print no
 * amount; `account` is the full path, shown on hover.
 */
export interface IsRow extends OutlineFields {
    account: string;
    /** Number of `:`-separated segments in `account`. */
    depth: number;
    amounts: Amounts;
    /**
     * The Budget column: the goals placed on this row or beneath
     * it over the whole `[from, to]`, display-signed. Null when no goal sits
     * here, and always null when `IncomeStatementReport.budgeted` is false.
     */
    budget: MixedAmount | null;
}

/** A goal shown only in its section's total, because its accounts span groups. */
export interface UnplacedBudget {
    account: string;
    label: string;
}

/** One named line within a section, with its own subtotal. */
export interface IsGroup {
    name: string;
    source: GroupSource;
    /** Outline rows in display order: indent by `level`, headings carry no amount. */
    rows: IsRow[];
    /** Summed over MEMBERS, never over displayed rows, so collapsing a group cannot change it. */
    total: Amounts;
    /** Every goal placed in this group, or null (see `IsRow.budget`). */
    budget: MixedAmount | null;
}

/**
 * A ruled ladder line. It hangs off the section it FOLLOWS (`IsSection.trailing`)
 * rather than floating in a list of its own, so a subtotal can never be orphaned
 * from the box it summarizes — or survive that box being omitted.
 */
export interface IsSubtotal {
    kind: IsSubtotalKind;
    label: string;
    total: Amounts;
    /** The same running total over the boxes' goals, or null. */
    budget: MixedAmount | null;
}

/**
 * One box. Figures arrive DISPLAY-SIGNED: the engine has already flipped the
 * sections that are negative internally, so revenue and every cost section read
 * positive here and nothing on this side of the wire negates anything.
 *
 * `other` is the exception, and deliberately: a grant and a lawsuit settlement
 * can share it, so it is presented as a net contribution to income and is
 * allowed to print negative.
 */
export interface IsSection {
    kind: IsSectionKind;
    title: string;
    groups: IsGroup[];
    total: Amounts;
    /** Ladder lines printed below this box. Usually empty; never null. */
    trailing: IsSubtotal[];
    /** Every goal in this box, placed in a group or not, or null. */
    budget: MixedAmount | null;
    /** Goals counted only in `budget` because their accounts span groups. Empty without the Budget column. */
    budgetUnplaced: UnplacedBudget[];
}

/** The grouped, valued income statement: ladder-ordered boxes and a bottom line. */
export interface IncomeStatementReport {
    /** Decoder-applied discriminator (see the note above); never on the wire. */
    kind: "incomeStatement";
    from: ISODate;
    to: ISODate;
    /**
     * The window the `prior` figures cover — the immediately preceding window of
     * EQUAL LENGTH — or null when not comparing.
     *
     * Each period is valued at ITS OWN period end, matching `hledger is -V` run
     * over that range. That makes the change column noisier than constant-currency
     * would, and is the right trade: the prior column agrees with the report you
     * actually ran last year.
     */
    prior: DateRange | null;
    /**
     * Interval mode's columns, oldest → newest, or null in Total mode. Never
     * non-null alongside `prior`: an interval statement has no comparison.
     */
    buckets: IsBucket[] | null;
    /** The commodity every line is valued in, or null when the journal has no base commodity. */
    base: string | null;
    value: BsValuation;
    /** Non-empty sections only, in ladder order. */
    sections: IsSection[];
    /** The bottom line, display-signed (positive = a profit). */
    netIncome: Amounts;
    /** Whether the Budget column was asked for (`budget=1`): the wire's `netIncomeBudget` key is present. */
    budgeted: boolean;
    /** The goals' net income, or null (no goal on the statement, or no Budget column). */
    netIncomeBudget: MixedAmount | null;
    /**
     * Whether any member resolved to a section other than revenue/opex — i.e.
     * whether the journal asked for the GAAP ladder at all.
     *
     * It is the engine's, not re-derived from `sections.length`: it also decides
     * whether `opex` is titled "Expenses" or "Operating expenses", and a client
     * guessing that would relabel a box the engine had already named.
     */
    multiStep: boolean;
    /** The deepest member account's segment count, unclipped: the Depth slider's max. 0 with no members. */
    maxDepth: number;
    /** Present only when something noteworthy happened (commodities with no price to `base`). */
    meta?: ReportMeta;
    commodities?: ReportCommodities;
}

// --- Income-statement money flows (the two Sankey diagrams) ------------------
// A DECOMPOSITION of the statement above, not a second statement. `inflows` is
// "Money in": revenue lines on the source side, the accounts the money landed in
// on the target side. `outflows` is "Money out", the same two columns swapped:
// the accounts that funded the spending are sources and the cost lines targets.
//
// Every figure is a bare `Dec`, not a `MixedAmount`. This is the one report on
// the native wire that narrows money to a single commodity, because a link's
// WIDTH is one number and a second commodity beside it has nowhere to go.
// Commodities the valuation could not reach are named in `meta.unpriced`.
//
// No `kind` discriminator: this report has its own store and never enters the
// `AnyReport` union, so there is nothing to tell it apart from.

/** Which column a node sits in. Source is the left column, target the right. */
export type FlowSide = "source" | "target";

/**
 * One end of a link. `account` is a full colon-delimited account name, or null
 * when the node is a statement line (a group of the P&L).
 *
 * `key` is namespaced `g:<group>` / `a:<account>`: a group may be named after
 * the very account it holds, and `links` reference these keys.
 */
export interface FlowNode {
    key: string;
    label: string;
    side: FlowSide;
    account: string | null;
    total: Dec;
}

/** One link, by `FlowNode.key` at each end. */
export interface FlowLink {
    source: string;
    target: string;
    value: Dec;
}

/** One diagram. Nodes arrive ordered by `total` descending, links by `value` descending. */
export interface FlowGraph {
    nodes: FlowNode[];
    links: FlowLink[];
    /** Summed over the drawn `links`. */
    total: Dec;
    /**
     * The statement figure those links decompose. Equal to `total` on an
     * ordinary journal; smaller when a statement posting had no counterparty, or
     * a line netted negative over the window and so has no width to draw.
     */
    sectionTotal: Dec;
}

/** Both graphs over one window. `base: null` means the window has no income or expense to draw, and both graphs are then empty. */
export interface FlowReport {
    from: ISODate;
    to: ISODate;
    base: string | null;
    inflows: FlowGraph;
    outflows: FlowGraph;
    meta?: ReportMeta;
    commodities?: ReportCommodities;
    /**
     * As recorded: the commodities the drawn transactions hold besides `base`.
     * A width is one number, so they are left out of the diagrams, and the
     * panel names them. Absent when there are none, and whenever the report is
     * valued (what a valuation can't reach is `meta.unpriced`).
     */
    notDrawn?: readonly string[];
}

/**
 * The balance-sheet side a net-worth row's balance comes from, decided by the
 * engine from the EFFECTIVE declared type of the accounts rolled into it —
 * never by sign or name. `mixed` is a clamped row whose subtree holds both.
 */
export type PeriodRowKind = "asset" | "liability" | "mixed";

/** One period-report row: one `MixedAmount` per bucket. */
export interface PeriodRow {
    account: string;
    depth: number;
    values: MixedAmount[];
    /** Net worth only; absent on every other period report. */
    kind?: PeriodRowKind;
    /** The sum of `values`, the row's Total column. Present exactly when `PeriodReport.grandTotal` is. */
    total?: MixedAmount;
    /**
     * A fixed chart colour, by theme token NAME (never a colour string, so the
     * model stays theme-free; `format/palette.ts`'s `pinColor` resolves it).
     * Only the cash flow chart's activities set it; absent rows are coloured
     * biggest-first as always (`periodStack.ts`, rule 4).
     */
    pin?: "info" | "secondary" | "accent" | "other";
}

/** A section of the Accounts report, in display order (2026-10-28). */
export type AccountSectionKind = "assets" | "liabilities" | "equity" | "revenue" | "expenses" | "other";
export const ACCOUNT_SECTION_KINDS: readonly AccountSectionKind[] = ["assets", "liabilities", "equity", "revenue", "expenses", "other"];

/** What a section's columns hold: each period's closing balance (last column Δ), or its net change (last column Total). */
export type AccountReading = "balance" | "change";
export const ACCOUNT_READINGS: readonly AccountReading[] = ["balance", "change"];

/** One account's row. `summary` is the last column: the window's Δ for a balance, the Total for a change. */
export interface AccountReportRow {
    account: string;
    depth: number;
    values: MixedAmount[];
    summary: MixedAmount;
}

export interface AccountReportSection {
    section: AccountSectionKind;
    reading: AccountReading;
    rows: AccountReportRow[];
    /** The section's figure per period, over its unclamped accounts. */
    totals: MixedAmount[];
    summary: MixedAmount;
}

/**
 * Every account per period, each section read its own way: assets and
 * liabilities as balances with a Δ over the window, equity, revenue, expenses
 * (and anything untyped) as each period's change with a Total. As written: no
 * valuation, natural signs.
 */
export interface AccountReport {
    /** Decoder-applied discriminator; never on the wire. */
    kind: "accounts";
    buckets: string[];
    periods: PeriodInfo[];
    sections: AccountReportSection[];
    /** Reports › Accounts: what the Commodities control offers. Absent on Projections, which the engine does not list. */
    commodities?: ReportCommodities;
    /** Present on a report shown in another commodity (`valueIn`). */
    meta?: ReportMeta;
}

/** Net worth, projections, and the cash-flow chart's input: one column per bucket, oldest → newest. */
export interface PeriodReport {
    buckets: string[];
    /** One per `buckets` key, same order. */
    periods: PeriodInfo[];
    rows: PeriodRow[];
    totals: MixedAmount[];
    /**
     * The sum of `totals`, the Net row's Total column, on reports that have one. Its
     * presence is what says the report HAS a Total column — net worth's
     * snapshot columns mean nothing summed, so it never carries one.
     */
    grandTotal?: MixedAmount;
    /**
     * What a valuation left out or took from a cost. Net worth always sends
     * it: the commodities no price reaches, which its figures leave out.
     */
    meta?: ReportMeta;
    /** Net worth: the Commodities control's choices. Absent on a projection's report. */
    commodities?: ReportCommodities;
}

// Budget report (actuals vs. `~` periodic-rule goals). Structurally a period
// report whose cells are two-valued: `actual` and, when the account is part of
// the selected goal tree, `goal` (null for `<unbudgeted>` and non-budgeted
// accounts — kept distinct from an all-zero `{}` goal). The `kind` tag
// discriminates it from PeriodReport (both carry buckets/rows/totals).

/** One account × bucket cell: the actual balance and, when budgeted, its goal. */
export interface BudgetCell {
    actual: MixedAmount;
    /** Subaccount-inclusive goal, or null when the account has no goal (e.g. `<unbudgeted>`). */
    goal: MixedAmount | null;
}

/** One budget row: an account and its per-bucket cells (parallel to `buckets`). */
export interface BudgetRow {
    account: string;
    /** Number of `:`-separated segments in `account`. */
    depth: number;
    cells: BudgetCell[];
}

/** Budget report: bucket keys (oldest → newest), rows, a grand-total cell per bucket, and the span summary. */
export interface BudgetReport {
    kind: "budget";
    buckets: string[];
    /** One per `buckets` key, same order. */
    periods: PeriodInfo[];
    rows: BudgetRow[];
    totals: BudgetCell[];
    /** The Budget tab's reading: one bar per leaf budget over the whole span. */
    summary: BudgetSummary;
    /** What the Commodities choice could not convert. Absent from an engine that predates it. */
    meta?: ReportMeta;
    /** The Commodities control's choices. Absent from an engine that predates it. */
    commodities?: ReportCommodities;
}

/** How a bar is doing. `behind` is the unhealthy side of pace in either column; `over` is an expense past its whole goal. */
export type BudgetHealth = "healthy" | "behind" | "over";

/**
 * Which sentence goes under a bar; the amount it quotes travels beside it.
 * `unconverted` is a line whose actual holds a commodity other than the
 * goal's, left as recorded; `unpriced` one the chosen conversion found no
 * price for. Either way its amount is that other-commodity part.
 */
export type BudgetLabelKind = "onPlan" | "behindPace" | "aboveTarget" | "toGo" | "over" | "aheadOfPace" | "left" | "unpriced" | "unconverted";

/**
 * One bullet bar, computed by the engine (`reports/budget_summary.rs`). Every
 * amount is a MAGNITUDE — `income` says the goal was written credit-normal —
 * so nothing on this side negates or prorates.
 */
export interface BudgetBar {
    /** The account, or "" for a section's overall bar. */
    account: string;
    /** The goal was written negative: word it as earnings. */
    income: boolean;
    actual: MixedAmount;
    /** The span total. */
    goal: MixedAmount;
    /** Where `actual` should be by `asOf`. */
    pace: MixedAmount;
    /** `goal − actual`. */
    remaining: MixedAmount;
    /**
     * null for a line with no single comparison: an actual holding a commodity
     * other than the goal's (as recorded, or with no price), or a goal in
     * several commodities.
     */
    health: BudgetHealth | null;
    label: {kind: BudgetLabelKind; amount: MixedAmount | null};
}

/** One half of the Budget tab. */
export interface BudgetSummarySection {
    /** By the accounts' resolved type, never their names. */
    kind: "revenue" | "expense";
    /** The section's "spent of budgeted" bar. */
    overall: BudgetBar;
    /** One per leaf budget, in account order. */
    bars: BudgetBar[];
}

/** The span summary: Income then Expenses, each present only when it has a budget. */
export interface BudgetSummary {
    from: ISODate;
    to: ISODate;
    /** The day pace was measured at. */
    asOf: ISODate;
    /** Pace is exactly `goal × elapsedDays ÷ spanDays`. */
    elapsedDays: number;
    spanDays: number;
    sections: BudgetSummarySection[];
}

// Budget gaps (`GET /api/budget/gaps`) — what the `~` rules do NOT measure, over
// the same span as the report above. A separate payload, not a field on it: the
// report is refetched on every control change and after every goal save, and
// this answers a section the tab opens collapsed.

/** One unbudgeted category: an account with activity that no goal covers. */
export interface GapRow {
    account: string;
    /** Number of `:`-separated segments in `account`. */
    depth: number;
    /** The span total, in the journal's own signs — revenue is credit-normal (negative). */
    total: MixedAmount;
    /** `|total|`, the figure the section shows. */
    magnitude: MixedAmount;
}

/** The unbudgeted categories, split by resolved account type and ordered largest first. */
export interface BudgetGaps {
    revenue: GapRow[];
    expense: GapRow[];
    /** Inclusive span start, echoed by the engine so the section cannot mislabel its figures. */
    from: ISODate;
    /** Inclusive span end. */
    to: ISODate;
    /** `|Σ revenue|`. */
    revenueTotal: MixedAmount;
    /** `|Σ expense|`. */
    expenseTotal: MixedAmount;
    /** `|Σ revenue| + |Σ expense|` — summed separately, never netted against each other. */
    headline: MixedAmount;
    /** What the Commodities choice could not convert. Absent from an engine that predates it. */
    meta?: ReportMeta;
}

// ---------------------------------------------------------------------------
// Statement of cash flows
// ---------------------------------------------------------------------------

/**
 * One figure per column, and the Total column. For a flow the Total is the sum
 * of the columns; for a balance (beginning or ending cash) it is the first or
 * last column's, never a sum.
 */
export interface CfColumns {
    values: MixedAmount[];
    total: MixedAmount;
}

/** Where a line's name came from: a `cfgroup:` tag, or the account itself at the report's depth. */
export type CfLineSource = "group" | "account";

export type CfSectionKind = "operating" | "investing" | "financing";

/**
 * One outline row inside a line: an account, a heading over two or
 * more of the line's accounts, or a heading's own postings. Its contribution
 * (−Δ) per column is the sum of the accounts it stands for; a heading's is
 * not printed.
 */
export interface CfRow extends OutlineFields {
    /** Full account path, for hover. */
    account: string;
    amounts: CfColumns;
}

export interface CfLine {
    /** The fold key's name: the `cfgroup:` value, or the account path at the report's depth. */
    name: string;
    source: CfLineSource;
    /** What to print: the group name, or the account's own `name:` / humanized last segment. */
    label: string;
    /** The line's account (full path, for hover); null for a group line. */
    account: string | null;
    total: CfColumns;
    rows: CfRow[];
}

export interface CfSection {
    kind: CfSectionKind;
    title: string;
    /** Operating's lines do not include net income, which is `CashFlowStatement.netIncome`. */
    lines: CfLine[];
    /** Net cash from the activity. Operating's includes net income. */
    total: CfColumns;
}

/** One outline row inside a cash line, as `CfRow`. */
export interface CfCashRow extends OutlineFields {
    account: string;
    beginning: CfColumns;
    ending: CfColumns;
}

export interface CfCashLine {
    name: string;
    source: CfLineSource;
    /** As `CfLine.label`. */
    label: string;
    /** As `CfLine.account`. */
    account: string | null;
    beginning: CfColumns;
    ending: CfColumns;
    rows: CfCashRow[];
}

/** `GET /api/reports/cashflow`: net income, adjusted by every non-cash balance-sheet change, reconciled to cash. */
export interface CashFlowStatement {
    /** Decoder-applied discriminator; never on the wire. */
    kind: "cashFlow";
    from: ISODate;
    to: ISODate;
    buckets: IsBucket[];
    netIncome: CfColumns;
    sections: CfSection[];
    /** Effect of exchange rates on cash; empty in a single-currency journal. */
    exchange: CfColumns;
    /** Filtered reports only: cash the accounts held when the books began. */
    fromStarting?: CfColumns;
    /** Filtered reports only: cash moved in from, or out to, accounts the filter leaves out. */
    fromRest?: CfColumns;
    netChange: CfColumns;
    cash: CfCashLine[];
    beginningCash: CfColumns;
    endingCash: CfColumns;
    /** Net change equals ending − beginning cash in every column. False only when a posting date splits a transaction across columns. */
    reconciles: boolean;
    /** Segments in the deepest account behind any line: the Depth control's max. */
    maxDepth: number;
    /** Reports only: the commodity a Show in choice shows everything in; null as recorded. Absent on a projection's statement. */
    base?: string | null;
    /** Reports only: what a conversion left as it was, and the prices it took from costs. */
    meta?: ReportMeta;
    /** Reports only: the Commodities control's choices. */
    commodities?: ReportCommodities;
}
