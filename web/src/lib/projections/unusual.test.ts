import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
import type {UnusualAmount} from "./types";
import {noticeVerdicts, unusualFor, unusualLabel, unusualRatio, unusualSentence} from "./unusual";

const STYLES: ReadonlyMap<string, AmountStyle> = new Map([["$", DEFAULT_AMOUNT_STYLE]]);

function verdict(overrides: Partial<UnusualAmount> = {}): UnusualAmount {
    return {
        account: "liabilities:mortgage",
        commodity: "$",
        kind: "high",
        projected: dec(1850000, 2),
        usual: dec(185000, 2),
        months: 12,
        groups: ["rule:3"],
        ...overrides,
    };
}

describe("UNIT unusual — the pill's words", () => {
    it("an extra zero reads as ten times the usual", () => {
        expect(unusualRatio(verdict())).toBe(10);
        expect(unusualLabel(verdict())).toBe("10× usual");
    });

    it("keeps one decimal below ten", () => {
        expect(unusualLabel(verdict({projected: dec(62000, 2), usual: dec(18200, 2)}))).toBe("3.4× usual");
    });

    it("a dropped digit reads as a share of the usual, never 0%", () => {
        expect(unusualLabel(verdict({kind: "low", projected: dec(6000, 2), usual: dec(60000, 2)}))).toBe("10% of usual");
        expect(unusualLabel(verdict({kind: "low", projected: dec(100, 2), usual: dec(1000000, 2)}))).toBe("under 1% of usual");
    });

    it("compares magnitudes whatever the sign: income is negative on both sides", () => {
        expect(unusualRatio(verdict({account: "income:salary", projected: dec(-5000000, 2), usual: dec(-500000, 2)}))).toBe(10);
    });

    it("a reversed sign says so, and says how hledger signs income and spending", () => {
        const reversed = verdict({account: "income:salary", kind: "reversed", projected: dec(500000, 2), usual: dec(-520000, 2)});
        expect(unusualLabel(reversed)).toBe("sign reversed");
        expect(unusualSentence(reversed, STYLES)).toBe(
            "Projected $5,000.00 a month through income:salary, but over the last 12 months it only moved the other way (−$5,200.00 a month). Check the sign: hledger writes income negative and spending positive."
        );
    });
});

describe("UNIT unusual — two rules that each look like the usual amount", () => {
    const doubled = verdict({account: "expenses:insurance", kind: "doubled", projected: dec(24000, 2), usual: dec(12000, 2), groups: ["rule:4", "rule:5"]});

    it("counts the rules in the pill", () => {
        expect(unusualLabel(doubled)).toBe("2 rules, 2× usual");
    });

    it("asks whether one is a copy", () => {
        expect(unusualSentence(doubled, STYLES)).toBe(
            "Projected $240.00 a month through expenses:insurance across 2 rules; over the last 12 months it averaged $120.00 a month. At least two of those rules come close to that on their own: is one a copy of another?"
        );
    });
});

describe("UNIT unusual — the sentence", () => {
    it("sets the monthly projection beside the monthly average", () => {
        expect(unusualSentence(verdict(), STYLES)).toBe(
            "Projected $18,500.00 a month through liabilities:mortgage; over the last 12 months it averaged $1,850.00 a month."
        );
    });

    it("says 'the last month' for a one-month window", () => {
        expect(unusualSentence(verdict({months: 1}), STYLES)).toContain("over the last month it averaged");
    });
});

describe("UNIT unusual — which posting carries it", () => {
    it("is the posting to the flagged account, in a rule the verdict names", () => {
        const verdicts = [verdict()];
        expect(unusualFor(verdicts, "rule:3", "liabilities:mortgage")).toBe(verdicts[0]);
        expect(unusualFor(verdicts, "rule:3", " liabilities:mortgage ")).toBe(verdicts[0]);
        expect(unusualFor(verdicts, "rule:3", "expenses:interest")).toBeNull();
        expect(unusualFor(verdicts, "rule:4", "liabilities:mortgage")).toBeNull();
        expect(unusualFor(verdicts, "rule:3", null)).toBeNull();
    });

    it("is the nearest flagged parent when the posting is on a child, never a sibling that shares its letters", () => {
        const housing = verdict({account: "expenses:housing", groups: ["rule:1", "rule:2"]});
        const rent = verdict({account: "expenses:housing:rent", groups: ["rule:2"]});
        expect(unusualFor([housing, rent], "rule:1", "expenses:housing:utilities")).toBe(housing);
        expect(unusualFor([housing, rent], "rule:2", "expenses:housing:rent")).toBe(rent);
        expect(unusualFor([verdict({account: "expenses:rent"})], "rule:3", "expenses:rent-old")).toBeNull();
    });
});

describe("UNIT unusual — a posting's commodity", () => {
    it("keeps a dollar verdict off the euro posting to the same account, and gives the counter line either", () => {
        const dollars = verdict({account: "expenses:travel", groups: ["rule:1"]});
        expect(unusualFor([dollars], "rule:1", "expenses:travel", "EUR")).toBeNull();
        expect(unusualFor([dollars], "rule:1", "expenses:travel", "$")).toBe(dollars);
        expect(unusualFor([dollars], "rule:1", "expenses:travel")).toBe(dollars);
    });
});

describe("UNIT unusual — the notice above the readings", () => {
    it("REGRESSION: names an account once when its money in and money out are both flagged", () => {
        // A card's charges and its payments, both three times the usual: two
        // verdicts of one kind on one account, which keyed the notice's list twice.
        const charges = verdict({account: "liabilities:card", projected: dec(-600000, 2), usual: dec(-60000, 2), groups: ["rule:0"]});
        const payments = verdict({account: "liabilities:card", projected: dec(600000, 2), usual: dec(60000, 2), groups: ["rule:1"]});
        expect(noticeVerdicts([charges, payments], new Set(["rule:0", "rule:1"]))).toEqual([charges]);
    });

    it("leaves out a verdict whose rules have all left the scenario", () => {
        const gone = verdict({groups: ["rule:9"]});
        const kept = verdict({account: "expenses:rent", groups: ["rule:9", "rule:2"]});
        expect(noticeVerdicts([gone, kept], new Set(["rule:2"]))).toEqual([kept]);
    });
});
