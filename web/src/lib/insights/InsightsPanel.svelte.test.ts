// The insights box's tab strip, mounted.
//
// The two views are tested in their own files (BalancesView.svelte.test.ts and
// series.test.ts); what is only testable here is the SWITCH — that exactly one
// view is mounted at a time, that the collapsed header's figure follows the
// chosen tab, and where the controls live.
//
// On a wide window they share the title row, which daisyUI's `collapse` covers
// with its toggle checkbox: a control left under it would shut the box instead
// of answering. They sit above it, which only a browser can show
// (`e2e/journalHeight.e2e.ts`).

import {render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {AS_RECORDED} from "#lib/components/commodityChoice.js";
import {dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle, Posting, Transaction} from "#lib/domain/types.js";
import {filters} from "#lib/stores/filters.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {running} from "#lib/stores/running.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";
import {balanceSeriesWire} from "#lib/testing/balanceSeriesFixture.js";
import {journalView} from "#lib/stores/journalView.svelte.js";
import {showRows, summaryBody, VIEW_GENERATION} from "#lib/testing/journalViewFixture.js";
import InsightsPanel from "./InsightsPanel.svelte";

// The width is the browser's to measure; the tests say it.
const width = vi.hoisted(() => ({belowMd: false}));
vi.mock("#ui/ui/appWidth.svelte.js", async (original) => ({
    ...(await original<typeof import("#ui/ui/appWidth.svelte.js")>()),
    belowMd: () => width.belowMd,
}));

const STYLE: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const usd = (cents: number): Amount => ({commodity: "$", qty: dec(cents, 2), style: STYLE});

let nextIndex = 0;
function txn(date: string, postings: [string, Amount][]): Transaction {
    nextIndex += 1;
    const built: Posting[] = postings.map(([account, amount]) => ({account, amounts: [amount], status: "unmarked", comment: "", tags: []}));
    return {index: nextIndex, date, status: "cleared", description: "t", code: "", comment: "", tags: [], postings: built};
}

const TXNS: Transaction[] = [
    txn("2026-02-11", [
        ["income:salary", usd(-300_000)],
        ["assets:bank:checking", usd(300_000)],
    ]),
    txn("2026-02-10", [
        ["expenses:food", usd(20_000)],
        ["assets:bank:checking", usd(-20_000)],
    ]),
    txn("2026-01-02", [
        ["assets:bank:checking", usd(500_000)],
        ["equity:opening", usd(-500_000)],
    ]),
];

const STYLE_WIRE = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
/** What the engine summarizes TXNS as: $3,000 of income, $200 spent, $2,800 net. */
const SUMMARY = summaryBody(3, {
    visibleNet: [{commodity: "$", qty: {m: "280000", p: 2}, style: STYLE_WIRE}],
    commodities: ["$"],
    perCommodity: [
        {
            commodity: "$",
            style: STYLE_WIRE,
            income: {m: "300000", p: 2},
            expenses: {m: "20000", p: 2},
            net: {m: "280000", p: 2},
            categories: ["expense", "revenue", "asset", "equity"],
        },
    ],
    maxDepth: 3,
    primary: "$",
});
const CHART = {generation: "fake-1", commodity: "$", groups: ["expenses:food"], pie: [{account: "expenses:food", value: 200, formatted: "$200.00"}]};

/** The line for the account the tests pin. */
const SERIES = balanceSeriesWire({account: "assets:bank:checking"});

const mount = () => render(InsightsPanel);
const tab = (name: string): HTMLElement => screen.getByRole("tab", {name});

/** What the engine answers for TXNS as of today: $5,000 opening, less $200 spent, plus $3,000 of salary. */
const CASH_VIEW = {
    asOf: "2026-09-13",
    commodities: ["$"],
    summaries: [
        {
            commodity: "$",
            style: STYLE_WIRE,
            cash: [{account: "assets:bank:checking", qty: {m: "780000", p: 2}, asOf: "2026-02-11", confirmed: false}],
            liabilities: [],
            totalCash: {m: "780000", p: 2},
            totalLiabilities: {m: "0", p: 0},
            net: {m: "780000", p: 2},
        },
    ],
    guessedLongTerm: [],
};

beforeEach(async () => {
    settings.insightsOpen = true;
    settings.insightsTab = "activity";
    // The Balances tab reads the engine, keyed on the journal generation, so
    // the journal round has to have run once against the fake engine.
    await connectFakeEngine({"/api/balances/cash": CASH_VIEW});
    await journal.refresh({force: true});
    // The Activity tab reads the journal VIEW: the engine's summary and chart.
    await showRows(TXNS, {
        "/version": "1.52",
        "/api/journal": FAKE_JOURNAL_INFO,
        "/api/journal/summary": SUMMARY,
        "/api/journal/chart": CHART,
        "/api/balances/cash": CASH_VIEW,
        "/api/journal/running/series": SERIES,
    });
});

afterEach(() => vi.unstubAllGlobals());

describe("COMPONENT InsightsPanel tabs", () => {
    it("opens on Activity, the P&L view, as the default", () => {
        mount();
        expect(tab("Activity").getAttribute("aria-selected")).toBe("true");
        expect(tab("Balances").getAttribute("aria-selected")).toBe("false");
        expect(screen.queryByTestId("balances-view")).toBeNull();
        expect(screen.queryByLabelText("Chart mode")).not.toBeNull();
    });

    it("swaps to the balances view, unmounting the charts rather than hiding them", async () => {
        mount();
        tab("Balances").click();
        expect(await screen.findByTestId("balances-view")).not.toBeNull();
        // The chart and the depth slider are GONE, not merely off screen: their
        // whole-journal passes are what the panel's mount guard exists to avoid
        // paying for.
        expect(screen.queryByLabelText("Chart mode")).toBeNull();
        expect(screen.queryByLabelText("Account depth")).toBeNull();
    });

    it("remembers the tab across mounts", async () => {
        const first = mount();
        tab("Balances").click();
        await screen.findByTestId("balances-view");
        first.unmount();
        mount();
        expect(await screen.findByTestId("balances-view")).not.toBeNull();
        expect(settings.insightsTab).toBe("balances");
    });

    it("shows the active view's headline figure in the header, and keeps it when collapsed", async () => {
        mount();
        const header = (): HTMLElement => document.querySelector(".collapse-title") as HTMLElement;
        // Activity: income − expenses over the filtered period (the engine's summary).
        expect(header().textContent).toContain("Net");
        await vi.waitFor(() => expect(header().textContent).toContain("$2,800.00"));

        tab("Balances").click();
        await screen.findByTestId("balances-view");
        // Balances: cash + short-term debt as of today, over the whole journal —
        // a different question, so deliberately a different number (the
        // engine's, see CASH_VIEW).
        expect(header().textContent).toContain("Net cash");
        await vi.waitFor(() => expect(header().textContent).toContain("$7,800.00"));

        settings.insightsOpen = false;
        await tick();
        // The body unmounts; the headline does not — that is the point of a box
        // that collapses rather than one that hides.
        expect(header().textContent).toContain("Net cash");
        expect(screen.queryByTestId("balances-view")).toBeNull();
    });

    describe("the controls' place", () => {
        const LABELS = ["Chart mode", "Category", "Account depth"];
        const title = (): HTMLElement => document.querySelector(".collapse-title") as HTMLElement;
        afterEach(() => (width.belowMd = false));

        it("is the title row on a wide window, all of them", () => {
            mount();
            const controls = within(within(title()).getByTestId("insights-controls"));
            expect(controls.getAllByRole("tab")).toHaveLength(2);
            for (const label of LABELS) expect(controls.getByLabelText(label)).not.toBeNull();
        });

        it("is empty while the panel is closed: the title is only the title", async () => {
            settings.insightsOpen = false;
            mount();
            await tick();
            expect(screen.queryByTestId("insights-controls")).toBeNull();
            expect(screen.queryByRole("tab")).toBeNull();
        });

        it("is the panel's body below `md`, with none lost", () => {
            width.belowMd = true;
            mount();
            expect(within(title()).queryByRole("tab")).toBeNull();
            expect(screen.getAllByRole("tab")).toHaveLength(2);
            for (const label of LABELS) expect(screen.getByLabelText(label)).not.toBeNull();
        });
    });

    describe("what the chart groups by", () => {
        const PAYEES = {
            generation: "fake-1",
            commodity: "$",
            groups: [],
            bars: {
                by: "payee",
                total: {value: 200, formatted: "$200.00"},
                rows: [
                    {name: "Corner Cafe", value: 150, formatted: "$150.00", transactions: 2},
                    {name: "Dale Bakery", value: 50, formatted: "$50.00", transactions: 1},
                ],
            },
            tags: ["trip"],
        };
        let charts: URLSearchParams[] = [];
        let narrowed: URLSearchParams[] = [];
        /** Answers by payee when asked to, or when "auto" has a search. */
        beforeEach(() => {
            filters.reset();
            charts = [];
            narrowed = [];
            const answer = globalThis.fetch;
            vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
                const url = new URL(String(input));
                if (url.pathname === "/api/journal/chart") {
                    charts.push(url.searchParams);
                    const by = url.searchParams.get("group");
                    if (by === "payee" || by?.startsWith("tag:")) return Promise.resolve(new Response(JSON.stringify(PAYEES), {status: 200}));
                    return Promise.resolve(new Response(JSON.stringify({...CHART, tags: ["trip"]}), {status: 200}));
                }
                if (url.pathname === "/api/filter/narrow") {
                    narrowed.push(url.searchParams);
                    return Promise.resolve(new Response(JSON.stringify({text: "coffee payee:'corner cafe'"}), {status: 200}));
                }
                return answer(input, init);
            });
        });
        afterEach(() => filters.reset());

        const groupBy = (): HTMLSelectElement => screen.getByLabelText<HTMLSelectElement>("Group by");
        async function pick(value: string): Promise<void> {
            groupBy().value = value;
            groupBy().dispatchEvent(new Event("change", {bubbles: true}));
            await tick();
        }

        it("leaves it to the engine at first, and offers the tags worth it", async () => {
            mount();
            await vi.waitFor(() =>
                expect([...groupBy().options].map((option) => option.textContent)).toEqual(["Group: auto", "By account", "By payee", "By trip"])
            );
            expect(charts.at(-1)?.get("group")).toBe("auto");
            expect(screen.queryByTestId("insights-bars")).toBeNull();
            expect(screen.queryByLabelText("Combine similar names")).toBeNull();
        });

        it("draws payees as bars, with nothing left for a mode or a depth to change", async () => {
            mount();
            await pick("payee");
            expect(await screen.findByTestId("insights-bars")).not.toBeNull();
            expect(screen.queryByLabelText("Chart mode")).toBeNull();
            expect(screen.queryByLabelText("Account depth")).toBeNull();
            expect(charts.at(-1)?.has("similar")).toBe(false);

            screen.getByLabelText("Combine similar names").click();
            await vi.waitFor(() => expect(charts.at(-1)?.get("similar")).toBe("1"));

            await pick("tag:trip");
            await vi.waitFor(() => expect(charts.at(-1)?.get("group")).toBe("tag:trip"));
            expect(screen.queryByLabelText("Combine similar names")).toBeNull();
        });

        it("adds a clicked bar to the journal's search", async () => {
            filters.setQuery("coffee");
            mount();
            await pick("payee");
            await screen.findByTestId("insights-bars");
            screen.getByRole("button", {name: /^Corner Cafe/}).click();
            await vi.waitFor(() => expect(filters.value.query).toBe("coffee payee:'corner cafe'"));
            expect(Object.fromEntries(narrowed[0])).toEqual({text: "coffee", by: "payee", name: "Corner Cafe", category: "expense"});
        });
    });

    describe("the pinned account's balance line", () => {
        /** Every `/api/journal/running/series` URL fetched since the last reset. */
        let seriesCalls: string[] = [];
        beforeEach(() => {
            filters.reset();
            seriesCalls = [];
            const answer = globalThis.fetch;
            vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
                const url = String(input);
                if (url.includes("/api/journal/running/series")) seriesCalls.push(url);
                return answer(input, init);
            });
        });

        it("is fetched only while the Balances tab is open and an account is pinned", async () => {
            mount();
            filters.pin("assets:bank:checking");
            await tick();
            // Activity is the active tab: nothing reads the line, so nothing asks.
            expect(seriesCalls).toEqual([]);

            tab("Balances").click();
            await vi.waitFor(() => expect(seriesCalls).toHaveLength(1));
            const url = new URL(seriesCalls[0]);
            expect(url.searchParams.get("account")).toBe("assets:bank:checking");
            expect(url.searchParams.get("today")).toMatch(/^\d{4}-\d{2}-\d{2}$/);
            await vi.waitFor(() => expect(screen.getByTestId("balances-line").querySelector('[data-testid="balance-trend"]')).not.toBeNull());

            // Collapsing the box stops it asking, even when the range moves.
            settings.insightsOpen = false;
            await tick();
            filters.setRange("2026-01-01", "2026-03-31");
            await tick();
            expect(seriesCalls).toHaveLength(1);
        });

        it("follows the journal's date range but not its search", async () => {
            settings.insightsTab = "balances";
            filters.pin("assets:bank:checking", "$");
            mount();
            await vi.waitFor(() => expect(seriesCalls).toHaveLength(1));

            filters.setQuery("coffee");
            await tick();
            expect(seriesCalls).toHaveLength(1);

            filters.setRange("2026-01-01", "2026-03-31");
            await vi.waitFor(() => expect(seriesCalls).toHaveLength(2));
            const url = new URL(seriesCalls[1]);
            expect([url.searchParams.get("from"), url.searchParams.get("to"), url.searchParams.get("commodity")]).toEqual(["2026-01-01", "2026-03-31", "$"]);
        });

        it("does not ask about an account the engine refused, and says why instead of spinning", async () => {
            const answer = globalThis.fetch;
            vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) =>
                String(input).includes("/api/journal/running?")
                    ? Promise.resolve(new Response("no posting is in the account", {status: 400}))
                    : answer(input, init)
            );
            filters.pin("assets:gone");
            await running.load(FAKE_ENGINE, {account: "assets:gone", generation: "fake-1"});
            expect(running.refused("assets:gone")).toBe(true);
            settings.insightsTab = "balances";
            mount();
            await vi.waitFor(() => expect(screen.getByTestId("balances-line").textContent).toContain("Couldn't chart assets:gone"));
            expect(seriesCalls.filter((url) => url.includes("assets%3Agone"))).toEqual([]);
        });

        it("does not ask without a pin", async () => {
            settings.insightsTab = "balances";
            mount();
            await screen.findByTestId("balances-view");
            await tick();
            expect(seriesCalls).toEqual([]);
            expect(screen.queryByTestId("balances-line")).toBeNull();
        });
    });
});

describe("COMPONENT InsightsPanel Commodities choice", () => {
    const ROUTES = {
        "/version": "1.52",
        "/api/journal": FAKE_JOURNAL_INFO,
        "/api/journal/chart": CHART,
        "/api/journal/running/series": SERIES,
    };
    const ONE = {present: ["$"], showIn: [], hasCosts: false};
    const TWO = {present: ["$", "₹", "POINTS"], showIn: ["₹"], hasCosts: false};
    const EMPTY_META = {unpriced: [], fromCosts: []};
    const POINTS_STYLE = {side: "R", spaced: true, precision: 0, decimalPoint: ".", digitGroups: [",", [3]]};
    /** What the engine answers under Show in ₹: ₹232,400 net, and 500 POINTS nothing prices. */
    const IN_RUPEES = summaryBody(3, {
        visibleNet: [{commodity: "₹", qty: {m: "23240000", p: 2}, style: STYLE_WIRE}],
        commodities: ["₹", "POINTS"],
        perCommodity: [
            {
                commodity: "₹",
                style: STYLE_WIRE,
                income: {m: "24900000", p: 2},
                expenses: {m: "1660000", p: 2},
                net: {m: "23240000", p: 2},
                categories: ["expense", "revenue"],
            },
            {commodity: "POINTS", style: POINTS_STYLE, income: {m: "500", p: 0}, expenses: {m: "0", p: 0}, net: {m: "500", p: 0}, categories: ["revenue"]},
        ],
        maxDepth: 3,
        primary: "₹",
        commodityOptions: TWO,
        meta: {unpriced: ["POINTS"], fromCosts: []},
    });

    /** Every Home request's URL since `show`, by route. */
    let calls: {summary: URL[]; cash: URL[]; chart: URL[]} = {summary: [], cash: [], chart: []};

    /** Serve `recorded` as the journal view's summary, and IN_RUPEES to any request for ₹. */
    async function show(
        recorded: Record<string, unknown>,
        cash: Record<string, unknown> = {...CASH_VIEW, commodityOptions: ONE, meta: EMPTY_META}
    ): Promise<void> {
        await showRows(TXNS, {...ROUTES, "/api/journal/summary": recorded, "/api/balances/cash": cash});
        calls = {summary: [], cash: [], chart: []};
        const answer = globalThis.fetch;
        vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
            const url = new URL(String(input));
            if (url.pathname.endsWith("/api/journal/summary")) {
                calls.summary.push(url);
                if (url.searchParams.get("valueIn") === "₹") return Promise.resolve(new Response(JSON.stringify(IN_RUPEES), {status: 200}));
            }
            if (url.pathname.endsWith("/api/balances/cash")) calls.cash.push(url);
            if (url.pathname.endsWith("/api/journal/chart")) calls.chart.push(url);
            return answer(input, init);
        });
    }

    afterEach(() => settings.setReportCommodities("home", AS_RECORDED));

    it("is not offered on a book in one commodity, which reads exactly as before", async () => {
        await show({...SUMMARY, commodityOptions: ONE, meta: EMPTY_META});
        mount();
        const header = (): HTMLElement => document.querySelector(".collapse-title") as HTMLElement;
        await vi.waitFor(() => expect(header().textContent).toContain("$2,800.00"));
        expect(screen.queryByTestId("insights-commodities")).toBeNull();
        expect(screen.queryByTestId("insights-not-drawn")).toBeNull();
        expect(screen.queryByTestId("insights-unpriced")).toBeNull();
        // Nothing asks for a choice as recorded: Home reads the journal view's summary.
        expect(calls.summary).toEqual([]);
    });

    it("is offered when the view holds two commodities, and remembers Home's choice", async () => {
        await show({...SUMMARY, commodityOptions: TWO, meta: EMPTY_META});
        mount();
        const control = await screen.findByTestId("insights-commodities");
        (control.querySelector("summary") as HTMLElement).click();
        await tick();
        screen.getByTestId("insights-commodities-show-in-₹").click();
        expect(settings.reportCommodities.home.showIn).toBe("₹");
        await vi.waitFor(() => expect(calls.summary.some((url) => url.searchParams.get("valueIn") === "₹")).toBe(true));
    });

    it("reads Home's own summary under a choice, and names what no price reaches", async () => {
        settings.setReportCommodities("home", {...AS_RECORDED, showIn: "₹"});
        await show({...SUMMARY, commodityOptions: TWO, meta: EMPTY_META});
        mount();
        const header = (): HTMLElement => document.querySelector(".collapse-title") as HTMLElement;
        await vi.waitFor(() => expect(header().textContent).toContain("₹232,400.00"));
        expect(screen.getByTestId("insights-unpriced").textContent).toContain("No price reaches POINTS, so it stays as recorded.");
        // The chart is asked for in rupees too, and says what it leaves out.
        await vi.waitFor(() => expect(calls.chart.some((url) => url.searchParams.get("valueIn") === "₹")).toBe(true));
        expect(screen.getByTestId("insights-commodities-label").textContent).toContain("₹");
    });

    it("asks the Balances view for the choice, and nothing as recorded", async () => {
        settings.insightsTab = "balances";
        await show({...SUMMARY, commodityOptions: TWO, meta: EMPTY_META}, {...CASH_VIEW, commodityOptions: TWO, meta: EMPTY_META});
        const view = mount();
        await screen.findByTestId("balances-view");
        await vi.waitFor(() => expect(calls.cash.length).toBeGreaterThan(0));
        expect(calls.cash.every((url) => url.searchParams.get("valueIn") === null && url.searchParams.get("value") === null)).toBe(true);
        view.unmount();

        settings.setReportCommodities("home", {...AS_RECORDED, showIn: "₹"});
        mount();
        await vi.waitFor(() => expect(calls.cash.some((url) => url.searchParams.get("valueIn") === "₹")).toBe(true));
    });

    it("names under the chart what it leaves out, and how to draw it all", async () => {
        const euros = {
            commodity: "EUR",
            style: STYLE_WIRE,
            income: {m: "0", p: 2},
            expenses: {m: "4000", p: 2},
            net: {m: "-4000", p: 2},
            categories: ["expense"],
        };
        const both = {...(SUMMARY.perCommodity as object[])[0], categories: ["expense", "revenue"]};
        await show({
            ...SUMMARY,
            commodities: ["$", "EUR"],
            perCommodity: [both, euros],
            commodityOptions: {present: ["$", "EUR"], showIn: ["$", "EUR"], hasCosts: false},
            meta: EMPTY_META,
        });
        mount();
        const line = await screen.findByTestId("insights-not-drawn");
        expect(line.textContent).toContain("Drawn in $. Not drawn: EUR.");
        expect(line.textContent).toContain("Show in");
    });

    it("names what it leaves out even when no price joins them, without the hint", async () => {
        const euros = {
            commodity: "EUR",
            style: STYLE_WIRE,
            income: {m: "0", p: 2},
            expenses: {m: "4000", p: 2},
            net: {m: "-4000", p: 2},
            categories: ["expense"],
        };
        await show({
            ...SUMMARY,
            commodities: ["$", "EUR"],
            perCommodity: [(SUMMARY.perCommodity as object[])[0], euros],
            commodityOptions: {present: ["$", "EUR"], showIn: [], hasCosts: false},
            meta: EMPTY_META,
        });
        mount();
        const line = await screen.findByTestId("insights-not-drawn");
        expect(line.textContent).toContain("Not drawn: EUR.");
        expect(line.textContent).not.toContain("Show in");
    });

    it("says why when the choice cannot be shown, and keeps the control to change it", async () => {
        settings.setReportCommodities("home", {...AS_RECORDED, showIn: "GBP"});
        await show({...SUMMARY, commodityOptions: TWO, meta: EMPTY_META});
        const answer = globalThis.fetch;
        vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) =>
            new URL(String(input)).searchParams.get("valueIn") === "GBP"
                ? Promise.resolve(new Response("cannot show this report in 'GBP'", {status: 400}))
                : answer(input, init)
        );
        mount();
        await vi.waitFor(() => expect(screen.getByTestId("insights-commodities-error").textContent).toContain("GBP"));
        expect(screen.getByTestId("insights-commodities")).not.toBeNull();
    });
});

describe("COMPONENT InsightsPanel when the summary fails", () => {
    const FILTER = {from: null, to: null, accounts: new Set<string>(), query: ""};
    const failure = () => new Response("the journal could not be read", {status: 500});
    const header = (): string => document.querySelector(".collapse-title")?.textContent ?? "";

    it("says why, with Retry, instead of zeros and an endless spinner", async () => {
        await showRows(TXNS, {"/api/journal/summary": failure()});
        await vi.waitFor(() => expect(journalView.summaryError).not.toBeNull());
        mount();
        expect(screen.getByTestId("insights-summary-error").textContent).toContain("the journal could not be read");
        expect(screen.queryByText("Income")).toBeNull();
        expect(screen.queryByLabelText("Loading chart")).toBeNull();
        expect(header()).toContain("—");
        expect(header()).not.toContain("0.00");

        await showRows(TXNS, {"/api/journal/summary": SUMMARY, "/api/journal/chart": CHART});
        journalView.retry();
        await vi.waitFor(() => expect(header()).toContain("$2,800.00"));
        expect(screen.queryByTestId("insights-summary-error")).toBeNull();
    });

    it("keeps the older figures through a failed refresh, and says they may be out of date", async () => {
        mount();
        await vi.waitFor(() => expect(header()).toContain("$2,800.00"));
        vi.stubGlobal("fetch", () => Promise.resolve(failure()));
        journalView.sync(FAKE_ENGINE, `${VIEW_GENERATION}-next`, FILTER);
        await vi.waitFor(() => expect(document.body.textContent).toContain("What's shown may be out of date"));
        expect(header()).toContain("$2,800.00");
    });
});
