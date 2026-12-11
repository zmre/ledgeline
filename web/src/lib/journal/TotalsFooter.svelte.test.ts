// The footer's debit and credit block: drawn only when the page passes one
// (the table draws Debit and Credit columns), labelled, with the net only
// when it is not zero.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {debitCreditFooter} from "./debitCreditFooter";
import TotalsFooter from "./TotalsFooter.svelte";

const STYLE: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const BASE = {count: 3, period: "All dates", total: []};

describe("COMPONENT TotalsFooter debit and credit totals", () => {
    it("draws nothing without them", () => {
        render(TotalsFooter, BASE);
        expect(screen.queryByTestId("footer-debit-credit")).toBeNull();
    });

    it("draws debits, credits and a non-zero net, labelled with the accounts", () => {
        const debitCredit = debitCreditFooter([{commodity: "$", style: STYLE, debit: dec(125000, 2), credit: dec(25000, 2)}], new Set(["assets:receivable"]));
        render(TotalsFooter, {...BASE, debitCredit});
        const block = screen.getByTestId("footer-debit-credit");
        expect(block.textContent).toContain("Totals for assets:receivable");
        const line = screen.getByTestId("footer-debit-credit-line").textContent?.replace(/\s+/g, " ").trim();
        expect(line).toBe("Debits $1,250.00 · Credits $250.00 · Net Dr $1,000.00");
    });

    it("leaves the net out when the totals balance", () => {
        const debitCredit = debitCreditFooter([{commodity: "$", style: STYLE, debit: dec(500, 2), credit: dec(500, 2)}], new Set());
        render(TotalsFooter, {...BASE, debitCredit});
        expect(screen.getByTestId("footer-debit-credit").textContent).toContain("Totals");
        expect(screen.queryByTestId("footer-debit-credit-net")).toBeNull();
    });
});
