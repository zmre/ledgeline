// Posting lines over worked examples: the
// month-end revenue recognition, the VTI sale at cost, the invoice with tags,
// and the Corner Grocer entry with a code, date2 and a pending leg.

import {describe, expect, it} from "vitest";
import {dec, type Dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle, Posting, Transaction} from "#lib/domain/types.js";
import {canGroup, clipLegRows, legHeader, legRowCount, legRows, transactionLegs, transferLegLines, type AmountRow, type PostingLine} from "./legs";

const DOLLARS: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const SHARES: AmountStyle = {side: "R", spaced: true, precision: 0, decimalPoint: ".", digitGroups: null};
const styleOf = (commodity: string): AmountStyle => (commodity === "$" ? DOLLARS : SHARES);

/** `$` amounts from cents. */
const usd = (cents: number, cost?: Amount["cost"]): Amount => ({commodity: "$", qty: dec(cents, 2), style: DOLLARS, ...(cost ? {cost} : {})});
const shares = (commodity: string, qty: Dec, cost?: Amount["cost"]): Amount => ({commodity, qty, style: SHARES, ...(cost ? {cost} : {})});

const posting = (account: string, amounts: Amount[], extra: Partial<Posting> = {}): Posting => ({
    account,
    amounts,
    status: "unmarked",
    comment: "",
    tags: [],
    ...extra,
});

const txn = (description: string, postings: Posting[], extra: Partial<Transaction> = {}): Transaction => ({
    index: 1,
    date: "2026-01-31",
    status: "unmarked",
    description,
    code: "",
    comment: "",
    tags: [],
    postings,
    ...extra,
});

/** A commented posting, the way the engine serves `; Northwind annual plan`. */
const noted = (account: string, cents: number, comment: string): Posting => posting(account, [usd(cents)], {comment});

const RECOGNITION = txn(
    "Month-end: revenue recognition",
    [
        noted("liabilities:unearned-revenue", 1_240_000, "Northwind annual plan"),
        noted("revenue:subscriptions", -1_240_000, "Northwind annual plan"),
        noted("liabilities:unearned-revenue", 625_000, "Contoso support"),
        noted("revenue:support", -625_000, "Contoso support"),
        noted("liabilities:unearned-revenue", 310_000, "Tailspin onboarding"),
        noted("revenue:services", -310_000, "Tailspin onboarding"),
        noted("liabilities:unearned-revenue", 87_550, "Litware add-on"),
        noted("revenue:subscriptions", -87_550, "Litware add-on"),
        noted("liabilities:unearned-revenue", -3_000_000, "New annual billings"),
        posting("assets:accounts-receivable", [usd(3_000_000)], {elided: true}),
    ],
    {comment: "ref: JE-0412", tags: [["ref", "JE-0412"]]}
);

const VTI_SALE = txn(
    "Fidelity | sell VTI (partial)",
    [
        posting("assets:broker:taxable:vti", [shares("VTI", dec(-8, 0), {commodity: "$", qty: dec(26540, 2), per: true})]),
        posting("assets:broker:taxable:cash", [usd(241_240)]),
        posting("income:gains:realized", [usd(-28_920)], {elided: true}),
    ],
    {date: "2026-04-14", status: "cleared"}
);

const INVOICE = txn(
    "Fabrikam | Invoice 102",
    [
        posting("assets:accounts receivable", [usd(313_200)], {comment: "customer: Fabrikam", tags: [["customer", "Fabrikam"]]}),
        posting("revenue:consulting", [usd(-200_000)], {comment: "item: Discovery workshop", tags: [["item", "Discovery workshop"]]}),
        posting("liabilities:tax:sales", [usd(-23_200)], {comment: "Sales tax 8%"}),
    ],
    {
        date: "2026-09-15",
        comment: "invoice: 102, due: 2026-10-15",
        tags: [
            ["invoice", "102"],
            ["due", "2026-10-15"],
        ],
    }
);

const GROCER = txn(
    "Corner Grocer | weekly shop",
    [
        posting("expenses:food:groceries", [usd(8_412)], {comment: "organic produce"}),
        posting("expenses:household", [usd(1_588)]),
        posting("assets:bank:checking", [usd(-10_000)], {status: "pending", elided: true}),
    ],
    {
        date: "2026-01-03",
        date2: "2026-01-05",
        status: "cleared",
        code: "1042",
        comment: "id: chk-1042, trip: none",
        tags: [
            ["id", "chk-1042"],
            ["trip", "none"],
            ["_hidden", "x"],
        ],
    }
);

const signedTexts = (row: AmountRow): string => (row.kind === "signed" ? row.cell.text : "?");
const drcr = (row: AmountRow): [string | null, string | null] =>
    row.kind === "debitCredit" ? [row.debit?.text ?? null, row.credit?.text ?? null] : [null, null];
const summary = (lines: readonly PostingLine[]) => lines.map((line) => [line.account, line.note, line.amounts.map(signedTexts)]);

describe("UNIT legs — header line", () => {
    it("carries the code, =date2 and the written transaction tags, never hidden ones or an id", () => {
        expect(legHeader(GROCER)).toEqual({
            code: "1042",
            date2: "2026-01-05",
            tagsText: "trip:none",
            factsText: "=2026-01-05  trip:none",
        });
    });

    it("is empty facts for a plain transaction", () => {
        expect(legHeader(txn("City Power", [posting("expenses:utilities", [usd(11028)]), posting("assets:bank", [usd(-11028)])]))).toEqual({
            code: "",
            date2: null,
            tagsText: "",
            factsText: "",
        });
    });
});

describe("UNIT legs — signed posting lines", () => {
    it("leaves a posting's id out of its note, and has no note for one with nothing else", () => {
        const imported = txn("Corner Grocer", [
            posting("expenses:food", [usd(100)], {
                comment: "apples, id: qif-3f1c0a9d, store: north",
                tags: [
                    ["id", "qif-3f1c0a9d"],
                    ["store", "north"],
                ],
            }),
            posting("assets:bank", [usd(-100)], {comment: "id: qif-77aa", tags: [["id", "qif-77aa"]]}),
        ]);
        const {lines} = transactionLegs(imported, {amounts: "signed", styleOf});
        expect(lines.map((line) => [line.note, line.noteTitle])).toEqual([
            ["apples · store:north", "apples\nstore:north"],
            ["", ""],
        ]);
    });

    it("keeps an id that is a person's note, with a space in it", () => {
        const noted = txn("Corner Grocer", [posting("expenses:food", [usd(100)], {comment: "id: ask Anna", tags: [["id", "ask Anna"]]})]);
        expect(transactionLegs(noted, {amounts: "signed", styleOf}).lines.map((line) => line.note)).toEqual(["id:ask Anna"]);
    });

    it("draws every posting of the revenue recognition with its comment and signed amount", () => {
        const {header, lines} = transactionLegs(RECOGNITION, {amounts: "signed", styleOf});
        expect(header.factsText).toBe("ref:JE-0412");
        expect(summary(lines)).toEqual([
            ["liabilities:unearned-revenue", "Northwind annual plan", ["$12,400.00"]],
            ["revenue:subscriptions", "Northwind annual plan", ["$-12,400.00"]],
            ["liabilities:unearned-revenue", "Contoso support", ["$6,250.00"]],
            ["revenue:support", "Contoso support", ["$-6,250.00"]],
            ["liabilities:unearned-revenue", "Tailspin onboarding", ["$3,100.00"]],
            ["revenue:services", "Tailspin onboarding", ["$-3,100.00"]],
            ["liabilities:unearned-revenue", "Litware add-on", ["$875.50"]],
            ["revenue:subscriptions", "Litware add-on", ["$-875.50"]],
            ["liabilities:unearned-revenue", "New annual billings", ["$-30,000.00"]],
            ["assets:accounts-receivable", "", ["$30,000.00"]],
        ]);
        expect(lines.map((line) => line.postingIndexes)).toEqual(lines.map((_, i) => [i]));
        expect(legRowCount(lines)).toBe(10);
    });

    it("keeps the elided marker on the inferred leg only", () => {
        const {lines} = transactionLegs(RECOGNITION, {amounts: "signed", styleOf});
        expect(lines.map((line) => line.elided)).toEqual([false, false, false, false, false, false, false, false, false, true]);
        const last = lines[9].amounts[0];
        expect(last.kind === "signed" && last.cell.elided).toBe(true);
        const first = lines[1].amounts[0];
        expect(first.kind === "signed" && first.cell.negative).toBe(true);
    });

    it("notes a priced leg's price and what it comes to, signed", () => {
        const {lines} = transactionLegs(VTI_SALE, {amounts: "signed", styleOf});
        expect(summary(lines)).toEqual([
            ["assets:broker:taxable:vti", "@ $265.40 = $-2,123.20", ["-8 VTI"]],
            ["assets:broker:taxable:cash", "", ["$2,412.40"]],
            ["income:gains:realized", "", ["$-289.20"]],
        ]);
    });

    it("writes a @@ total cost as its own value", () => {
        const {lines} = transactionLegs(
            txn("Buy", [
                posting("assets:vti", [shares("VTI", dec(8, 0), {commodity: "$", qty: dec(212320, 2), per: false})]),
                posting("assets:cash", [usd(-212320)]),
            ]),
            {amounts: "signed", styleOf}
        );
        expect(lines[0].note).toBe("@@ $2,123.20");
    });

    it("shows posting tags as name:value after the free text, and leaves the transaction's tags to the header", () => {
        const {lines} = transactionLegs(INVOICE, {amounts: "signed", styleOf});
        expect(lines.map((line) => line.note)).toEqual(["customer:Fabrikam", "item:Discovery workshop", "Sales tax 8%"]);
    });

    it("leaves out tags a posting inherits from its account or transaction (type:X from an account directive)", () => {
        const inherited = txn("Safeway | weekly groceries", [
            posting("expenses:food:groceries", [usd(5_624)], {tags: [["type", "X"]]}),
            posting("liabilities:cc:visa", [usd(-5_624)], {
                comment: "split: half",
                tags: [
                    ["type", "L"],
                    ["trip", "none"],
                    ["split", "half"],
                ],
            }),
        ]);
        const {lines} = transactionLegs(inherited, {amounts: "signed", styleOf});
        expect(lines.map((line) => line.note)).toEqual(["", "split:half"]);
    });

    it("orders the note assertion, cost, free text, tags, and keeps the whole of it in the tooltip", () => {
        const line = transactionLegs(
            txn("Order", [
                posting("assets:vti", [shares("VTI", dec(2, 0), {commodity: "$", qty: dec(10000, 2), per: true})], {
                    comment: "rebalance, lot: A\nsecond line",
                    tags: [
                        ["lot", "A"],
                        ["date", "2026-02-01"],
                        ["_lot", "A"],
                        ["generated-posting", "= x"],
                    ],
                    date: "2026-02-01",
                    balanceAssertion: {amount: shares("VTI", dec(10, 0)), inclusive: false, total: false},
                }),
                posting("assets:cash", [usd(-20000)], {balanceAssertion: {amount: usd(100000), inclusive: true, total: true}}),
            ]),
            {amounts: "signed", styleOf}
        ).lines;
        expect(line[0].note).toBe("= 10 VTI · @ $100.00 = $200.00 · rebalance · second line · lot:A");
        expect(line[0].noteTitle).toBe("= 10 VTI\n@ $100.00 = $200.00\nrebalance\nsecond line\nlot:A");
        expect(line[0].date).toBe("2026-02-01");
        expect(line[1].note).toBe("==* $1,000.00");
        expect(line[1].date).toBeNull();
    });

    it("shows a posting's own status only, and its virtual kind and rule", () => {
        const {lines} = transactionLegs(GROCER, {amounts: "signed", styleOf});
        expect(lines.map((line) => line.status)).toEqual([null, null, "pending"]);
        const generated = transactionLegs(
            txn("Sale", [
                posting("revenue:sales", [usd(-10000)]),
                posting("assets:cash", [usd(10000)]),
                posting("(budget:food)", [usd(500)], {type: "virtual"}),
                posting("liabilities:tax", [usd(-800)], {generated: {rule: 0, query: "revenue:sales"}}),
            ]),
            {amounts: "signed", styleOf}
        ).lines;
        expect(generated.map((line) => [line.virtual, line.generated])).toEqual([
            ["regular", null],
            ["regular", null],
            ["virtual", null],
            ["regular", {rule: 0, query: "revenue:sales"}],
        ]);
    });

    it("gives a two-commodity leg one amount row each, and an amountless one none (still one line)", () => {
        const {lines} = transactionLegs(
            txn("Swap", [
                posting("assets:a", [shares("AAPL", dec(3, 0)), usd(-5000)]),
                posting("(assets:memo)", [], {type: "virtual", elided: true}),
                posting("assets:b", [shares("AAPL", dec(-3, 0)), usd(5000)]),
            ]),
            {amounts: "signed", styleOf}
        );
        expect(lines.map((line) => line.amounts.map(signedTexts))).toEqual([["3 AAPL", "$-50.00"], [], ["-3 AAPL", "$50.00"]]);
        expect(legRowCount(lines)).toBe(5);
    });

    it("styles a cost from the transaction's own amounts when no style map is given", () => {
        const {lines} = transactionLegs(VTI_SALE, {amounts: "signed"});
        expect(lines[0].note).toBe("@ $265.40 = $-2,123.20");
    });
});

describe("UNIT legs — Debit and Credit", () => {
    it("puts positives in Debit and negatives unsigned in Credit, a priced leg at cost with its quantity noted", () => {
        const {lines} = transactionLegs(VTI_SALE, {amounts: "debitCredit", styleOf});
        expect(lines.map((line) => [line.note, line.amounts.map(drcr)])).toEqual([
            ["-8 VTI @ $265.40", [[null, "$2,123.20"]]],
            ["", [["$2,412.40", null]]],
            ["", [[null, "$289.20"]]],
        ]);
        const inferred = lines[2].amounts[0];
        expect(inferred.kind === "debitCredit" && inferred.credit?.elided).toBe(true);
        expect(inferred.kind === "debitCredit" && inferred.credit?.negative).toBe(false);
    });

    it("mutes an unbalanced (virtual) amount, never a balanced [virtual] one", () => {
        const {lines} = transactionLegs(
            txn("Envelope", [
                posting("expenses:food", [usd(5000)]),
                posting("assets:cash", [usd(-5000)]),
                posting("budget:food", [usd(-5000)], {type: "virtual"}),
                posting("envelope:food", [usd(-5000)], {type: "balancedVirtual"}),
                posting("envelope:free", [usd(5000)], {type: "balancedVirtual"}),
            ]),
            {amounts: "debitCredit", styleOf}
        );
        const muted = lines.map((line) => line.amounts.map((row) => (row.kind === "debitCredit" ? (row.debit ?? row.credit)?.muted : null)));
        expect(muted).toEqual([[false], [false], [true], [false], [false]]);
    });
});

describe("UNIT legs — group by account", () => {
    it("is offered only when an account repeats", () => {
        expect(canGroup(RECOGNITION)).toBe(true);
        expect(canGroup(VTI_SALE)).toBe(false);
        expect(canGroup(INVOICE)).toBe(false);
    });

    it("nets the revenue recognition per account, first-seen order, with a postings count", () => {
        const {lines} = transactionLegs(RECOGNITION, {amounts: "signed", grouped: true, styleOf});
        expect(summary(lines)).toEqual([
            ["liabilities:unearned-revenue", "5 postings", ["$-7,374.50"]],
            ["revenue:subscriptions", "2 postings", ["$-13,275.50"]],
            ["revenue:support", "Contoso support", ["$-6,250.00"]],
            ["revenue:services", "Tailspin onboarding", ["$-3,100.00"]],
            ["assets:accounts-receivable", "", ["$30,000.00"]],
        ]);
        expect(lines[0].postingIndexes).toEqual([0, 2, 4, 6, 8]);
        expect(lines[1].postingIndexes).toEqual([1, 7]);
        expect(lines[0].noteTitle).toBe("5 postings\nNorthwind annual plan\nContoso support\nTailspin onboarding\nLitware add-on\nNew annual billings");
        expect(lines.map((line) => line.elided)).toEqual([false, false, false, false, true]);
    });

    it("shows gross debits and gross credits side by side with Debit and Credit", () => {
        const {lines} = transactionLegs(RECOGNITION, {amounts: "debitCredit", grouped: true, styleOf});
        expect(lines.map((line) => [line.account, line.amounts.map(drcr)])).toEqual([
            ["liabilities:unearned-revenue", [["$22,625.50", "$30,000.00"]]],
            ["revenue:subscriptions", [[null, "$13,275.50"]]],
            ["revenue:support", [[null, "$6,250.00"]]],
            ["revenue:services", [[null, "$3,100.00"]]],
            ["assets:accounts-receivable", [["$30,000.00", null]]],
        ]);
        const inferred = lines[4].amounts[0];
        expect(inferred.kind === "debitCredit" && inferred.debit?.elided).toBe(true);
    });

    it("keeps a group's elided marker when any member was inferred, and its shared status and date only", () => {
        const {lines} = transactionLegs(
            txn("Split", [
                posting("assets:cash", [usd(-100)], {status: "cleared", date: "2026-02-02"}),
                posting("expenses:a", [usd(100)]),
                posting("assets:cash", [usd(-200)], {status: "cleared", date: "2026-02-03"}),
                posting("expenses:a", [usd(200)], {status: "pending", elided: true}),
            ]),
            {amounts: "signed", grouped: true, styleOf}
        );
        expect(lines.map((line) => [line.account, line.status, line.date, line.elided])).toEqual([
            ["assets:cash", "cleared", null, false],
            ["expenses:a", null, null, true],
        ]);
    });

    it("keeps (virtual), [balanced] and generated postings of one name apart", () => {
        const t = txn("Mixed", [
            posting("budget:food", [usd(100)]),
            posting("budget:food", [usd(100)], {type: "virtual"}),
            posting("budget:food", [usd(100)], {type: "balancedVirtual"}),
            posting("budget:food", [usd(100)], {generated: {rule: 2, query: "x"}}),
            posting("assets:cash", [usd(-100)]),
        ]);
        expect(canGroup(t)).toBe(false);
        expect(transactionLegs(t, {amounts: "signed", grouped: true, styleOf}).lines).toHaveLength(5);
    });

    it("nets each commodity of a group separately", () => {
        const {lines} = transactionLegs(
            txn("Two", [
                posting("assets:a", [shares("AAPL", dec(3, 0)), usd(-5000)]),
                posting("assets:a", [shares("AAPL", dec(2, 0))]),
                posting("assets:b", [usd(5000)]),
            ]),
            {amounts: "signed", grouped: true, styleOf}
        );
        expect(lines[0].amounts.map(signedTexts)).toEqual(["5 AAPL", "$-50.00"]);
    });
});

describe("UNIT legRows and clipLegRows", () => {
    const twoCommodities = txn("Swap", [
        posting("assets:broker", [shares("VTI", dec(10, 0)), usd(-50_000)]),
        posting("assets:cash", [usd(50_000)]),
        posting("equity:note", []),
    ]);
    const lines = transactionLegs(twoCommodities, {amounts: "signed", styleOf}).lines;

    it("draws a row per amount, and one for a posting with none", () => {
        const rows = legRows(lines);
        expect(rows).toHaveLength(legRowCount(lines));
        expect(rows.map((row) => [row.line.account, row.first, row.amount === null])).toEqual([
            ["assets:broker", true, false],
            ["assets:broker", false, false],
            ["assets:cash", true, false],
            ["equity:note", true, true],
        ]);
    });

    it("fits the engine's count exactly: as is, padded, or clipped with +N more in the last slot", () => {
        expect(clipLegRows(lines, 4)).toMatchObject({more: 0, filler: 0});
        expect(clipLegRows(lines, 6)).toMatchObject({more: 0, filler: 2});
        const clipped = clipLegRows(lines, 3);
        expect(clipped.rows).toHaveLength(2);
        expect(clipped.more).toBe(2);
        for (let budget = 0; budget <= 6; budget += 1) {
            const fit = clipLegRows(lines, budget);
            expect(fit.rows.length + (fit.more > 0 ? 1 : 0) + fit.filler).toBe(budget);
        }
    });
});

describe("UNIT transferLegLines", () => {
    const out = txn("ACH AMEX EPAYMENT", [posting("assets:checking", [usd(-50_000)]), posting("assets:transfers", [usd(50_000)])], {index: 10});
    const inbound = txn("PAYMENT THANK YOU", [posting("liabilities:amex", [usd(50_000)]), posting("assets:transfers", [usd(-50_000)])], {index: 11});

    it("is each end's real leg, from the half that holds it, source first", () => {
        const lines = transferLegLines(
            [
                {txn: out, account: "assets:checking"},
                {txn: inbound, account: "liabilities:amex"},
            ],
            {amounts: "signed", styleOf}
        );
        expect(lines.map((line) => line.account)).toEqual(["assets:checking", "liabilities:amex"]);
        expect(lines.map((line) => (line.amounts[0] as Extract<AmountRow, {kind: "signed"}>).cell.text)).toEqual(["$-500.00", "$500.00"]);
    });

    it("leaves out an end with no real account", () => {
        expect(transferLegLines([{txn: out, account: null}], {amounts: "signed"})).toEqual([]);
    });
});
