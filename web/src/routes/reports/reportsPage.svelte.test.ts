// The Reports PAGE and its remembered Commodities choices, mounted for real in
// jsdom against a stubbed `fetch` (`#lib/testing/fakeEngine`).
//
// Page-level because the property is the page's: it holds a link's choice for
// the tab the link opened on, and follows the remembered choices when they
// change under it. What it writes to the address bar is the observable.

import {render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {replaceState} from "$app/navigation";
import {settings} from "#lib/stores/settings.svelte.js";
import type {CommodityChoice} from "#lib/components/commodityChoice.js";
import {unchosenChoices} from "#lib/reports/ui/params.js";
import {connectFakeEngine, FAKE_ENGINE, journalInfoBody, routes, uiPrefsBody} from "#lib/testing/fakeEngine.js";
import Page from "./+page.svelte";

// The URL mirror writes through SvelteKit's router, which a bare mount has not
// started: the mock records what it would have written.
vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn()}));

/** The query string the page last wrote to the address bar. */
const written = (): URLSearchParams => {
    const url = vi.mocked(replaceState).mock.calls.at(-1)?.[0];
    return new URLSearchParams(String(url ?? "").split("?")[1] ?? "");
};

afterEach(() => {
    vi.unstubAllGlobals();
    vi.mocked(replaceState).mockClear();
    window.history.replaceState(null, "", "/");
});

const HUNDRED = {$: {mantissa: "100", places: 0}};
/** A small balance sheet in dollars, as the engine answers `value=main`. */
const MAIN_SHEET = {
    asOf: "2026-06-30",
    base: "$",
    value: "market",
    sections: [
        {kind: "assets", title: "Assets", groups: [], subsections: [], total: HUNDRED},
        {kind: "liabilities", title: "Liabilities", groups: [], subsections: [], total: {}},
        {kind: "equity", title: "Equity", groups: [], subsections: [], total: HUNDRED},
    ],
    netWorth: HUNDRED,
    check: {},
    balanced: true,
    meta: {unpriced: [], fromCosts: []},
    commodities: {present: ["$", "STK1", "STK2"], showIn: ["$"], hasCosts: false},
    mainMoney: "$",
};

describe("COMPONENT Reports page — with no Commodities choice", () => {
    /** The balance sheet's requests, in order. */
    async function asked(prefs: Parameters<typeof uiPrefsBody>[0], search: string): Promise<URLSearchParams[]> {
        await connectFakeEngine();
        const table = routes({"/api/ui-prefs": uiPrefsBody(prefs), "/api/journal": journalInfoBody(), "/api/reports/balancesheet/grouped": MAIN_SHEET});
        const seen: string[] = [];
        vi.stubGlobal("fetch", (url: string) => {
            if (url.includes("/api/reports/balancesheet")) seen.push(url);
            return table(url);
        });
        await settings.loadUiPrefs(FAKE_ENGINE);
        window.history.replaceState(null, "", `/reports?${search}`);
        render(Page);
        await vi.waitFor(() => expect(seen.length).toBeGreaterThan(0));
        await new Promise((resolve) => setTimeout(resolve, 400));
        expect(screen.queryByTestId("reports-error")).toBeNull();
        expect(screen.getByTestId("bs-section-assets")).toBeTruthy();
        return seen.map((url) => new URL(url).searchParams);
    }

    it("asks once, for the main money, and never first as recorded", async () => {
        const requests = await asked({}, "tab=bs&asof=2026-06-30");
        expect(requests.map((q) => q.get("value"))).toEqual(["main"]);
        expect(written().has("in"), "the link still states nothing").toBe(false);
        expect(written().has("show")).toBe(false);
    });

    it("asks for what is remembered instead, As recorded too", async () => {
        const plain = {showIn: null, atCost: false, except: []};
        const requests = await asked(
            {reportCommodities: {...unchosenChoices(), bs: {...plain, asRecorded: true} as CommodityChoice}},
            "tab=bs&asof=2026-06-30"
        );
        expect(requests.map((q) => q.get("value"))).toEqual(["none"]);
        expect(written().get("show")).toBe("recorded");
    });

    it("a link's As recorded wins over what is remembered", async () => {
        const euros = {showIn: "€", atCost: false, except: []};
        const requests = await asked({reportCommodities: {...unchosenChoices(), bs: euros}}, "tab=bs&asof=2026-06-30&show=recorded");
        expect(requests.map((q) => [q.get("value"), q.get("valueIn")])).toEqual([["none", null]]);
    });
});

describe("COMPONENT Reports page — a link's Commodities choice", () => {
    it("outlives a reconnect that reads the same remembered choices", async () => {
        await connectFakeEngine();
        window.history.replaceState(null, "", "/reports?tab=bs&in=EUR");
        render(Page);
        await vi.waitFor(() => expect(written().get("in")).toBe("EUR"));

        // A reconnect: the engine's view state read again, the same choices
        // under a new object.
        const before = settings.reportCommodities;
        vi.stubGlobal("fetch", routes({"/api/ui-prefs": uiPrefsBody({reportCommodities: before})}));
        await settings.loadUiPrefs(FAKE_ENGINE);
        expect(settings.reportCommodities).not.toBe(before);
        // Give the page's effects and the debounced mirror their turn.
        await new Promise((resolve) => setTimeout(resolve, 400));
        expect(written().get("tab")).toBe("bs");
        expect(written().get("in")).toBe("EUR");
    });
});
