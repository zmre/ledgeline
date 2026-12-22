import {describe, expect, it} from "vitest";
import {canUpdatePrices, ratePair, ratesDue, rateUse, resultLabel, updateSummary} from "./exchangeRates";
import type {PriceRate, PriceResult, PricesStatus} from "./pricesTypes";

// A ₹ book that also holds $ and € (fixtures/conversions/multi-currency.journal's shape).
const DOLLAR: PriceRate = {
    commodity: "$",
    code: "USD",
    ticked: true,
    from: "$",
    to: "₹",
    yahooTicker: "USDINR=X",
    lastHeld: "2026-12-20",
    due: true,
    journalId: "prices/USD.prices",
    create: true,
    note: null,
};
const EURO: PriceRate = {
    ...DOLLAR,
    commodity: "€",
    code: "EUR",
    ticked: false,
    from: "€",
    to: "$",
    yahooTicker: "EURUSD=X",
    journalId: "main.journal",
    create: false,
};
const YEN: PriceRate = {
    ...DOLLAR,
    commodity: "¥",
    code: null,
    from: null,
    to: null,
    yahooTicker: null,
    due: false,
    journalId: null,
    note: "¥ has no currency code Ledgeline knows.",
};

const STATUS: PricesStatus = {
    editable: true,
    quoteCommodity: "$",
    symbols: [],
    routes: [],
    files: [],
    auto: {enabled: false, lastRun: null, lastOutcome: null, lastAdded: 0, backoffUntil: null},
    ratesIn: "₹",
    rates: [DOLLAR, EURO, YEN],
};

const result = (extra: Partial<PriceResult>): PriceResult => ({
    symbol: "AAPL",
    yahooTicker: "AAPL",
    outcome: "updated",
    journalId: "prices/AAPL.prices",
    date: "2026-12-18",
    price: {m: 22800n, p: 2},
    commodity: "$",
    name: null,
    rate: false,
    warning: null,
    ...extra,
});
const RATE = result({symbol: "$", yahooTicker: "USDINR=X", commodity: "₹", rate: true, journalId: "prices/USD.prices"});

describe("UNIT exchangeRates", () => {
    it("fetches only ticked rates that are due and have somewhere to go", () => {
        expect(ratesDue(STATUS)).toEqual([DOLLAR]);
        expect(
            ratesDue({
                ...STATUS,
                rates: [
                    {...DOLLAR, due: false},
                    {...DOLLAR, journalId: null},
                    {...DOLLAR, ticked: false},
                ],
            })
        ).toEqual([]);
    });

    it("offers Update prices for a due rate even with no stock to price, never on read-only books", () => {
        expect(canUpdatePrices(STATUS)).toBe(true);
        expect(canUpdatePrices({...STATUS, rates: [EURO, YEN]})).toBe(false);
        expect(canUpdatePrices({...STATUS, editable: false})).toBe(false);
        const stocks = {...STATUS, rates: [], symbols: [{symbol: "AAPL", yahooTicker: "AAPL"}], routes: [{symbol: "AAPL", journalId: "p", create: false}]};
        expect(canUpdatePrices(stocks)).toBe(true);
        expect(canUpdatePrices({...stocks, routes: []})).toBe(false);
    });

    it("counts rates apart from prices, and names them only when there are any", () => {
        expect(updateSummary([result({})])).toBe("1 price updated.");
        expect(updateSummary([result({}), result({}), RATE])).toBe("2 prices and 1 exchange rate updated.");
        expect(updateSummary([RATE, {...RATE, symbol: "€"}])).toBe("2 exchange rates updated.");
        expect(updateSummary([result({outcome: "duplicate"}), RATE])).toBe("1 exchange rate updated, 1 already current.");
        expect(updateSummary([{...RATE, outcome: "duplicate"}])).toBe("0 exchange rates updated, 1 already current.");
        expect(updateSummary([result({outcome: "not-found"}), {...RATE, outcome: "refused"}])).toBe("0 prices updated, 2 unavailable.");
        expect(updateSummary([])).toBe("0 prices updated.");
    });

    it("names a rate by its currency", () => {
        expect(resultLabel(RATE)).toBe("$ rate");
        expect(resultLabel(result({}))).toBe("AAPL");
    });

    it("says what each currency's rate is fetched as, or why it can't be", () => {
        expect(ratePair(DOLLAR)).toBe("$ in ₹, as USDINR=X");
        expect(ratePair(EURO)).toBe("€ in $, as EURUSD=X");
        expect(ratePair(YEN)).toBe("¥ has no currency code Ledgeline knows.");
    });

    it("says when a currency was last held or used", () => {
        expect(rateUse(DOLLAR)).toBe("in use");
        expect(rateUse({...EURO, due: false, lastHeld: "2026-11-06"})).toBe("last held or used 2026-11-06");
        expect(rateUse({...EURO, due: false, lastHeld: null})).toBe("never held or used");
    });
});
