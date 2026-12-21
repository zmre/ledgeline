// The Holdings tab's "Update prices" button, mounted against a real
// `pricesStore` fed by a stubbed `fetch` — the `FAKE_ENGINE` convention
// (see `EditRulesPanel.svelte.test.ts`): the store is real, only the bytes it
// reads are fake, so what breaks is what the button does with the response, not
// whatever a hand-mocked store was told to say.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {pricesStore} from "#lib/stores/prices.svelte.js";
import UpdatePricesButton from "./UpdatePricesButton.svelte";

/** The page's formatter, in the base ($) unless told the price's own commodity. */
const format = (qty: {m: bigint; p: number}, commodity = "$"): string => `${commodity}${(Number(qty.m) / 10 ** qty.p).toFixed(2)}`;

const STATUS_ONE_SYMBOL = {
    editable: true,
    quoteCommodity: "$",
    symbols: [{symbol: "AAPL", yahooTicker: "AAPL"}],
    routes: [{symbol: "AAPL", journalId: "prices.journal", create: false}],
    files: [{journalId: "prices.journal", label: "prices.journal", writable: true, priceCount: 3}],
};

/** A journal with no prices anywhere: the first price gets a new file of its own. */
const STATUS_FIRST_PRICE = {
    ...STATUS_ONE_SYMBOL,
    routes: [{symbol: "AAPL", journalId: "prices/AAPL.prices", create: true}],
    files: [{journalId: "main.journal", label: "main.journal", writable: true, priceCount: 0}],
};

/** Held symbols, but nowhere an update could write. */
const STATUS_NOWHERE = {...STATUS_ONE_SYMBOL, routes: [], files: []};

const STATUS_NO_SYMBOLS = {...STATUS_ONE_SYMBOL, symbols: [], routes: []};
const STATUS_READ_ONLY = {...STATUS_ONE_SYMBOL, editable: false};

const UPDATED_RESPONSE = {
    files: [{journalId: "prices.journal", label: "prices.journal", writable: true, priceCount: 4}],
    results: [
        {
            symbol: "AAPL",
            yahooTicker: "AAPL",
            outcome: "updated",
            journalId: "prices.journal",
            date: "2026-06-30",
            price: {mantissa: "22800", places: 2},
        },
    ],
};

/** The first press on a journal with no prices: `prices/AAPL.prices` created and included. */
const CREATED_RESPONSE = {
    files: [
        {journalId: "main.journal", label: "main.journal", writable: true, priceCount: 0},
        {journalId: "prices/AAPL.prices", label: "AAPL.prices", writable: true, priceCount: 1},
    ],
    results: [{...UPDATED_RESPONSE.results[0], journalId: "prices/AAPL.prices"}],
    includedAs: "include prices/*.prices",
};

let calls: string[] = [];
/** The JSON body each POSTed route was sent, by route — "which file did it write to?". */
let payloads: Record<string, string> = {};

async function stub(table: Record<string, unknown>): Promise<void> {
    calls = [];
    payloads = {};
    await connectFakeEngine();
    vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
        const url = String(input);
        const method = init?.method ?? "GET";
        const route = url.replace(FAKE_ENGINE, "");
        if (init?.body !== undefined && init.body !== null) payloads[route] = String(init.body);
        calls.push(`${method} ${route}`);
        if (url.endsWith("/version")) return Promise.resolve(new Response(JSON.stringify("1.52"), {status: 200}));
        const key = Object.keys(table).find((route) => url.endsWith(route));
        const body = key === undefined ? undefined : table[key];
        if (body === undefined) return Promise.resolve(new Response(`no route for ${url}`, {status: 404}));
        if (body instanceof Response) return Promise.resolve(body);
        return Promise.resolve(new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}}));
    });
}

beforeEach(() => {
    calls = [];
    payloads = {};
});

afterEach(() => vi.unstubAllGlobals());

describe("COMPONENT UpdatePricesButton", () => {
    it("is absent when the journal is read-only", async () => {
        await stub({"/api/prices/status": STATUS_READ_ONLY});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        expect(screen.queryByTestId("update-prices")).toBeNull();
    });

    it("is the page's primary action", async () => {
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        expect(screen.getByTestId("update-prices").classList).toContain("btn-primary");
    });

    it("says quietly what the automatic updater last did, and nothing while it is off", async () => {
        const twoHoursAgo = Math.floor(Date.now() / 1000) - 2 * 3_600 - 30;
        const auto = {enabled: true, lastRun: twoHoursAgo, lastOutcome: "updated", lastAdded: 3, backoffUntil: null};
        await stub({"/api/prices/status": {...STATUS_ONE_SYMBOL, auto}});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        const on = render(UpdatePricesButton, {format});
        expect(screen.getByTestId("auto-prices-note").textContent).toBe("Prices auto-updated 2 h ago");
        on.unmount();

        await stub({"/api/prices/status": {...STATUS_ONE_SYMBOL, auto: {...auto, enabled: false}}});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        expect(screen.queryByTestId("auto-prices-note")).toBeNull();
    });

    it("is absent when no currently-held symbol needs a quote", async () => {
        await stub({"/api/prices/status": STATUS_NO_SYMBOLS});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        expect(screen.queryByTestId("update-prices")).toBeNull();
    });

    it("is absent when no file could hold a price", async () => {
        await stub({"/api/prices/status": STATUS_NOWHERE});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        expect(screen.queryByTestId("update-prices")).toBeNull();
    });

    it("updates on click, leaving the choice of file to the engine, and names the file", async () => {
        // Each symbol goes where its prices already are, whatever that file is
        // called; the button names no file.
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL, "/api/prices/update": UPDATED_RESPONSE});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.getByTestId("update-prices-results")).toBeTruthy());

        const results = screen.getByTestId("update-prices-results").textContent ?? "";
        expect(results).toContain("1 price updated");
        expect(results).toContain("AAPL: $228.00 as of 2026-06-30 → prices.journal");
        expect(calls).toContain("POST /api/prices/update");
        expect(payloads["/api/prices/update"]).toBe(JSON.stringify({}));
        expect(screen.queryByTestId("update-prices-included")).toBeNull();
    });

    it("shows a price in the commodity the engine wrote it in, when that is not the base", async () => {
        const sap = {symbol: "SAP", yahooTicker: "SAP.DE", outcome: "updated", journalId: "prices.journal", date: "2026-06-30"};
        const response = {
            files: UPDATED_RESPONSE.files,
            results: [...UPDATED_RESPONSE.results, {...sap, price: {mantissa: "18000", places: 2}, commodity: "€"}],
        };
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL, "/api/prices/update": response});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.getByTestId("update-prices-results")).toBeTruthy());

        const results = screen.getByTestId("update-prices-results").textContent ?? "";
        expect(results).toContain("SAP: €180.00 as of 2026-06-30");
        // No commodity is the base.
        expect(results).toContain("AAPL: $228.00 as of 2026-06-30");
    });

    it("offers a journal with no prices its first update, and says what it added to the main journal", async () => {
        await stub({"/api/prices/status": STATUS_FIRST_PRICE, "/api/prices/update": CREATED_RESPONSE});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.getByTestId("update-prices-results")).toBeTruthy());

        expect(calls.filter((call) => call.startsWith("POST"))).toEqual(["POST /api/prices/update"]);
        expect(screen.getByTestId("update-prices-results").textContent).toContain("→ prices/AAPL.prices");
        expect(screen.getByTestId("update-prices-included").textContent).toBe("Added include prices/*.prices to your main journal.");
    });

    it("re-reads the holdings report after a successful update", async () => {
        // The market values under the table are the whole point of the button;
        // the page's own load effect is keyed on (server, nonce, scope) and a
        // price write moves none of them. See `pricesStore.afterWrite`.
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL, "/api/prices/update": UPDATED_RESPONSE});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        calls = [];

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.getByTestId("update-prices-results")).toBeTruthy());

        expect(calls.some((call) => call.includes("/api/holdings?"))).toBe(true);
        expect(calls.some((call) => call.includes("/api/holdings/series"))).toBe(true);
        expect(calls).toContain("GET /api/prices/status");
    });

    it("names what a coin was priced as, and says why a refused one was not recorded", async () => {
        const response = {
            files: UPDATED_RESPONSE.files,
            results: [
                {
                    symbol: "ETH",
                    yahooTicker: "ETH",
                    outcome: "updated",
                    date: "2026-11-26",
                    price: {mantissa: "1610", places: 2},
                    name: "Grayscale Ethereum Mini Trust ETF",
                    warning:
                        "ETH priced as Grayscale Ethereum Mini Trust ETF (NYSEArca). If you hold the coin, add type: crypto or yahoo: ETH-USD to commodity ETH.",
                },
                {symbol: "BTC", yahooTicker: "BTC", outcome: "refused", warning: "BTC is tagged as a coin, but Yahoo's BTC is an ETF, not a coin."},
            ],
        };
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL, "/api/prices/update": response});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.getByTestId("update-prices-warnings")).toBeTruthy());
        const warnings = screen.getByTestId("update-prices-warnings").textContent ?? "";
        expect(warnings).toContain("ETH priced as Grayscale Ethereum Mini Trust ETF");
        expect(warnings).toContain("BTC is tagged as a coin");
        const results = screen.getByTestId("update-prices-results").textContent ?? "";
        expect(results).toContain("BTC: not recorded");
        expect(results).toContain("(Grayscale Ethereum Mini Trust ETF)");
    });

    it("is offered for a ticked exchange rate that is due, even with no stock to price", async () => {
        const euro = {
            commodity: "€",
            code: "EUR",
            ticked: true,
            from: "€",
            to: "$",
            yahooTicker: "EURUSD=X",
            lastHeld: "2026-11-06",
            due: true,
            journalId: "prices/EUR.prices",
            create: true,
            note: null,
        };
        await stub({"/api/prices/status": {...STATUS_NO_SYMBOLS, ratesIn: "$", rates: [euro]}});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        const due = render(UpdatePricesButton, {format});
        expect(screen.getByTestId("update-prices")).toBeTruthy();
        due.unmount();

        // Unticked, or not used since the latest close: nothing to fetch.
        await stub({
            "/api/prices/status": {
                ...STATUS_NO_SYMBOLS,
                ratesIn: "$",
                rates: [
                    {...euro, ticked: false},
                    {...euro, commodity: "£", due: false},
                ],
            },
        });
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});
        expect(screen.queryByTestId("update-prices")).toBeNull();
    });

    it("counts and names the exchange rates written apart from the prices, to every digit", async () => {
        const rate = {
            symbol: "€",
            yahooTicker: "EURUSD=X",
            outcome: "updated",
            journalId: "prices/EUR.prices",
            date: "2026-06-30",
            price: {mantissa: "11234", places: 4},
            commodity: "$",
            rate: true,
        };
        const response = {
            files: UPDATED_RESPONSE.files,
            results: [...UPDATED_RESPONSE.results, rate, {...rate, symbol: "£", yahooTicker: "GBPUSD=X", outcome: "not-found"}],
        };
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL, "/api/prices/update": response});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.getByTestId("update-prices-results")).toBeTruthy());

        const results = screen.getByTestId("update-prices-results").textContent ?? "";
        expect(results).toContain("1 price and 1 exchange rate updated, 1 unavailable.");
        expect(results).toContain("AAPL: $228.00 as of 2026-06-30 → prices.journal");
        expect(results).toContain("€ rate: $1.1234 as of 2026-06-30 → prices/EUR.prices");
        expect(results).toContain("£ rate: no quote found");
    });

    it("shows an error toast, not a crash, when the update fails", async () => {
        await stub({"/api/prices/status": STATUS_ONE_SYMBOL, "/api/prices/update": new Response("boom", {status: 500})});
        await pricesStore.reloadStatus(FAKE_ENGINE);
        render(UpdatePricesButton, {format});

        await fireEvent.click(screen.getByTestId("update-prices"));
        await vi.waitFor(() => expect(screen.queryByText(/Updating prices failed/)).toBeTruthy());
        expect(screen.queryByTestId("update-prices-results")).toBeNull();
    });
});
