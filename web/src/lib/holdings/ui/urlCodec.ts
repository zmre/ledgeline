// Pure holdings-scope ⇄ URL-query codec. No
// Svelte/DOM/$app imports so the round-trip is unit-testable under node; browser
// glue lives in urlSync.ts.
//
// Scheme: `?asof=&acct=&mode=&gain=&hold=&tab=&view=`, plus the Commodities
// choice as the reports write it (`in=`, `only=`/`except=`; see
// `commodityChoiceToSearch`). An absent choice means the remembered one, which
// the caller passes in: it is this ledger's, not a scope from earlier.
// Absent params ALWAYS mean the fresh-visit defaults — asOf today, no accounts,
// include mode, the last 12 months, no holdings filter, Stocks tab, the Value
// chart — never a
// remembered date, so `today` is threaded through both directions (injectable
// for tests). Account names and `hold` keys (symbols, or account names on the
// Other tab) are individually percent-encoded before the comma join so names
// containing commas survive (same as filters/urlCodec).
//
// `tab` is here rather than in a params module of its own because this screen
// must have exactly ONE writer to its query string. The scope is mirrored by a
// store subscription (urlSync.ts); a second `searchMirror` for the tab would
// race it, and whichever debounce fired last would erase the other's keys. So
// the tab travels with the scope through `stateToSearch`, while staying OUT of
// `HoldingsScope` itself — scope is the report resource's refetch key, and a tab
// in it would refetch the stock report on every tab click. The chart's
// Value / Performance switch (`view`) travels the same way.
import {AS_RECORDED, type CommodityChoice} from "#lib/components/commodityChoice.js";
import type {ISODate} from "#lib/domain/types.js";
import {DEFAULT_CHART_VIEW, isChartView, isTab, TAB_ORDER, type ChartView, type HoldingsTab} from "#lib/holdings/params.js";
import type {GainPeriod, HoldingsScope} from "#lib/holdings/types.js";
import {DEFAULT_GAIN_PERIOD, isGainPeriod} from "./gainPeriod";
import {safeDecode} from "#lib/url/safeDecode.js";
import {commodityChoiceToSearch, searchCommodityChoice} from "#lib/reports/ui/params.js";

const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;

/** Derived, not restated, so the default tab and the strip's first tab cannot drift apart. */
const DEFAULT_TAB: HoldingsTab = TAB_ORDER[0];

/** Everything the holdings screen restores from — and mirrors into — the query string. */
export interface HoldingsUrlState {
    scope: HoldingsScope;
    tab: HoldingsTab;
    /** What the Stocks chart plots. */
    view: ChartView;
}

/** The scope half, as params, so the tab can join it without a second codec re-encoding anything. */
function scopeParams(scope: HoldingsScope, today: ISODate): URLSearchParams {
    const params = new URLSearchParams();
    if (scope.asOf !== today) params.set("asof", scope.asOf);
    if (scope.accounts.size > 0) params.set("acct", joinList(scope.accounts));
    if (scope.mode !== "include") params.set("mode", scope.mode);
    if (scope.gainPeriod !== DEFAULT_GAIN_PERIOD) params.set("gain", scope.gainPeriod);
    if (scope.holdings.size > 0) params.set("hold", joinList(scope.holdings));
    commodityChoiceToSearch(scope.commodities, params);
    return params;
}

/** A set as one comma list: sorted (so equal sets are equal URLs), each item percent-encoded. */
function joinList(items: ReadonlySet<string>): string {
    return [...items].sort().map(encodeURIComponent).join(",");
}

/** The inverse of `joinList`; absent or empty → the empty set. Never throws: `?acct=%` must not break the mount (SEC-12). */
function splitList(raw: string | null): Set<string> {
    return raw === null || raw === ""
        ? new Set<string>()
        : new Set(
              raw
                  .split(",")
                  .filter((s) => s !== "")
                  .map(safeDecode)
          );
}

/** Serialize to a query string ("" when everything is the default for `today`). No leading "?". */
export function scopeToSearch(scope: HoldingsScope, today: ISODate): string {
    return scopeParams(scope, today).toString();
}

/**
 * Serialize scope, tab and chart view — the one function the URL sync writes through.
 *
 * `tab` is omitted on the default, exactly like every other param here: a link
 * to the screen everyone opens on should not carry a key naming it, and a
 * fresh-visit URL stays bare.
 */
export function stateToSearch(state: HoldingsUrlState, today: ISODate): string {
    const params = scopeParams(state.scope, today);
    if (state.tab !== DEFAULT_TAB) params.set("tab", state.tab);
    if (state.view !== DEFAULT_CHART_VIEW) params.set("view", state.view);
    return params.toString();
}

/**
 * A choice as Holdings can show it: never at cost (a holding's basis is its
 * cost already, and the engine refuses the view). A remembered or linked
 * `cost=1` is dropped rather than refused, so the page still opens.
 */
export function holdingsChoice(choice: CommodityChoice): CommodityChoice {
    return choice.atCost ? {...choice, atCost: false} : choice;
}

/**
 * Parse a query string (with or without leading "?"); absent/malformed params
 * fall back to today/empty/include, and to `commodities` — the remembered
 * choice — when the link states none.
 */
export function searchToScope(search: string, today: ISODate, commodities: CommodityChoice = AS_RECORDED): HoldingsScope {
    const params = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    const asof = params.get("asof");
    const gain = params.get("gain");
    const gainPeriod: GainPeriod = isGainPeriod(gain) ? gain : DEFAULT_GAIN_PERIOD;
    return {
        asOf: asof !== null && ISO_DATE.test(asof) ? asof : today,
        accounts: splitList(params.get("acct")),
        mode: params.get("mode") === "exclude" ? "exclude" : "include",
        gainPeriod,
        holdings: splitList(params.get("hold")),
        commodities: holdingsChoice(searchCommodityChoice(params) ?? commodities),
    };
}

/**
 * Parse scope, tab and chart view. An absent, empty or unknown `tab` opens Stocks rather
 * than stranding the page on a blank sub-screen — the same refusal `isTab`
 * exists for, and the reason a stale link from another surface cannot break this
 * one. An unknown `view` opens the Value chart, for the same reason.
 */
export function searchToState(search: string, today: ISODate, commodities: CommodityChoice = AS_RECORDED): HoldingsUrlState {
    const params = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    const tab = params.get("tab");
    const view = params.get("view");
    return {
        scope: searchToScope(search, today, commodities),
        tab: tab !== null && isTab(tab) ? tab : DEFAULT_TAB,
        view: view !== null && isChartView(view) ? view : DEFAULT_CHART_VIEW,
    };
}
