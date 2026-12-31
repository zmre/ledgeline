import {describe, expect, it} from "vitest";
import {ApiShapeError} from "./client";
import {decodeFilterExamples, decodeFilterOffers, decodeFilterPreview, decodeFilterSuggestions, withFilter} from "./filterDecode";

describe("UNIT filter decoders", () => {
    it("hands back an unfiltered report as it is", () => {
        const report = Object.freeze({total: 1});
        expect(withFilter({total: "1"}, report)).toBe(report);
    });

    it("adds what the filter did to a filtered one", () => {
        const raw = {
            total: "1",
            filter: {
                query: ":js",
                applied: true,
                transactions: 2,
                postings: 3,
                goals: ["expenses:js"],
                notes: [{kind: "as-recorded", message: "Nothing converts."}],
            },
        };
        const report: {total: number; filter?: unknown} = withFilter(raw, {total: 1});
        expect(report).toEqual({total: 1, filter: raw.filter});
        expect(() => withFilter({filter: {query: ":js"}}, {})).toThrow(ApiShapeError);
    });

    it("reads a preview, and one that says why not", () => {
        expect(decodeFilterPreview({transactions: 2, postings: 3, totalTransactions: 9, accountsOnly: true, error: null})).toEqual({
            transactions: 2,
            totalTransactions: 9,
            error: null,
            found: null,
        });
        const found = {stocks: ["Nordlys Shipping · NORD"], accounts: false, spelledOut: null};
        expect(decodeFilterPreview({transactions: 2, postings: 3, totalTransactions: 9, accountsOnly: false, error: null, found}).found).toEqual(found);
        expect(decodeFilterPreview({transactions: null, postings: null, totalTransactions: 9, accountsOnly: false, error: "No."}).error).toBe("No.");
    });

    it("reads suggestions with their spellings, and refuses a kind it doesn't know", () => {
        const spelling = {kind: "payee", label: "ACME", count: 1, before: "payee:acme ", after: ""};
        const [found] = decodeFilterSuggestions({suggestions: [{...spelling, spellings: [spelling]}]});
        expect(found.spellings).toEqual([{...spelling, spellings: []}]);
        expect(() => decodeFilterSuggestions({suggestions: [{...spelling, kind: "mood"}]})).toThrow(ApiShapeError);
    });

    it("reads offers and examples", () => {
        const offer = {reason: null, label: "Match either", text: "payee:'a|b'", transactions: 4};
        expect(decodeFilterOffers({offers: [offer]})).toEqual([offer]);
        expect(decodeFilterExamples({examples: [{text: "a", means: "b"}]})).toEqual([{text: "a", means: "b"}]);
    });
});
