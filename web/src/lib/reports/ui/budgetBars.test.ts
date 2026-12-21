// The words and geometry the Budget tab puts on an engine bar. The verdicts
// themselves (and the valuation that decides whether a row has one) are the
// engine's, tested in `crates/ledgeline-core`; this checks that a row the
// engine could not compare says why instead of claiming to be on plan.
import {describe, expect, it} from "vitest";
import {dec, type MixedAmount} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import type {BudgetBar} from "#lib/reports/types.js";
import {labelText, toBarView} from "./budgetBars";

const USD: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const STYLES = new Map([["$", USD]]);

const usd = (n: number): MixedAmount => new Map([["$", dec(n, 0)]]);

/** $360 and 18.75 EUR: what a restaurants row holds when EUR has no price in $. */
const MIXED: MixedAmount = new Map([
    ["$", dec(360, 0)],
    ["EUR", dec(1875, 2)],
]);

function bar(overrides: Partial<BudgetBar>): BudgetBar {
    return {
        account: "expenses:food:restaurants",
        income: false,
        actual: usd(300),
        goal: usd(525),
        pace: usd(525),
        remaining: usd(225),
        health: "healthy",
        label: {kind: "left", amount: usd(225)},
        ...overrides,
    };
}

describe("UNIT budgetBars — labelText", () => {
    it("names the commodities an unpriced row could not value", () => {
        const label = {kind: "unpriced" as const, amount: new Map([["EUR", dec(1875, 2)]])};
        expect(labelText(label, STYLES)).toBe("no price for EUR");
    });

    it("names the commodities an as-recorded row left unconverted", () => {
        const label = {kind: "unconverted" as const, amount: new Map([["EUR", dec(1875, 2)]])};
        expect(labelText(label, STYLES)).toBe("EUR not converted");
    });

    it("lists every unpriced commodity", () => {
        const amount = new Map([
            ["CHF", dec(40, 0)],
            ["EUR", dec(5, 0)],
        ]);
        expect(labelText({kind: "unpriced", amount}, STYLES)).toBe("no price for CHF, EUR");
    });

    it("keeps the quoted-amount sentences", () => {
        expect(labelText({kind: "left", amount: usd(225)}, STYLES)).toBe("$225.00 left");
        expect(labelText({kind: "onPlan", amount: null}, STYLES)).toBe("on plan");
    });
});

describe("UNIT budgetBars — toBarView", () => {
    it("draws a valued row like any single-commodity row", () => {
        const view = toBarView(bar({}), STYLES);
        expect(view.geom).not.toBeNull();
        expect(view.pct).toBe(57);
        expect(view.remainderText).toBe("$225.00 left");
    });

    it("draws no bar for an unpriced row, shows both commodities spent, and says why", () => {
        const view = toBarView(
            bar({actual: MIXED, remaining: MIXED, health: null, label: {kind: "unpriced", amount: new Map([["EUR", dec(1875, 2)]])}}),
            STYLES
        );
        expect(view.geom).toBeNull();
        expect(view.pct).toBeNull();
        expect(view.health).toBeNull();
        expect(view.spentText).toBe("$360.00, 18.75 EUR");
        expect(view.remainderText).toBe("no price for EUR");
    });
});
