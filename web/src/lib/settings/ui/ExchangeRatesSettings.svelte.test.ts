// Settings → Prices → Exchange rates, against the real `settings` and
// `pricesStore` fed by a stubbed `fetch` (see `fakeEngine.ts`): shown only for
// books in two or more currencies, each box saved to the engine before the
// prices status is read again, and worked from the keyboard.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {pricesStore} from "#lib/stores/prices.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import type {PriceRate} from "#lib/holdings/pricesTypes.js";
import {connectFakeEngine, FAKE_ENGINE, keepUiPrefsOnFakeEngine, uiPrefsBody} from "#lib/testing/fakeEngine.js";
import ExchangeRatesSettings from "./ExchangeRatesSettings.svelte";

// A $ book that also holds € and ¥ (fixtures/conversions/multi-currency.journal's
// shape, with an untagged ¥ that has no code).
const EURO: PriceRate = {
    commodity: "€",
    code: "EUR",
    ticked: false,
    from: "€",
    to: "$",
    yahooTicker: "EURUSD=X",
    lastHeld: "2026-11-06",
    due: false,
    journalId: "prices/EUR.prices",
    create: true,
    note: null,
};
const POUND: PriceRate = {
    ...EURO,
    commodity: "£",
    code: "GBP",
    from: "£",
    yahooTicker: "GBPUSD=X",
    lastHeld: "2026-12-20",
    due: true,
    journalId: "prices.journal",
    create: false,
};
const YEN: PriceRate = {
    ...EURO,
    commodity: "¥",
    code: null,
    from: null,
    to: null,
    yahooTicker: null,
    lastHeld: null,
    journalId: null,
    create: false,
    note: "¥ has no currency code Ledgeline knows. Add a currency: tag to its commodity directive.",
};

const statusBody = (rates: unknown[]) => ({
    editable: true,
    quoteCommodity: "$",
    symbols: [],
    routes: [],
    files: [],
    ratesIn: rates.length > 0 ? "$" : null,
    rates,
});

let calls: string[] = [];
let held: Record<string, unknown> = {};

/** The engine: keeps what is PATCHed, and answers the status with it ticked. */
function engine(rates: PriceRate[]): void {
    vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
        const url = String(input);
        const method = init?.method ?? "GET";
        calls.push(`${method} ${url.replace(FAKE_ENGINE, "")}`);
        if (url.endsWith("/api/ui-prefs")) {
            if (method === "PATCH") held = {...held, ...(JSON.parse(String(init?.body)) as Record<string, unknown>)};
            return Promise.resolve(Response.json(uiPrefsBody(held)));
        }
        if (url.endsWith("/api/prices/status")) {
            const ticked = (held.exchangeRates as string[] | undefined) ?? [];
            return Promise.resolve(Response.json(statusBody(rates.map((rate) => ({...rate, ticked: ticked.includes(rate.commodity)})))));
        }
        return Promise.resolve(new Response(`no route for ${url}`, {status: 404}));
    });
}

beforeEach(async () => {
    calls = [];
    held = {};
    await connectFakeEngine();
    await keepUiPrefsOnFakeEngine();
});

afterEach(() => vi.unstubAllGlobals());

describe("COMPONENT ExchangeRatesSettings", () => {
    it("is absent for books in one currency", async () => {
        engine([]);
        render(ExchangeRatesSettings);
        await vi.waitFor(() => expect(pricesStore.status.value?.ratesIn).toBeNull());
        expect(screen.queryByTestId("settings-exchange-rates")).toBeNull();
    });

    it("lists the currencies in the engine's order, with what is fetched, when and where", async () => {
        engine([POUND, EURO, YEN]);
        render(ExchangeRatesSettings);
        await vi.waitFor(() => expect(screen.getByTestId("settings-exchange-rates")).toBeTruthy());

        const details = screen.getAllByTestId("exchange-rate-detail").map((detail) => detail.textContent);
        expect(details).toEqual([
            "£ in $, as GBPUSD=X · in use · to prices.journal",
            "€ in $, as EURUSD=X · last held or used 2026-11-06 · to prices/EUR.prices (a new file)",
            "¥ has no currency code Ledgeline knows. Add a currency: tag to its commodity directive. · never held or used",
        ]);
        expect((screen.getByTestId("exchange-rate-€") as HTMLInputElement).checked).toBe(false);
        // No ticker: nothing to tick.
        expect((screen.getByTestId("exchange-rate-¥") as HTMLInputElement).disabled).toBe(true);
        expect(screen.getByTestId("settings-exchange-rates").textContent).toContain("Nothing is fetched until you click Update prices");
    });

    it("saves a tick to the engine, then reads the prices status again", async () => {
        engine([POUND, EURO]);
        render(ExchangeRatesSettings);
        await vi.waitFor(() => expect(screen.getByTestId("exchange-rate-€")).toBeTruthy());
        calls = [];

        await fireEvent.click(screen.getByTestId("exchange-rate-€"));
        await vi.waitFor(() => expect(calls).toEqual(["PATCH /api/ui-prefs", "GET /api/prices/status"]));
        expect(held.exchangeRates).toEqual(["€"]);
        expect(settings.exchangeRates).toEqual(["€"]);
        expect((screen.getByTestId("exchange-rate-€") as HTMLInputElement).checked).toBe(true);

        // In the books' order, whichever was ticked first.
        await fireEvent.click(screen.getByTestId("exchange-rate-£"));
        await vi.waitFor(() => expect(held.exchangeRates).toEqual(["£", "€"]));

        await fireEvent.click(screen.getByTestId("exchange-rate-€"));
        await vi.waitFor(() => expect(held.exchangeRates).toEqual(["£"]));
    });

    it("moves between the boxes with the arrow keys, skipping one that can't be ticked", async () => {
        engine([POUND, YEN, EURO]);
        render(ExchangeRatesSettings);
        await vi.waitFor(() => expect(screen.getByTestId("exchange-rate-£")).toBeTruthy());

        const pound = screen.getByTestId("exchange-rate-£");
        pound.focus();
        await fireEvent.keyDown(pound, {key: "ArrowDown"});
        expect(document.activeElement).toBe(screen.getByTestId("exchange-rate-€"));
        await fireEvent.keyDown(document.activeElement as HTMLElement, {key: "ArrowDown"});
        expect(document.activeElement).toBe(screen.getByTestId("exchange-rate-€"));
        await fireEvent.keyDown(document.activeElement as HTMLElement, {key: "ArrowUp"});
        expect(document.activeElement).toBe(pound);
    });

    it("is absent where the browser keeps the settings, since the engine could not read the list", async () => {
        vi.stubGlobal("fetch", () => Promise.resolve(Response.json({...uiPrefsBody(), storage: "browser"})));
        await settings.loadUiPrefs(FAKE_ENGINE);
        engine([POUND, EURO]);
        render(ExchangeRatesSettings);
        await new Promise((resolve) => setTimeout(resolve, 20));
        expect(screen.queryByTestId("settings-exchange-rates")).toBeNull();
    });
});
