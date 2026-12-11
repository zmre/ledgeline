import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {debitCreditFooter} from "./debitCreditFooter";

const STYLE: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const total = (commodity: string, debit: number, credit: number) => ({commodity, style: STYLE, debit: dec(debit, 2), credit: dec(credit, 2)});

describe("UNIT debitCreditFooter", () => {
    it("is null with nothing to total", () => {
        expect(debitCreditFooter([], new Set())).toBeNull();
    });

    it("labels the totals by the selected accounts", () => {
        expect(debitCreditFooter([total("$", 100, 100)], new Set())?.label).toBe("Totals");
        expect(debitCreditFooter([total("$", 100, 100)], new Set(["liabilities:card", "assets:bank"]))?.label).toBe("Totals for assets:bank, liabilities:card");
    });

    it("shows the net only when debits and credits differ, on the side it falls", () => {
        const [balanced] = debitCreditFooter([total("$", 12500, 12500)], new Set())?.lines ?? [];
        expect(balanced.net).toBeNull();
        const [debits] = debitCreditFooter([total("$", 30000, 10000)], new Set(["assets:bank"]))?.lines ?? [];
        expect(debits.net?.side).toBe("Dr");
        expect(debits.net?.amount.qty).toEqual(dec(20000, 2));
        const [credits] = debitCreditFooter([total("$", 10000, 30000)], new Set(["assets:bank"]))?.lines ?? [];
        expect(credits.net?.side).toBe("Cr");
        expect(credits.net?.amount.qty).toEqual(dec(20000, 2));
    });

    it("keeps one line per commodity, in the engine's order", () => {
        const footer = debitCreditFooter([total("$", 1, 1), total("EUR", 2, 2)], new Set());
        expect(footer?.lines.map((line) => line.commodity)).toEqual(["$", "EUR"]);
        expect(footer?.lines[1].debit).toEqual({commodity: "EUR", qty: dec(2, 2), style: STYLE});
    });
});
