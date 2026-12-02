// One posting line on its own (plan 52 D1, D4–D6), mounted inside a real
// <tbody> so jsdom keeps the <tr>: the running balance's ▸ (D2's pinned
// subtree), Debit/Credit's muted virtual amount, and the shortened account
// that still says its whole name.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle, Posting, Transaction} from "#lib/domain/types.js";
import {legRows, transactionLegs} from "./legs";
import PostingLine from "./PostingLine.svelte";

const DOLLARS: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const usd = (cents: number): Amount => ({commodity: "$", qty: dec(cents, 2), style: DOLLARS});
const COLUMNS = {date: true, status: true, description: true, accounts: true, amount: true};

const posting = (account: string, amounts: Amount[], extra: Partial<Posting> = {}): Posting => ({
    account,
    amounts,
    status: "unmarked",
    comment: "",
    tags: [],
    ...extra,
});
const TXN: Transaction = {
    index: 1,
    date: "2026-03-01",
    status: "unmarked",
    description: "Groceries",
    code: "",
    comment: "",
    tags: [],
    postings: [
        posting("expenses:food:groceries", [usd(4200)]),
        posting("budget:food", [usd(-4200)], {type: "virtual"}),
        posting("assets:bank:checking", [usd(-4200)]),
    ],
};

function mountLine(index: number, props: Record<string, unknown>): HTMLTableRowElement {
    const table = document.createElement("table");
    const body = document.createElement("tbody");
    table.append(body);
    document.body.append(table);
    const amounts = props.debitCredit === true ? "debitCredit" : "signed";
    const row = legRows(transactionLegs(TXN, {amounts}).lines)[index];
    render(PostingLine, {target: body, props: {row, label: row.line.account, columns: COLUMNS, ...props}});
    return body.querySelector("tr") as HTMLTableRowElement;
}

describe("COMPONENT PostingLine", () => {
    it("marks a line in the pinned subtree with ▸ and the stronger text", () => {
        const line = mountLine(2, {pinned: "assets:bank"});

        expect(screen.getByTestId("posting-pinned").textContent).toBe("▸");
        expect(screen.getByTestId("posting-account").className).toContain("font-medium");
        // Change and Balance sit on the header: the line's two cells are empty.
        expect(line.querySelectorAll("td")).toHaveLength(7);
        expect(line.querySelectorAll("td")[5].textContent).toBe("");
    });

    it("leaves a line outside the pinned subtree unmarked", () => {
        mountLine(0, {pinned: "assets:bank"});

        expect(screen.queryByTestId("posting-pinned")).toBeNull();
    });

    it("draws Debit and Credit as two cells, an unbalanced virtual amount muted", () => {
        const line = mountLine(1, {debitCredit: true});

        expect(screen.getByTestId("posting-debit").textContent?.trim()).toBe("");
        const credit = screen.getByTestId("posting-credit").querySelector("span") as HTMLElement;
        expect(credit.textContent).toBe("$42.00");
        expect(credit.className).toContain("text-muted");
        expect(line.querySelectorAll("td")).toHaveLength(6);
    });

    it("keeps the full account for screen readers and the tooltip when it is shortened", () => {
        const table = document.createElement("table");
        const body = document.createElement("tbody");
        table.append(body);
        document.body.append(table);
        const row = legRows(transactionLegs(TXN, {amounts: "signed"}).lines)[0];
        render(PostingLine, {target: body, props: {row, label: "exp:foo:groceries", columns: COLUMNS}});

        expect(screen.getByTitle("expenses:food:groceries").textContent).toContain("exp:foo:groceries");
        expect(screen.getByTitle("expenses:food:groceries").querySelector(".sr-only")?.textContent).toBe("expenses:food:groceries");
    });
});
