import {describe, expect, it} from "vitest";
import {counted, exampleRows, foundByStock, suggestionRows} from "./suggestions";
import type {FilterSuggestion} from "./types";

const suggestion = (over: Partial<FilterSuggestion>): FilterSuggestion => ({
    kind: "payee",
    label: "Corner Market",
    count: 3,
    before: "payee:corner ",
    after: "",
    spellings: [],
    ...over,
});

const PAYEE = suggestion({count: 87, spellings: [suggestion({label: "CORNER MKT #12", count: 80}), suggestion({label: "Corner Market", count: 7})]});

describe("UNIT foundByStock", () => {
    it.each([
        [["Apple Inc. · AAPL"], false, "Found by stock: Apple Inc. · AAPL"],
        [["Apple Inc. · AAPL", "VTI"], true, "Found by account name and by stock: Apple Inc. · AAPL and VTI"],
        [["A", "B", "C", "D"], false, "Found by stock: A, B and 2 more"],
    ])("names a few and counts the rest: %j", (stocks, accounts, line) => {
        expect(foundByStock({stocks, accounts, spelledOut: null})).toBe(line);
    });
});

describe("UNIT suggestion rows", () => {
    it("tells a holding from a currency", () => {
        const rows = suggestionRows([suggestion({kind: "holding", label: "Apple Inc. · AAPL"}), suggestion({kind: "commodity", label: "EUR"})], null);
        expect(rows.map((row) => row.kind)).toEqual(["Holding", "Currency"]);
    });

    it("says what each row is once per kind, and counts accounts as accounts", () => {
        const rows = suggestionRows(
            [
                suggestion({kind: "accounts", label: 'named "co"', count: 2}),
                suggestion({kind: "account", label: "assets:coins"}),
                PAYEE,
                suggestion({label: "Co-op", count: 1}),
            ],
            null
        );
        expect(rows.map((row) => [row.kind, row.label, row.count])).toEqual([
            ["Accounts", 'named "co"', "2 accounts"],
            ["Account", "assets:coins", "3 transactions"],
            ["Payee", "Corner Market", "87 transactions"],
            ["", "Co-op", "1 transaction"],
        ]);
    });

    it("lists the opened payee's spellings under it, and only that one's", () => {
        expect(suggestionRows([PAYEE], null)).toHaveLength(1);
        const rows = suggestionRows([PAYEE], "0");
        expect(rows.map((row) => [row.label, row.nested, row.open])).toEqual([
            ["Corner Market", false, true],
            ["CORNER MKT #12", true, false],
            ["Corner Market", true, false],
        ]);
    });

    it("leaves out a count there is none of", () => {
        expect(suggestionRows([suggestion({kind: "text", count: null})], null)[0].count).toBe("");
    });

    it("adds an example to what the field holds", () => {
        const examples = [{text: "payee:acme", means: "One payee"}];
        expect(exampleRows(examples, "")[0].before).toBe("payee:acme ");
        expect(exampleRows(examples, " food ")[0].before).toBe("food payee:acme ");
    });

    it("groups thousands", () => {
        expect(counted(1204, "transaction")).toBe("1,204 transactions");
    });
});
