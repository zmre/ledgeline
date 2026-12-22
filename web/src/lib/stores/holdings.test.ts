import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {AS_RECORDED} from "#lib/components/commodityChoice.js";
import type {GainPeriod, HoldingsScope} from "#lib/holdings/types.js";
import {localToday} from "./filters.svelte";
import {defaultScope, holdingsData, holdingsScope, holdingsTab, intradayWindow, liveFor, otherHoldingsData, trendQuery} from "./holdings.svelte";
import {keepUiPrefsOnFakeEngine} from "#lib/testing/fakeEngine.js";

/** Set "Intraday values" as the engine would hand it over, keeping whatever `fetch` the test has stubbed. */
async function intradayChecked(on: boolean): Promise<void> {
    const fetch = globalThis.fetch;
    await keepUiPrefsOnFakeEngine({intradayQuotes: on});
    vi.stubGlobal("fetch", fetch);
}

describe("UNIT holdings scope store (module state, reset between tests)", () => {
    beforeEach(() => {
        holdingsScope.replace(defaultScope());
    });

    it("defaults to include-everything as of today, the last 12 months (never a remembered date)", () => {
        expect(holdingsScope.value.asOf).toBe(localToday());
        expect(holdingsScope.value.mode).toBe("include");
        expect(holdingsScope.value.accounts.size).toBe(0);
        expect(holdingsScope.value.gainPeriod).toBe("12mo");
    });

    it("toggleAccount keeps the subtree-root invariant (same rules as the journal filters)", () => {
        holdingsScope.toggleAccount("assets:broker:taxable:vti");
        holdingsScope.toggleAccount("assets:broker:taxable:aapl");
        holdingsScope.toggleAccount("assets:broker");
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
        holdingsScope.toggleAccount("assets:broker:taxable:vti");
        expect(holdingsScope.value.accounts.size).toBe(0);
    });

    it("setMode switches include/exclude and keeps the selection", () => {
        holdingsScope.toggleAccount("assets:broker");
        holdingsScope.setMode("exclude");
        expect(holdingsScope.value.mode).toBe("exclude");
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
    });

    it("setAsOf changes only the date", () => {
        holdingsScope.toggleAccount("assets:broker");
        holdingsScope.setAsOf("2025-01-01");
        expect(holdingsScope.value.asOf).toBe("2025-01-01");
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
    });

    it("setGainPeriod changes only the gain window", () => {
        holdingsScope.toggleAccount("assets:broker");
        holdingsScope.setAsOf("2025-01-01");
        holdingsScope.setGainPeriod("ytd");
        expect(holdingsScope.value.gainPeriod).toBe("ytd");
        expect(holdingsScope.value.asOf).toBe("2025-01-01");
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
    });

    it("setCommodities keeps the rest of the scope and drops at cost", () => {
        holdingsScope.toggleAccount("assets:broker");
        holdingsScope.selectHoldings(["VTI"]);
        holdingsScope.setCommodities({showIn: "€", atCost: true, except: ["AUD"]});
        expect(holdingsScope.value.commodities).toEqual({showIn: "€", atCost: false, except: ["AUD"]});
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
        expect([...holdingsScope.value.holdings]).toEqual(["VTI"]);
        holdingsScope.setCommodities(AS_RECORDED);
        expect(holdingsScope.value.commodities).toEqual(AS_RECORDED);
    });

    it("clear drops the selection but keeps mode, asOf and gain window", () => {
        holdingsScope.toggleAccount("assets:broker");
        holdingsScope.setMode("exclude");
        holdingsScope.setAsOf("2025-01-01");
        holdingsScope.setGainPeriod("12mo");
        holdingsScope.clear();
        expect(holdingsScope.value.accounts.size).toBe(0);
        expect(holdingsScope.value.mode).toBe("exclude");
        expect(holdingsScope.value.asOf).toBe("2025-01-01");
        expect(holdingsScope.value.gainPeriod).toBe("12mo");
    });

    it("replace swaps the whole scope and copies the account set", () => {
        const accounts = new Set(["assets:broker"]);
        holdingsScope.replace({accounts, mode: "exclude", asOf: "2024-12-31", gainPeriod: "ytd", holdings: new Set(["VTI"]), commodities: AS_RECORDED});
        accounts.add("expenses"); // caller mutation must not leak in
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
        expect(holdingsScope.value.mode).toBe("exclude");
        expect(holdingsScope.value.asOf).toBe("2024-12-31");
        expect(holdingsScope.value.gainPeriod).toBe("ytd");
        expect([...holdingsScope.value.holdings]).toEqual(["VTI"]);
    });
});

describe("UNIT holdings filter", () => {
    beforeEach(() => {
        holdingsTab.value = "stocks";
        holdingsScope.replace(defaultScope());
    });

    it("toggles one row in and out, keeping the rest of the scope", () => {
        holdingsScope.toggleAccount("assets:broker");
        holdingsScope.toggleHolding("VTI");
        holdingsScope.toggleHolding("AAPL");
        expect([...holdingsScope.value.holdings].sort()).toEqual(["AAPL", "VTI"]);
        holdingsScope.toggleHolding("VTI");
        expect([...holdingsScope.value.holdings]).toEqual(["AAPL"]);
        expect([...holdingsScope.value.accounts]).toEqual(["assets:broker"]);
    });

    it("a click selects exactly its holdings, and the same click clears them", () => {
        holdingsScope.toggleHolding("AAPL");
        holdingsScope.selectHoldings(["VTI"]);
        expect([...holdingsScope.value.holdings]).toEqual(["VTI"]);
        holdingsScope.selectHoldings(["VTI"]);
        expect(holdingsScope.value.holdings.size).toBe(0);
    });

    it("switching tab clears it: symbols are no filter for the Other tab's accounts", () => {
        holdingsScope.selectHoldings(["VTI"]);
        holdingsTab.value = "other";
        expect(holdingsScope.value.holdings.size).toBe(0);
    });

    it("re-setting the same tab keeps it", () => {
        holdingsScope.selectHoldings(["VTI"]);
        holdingsTab.value = "stocks";
        expect([...holdingsScope.value.holdings]).toEqual(["VTI"]);
    });

    it("the other tab's view of the scope has no filter, and keeps its identity while unchanged", () => {
        const before = holdingsScope.forTab("other");
        holdingsScope.selectHoldings(["VTI"]);
        expect([...holdingsScope.forTab("stocks").holdings]).toEqual(["VTI"]);
        expect(holdingsScope.forTab("other")).toBe(before);
        holdingsScope.setAsOf("2025-01-01");
        expect(holdingsScope.forTab("other")).not.toBe(before);
    });

    it("live only for a 1wk/1mo window ending today, with intraday values checked", async () => {
        expect(liveFor({...defaultScope(), gainPeriod: "1wk"})).toBe(false);
        expect(intradayWindow({...defaultScope(), gainPeriod: "1wk"})).toBe(true);
        await intradayChecked(true);
        expect(liveFor({...defaultScope(), gainPeriod: "1wk"})).toBe(true);
        expect(liveFor({...defaultScope(), gainPeriod: "12mo"})).toBe(false);
        expect(liveFor({...defaultScope(), gainPeriod: "1mo", asOf: "2020-01-01"})).toBe(false);
        await intradayChecked(false);
    });
});

describe("UNIT holdings requests under a filter", () => {
    let urls: URL[] = [];

    beforeEach(() => {
        urls = [];
        holdingsTab.value = "stocks";
        vi.stubGlobal("fetch", (input: unknown) => {
            urls.push(new URL(String(input)));
            return Promise.resolve(new Response("not wired", {status: 404}));
        });
    });

    afterEach(() => {
        vi.unstubAllGlobals();
    });

    const today = (overrides: Partial<HoldingsScope>): HoldingsScope => ({...defaultScope(), ...overrides});
    const reportUrls = (path: string): URL[] => urls.filter((url) => url.pathname === path);

    it("asks for the full report (the table), a filtered one (the tiles) and a filtered, anchored series", async () => {
        await holdingsData.load("http://engine.test", today({gainPeriod: "3mo", holdings: new Set(["VTI", "AAPL"])}));
        const reports = reportUrls("/api/holdings");
        const [series] = reportUrls("/api/holdings/series");

        expect(reports.map((url) => url.searchParams.get("symbols"))).toEqual([null, "AAPL,VTI"]);
        expect(series.searchParams.get("symbols")).toBe("AAPL,VTI");
        expect(series.searchParams.get("anchor")).toBe("1yr");
        expect(series.searchParams.get("live")).toBeNull(); // 3mo is not an intraday window
    });

    it("sends no filtered report when nothing is selected", async () => {
        await holdingsData.load("http://engine.test", today({gainPeriod: "5yr"}));
        expect(reportUrls("/api/holdings")).toHaveLength(1);
        expect(reportUrls("/api/holdings/series")[0].searchParams.get("anchor")).toBe("5yr");
    });

    it("sends live=1 on every read of a 1wk window ending today, once intraday values are checked", async () => {
        await holdingsData.load("http://engine.test", today({gainPeriod: "1wk"}));
        expect(urls.map((url) => url.searchParams.get("live"))).toEqual([null, null]);

        await intradayChecked(true);
        try {
            urls = [];
            await holdingsData.load("http://engine.test", today({gainPeriod: "1wk"}));
            expect(urls.map((url) => url.searchParams.get("live"))).toEqual(["1", "1"]);
        } finally {
            await intradayChecked(false);
        }
    });

    it("filters the Other series by rows=, never its table, and only while Other is on screen", async () => {
        holdingsTab.value = "other";
        await otherHoldingsData.load("http://engine.test", today({gainPeriod: "all", holdings: new Set(["assets:van"])}));
        expect(reportUrls("/api/holdings/other")[0].searchParams.get("rows")).toBeNull();
        expect(reportUrls("/api/holdings/other/series")[0].searchParams.get("rows")).toBe("assets:van");
        expect(reportUrls("/api/holdings/other/series")[0].searchParams.get("anchor")).toBe("all");

        urls = [];
        holdingsTab.value = "stocks";
        await otherHoldingsData.load("http://engine.test", today({gainPeriod: "all", holdings: new Set(["VTI"])}));
        expect(reportUrls("/api/holdings/other/series")[0].searchParams.get("rows")).toBeNull();
    });

    it("sends the Commodities choice on every read, both tabs alike, and never at cost", async () => {
        const commodities = {showIn: "€", atCost: true, only: ["$", "€"]} as const;
        await holdingsData.load("http://engine.test", today({holdings: new Set(["VTI"]), commodities}));
        holdingsTab.value = "other";
        await otherHoldingsData.load("http://engine.test", today({commodities}));
        holdingsTab.value = "stocks";

        // Two stock reports (the table, the filtered tiles), the stock series, the Other report and series.
        expect(urls).toHaveLength(5);
        for (const url of urls) {
            expect(url.searchParams.get("valueIn"), url.pathname).toBe("€");
            expect(url.searchParams.get("only"), url.pathname).toBe("$,€");
            expect(url.searchParams.has("except"), url.pathname).toBe(false);
            expect(url.searchParams.has("atCost"), url.pathname).toBe(false);
        }
    });

    it("sends nothing for As recorded, so a one-currency book asks what it always asked", async () => {
        await holdingsData.load("http://engine.test", today({}));
        for (const url of urls) {
            for (const key of ["value", "valueIn", "only", "except", "atCost"]) expect(url.searchParams.has(key), `${url.pathname} ${key}`).toBe(false);
        }
    });

    it("sends a bare-number exception as an empty except=, which still names it", async () => {
        await holdingsData.load("http://engine.test", today({commodities: {showIn: null, atCost: false, except: [""]}}));
        expect(urls.map((url) => url.searchParams.get("except"))).toEqual(["", ""]);
    });
});

describe("UNIT holdings trend window follows the gain period", () => {
    const at = (gainPeriod: GainPeriod): HoldingsScope => ({
        accounts: new Set(["assets:broker"]),
        mode: "exclude",
        asOf: "2026-09-28",
        gainPeriod,
        holdings: new Set(),
        commodities: AS_RECORDED,
    });

    it("starts the twelve-month chart at the twelve-month gain's own reference date", () => {
        expect(trendQuery(at("12mo"))).toEqual({asOf: "2026-09-28", accounts: "assets:broker", mode: "exclude", interval: "monthly", since: "2025-09-28"});
    });

    it("sends a since for every window, inception for all time", () => {
        expect(trendQuery(at("1wk"))).toMatchObject({interval: "daily", since: "2026-09-21"});
        expect(trendQuery(at("ytd"))).toMatchObject({interval: "auto", since: "2025-12-31"});
        expect(trendQuery(at("all"))).toMatchObject({interval: "auto", since: "inception"});
    });

    afterEach(() => {
        vi.unstubAllGlobals();
    });

    it("asks both tabs' series endpoints for the same window", async () => {
        const urls: string[] = [];
        vi.stubGlobal("fetch", (input: unknown) => {
            urls.push(String(input));
            return Promise.resolve(new Response("not wired", {status: 404}));
        });
        await holdingsData.load("http://engine.test", at("5yr"));
        await otherHoldingsData.load("http://engine.test", at("5yr"));
        const series = urls.filter((url) => url.includes("/series"));

        expect(series).toHaveLength(2);
        for (const url of series) {
            const params = new URL(url).searchParams;
            expect(params.get("interval")).toBe("monthly");
            expect(params.get("since")).toBe("2021-09-28");
            expect(params.get("count")).toBeNull();
        }
        expect(urls.some((url) => url.includes("/api/holdings?") && url.includes("gainSince=2021-09-28"))).toBe(true);
    });
});
