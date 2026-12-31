import {readFileSync} from "node:fs";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {AS_RECORDED, commodityQuery, type CommodityChoice} from "#lib/components/commodityChoice.js";
import {defaultReportParams, type ReportParams} from "#lib/reports/ui/params.js";
import {GROUPED_BALANCE_SHEET} from "#lib/testing/balanceSheetFixture.js";
import {GROUPED_INCOME_STATEMENT, UNCOMPARED_INCOME_STATEMENT} from "#lib/testing/incomeStatementFixture.js";
import {buildReportQuery, netWorthQuery, reports, sameReportQuery, type ReportQuery} from "./reports.svelte";

/** A minimal engine response for a period (cf/nw) report. */
const period = () => ({buckets: ["2026-01"], rows: [], totals: [{}]});

/**
 * Stub the network so `reports.load` decodes a real payload without an engine.
 *
 * The handler is routed on the URL rather than answering one canned body,
 * because the tabs no longer share a wire shape: `bs` goes to
 * `/balancesheet/grouped` and `is` to `/incomestatement/grouped`, and each
 * decoder REFUSES the other's body — as it should, and as it did the moment
 * this file was left serving the old flat report to both.
 */
function serve(handler: (url: string) => unknown): void {
    vi.stubGlobal("fetch", (input: string) =>
        Promise.resolve(new Response(JSON.stringify(handler(String(input))), {status: 200, headers: {"Content-Type": "application/json"}}))
    );
}

/** The engine's own multi-period sheet (`fixtures/native/v1`, replayed by the Rust golden suite). */
const BALANCE_SHEET_COLUMNS: unknown = JSON.parse(readFileSync(new URL("../../../../fixtures/native/v1/balancesheet-columns.json", import.meta.url), "utf8"));

/** The body each report route expects, keyed off the requested path. */
const engine = (url: string): unknown =>
    url.includes("/balancesheet/grouped")
        ? GROUPED_BALANCE_SHEET
        : url.includes("/balancesheet/columns")
          ? BALANCE_SHEET_COLUMNS
          : url.includes("/incomestatement/grouped")
            ? GROUPED_INCOME_STATEMENT
            : period();

/** The flat query fields of "As recorded": what every tab sends until a choice is made. */
const RECORDED = commodityQuery(AS_RECORDED);
/** What a tab asks for while nothing is chosen. */
const UNCHOSEN = commodityQuery(null);
const BS: ReportQuery = {tab: "bs", asOf: "2025-12-31", ...RECORDED};
const IS: ReportQuery = {tab: "is", from: "2026-01-01", to: "2026-12-31", interval: "total", depth: null, budget: false, ...RECORDED};

describe("UNIT reports store tags each report with the query it came from (FE-1)", () => {
    beforeEach(() => {
        serve(engine);
    });
    afterEach(() => {
        vi.unstubAllGlobals();
    });

    it("remembers which query produced the held report", async () => {
        await reports.load("http://engine", BS);
        // Without this the page had only the report's SHAPE to go on — and
        // `bs`/`is` are both SectionedReport, `cf`/`nw` both PeriodReport — so a
        // loaded balance sheet rendered, and exported, under the P&L's label.
        expect(reports.query).toEqual(BS);
        expect(reports.report).not.toBeNull();
    });

    it("keeps the FAILED query's tag pointing at the report actually held", async () => {
        await reports.load("http://engine", BS);
        vi.stubGlobal("fetch", () => Promise.reject(new TypeError("connection refused")));
        await reports.load("http://engine", IS);

        expect(reports.status).toBe("error");
        // The balance sheet is still in hand — that is what made the old
        // `report === null` guard unsatisfiable — but it is still tagged `bs`,
        // so the page can see it does not answer the P&L tab.
        expect(reports.report).not.toBeNull();
        expect(reports.query?.tab).toBe("bs");
        expect(reports.query?.tab).not.toBe(IS.tab);
    });
});

describe("UNIT sameReportQuery gates the export on an exact match", () => {
    it("accepts an identical query", () => {
        expect(sameReportQuery(BS, {tab: "bs", asOf: "2025-12-31", ...RECORDED})).toBe(true);
    });

    it("rejects a different tab", () => {
        expect(sameReportQuery(BS, IS)).toBe(false);
    });

    it("rejects the same tab at a different as-of", () => {
        // The export names the file and titles the sheet from the CURRENT
        // controls: `balance-sheet-2026-06-30.xlsx` holding December's figures
        // is exactly the failure this prevents.
        expect(sameReportQuery(BS, {tab: "bs", asOf: "2026-06-30", ...RECORDED})).toBe(false);
    });

    it("rejects a different depth", () => {
        // Neither statement HAS a depth any more (both ask for an unclamped
        // report), so this is pinned on cash flow, which still does.
        const CF: ReportQuery = {tab: "cf", from: "2026-01-01", to: "2026-12-31", interval: "monthly", depth: 2, ...RECORDED};
        expect(sameReportQuery(CF, {...CF, depth: 3})).toBe(false);
    });

    it("rejects the same P&L tab over a different range", () => {
        // The export names the file and titles the sheet from the CURRENT
        // controls: `income-statement-2026-01-01-to-2026-12-31.xlsx` holding last
        // year's figures is exactly the failure this prevents.
        expect(sameReportQuery(IS, {...IS, from: "2025-01-01", to: "2025-12-31"})).toBe(false);
    });

    it("rejects the same P&L range at a different interval", () => {
        // A Total workbook and a monthly one are different documents.
        expect(sameReportQuery(IS, {...IS, interval: "monthly"})).toBe(false);
    });

    /** `params` on `tab` with that tab's Commodities choice set to `choice`. */
    function choosing(tab: "bs" | "is" | "cf" | "nw" | "accounts", choice: CommodityChoice): ReportParams {
        const params = defaultReportParams("2026-07-08");
        return {...params, tab, commodities: {...params.commodities, [tab]: choice}};
    }

    it("carries each tab's OWN Commodities choice, and refetches when it changes", () => {
        const inRupees: CommodityChoice = {showIn: "₹", atCost: false, except: []};
        for (const tab of ["bs", "is", "cf", "accounts"] as const) {
            const plain = buildReportQuery(choosing(tab, AS_RECORDED));
            expect(plain).toMatchObject({value: "none", valueIn: null, atCost: false, only: null, except: null});
            const converted = buildReportQuery(choosing(tab, inRupees));
            expect(converted).toMatchObject({value: null, valueIn: "₹"});
            expect(sameReportQuery(plain, converted)).toBe(false);
        }
        // Another tab's choice never leaks in: this one is still nobody's.
        const params = defaultReportParams("2026-07-08");
        const other = {...params, tab: "bs" as const, commodities: {...params.commodities, is: inRupees}};
        expect(buildReportQuery(other)).toMatchObject({value: "main", valueIn: null});
    });

    it("never asks net worth for as recorded: its unconverted choice is market value", () => {
        const plain = buildReportQuery(choosing("nw", AS_RECORDED));
        expect(plain).toMatchObject({tab: "nw", value: null, valueIn: null, atCost: false, only: null, except: null});
        expect(buildReportQuery(choosing("nw", {showIn: null, atCost: true, except: []}))).toMatchObject({value: null, atCost: true});
        expect(buildReportQuery(choosing("nw", {showIn: "₹", atCost: false, except: []}))).toMatchObject({value: null, valueIn: "₹"});
        expect(netWorthQuery(AS_RECORDED).value).toBeNull();
    });

    it("spells the lists sorted, so one view is one query whatever order it was built in", () => {
        const a = buildReportQuery(choosing("accounts", {showIn: null, atCost: true, except: ["TOK", "POINTS"]}));
        const b = buildReportQuery(choosing("accounts", {showIn: null, atCost: true, except: ["POINTS", "TOK"]}));
        expect(a).toMatchObject({atCost: true, except: "POINTS,TOK", only: null});
        expect(sameReportQuery(a, b)).toBe(true);
        expect(buildReportQuery(choosing("accounts", {showIn: "$", atCost: false, only: ["AAPL"]}))).toMatchObject({only: "AAPL", except: null});
    });

    it("builds the bs query without a depth, whatever the shared field holds", () => {
        // The balance sheet asks the engine for an UNCLAMPED report — expanding
        // a group has to show all of it — and absent is how that endpoint spells
        // "no clamp" (`depth=0` is already totals-only). A stale `?depth=` from a
        // bookmark still lands in the shared param for cf/nw, and must not leak
        // back into its request.
        const build = (depth: number) => buildReportQuery({...defaultReportParams(), tab: "bs", depth});
        expect(build(3)).not.toHaveProperty("depth");
        expect(build(1)).toEqual(build(9));
    });

    it("builds the is query from the P&L's OWN depth, never the shared one", () => {
        const params = {...defaultReportParams(), tab: "is" as const};
        // Unlimited by default, whatever the period reports' depth holds.
        expect(buildReportQuery({...params, depth: 1})).toEqual(buildReportQuery({...params, depth: 9}));
        expect(buildReportQuery(params)).toMatchObject({depth: null});
        expect(buildReportQuery({...params, isDepth: 2})).toMatchObject({depth: 2});
        expect(sameReportQuery(buildReportQuery(params), buildReportQuery({...params, isDepth: 2}))).toBe(false);
    });

    it("builds the bs and is queries from the params each tab actually shows", () => {
        const params = defaultReportParams();
        expect(buildReportQuery({...params, tab: "bs", interval: "total"})).toEqual({tab: "bs", asOf: params.asOf, ...UNCHOSEN});
        expect(buildReportQuery({...params, tab: "is", interval: "quarterly"})).toEqual({
            tab: "is",
            from: params.from,
            to: params.to,
            interval: "quarterly",
            depth: null,
            budget: false,
            ...UNCHOSEN,
        });
    });

    it("builds the multi-period balance sheet query from its own start, As of and grain", () => {
        const params = {...defaultReportParams("2026-07-08"), tab: "bs" as const};
        expect(buildReportQuery({...params, interval: "quarterly"})).toEqual({
            tab: "bs",
            asOf: "2026-07-08",
            from: "2025-08-01",
            interval: "quarterly",
            ...UNCHOSEN,
        });
        // A single-date query does not move when the inert start does.
        const single = buildReportQuery({...params, interval: "total"});
        expect(sameReportQuery(single, buildReportQuery({...params, interval: "total", bsFrom: "2020-01-01"}))).toBe(true);
        // A single date and the same As of in columns are different documents.
        expect(sameReportQuery(single, buildReportQuery({...params, interval: "monthly"}))).toBe(false);
    });

    it("builds the cash-flow query from ITS OWN range, with no end or count", () => {
        // Cash flow moved to From/To. Its range is its own pair, so the
        // P&L's calendar year cannot leak into it, and End/Periods (net worth's)
        // must not travel either.
        const params = {...defaultReportParams("2026-07-08"), tab: "cf" as const, interval: "total" as const};
        expect(buildReportQuery(params)).toEqual({tab: "cf", from: "2025-08-01", to: "2026-07-08", interval: "total", depth: params.depth, ...UNCHOSEN});
    });

    it("fetches a multi-period balance sheet from the COLUMNS endpoint, As of as its `to`", async () => {
        const seen: string[] = [];
        serve((url) => {
            seen.push(url);
            return engine(url);
        });
        await reports.load("http://engine", {tab: "bs", asOf: "2026-07-08", from: "2026-04-15", interval: "monthly", ...RECORDED});

        const url = seen.find((candidate) => candidate.includes("/api/reports/balancesheet/columns"));
        expect(url).toBeDefined();
        expect(url).toContain("from=2026-04-15");
        expect(url).toContain("to=2026-07-08");
        expect(url).toContain("interval=monthly");
        expect(reports.report).toMatchObject({kind: "balanceSheetColumns"});

        // The single date still goes to the grouped endpoint.
        await reports.load("http://engine", {tab: "bs", asOf: "2026-07-08", ...RECORDED});
        expect(seen.at(-1)).toContain("/api/reports/balancesheet/grouped");
        expect(reports.report).toMatchObject({kind: "balanceSheet"});
    });

    it("fetches the P&L from the GROUPED endpoint, whose decoder refuses the flat body", async () => {
        // The two decoders are not interchangeable, and that is the safety net:
        // pointing this tab at the old `/api/reports/incomestatement` again would
        // fail loudly here rather than render a flat report under the new view.
        const seen: string[] = [];
        serve((url) => {
            seen.push(url);
            return engine(url);
        });
        await reports.load("http://engine", IS);

        expect(seen.some((url) => url.includes("/api/reports/incomestatement/grouped"))).toBe(true);
        // No depth (unlimited is spelled by omission), and no `compare`: the
        // engine's default is the previous equal-length window, which is what
        // the comparison column shows.
        expect(seen.every((url) => !url.includes("depth="))).toBe(true);
        expect(reports.report).toMatchObject({kind: "incomeStatement"});

        await reports.load("http://engine", {...IS, depth: 2});
        expect(seen.at(-1)).toContain("depth=2");
        vi.unstubAllGlobals();
    });

    it("asks for an interval P&L with compare=none, and a Total one without", async () => {
        // An interval statement has no prior comparison, and the engine refuses
        // the default `previous` beside one — so the SPA must say `none`.
        const seen: string[] = [];
        serve((url) => {
            seen.push(url);
            return UNCOMPARED_INCOME_STATEMENT;
        });
        await reports.load("http://engine", {...IS, interval: "monthly"});
        expect(seen.at(-1)).toContain("interval=monthly");
        expect(seen.at(-1)).toContain("compare=none");

        serve((url) => {
            seen.push(url);
            return engine(url);
        });
        await reports.load("http://engine", IS);
        expect(seen.at(-1)).toContain("interval=total");
        expect(seen.at(-1)).not.toContain("compare=");
        vi.unstubAllGlobals();
    });

    it("asks for cash flow by from/to, never by end/count", async () => {
        const seen: string[] = [];
        serve((url) => {
            seen.push(url);
            return period();
        });
        await reports.load("http://engine", {tab: "cf", from: "2025-08-01", to: "2026-07-08", interval: "monthly", depth: 2, ...RECORDED});
        const url = seen.at(-1) ?? "";
        expect(url).toContain("from=2025-08-01");
        expect(url).toContain("to=2026-07-08");
        expect(url).not.toContain("end=");
        expect(url).not.toContain("count=");
        vi.unstubAllGlobals();
    });
});

describe("UNIT the reports store sends each tab's Commodities choice to its endpoint", () => {
    afterEach(() => {
        vi.unstubAllGlobals();
    });

    /** Load `query` against the stub engine and return the request's query params. */
    async function sent(query: ReportQuery): Promise<URLSearchParams> {
        const seen: string[] = [];
        serve((url) => {
            seen.push(url);
            return url.includes("/api/reports/accounts") ? ACCOUNTS : engine(url);
        });
        await reports.load("http://engine", query);
        return new URL(seen.at(-1) ?? "http://engine/").searchParams;
    }

    /** The smallest Accounts body the decoder takes: one monthly column, no sections. */
    const ACCOUNTS = {buckets: ["2026-01"], periods: [{key: "2026-01", label: "Jan 2026", start: "2026-01-01", end: "2026-01-31"}], sections: []};

    it("says value=none when nothing is converted, and nothing else", async () => {
        const q = await sent(BS);
        expect(q.get("value")).toBe("none");
        for (const key of ["valueIn", "atCost", "only", "except"]) expect(q.has(key)).toBe(false);
    });

    it("sends valueIn alone to convert, plus atCost=1 for -B -X", async () => {
        const q = await sent({...IS, ...commodityQuery({showIn: "€", atCost: true, except: []})});
        expect(q.get("valueIn")).toBe("€");
        expect(q.get("atCost")).toBe("1");
        expect(q.has("value")).toBe(false);
    });

    it("sends at cost without a conversion as value=none plus atCost=1", async () => {
        const q = await sent({...BS, ...commodityQuery({showIn: null, atCost: true, except: []})});
        expect(q.get("value")).toBe("none");
        expect(q.get("atCost")).toBe("1");
    });

    it("sends only= or except= as a comma list, never both", async () => {
        const only = await sent({...BS, ...commodityQuery({showIn: "₹", atCost: false, only: ["€", "$"]})});
        expect(only.get("only")).toBe("$,€");
        expect(only.has("except")).toBe(false);
        const except = await sent({...IS, ...commodityQuery({showIn: null, atCost: false, except: ["POINTS", "TOK"]})});
        expect(except.get("except")).toBe("POINTS,TOK");
        expect(except.has("only")).toBe(false);
    });

    it("sends the bare-number commodity as an empty entry rather than dropping the list", async () => {
        const q = await sent({...BS, ...commodityQuery({showIn: null, atCost: false, only: [""]})});
        expect(q.has("only")).toBe(true);
        expect(q.get("only")).toBe("");
    });

    it("sends the multi-period sheet and Accounts the same params", async () => {
        const choice = commodityQuery({showIn: "₹", atCost: false, except: ["POINTS"]});
        const columns = await sent({tab: "bs", asOf: "2026-07-08", from: "2026-04-15", interval: "monthly", ...choice});
        expect(columns.get("valueIn")).toBe("₹");
        expect(columns.get("except")).toBe("POINTS");
        const accounts = await sent({tab: "accounts", from: "2026-01-01", to: "2026-01-31", interval: "monthly", depth: 2, empty: false, ...choice});
        expect(accounts.get("valueIn")).toBe("₹");
        expect(accounts.get("except")).toBe("POINTS");
        // The one-commodity `commodity` param is gone: `only` replaced it.
        expect(accounts.has("commodity")).toBe(false);
    });

    it("sends cash flow its choice, as recorded by default", async () => {
        const window = {tab: "cf", from: "2026-01-01", to: "2026-06-30", interval: "monthly", depth: 2} as const;
        const plain = await sent({...window, ...RECORDED});
        expect(plain.get("value")).toBe("none");
        const converted = await sent({...window, ...commodityQuery({showIn: "₹", atCost: false, except: ["POINTS"]})});
        expect(converted.get("valueIn")).toBe("₹");
        expect(converted.get("except")).toBe("POINTS");
    });

    it("sends net worth no value at all for market value, which is its default", async () => {
        const window = {tab: "nw", end: "2026-06-30", interval: "yearly", count: 5, depth: 2} as const;
        const plain = await sent({...window, ...netWorthQuery(AS_RECORDED)});
        for (const key of ["value", "valueIn", "atCost", "only", "except"]) expect(plain.has(key)).toBe(false);
        const atCost = await sent({...window, ...netWorthQuery({showIn: null, atCost: true, only: ["$"]})});
        expect(atCost.has("value")).toBe(false);
        expect(atCost.get("atCost")).toBe("1");
        expect(atCost.get("only")).toBe("$");
        const inRupees = await sent({...window, ...netWorthQuery({showIn: "₹", atCost: false, except: []})});
        expect(inRupees.get("valueIn")).toBe("₹");
    });
});
