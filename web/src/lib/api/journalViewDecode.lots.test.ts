import {describe, expect, it} from "vitest";
import {decodeRow} from "./journalViewDecode";

const style = {side: "L", spaced: false, precision: 0, decimalPoint: ".", digitGroups: null};
const amount = (commodity: string, m: string, extra: Record<string, unknown> = {}) => ({commodity, qty: {m, p: 0}, style, ...extra});

describe("UNIT journalViewDecode — lots (plan 55 WP6)", () => {
    it("decodes an amount's lot, a posting's lot role and its written amounts", () => {
        const {txn} = decodeRow({
            index: 2,
            date: "2026-02-01",
            status: "unmarked",
            code: "",
            description: "Move",
            comment: "",
            tags: [],
            flags: [],
            postings: [
                {
                    account: "assets:wallet1",
                    amounts: [amount("BTC", "-19", {lot: {date: "2026-01-01", cost: {commodity: "$", qty: {m: "100", p: 0}, per: true}}})],
                    status: "unmarked",
                    comment: "",
                    tags: [],
                    lot: {
                        role: "transfer-from",
                        lots: [{account: "assets:wallet1:{2026-01-01, $100}", date: "2026-01-01", amount: amount("BTC", "-19"), basis: amount("$", "100")}],
                    },
                    written: [amount("BTC", "-2")],
                },
                {account: "revenues:gain", amounts: [amount("$", "-5")], status: "unmarked", comment: "", tags: [], lot: {role: "gain", generated: true}},
            ],
        });
        const [moved, gain] = txn.postings;
        expect(moved.amounts[0].lot).toEqual({date: "2026-01-01", cost: {commodity: "$", qty: {m: 100n, p: 0}, per: true}});
        expect(moved.lot?.role).toBe("transfer-from");
        expect(moved.lot?.lots[0].basis?.qty).toEqual({m: 100n, p: 0});
        expect(moved.written?.[0].qty).toEqual({m: -2n, p: 0});
        expect(gain.lot).toEqual({role: "gain", generated: true, lots: []});
        expect(() =>
            decodeRow({
                index: 1,
                date: "2026-01-01",
                status: "unmarked",
                code: "",
                description: "",
                comment: "",
                tags: [],
                flags: [],
                postings: [{account: "a", amounts: [], status: "unmarked", comment: "", tags: [], lot: {role: "sideways"}}],
            })
        ).toThrow(/unknown lot role/);
    });
});
