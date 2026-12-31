// The Holdings PAGE under the reports' filter: a stock typed as a plain word
// is one press from its figures, and the dropdown keeps to what the filter
// leaves. Mounted for real against the engine's own report, its rows cut to
// what the filter in each request picks.

import {readFileSync} from "node:fs";
import {resolve} from "node:path";
import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {defaultScope, holdingsScope} from "#lib/stores/holdings.svelte.js";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import HoldingsPage from "./+page.svelte";

vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn(), afterNavigate: vi.fn()}));

type Row = {symbol: string};
const GOLDEN = JSON.parse(readFileSync(resolve(process.cwd(), "../fixtures/native/v1/holdings.json"), "utf8")) as Record<string, unknown> & {holdings: Row[]};

const OTHER = JSON.parse(readFileSync(resolve(process.cwd(), "../fixtures/native/v1/holdings-other.json"), "utf8")) as Record<string, unknown>;

/** The symbols a filter's text picks here. */
const PICKED: Record<string, string[]> = {"cur:AAPL": ["AAPL"], apple: []};

function answer(url: URL): unknown {
    const q = url.searchParams.get("q") ?? "";
    if (url.pathname.endsWith("/filter/preview")) return {transactions: 3, totalTransactions: 403, error: null};
    if (url.pathname.endsWith("/filter/instead")) {
        const found = url.searchParams.get("in") === "holdings" && url.searchParams.get("text") === "apple";
        return {offers: found ? [{reason: null, label: "Show Apple Inc. · AAPL instead", text: "cur:AAPL", transactions: 3}] : []};
    }
    if (url.pathname.endsWith("/holdings/other")) return {...OTHER, base: q === "" ? "$" : "€"};
    if (url.pathname.endsWith("/holdings/series") || url.pathname.endsWith("/holdings/other/series"))
        return {base: "$", points: [], hasBasis: false, anchor: null, returnAnchor: null, liveAt: null};
    if (url.pathname.endsWith("/holdings")) {
        const kept = (rows: unknown) => (rows as Row[]).filter((row) => q === "" || PICKED[q].includes(row.symbol));
        const filter = q === "" ? {} : {filter: {query: q, applied: true, transactions: 3, postings: 3, goals: null, notes: []}};
        const lists = {holdings: kept(GOLDEN.holdings), topGainers: kept(GOLDEN.topGainers), topLosers: kept(GOLDEN.topLosers)};
        return {...GOLDEN, ...lists, ...filter};
    }
    return null;
}

beforeEach(async () => {
    await connectFakeEngine();
    const rest = globalThis.fetch as unknown as (url: string) => Promise<Response>;
    vi.stubGlobal("fetch", (raw: string) => {
        const body = answer(new URL(String(raw)));
        return body === null ? rest(String(raw)) : Promise.resolve(Response.json(body));
    });
});

afterEach(async () => {
    await reportFilter.apply("");
    holdingsScope.replace(defaultScope());
    vi.unstubAllGlobals();
    window.history.replaceState(null, "", "/");
});

describe("COMPONENT Holdings under the reports' filter", () => {
    it("offers the stock a plain word names, where the word picks accounts with none", async () => {
        await reportFilter.apply("apple");
        render(HoldingsPage);
        const empty = await screen.findByTestId("holdings-empty");
        expect(empty.textContent).toContain("No stocks match this filter");

        await fireEvent.click(await screen.findByRole("button", {name: "Show Apple Inc. · AAPL instead"}));

        await waitFor(() => expect(screen.getByTestId("holdings-table").textContent).toContain("Apple Inc."));
        expect(reportFilter.applied).toBe("cur:AAPL");
        expect(screen.queryByTestId("holdings-empty")).toBeNull();
    });

    it("totals the Other tab in its own currency, whatever the stocks are in", async () => {
        await reportFilter.apply("cur:AAPL");
        window.history.replaceState(null, "", "/holdings?tab=other");
        render(HoldingsPage);
        await waitFor(() => expect(screen.getByTestId("other-holdings-table").querySelector("tfoot")?.textContent).toContain("€"));
    });

    it("drops a choice in the dropdown that the filter leaves nothing of", async () => {
        window.history.replaceState(null, "", "/holdings?hold=VTI");
        render(HoldingsPage);
        await screen.findByTestId("holdings-table");
        expect([...holdingsScope.value.holdings]).toEqual(["VTI"]);

        await reportFilter.apply("cur:AAPL");

        await waitFor(() => expect(holdingsScope.value.holdings.size).toBe(0));
    });

    it("keeps a choice the filter leaves some of", async () => {
        window.history.replaceState(null, "", "/holdings?hold=AAPL,VTI");
        render(HoldingsPage);
        await screen.findByTestId("holdings-table");
        await reportFilter.apply("cur:AAPL");
        await waitFor(() => expect(screen.getByTestId("holdings-table").textContent).not.toContain("Vanguard"));
        await new Promise((done) => setTimeout(done, 20));
        expect([...holdingsScope.value.holdings].sort()).toEqual(["AAPL", "VTI"]);
    });
});
