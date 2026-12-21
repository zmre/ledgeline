import {describe, expect, it} from "vitest";
import {decodeHoldingsLots, decodeLotsStatus} from "./lotsDecode";

const dec = (mantissa: string, places = 0) => ({mantissa, places});

describe("UNIT lotsDecode", () => {
    it("decodes the holdings lots report", () => {
        const report = decodeHoldingsLots({
            asOf: "2026-03-01",
            base: "$",
            lots: [
                {
                    account: "assets:broker",
                    lotAccount: "assets:broker:{2026-01-15, $50}",
                    commodity: "AAPL",
                    date: "2026-01-15",
                    units: dec("6"),
                    unitCost: dec("50"),
                    costCommodity: "$",
                    cost: dec("300"),
                    realised: dec("80"),
                    currency: "$",
                    price: {qty: dec("7000", 2), date: "2026-02-28", source: "directive"},
                    value: dec("42000", 2),
                    basis: dec("300"),
                    unrealised: dec("12000", 2),
                },
            ],
            realised: [{account: "assets:broker", commodity: "AAPL", gain: dec("80"), gainCommodity: "$"}],
        });
        expect(report.lots[0]).toMatchObject({
            label: null,
            units: {m: 6n, p: 0},
            currency: "$",
            basis: {m: 300n, p: 0},
            price: {source: "directive", date: "2026-02-28"},
        });
        expect(report.realised[0].gain).toEqual({m: 80n, p: 0});
        expect(() => decodeHoldingsLots({asOf: "x", base: "$", lots: [{account: "a"}], realised: []})).toThrow();
        // Each lot must say what its value is in.
        const unsaid = {
            account: "assets:broker",
            lotAccount: "assets:broker:{2026-01-15, $50}",
            commodity: "AAPL",
            date: "2026-01-15",
            units: dec("6"),
            unitCost: dec("50"),
            costCommodity: "$",
            cost: dec("300"),
            realised: null,
            price: null,
            value: null,
            basis: null,
            unrealised: null,
        };
        expect(() => decodeHoldingsLots({asOf: "x", base: "$", lots: [unsaid], realised: []})).toThrow(/currency/);
    });

    it("decodes the lots status", () => {
        const plain = decodeLotsStatus({usesLots: false, tracked: [], editable: true, methods: ["FIFO", "LIFO"]});
        expect(plain.hledger).toBeNull();
        const lots = decodeLotsStatus({
            usesLots: true,
            tracked: [{commodity: "BTC", method: "HIFO"}],
            hledger: {version: "1.52", readsLots: false},
            editable: false,
            methods: ["FIFO"],
        });
        expect(lots).toEqual({
            usesLots: true,
            tracked: [{commodity: "BTC", method: "HIFO"}],
            hledger: {version: "1.52", readsLots: false},
            editable: false,
            methods: ["FIFO"],
        });
    });
});
