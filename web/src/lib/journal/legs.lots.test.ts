// Plan 55 WP6: posting lines show lot annotations, and lot tracking's
// generated legs read as inferred (italic, never `auto`).

import {describe, expect, it} from "vitest";
import type {Amount, Posting, Transaction} from "#lib/domain/types.js";
import {lotNote, lotText, transactionLegs} from "./legs";
import {isGeneratedPosting, lotGeneratedPostings, writtenPostings} from "./rowModel";
import {DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";

const STYLE = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: null} as const;
const usd = (cents: bigint): Amount => ({commodity: "$", qty: {m: cents, p: 2}, style: STYLE});
const aapl = (m: bigint): Amount => ({commodity: "AAPL", qty: {m, p: 0}, style: {...STYLE, side: "R", spaced: true, precision: 0}});
const leg = (account: string, amounts: Amount[], extra: Partial<Posting> = {}): Posting => ({
    account,
    amounts,
    status: "unmarked",
    comment: "",
    tags: [],
    ...extra,
});
const styleOf = (commodity: string) => (commodity === "$" ? STYLE : DEFAULT_AMOUNT_STYLE);

const sale: Transaction = {
    index: 1,
    date: "2026-03-01",
    status: "unmarked",
    description: "Sell",
    code: "",
    comment: "",
    tags: [],
    postings: [
        leg("assets:broker", [{...aapl(-15n), cost: {commodity: "$", qty: {m: 7000n, p: 2}, per: true}}], {
            lot: {
                role: "dispose",
                lots: [
                    {account: "assets:broker:{2026-01-15, $50}", date: "2026-01-15", amount: aapl(-10n), basis: usd(5000n)},
                    {account: "assets:broker:{2026-02-01, $60}", date: "2026-02-01", amount: aapl(-5n), basis: usd(6000n)},
                ],
            },
        }),
        leg("assets:cash", [usd(105000n)]),
        leg("revenues:gain", [usd(-25000n)], {lot: {role: "gain", generated: true, lots: []}}),
    ],
};

describe("UNIT legs — lots", () => {
    it("writes a lot as hledger does", () => {
        const cost = {commodity: "$", qty: {m: 5000n, p: 2}, per: true};
        expect(lotText({date: "2026-01-15", label: "L1", cost}, styleOf)).toBe('{2026-01-15, "L1", $50.00}');
        expect(lotText({}, styleOf)).toBe("{}");
        expect(lotText({cost: {...cost, per: false}}, styleOf)).toBe("{{$50.00}}");
    });

    it("names each lot a sale took, and says what a generated leg is", () => {
        expect(lotNote(sale.postings[0], styleOf)).toBe("2 lots: {2026-01-15, $50.00} -10 AAPL, {2026-02-01, $60.00} -5 AAPL");
        expect(lotNote(sale.postings[2], styleOf)).toBe("realised gain, inferred by lot tracking");
        expect(lotNote(sale.postings[1], styleOf)).toBe("");
    });

    it("draws the gain leg as inferred, and keeps it out of the written postings", () => {
        const {lines} = transactionLegs(sale, {amounts: "signed", styleOf});
        expect(lines.map((line) => line.lotGenerated)).toEqual([false, false, true]);
        expect(lines[2].elided).toBe(true);
        expect(lines[2].generated).toBeNull();
        expect(lines[0].note).toContain("2 lots:");
        expect(writtenPostings(sale).map((p) => p.account)).toEqual(["assets:broker", "assets:cash"]);
        expect(lotGeneratedPostings(sale).map((p) => p.account)).toEqual(["revenues:gain"]);
        expect(isGeneratedPosting(sale.postings[2])).toBe(true);
    });
});
