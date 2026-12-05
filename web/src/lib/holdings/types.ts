// Holdings report contracts (WP-10). Pure TS: no Svelte/DOM imports — ports
// to Rust later. Computed by ./engine.ts over the normalized journal.

import type {Dec, MixedAmount} from "../domain/money";
import type {ISODate} from "../domain/types";

/**
 * Gain/loss window selector, and the window of the value-over-time chart beside
 * it. "all" = all-time gain (marketValue − basis, the original behavior). Every
 * other value is WINDOWED: the report's gain/gainPct become marketValue −
 * value-at-window-start, keyed off a `gainSince` date derived from the scope's
 * asOf (see ui/gainPeriod.ts). basis stays all-time.
 */
export type GainPeriod = "1wk" | "1mo" | "3mo" | "ytd" | "12mo" | "5yr" | "all";

export interface HoldingsScope {
    /** Subtree roots, same invariant as JournalFilter. */
    accounts: ReadonlySet<string>;
    /** include + empty set = everything. */
    mode: "include" | "exclude";
    asOf: ISODate;
    /** Gain window: "all" sends no gainSince (all-time), others narrow the gain to a period. */
    gainPeriod: GainPeriod;
    /**
     * The holdings filter (plan 47 D6): which rows the CHART and the stat tiles
     * are narrowed to — symbols on the Stocks tab, account names on Other.
     * Empty = every row. Switching tab clears it, so it always names rows of the
     * tab on screen. The table, pie and gainers/losers ignore it (they keep every
     * row so the next one is still there to click) and only highlight it.
     */
    holdings: ReadonlySet<string>;
}

export interface Holding {
    symbol: string;
    /** `name:` tag, else symbol. */
    name: string;
    /** In-scope accounts currently holding shares; empty for a net-short row. */
    accounts: string[];
    /**
     * Non-zero by construction (a sold-out position is dropped), but NOT always
     * positive: a symbol sold without ever being bought is reported net-SHORT,
     * because the balance sheet carries and values exactly those shares. The
     * holdings page hides such rows and explains it — see
     * ui/view.ts `partitionShortPositions`.
     */
    shares: Dec;
    /** null = tainted (some lot lacks a cost, or the pool went short). */
    basis: Dec | null;
    /** Date the current position was opened (first lot since shares were last ≤ 0); null only if never bought in scope. */
    firstBasisDate: ISODate | null;
    price: {qty: Dec; date: ISODate; source: "directive" | "cost"} | null;
    /** shares × price, null when unpriced. */
    marketValue: Dec | null;
    /**
     * The UNREALIZED gain: marketValue − basis, or under a gain window its change
     * over the window (hledger 2's `holdings -b` UGain). Null when an input is missing.
     */
    gain: Dec | null;
    /** Display-boundary number: `gain` over the basis, or over the window's start value plus the net cost added; null when that is not positive. */
    gainPct: number | null;
    /**
     * The gain realized by sales (proceeds less the cost of the shares sold: their
     * average cost, or on a lot book the lots' own), all time or in the gain window.
     * Null when unknowable. `gain + realised` is hledger's `bal --gain`.
     */
    realised: Dec | null;
}

/** A position sold out over the period whose sales realized a gain: no row, but counted in `totals.realised`. */
export interface ClosedPosition {
    symbol: string;
    name: string;
    realised: Dec | null;
}

export interface HoldingsWarning {
    symbol: string;
    /**
     * `ticker-mismatch` (plan 48): Yahoo answered this symbol's ticker with
     * something that is not what the journal says it is — a coin-tagged
     * commodity answered by an ETF, or an untagged `BTC` priced as one.
     */
    kind: "missing-basis" | "negative-shares" | "unpriced" | "ticker-mismatch";
    message: string;
}

export interface HoldingsReport {
    asOf: ISODate;
    base: string;
    /** shares !== 0, sorted market value desc (unpriced last, by symbol). */
    holdings: Holding[];
    /**
     * Every account that could EVER be a stock row — the scope chooser's option
     * list, sorted, computed over the whole journal with the scope and `asOf`
     * deliberately ignored so options never vanish while a scope is being
     * composed.
     *
     * From the ENGINE, and it has to be: this was once derived in the SPA as
     * "every account that ever held a non-currency commodity", which offered a
     * `holdings: other` house — booked as `1 HOME` so P directives can revalue it
     * — as a STOCKS filter, where selecting it can only ever produce an empty
     * report. Membership turns on the `holdings:` account tag, and the SPA's
     * account declarations carry a name and a type, never the tags.
     */
    accounts: string[];
    /** `marketValue` sums every priced row, net-short rows included (negatively), so it reconciles with net worth. */
    totals: {marketValue: Dec; basis: Dec | null; gain: Dec | null; gainPct: number | null; realised: Dec | null};
    /** Positions closed over the period with a realized gain (their gain is in `totals.realised`). */
    closed: ClosedPosition[];
    /** gainPct > 0 only, sorted desc, ≤ 5. */
    topGainers: Holding[];
    /** gainPct < 0 only, sorted asc, ≤ 5 (zero-gain holdings in neither list). */
    topLosers: Holding[];
    /** Scope-local, rendered inline on the page. */
    warnings: HoldingsWarning[];
    /**
     * Unix seconds of the newest intraday quote this report was valued with
     * (plan 47 D10, `live=1`), or null when every price is a saved one. Absent
     * on an engine from before plan 47, which decodes as null.
     */
    liveAt: number | null;
}

// Other holdings (plans/14): the tracked assets that are neither a security nor
// cash — a house, a van, a partnership interest. Served by GET
// /api/holdings/other; the trend under it reuses HoldingsSeries below byte for
// byte, which is what lets HoldingsTrend.svelte render both tabs.
//
// The key is what makes this a second engine rather than a filter on the first:
// `Holding` is SYMBOL-keyed, and the stock engine drops every currency amount
// before it starts, so a house booked as `$150,000.00` produces no pool and no
// row. An other holding is ACCOUNT-keyed — the thing you own is the account, and
// its value is that account's balance.

export interface OtherHolding {
    /** Full account path. The row identity: rows are flat, one per posting-bearing account, no subtree roll-up. */
    account: string;
    /** Nearest declared `name:` tag, else the account's last segment. */
    name: string;
    /**
     * The balance AS WRITTEN — every commodity, unvalued. This is what lets the
     * table print "1 HOUSE" beside a dollar value: booking an asset as its own
     * commodity is the only way a dollar journal makes it revalue, and the unit
     * is the evidence that it can.
     */
    commodities: MixedAmount;
    /** Market value in `base` at `asOf`. null when any held commodity is unpriceable. */
    value: Dec | null;
    /** Balance at cost (`-B`), valued into `base`. */
    cost: Dec | null;
    /**
     * `value − reference`, where `reference` is `cost` for an all-time window and
     * the value recomputed at `gainSince` otherwise — the stock engine's rule
     * verbatim, so the scope bar's window control means the same thing on both
     * tabs. For a dollar-booked van, all-time change is honestly zero.
     */
    change: Dec | null;
    /** Display-boundary number; null when the reference is missing or zero. */
    changePct: number | null;
}

/**
 * The engine's totals, summed over the rows that carry the needed input and
 * NEVER recomputed in the UI. An unpriced row contributes to nothing and raises
 * a warning instead, exactly as on the Stocks tab — which is why every field but
 * `value` is nullable.
 */
export interface OtherHoldingsTotals {
    value: Dec;
    cost: Dec | null;
    change: Dec | null;
    changePct: number | null;
}

export interface OtherHoldingsWarning {
    account: string;
    /**
     * `unpriced`: the row's value has no price route, so it is excluded and
     * sorted last. `unpriced-cost`: the value is fine but the at-cost basis is
     * not, so cost/change are blank. The engine never emits both for one row.
     */
    kind: "unpriced" | "unpriced-cost";
    message: string;
}

export interface OtherHoldingsReport {
    asOf: ISODate;
    base: string;
    /** value desc, unpriced last, then by account. */
    holdings: OtherHolding[];
    /**
     * Every account that could EVER be an Other row — the scope chooser's option
     * list, sorted, computed over the whole journal with the scope and `asOf`
     * deliberately ignored so options never vanish while a scope is being
     * composed. Exactly `HoldingsReport.accounts`' contract, and disjoint from
     * it: nothing may be offered on both tabs.
     */
    accounts: string[];
    totals: OtherHoldingsTotals;
    /** Scope-local, rendered inline on the page. */
    warnings: OtherHoldingsWarning[];
    /** As `HoldingsReport.liveAt`. */
    liveAt: number | null;
}

// Holdings-over-time series (served by GET /api/holdings/series, and by
// /api/holdings/other/series in the identical shape). Kept here — the former
// client-side series.ts engine was dropped when /holdings went native.
export interface HoldingsPoint {
    /** Snapshot date: the bucket's last day, clamped so the final point never overshoots scope.asOf. */
    date: ISODate;
    /** Bucket key (e.g. "2026-07"), for axis labels. */
    bucket: string;
    /** Human bucket label (e.g. "Jul 2026"). */
    label: string;
    /** Total priced market value at `date`, in the base commodity (unpriced holdings excluded, per the honest-totals rule). */
    marketValue: Dec;
    /** Total cost basis at `date`, null when any held lot is tainted or unpriced (same refusal as HoldingsReport.totals.basis). */
    basis: Dec | null;
    /**
     * Net money INTO the scoped holdings during the bucket ending at this point
     * (plan 47 A1): buys at cost paid, sells at proceeds (negative), transfers
     * in or out of scope. Zero on the first point. Drives the Value chart's
     * bought/sold markers.
     */
    flow: Dec;
    /**
     * Cumulative time-weighted return since the window's first point, as a
     * fraction (0.123 = +12.3 %), Modified Dietz per bucket, chain-linked; null
     * before anything is held. Buying and selling do not move it (A1b). A plain
     * number: it only ever places a line on a percent axis.
     */
    returnPct: number | null;
}

export interface HoldingsSeries {
    base: string;
    /** Oldest → newest, length = requested count. */
    points: HoldingsPoint[];
    /** True when at least one point has a non-null basis (so the UI knows whether to draw the basis line). */
    hasBasis: boolean;
    /**
     * The y-axis anchor (plan 47 D1/D2): min and max of the value over a horizon
     * at least as long as the shown window (`anchor=1yr|5yr|all`), leading
     * points ≤ 0 skipped, unioned with the shown points — UNPADDED (padding is
     * presentation, `ui/yAxis.ts`). Null when the request carried no anchor,
     * when nothing in the horizon is > 0, and on an engine from before plan 47.
     *
     * Numbers, not Decs: it only ever places an axis, like `gainPct` only ever
     * labels one — no total is computed from it.
     */
    anchor: {min: number; max: number} | null;
    /**
     * The Performance chart's anchor (plan 47 A1c): min and max of the return
     * index over the same horizon as `anchor`, REBASED to the window's first
     * point, as fractions. Unpadded. Null when the request carried no anchor or
     * nothing in the horizon had a return.
     */
    returnAnchor: {min: number; max: number} | null;
    /** As `HoldingsReport.liveAt`: the newest intraday quote the last point was valued with. */
    liveAt: number | null;
}
