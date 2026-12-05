// Plan 55 WP6: the editor's lots. A lot posting is edited as the FILE writes
// it (its `written` amounts), lot tracking's generated legs are never in the
// form, and a form that holds lots says so (`lotsAsSent`) with each lot on
// its amount.

import {describe, expect, it} from "vitest";
import type {Amount, Posting, Transaction} from "#lib/domain/types.js";
import {formToBody, isSplit, lotErrors, lotLabel, lotToWire, reviewFormOf, txnToForm, validateForm} from "./editMapping";

const STYLE = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: null} as const;
const R = {side: "R", spaced: true, precision: 0, decimalPoint: ".", digitGroups: null} as const;
const usd = (cents: bigint): Amount => ({commodity: "$", qty: {m: cents, p: 2}, style: STYLE});
const btc = (m: bigint, p = 0): Amount => ({commodity: "BTC", qty: {m, p}, style: R});
const leg = (account: string, amounts: Amount[], extra: Partial<Posting> = {}): Posting => ({
    account,
    amounts,
    status: "unmarked",
    comment: "",
    tags: [],
    ...extra,
});

function txn(postings: Posting[]): Transaction {
    return {index: 3, date: "2026-03-01", status: "unmarked", description: "Sell", code: "", comment: "", tags: [], postings};
}

/** A sale under FIFO: the served amount carries the lot lot tracking chose; the file writes a plain `@`; the gain leg is inferred. */
const sale = (): Transaction =>
    txn([
        leg(
            "assets:wallet",
            [
                {
                    ...btc(-1n),
                    cost: {commodity: "$", qty: {m: 150n, p: 0}, per: true},
                    lot: {date: "2026-01-01", cost: {commodity: "$", qty: {m: 100n, p: 0}, per: true}},
                },
            ],
            {
                lot: {role: "dispose", lots: []},
                written: [{...btc(-1n), cost: {commodity: "$", qty: {m: 150n, p: 0}, per: true}}],
            }
        ),
        leg("assets:cash", [usd(15000n)]),
        leg("revenues:gain", [usd(-5000n)], {lot: {role: "gain", generated: true, lots: []}}),
    ]);

describe("UNIT editMapping — lots", () => {
    it("edits what the file writes, and leaves lot tracking's generated legs out", () => {
        const form = txnToForm(sale());
        expect(form.postings.map((row) => row.account)).toEqual(["assets:wallet", "assets:cash"]);
        expect(form.postings[0].lot).toBeUndefined();
        expect(form.postings[0].cost).toEqual({kind: "unit", amount: {commodity: "$", quantity: {mantissa: "150", places: 0}}});
        // Nothing lot-shaped in the form: the body is the one it always was.
        expect(formToBody(form, "$").lotsAsSent).toBeUndefined();
    });

    it("sends the written quantity of a transfer whose fee lot tracking split off", () => {
        const moved = txn([
            leg("assets:wallet1", [btc(-1n, 1)], {lot: {role: "dispose", generated: true, lots: []}}),
            leg("assets:wallet1", [btc(-19n, 1)], {lot: {role: "transfer-from", lots: []}, written: [btc(-2n)]}),
            leg("assets:wallet2", [btc(19n, 1)], {lot: {role: "transfer-to", lots: []}, written: [btc(19n, 1)]}),
            leg("expenses:fees", [btc(1n, 1)]),
        ]);
        const form = txnToForm(moved);
        expect(form.postings.map((row) => [row.account, row.amount])).toEqual([
            ["assets:wallet1", "-2"],
            ["assets:wallet2", "1.9"],
            ["expenses:fees", "0.1"],
        ]);
    });

    it("prefills a written lot and sends it back with lotsAsSent", () => {
        const buy = txn([
            leg("assets:wallet", [{...btc(2n), lot: {date: "2025-06-01", label: "cold", cost: {commodity: "$", qty: {m: 100n, p: 0}, per: true}}}], {
                lot: {role: "acquire", lots: []},
                written: [{...btc(2n), lot: {date: "2025-06-01", label: "cold", cost: {commodity: "$", qty: {m: 100n, p: 0}, per: true}}}],
            }),
            leg("equity:opening", [usd(-20000n)], {elided: true}),
        ]);
        const form = txnToForm(buy);
        expect(form.postings[0].lot).toEqual({date: "2025-06-01", label: "cold", cost: "100", costCommodity: "$", total: false});
        const body = formToBody(form, "$");
        expect(body.lotsAsSent).toBe(true);
        expect(body.postings[0].amount?.lot).toEqual({
            date: "2025-06-01",
            label: "cold",
            cost: {kind: "unit", amount: {commodity: "$", quantity: {mantissa: "100", places: 0}}},
        });
        expect(body.postings[1]).toEqual({account: "equity:opening"});

        // A removed lot is a lotless amount in a body that states its lots.
        const removed = {...form, postings: [{...form.postings[0], lot: null}, form.postings[1]]};
        const after = formToBody(removed, "$");
        expect(after.lotsAsSent).toBe(true);
        expect(after.postings[0].amount?.lot).toBeUndefined();
        expect(isSplit(buy, {...reviewFormOf(buy), postings: removed.postings})).toBe(true);
        expect(isSplit(buy, reviewFormOf(buy))).toBe(false);
    });

    it("writes only the parts given, and a total as a total", () => {
        expect(lotToWire({date: " ", label: "", cost: "", costCommodity: "$", total: false}, "$")).toEqual({});
        expect(lotToWire({date: "", label: "", cost: "500", costCommodity: "", total: true}, "EUR")).toEqual({
            cost: {kind: "total", amount: {commodity: "EUR", quantity: {mantissa: "500", places: 0}}},
        });
        expect(lotLabel({date: "2026-01-15", label: "L1", cost: "50.00", costCommodity: "$", total: false}, "$")).toBe('{2026-01-15, "L1", $50.00}');
        expect(lotLabel({date: "", label: "", cost: "500", costCommodity: "$", total: true}, "$")).toBe("{{$500}}");
        expect(lotLabel({date: "", label: "", cost: "", costCommodity: "$", total: false}, "$")).toBe("{}");
    });

    it("refuses a lot hledger would not read back", () => {
        expect(lotErrors("assets:broker", "", {date: "", label: "", cost: "", costCommodity: "$", total: false})).toHaveLength(1);
        const bad = lotErrors("assets:broker", "10", {date: "2026-13-40", label: 'say "hi"', cost: "-5", costCommodity: "$", total: false});
        expect(bad).toHaveLength(3);
        expect(lotErrors("assets:broker", "10", {date: "2026-01-15", label: "L1", cost: "50", costCommodity: "$", total: false})).toEqual([]);
        const form = txnToForm(sale());
        form.postings[0].lot = {date: "nope", label: "", cost: "", costCommodity: "$", total: false};
        expect(validateForm(form)).toEqual(['The lot date on "assets:wallet" must be a date in YYYY-MM-DD form.']);
    });
});
