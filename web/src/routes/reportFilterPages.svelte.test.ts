// One filter, every page: that each request a page makes for figures carries
// it, on every tab, and that with none each request is what it always was.
//
// Page-level because leaving it out of one request is the failure: a report
// that ignores the filter shows the whole books under a line that says it
// doesn't, and nothing on screen looks wrong.

import {render} from "@testing-library/svelte";
import type {Component} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {replaceState} from "$app/navigation";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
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

    it.each(SURFACES)("%s asks for exactly what it always did without one", async (at, Page, route) => {
        window.history.replaceState(null, "", at);
        render(Page);
        await vi.waitFor(() => expect(figures().map((url) => url.pathname)).toContain(route));
        await new Promise((resolve) => setTimeout(resolve, 300));
        expect(asked.filter((url) => url.searchParams.has("q") || url.searchParams.has("within"))).toEqual([]);
        expect(written()).toBeNull();
    });
});
