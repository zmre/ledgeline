import {describe, expect, it} from "vitest";
import {dayBefore, hledger1Warning, saleCandidates, sortedRealised, trackedMethod, type HeldLot, type LotsStatus} from "./lots";

const lot = (account: string, date: string, unitCost: bigint, extra: Partial<HeldLot> = {}): HeldLot => ({
    account,
    lotAccount: `${account}:{${date}, $${unitCost}}`,
    commodity: "AAPL",
    date,
    label: null,
    units: {m: 10n, p: 0},
    unitCost: {m: unitCost, p: 0},
    costCommodity: "$",
    cost: {m: 10n * unitCost, p: 0},
    realised: null,
    currency: "$",
    price: null,
    value: null,
    basis: null,
    unrealised: null,
    ...extra,
});

const status = (overrides: Partial<LotsStatus> = {}): LotsStatus => ({
    usesLots: true,
    tracked: [{commodity: "AAPL", method: "FIFO"}],
    hledger: {version: "1.52", readsLots: false},
    editable: true,
    methods: ["FIFO"],
    ...overrides,
});

describe("UNIT holdings lots", () => {
    it("offers a sale the account's own lots of the commodity, oldest first", () => {
        const lots = [
            lot("assets:broker", "2026-02-01", 60n),
            lot("assets:other", "2026-01-01", 40n),
            lot("assets:broker:ira", "2026-01-15", 50n),
            lot("assets:broker", "2026-01-15", 45n, {commodity: "MSFT"}),
            lot("assets:brokerage", "2025-01-01", 1n),
        ];
        expect(saleCandidates(lots, "assets:broker", "AAPL").map((l) => l.date)).toEqual(["2026-01-15", "2026-02-01"]);
    });

    it("warns about hledger 1.x only on a book with lots", () => {
        expect(hledger1Warning(status())).toContain("1.52");
        expect(hledger1Warning(status({hledger: {version: "2.0", readsLots: true}}))).toBeNull();
        expect(hledger1Warning(status({usesLots: false}))).toBeNull();
        expect(hledger1Warning(status({hledger: null}))).toBeNull();
        expect(hledger1Warning(null)).toBeNull();
    });

    it("reads the tracked method, and the day before a date", () => {
        expect(trackedMethod(status(), "AAPL")).toBe("FIFO");
        expect(trackedMethod(status(), "MSFT")).toBeNull();
        expect(dayBefore("2026-03-01")).toBe("2026-02-28");
        expect(dayBefore("2024-01-01")).toBe("2023-12-31");
        const gains = [
            {account: "b", commodity: "X", gain: {m: 1n, p: 0}, gainCommodity: "$"},
            {account: "a", commodity: "Y", gain: {m: 2n, p: 0}, gainCommodity: "$"},
        ];
        expect(sortedRealised(gains).map((g) => g.account)).toEqual(["a", "b"]);
    });
});
