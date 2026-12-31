// One filter, every page: that each request a page makes for figures carries
// it, on every tab, and that with none each request is what it always was.
//
// Page-level because leaving it out of one request is the failure: a report
// that ignores the filter shows the whole books under a line that says it
// doesn't, and nothing on screen looks wrong.

import {render, screen} from "@testing-library/svelte";
import type {Component} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {replaceState} from "$app/navigation";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import BudgetPage from "./budget/+page.svelte";
import HoldingsPage from "./holdings/+page.svelte";
import ReportsPage from "./reports/+page.svelte";

vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn(), afterNavigate: vi.fn()}));

/** Every page and tab that shows figures, and a route each must ask. */
const SURFACES: [string, Component, string][] = [
    ["/reports?tab=insights", ReportsPage, "/api/insights"],
    ["/reports?tab=bs", ReportsPage, "/api/reports/balancesheet/grouped"],
    ["/reports?tab=bs&interval=monthly", ReportsPage, "/api/reports/balancesheet/columns"],
    ["/reports?tab=is", ReportsPage, "/api/reports/incomestatement/grouped"],
    ["/reports?tab=cf", ReportsPage, "/api/reports/cashflow"],
    ["/reports?tab=nw", ReportsPage, "/api/reports/networth"],
    ["/reports?tab=accounts", ReportsPage, "/api/reports/accounts"],
    ["/reports?tab=subs", ReportsPage, "/api/subscriptions"],
    ["/holdings", HoldingsPage, "/api/holdings"],
    ["/holdings?tab=other", HoldingsPage, "/api/holdings/other"],
    ["/budget", BudgetPage, "/api/budget"],
];

/** Requests for figures, which a filter narrows: not the engine's settings, prices or files. */
const FIGURES = /^\/api\/(reports\/|insights|saas|subscriptions|holdings(\/(other|series|other\/series|lots))?$|budget(\/gaps)?$)/;

let asked: URL[] = [];
const figures = (): URL[] => asked.filter((url) => FIGURES.test(url.pathname));

beforeEach(async () => {
    await connectFakeEngine({"/api/filter/preview": {transactions: 179, totalTransactions: 403, error: null}});
    const answer = globalThis.fetch as unknown as (url: string) => Promise<Response>;
    asked = [];
    vi.stubGlobal("fetch", (url: string) => {
        asked.push(new URL(String(url)));
        return answer(String(url));
    });
});

afterEach(async () => {
    await reportFilter.apply("");
    vi.unstubAllGlobals();
    vi.mocked(replaceState).mockClear();
    window.history.replaceState(null, "", "/");
});

const ZERO = {mantissa: "0", places: 0};
const NO_RATES = {unpriced: [], fromCosts: []};
const NO_CHOICE = {present: ["$"], showIn: [], hasCosts: false};
const TOTALS = {marketValue: ZERO, basis: ZERO, gain: ZERO, gainPct: null, realised: ZERO};
const OTHER_TOTALS = {value: ZERO, cost: null, change: null, changePct: null};
const SERIES = {base: "$", points: [], hasBasis: false, anchor: null, returnAnchor: null, liveAt: null};
/** The smallest answers that count as figures, by route. */
const ANSWERS: Record<string, unknown> = {
    "/api/reports/balancesheet/grouped": {
        asOf: "2026-06-30",
        base: "$",
        value: "market",
        sections: [],
        netWorth: {},
        check: {},
        balanced: true,
    },
    "/api/subscriptions": {
        asOf: "2026-06-30",
        lookbackStart: "2024-06-30",
        monthly: [],
        annual: [],
        monthlyTotals: [],
        annualTotals: [],
        meta: NO_RATES,
        commodities: NO_CHOICE,
    },
    "/api/holdings": {
        asOf: "2026-06-30",
        base: "$",
        holdings: [],
        closed: [],
        accounts: [],
        totals: TOTALS,
        topGainers: [],
        topLosers: [],
        warnings: [],
        liveAt: null,
        totalsByCurrency: [{currency: "$", totals: TOTALS}],
        commodities: NO_CHOICE,
        meta: NO_RATES,
    },
    "/api/holdings/series": SERIES,
    "/api/holdings/other": {
        asOf: "2026-06-30",
        base: "$",
        holdings: [],
        accounts: [],
        totals: OTHER_TOTALS,
        warnings: [],
        liveAt: null,
        totalsByCurrency: [{currency: "$", totals: OTHER_TOTALS}],
        commodities: NO_CHOICE,
        meta: NO_RATES,
    },
    "/api/holdings/other/series": SERIES,
    "/api/holdings/lots": {asOf: "2026-06-30", base: "$", lots: [], realised: []},
    "/api/budget": {
        buckets: [],
        periods: [],
        rows: [],
        totals: [],
        summary: {from: "2026-05-01", to: "2026-06-30", asOf: "2026-06-30", elapsedDays: 1, spanDays: 1, sections: []},
        meta: NO_RATES,
        commodities: NO_CHOICE,
    },
};

const written = (): string | null => {
    const url = vi.mocked(replaceState).mock.calls.at(-1)?.[0];
    return url === undefined ? null : new URL(String(url), "http://x").searchParams.get("q");
};

describe("COMPONENT pages under the reports' filter", () => {
    it.each(SURFACES)("%s asks for filtered figures, and keeps the filter in its URL", async (at, Page, route) => {
        await reportFilter.apply(":js");
        window.history.replaceState(null, "", at);
        render(Page);
        await vi.waitFor(() => expect(figures().map((url) => url.pathname)).toContain(route));
        await vi.waitFor(() => expect(written()).toBe(":js"));
        expect(figures().filter((url) => url.searchParams.get("q") !== ":js")).toEqual([]);
    });

    // The figures on screen are the whole books' until the filtered ones come,
    // under a line that already names the filter.
    it.each([
        ["/reports?tab=bs", "/api/reports/balancesheet/grouped", null, ReportsPage],
        ["/reports?tab=subs", "/api/subscriptions", null, ReportsPage],
        ["/holdings", "/api/holdings", null, HoldingsPage],
        ["/holdings", "/api/holdings/lots", "L", HoldingsPage],
        ["/holdings?tab=other", "/api/holdings/other", null, HoldingsPage],
        ["/budget", "/api/budget", null, BudgetPage],
    ] as const)("%s marks the figures it has while it waits for filtered ones from %s (key %s)", async (at, route, key, Page) => {
        const release = Promise.withResolvers<void>();
        await connectFakeEngine({...ANSWERS, "/api/filter/preview": {transactions: 179, totalTransactions: 403, error: null}});
        const answer = globalThis.fetch as unknown as (url: string) => Promise<Response>;
        vi.stubGlobal("fetch", async (url: string) => {
            const {pathname, searchParams} = new URL(String(url));
            asked.push(new URL(String(url)));
            // Only this route is slow: what is dimmed must be for it.
            if (pathname === route && searchParams.has("q")) await release.promise;
            return answer(String(url));
        });
        window.history.replaceState(null, "", at);
        const {container} = render(Page);
        const busy = (): Element | null => container.querySelector('[aria-busy="true"]');
        const answered = (query: boolean): boolean => asked.some((url) => url.pathname === route && url.searchParams.has("q") === query);
        if (key !== null) {
            await vi.waitFor(() => expect(asked.map((url) => url.pathname)).toContain("/api/holdings"));
            await vi.waitFor(() => keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true})));
        }
        await vi.waitFor(() => expect(answered(false)).toBe(true));
        await vi.waitFor(() => expect(busy()).toBeNull());
        await new Promise((resolve) => setTimeout(resolve, 50));
        expect(screen.queryByRole("button", {name: "Retry"})).toBeNull();

        await reportFilter.apply(":js");
        await vi.waitFor(() => expect(answered(true)).toBe(true));
        await new Promise((resolve) => setTimeout(resolve, 50));
        expect(busy()?.className).toContain("opacity-60");
        release.resolve();
        await vi.waitFor(() => expect(busy()).toBeNull());
    });

    it.each(SURFACES)("%s asks for exactly what it always did without one", async (at, Page, route) => {
        window.history.replaceState(null, "", at);
        render(Page);
        await vi.waitFor(() => expect(figures().map((url) => url.pathname)).toContain(route));
        await new Promise((resolve) => setTimeout(resolve, 300));
        expect(asked.filter((url) => url.searchParams.has("q") || url.searchParams.has("within"))).toEqual([]);
        expect(written()).toBeNull();
    });
});
