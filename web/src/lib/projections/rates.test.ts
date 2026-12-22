import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
import {monthlyEquivalent, ratesOf} from "./rates";
import type {LineRate} from "./types";

const STYLES: ReadonlyMap<string, AmountStyle> = new Map([["$", DEFAULT_AMOUNT_STYLE]]);

function rate(overrides: Partial<LineRate> = {}): LineRate {
    return {group: "rule:0", line: "salary", firesPerYear: 26, perMonth: dec(866667, 2), ...overrides};
}

describe("UNIT rates — the monthly equivalent", () => {
    it("reads a fortnightly rule at 26 a year, not twice a month", () => {
        expect(monthlyEquivalent(rate(), "$", STYLES)).toEqual({label: "≈ $8,666.67/mo", sentence: "26 times a year: about $8,666.67 a month."});
    });

    it("says once and twice in words", () => {
        expect(monthlyEquivalent(rate({firesPerYear: 1, perMonth: dec(10000, 2)}), "$", STYLES)?.sentence).toBe("Once a year: about $100.00 a month.");
        expect(monthlyEquivalent(rate({firesPerYear: 2, perMonth: dec(10000, 2)}), "$", STYLES)?.sentence).toBe("Twice a year: about $100.00 a month.");
    });

    it("keeps the journal's sign: income is negative", () => {
        expect(monthlyEquivalent(rate({perMonth: dec(-866667, 2)}), "$", STYLES)?.label).toBe("≈ −$8,666.67/mo");
    });

    it("adds nothing to a monthly rule, a period that never fires, or a line with no rate yet", () => {
        expect(monthlyEquivalent(rate({firesPerYear: 12}), "$", STYLES)).toBeNull();
        expect(monthlyEquivalent(rate({firesPerYear: 0}), "$", STYLES)).toBeNull();
        expect(monthlyEquivalent(undefined, "$", STYLES)).toBeNull();
    });
});

describe("UNIT rates — one rule's", () => {
    it("keeps the rule's lines, by line id", () => {
        const rates = [rate(), rate({group: "rule:1", line: "rent"}), rate({line: "bonus", firesPerYear: 1})];
        const mine = ratesOf(rates, "rule:0");
        expect([...mine.keys()]).toEqual(["salary", "bonus"]);
        expect(mine.get("bonus")?.firesPerYear).toBe(1);
    });
});
