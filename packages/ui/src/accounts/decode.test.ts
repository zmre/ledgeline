import {describe, expect, it, vi} from "vitest";
import {ApiShapeError} from "#ui/api/client.js";
import {decodeAccountFilesResponse, decodeAccountListing, decodeRenamePreview} from "./decode";

const FILE = {
    journalId: "accounts.journal",
    label: "accounts.journal",
    revision: "r1",
    writable: true,
    accounts: [{journalId: "accounts.journal", index: 0, line: 3, name: "assets:cash", tags: [{name: "type", value: "C"}], note: ""}],
};

describe("decodeAccountListing", () => {
    it("reads an older engine's listing, with no accounts", () => {
        const listing = decodeAccountListing({editable: true, canCreateFile: false, createFileName: "accounts.journal", files: [FILE]});
        expect(listing.accounts).toEqual([]);
        expect(listing.files[0]?.accounts[0]?.tags).toEqual([{name: "type", value: "C"}]);
    });

    it("reads every account's facts", () => {
        const listing = decodeAccountListing({
            editable: true,
            canCreateFile: false,
            createFileName: "accounts.journal",
            files: [],
            accounts: [
                {
                    name: "assets:cash",
                    type: "C",
                    typeSource: "own",
                    typeFrom: null,
                    postings: 3,
                    first: "2026-01-01",
                    last: "2026-02-01",
                    figure: {label: "Balance", value: "$10.00"},
                    spark: [1, 2, 3],
                    sparkKind: "line",
                    virtualOnly: false,
                    allOnes: false,
                    assertions: false,
                    timeSource: false,
                    commodities: ["$"],
                    invoiceTagged: false,
                    billTagged: false,
                    netZero: false,
                    closed: "2026-06-30",
                    recentTags: [{name: "payee", count: 2}],
                    goal: null,
                },
            ],
        });
        expect(listing.accounts[0]).toMatchObject({type: "C", figure: {value: "$10.00"}, spark: [1, 2, 3], sparkKind: "line", closed: "2026-06-30"});
    });

    // Only shown, never written: a type or source from a newer engine reads
    // as unknown rather than failing the whole Accounts screen.
    it("reads an unknown type code or source as untyped, with a warning", () => {
        const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
        const listing = decodeAccountListing({files: [], createFileName: "a", accounts: [{name: "x", type: "Q", typeSource: "oracle"}]});
        expect(listing.accounts[0]).toMatchObject({name: "x", type: null, typeSource: "none"});
        expect(warn).toHaveBeenCalledTimes(2);
        warn.mockRestore();
    });

    it("reads a name hint, and drops one whose type it doesn't know, with a warning", () => {
        const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
        const listing = decodeAccountListing({
            files: [],
            createFileName: "a",
            accounts: [
                {name: "Ingresos:Cursos", nameHint: {account: "Ingresos", type: "R", word: "Ingresos", languages: ["Spanish"]}},
                {name: "Activo:Caja", nameHint: {account: "Activo:Caja", type: "Q", word: "Caja", languages: ["Spanish"]}},
                {name: "assets:cash"},
            ],
        });
        expect(listing.accounts.map((a) => a.nameHint)).toEqual([{account: "Ingresos", type: "R", word: "Ingresos", languages: ["Spanish"]}, null, null]);
        expect(warn).toHaveBeenCalledTimes(1);
        warn.mockRestore();
    });

    it("still refuses a listing that is not one", () => {
        expect(() => decodeAccountListing({createFileName: "a"})).toThrow(ApiShapeError);
    });
});

describe("the write responses", () => {
    it("reads a bulk save's files and a rename preview", () => {
        expect(decodeAccountFilesResponse({files: [FILE]})[0]?.revision).toBe("r1");
        const preview = decodeRenamePreview({
            from: "a",
            to: "b",
            transactions: 2,
            postings: 3,
            declarations: 1,
            added: 0,
            files: [{journalId: "main.journal", label: "main.journal", changes: 4}],
            leftBehind: 1,
            merge: false,
            outsideFiles: [],
            base: "tok",
        });
        expect(preview).toMatchObject({postings: 3, leftBehind: 1, base: "tok", carriedTags: [], droppedComments: [], warnings: []});
        expect(() => decodeRenamePreview({from: "a"})).toThrow(ApiShapeError);
        // A merge says what it carries onto the target, and what goes.
        const merge = decodeRenamePreview({
            from: "a",
            to: "b",
            transactions: 1,
            postings: 1,
            declarations: 1,
            files: [],
            merge: true,
            carriedTags: ["b: kpi: food"],
            droppedComments: ["a long note"],
            warnings: ["a keeps its declaration because it has alias lines under it; remove it by hand if you no longer need it."],
            base: "tok",
        });
        expect(merge).toMatchObject({
            carriedTags: ["b: kpi: food"],
            droppedComments: ["a long note"],
            warnings: ["a keeps its declaration because it has alias lines under it; remove it by hand if you no longer need it."],
        });
        expect(() => decodeRenamePreview({from: "a", to: "b", transactions: 1, postings: 1, declarations: 1, files: [], warnings: [1], base: "t"})).toThrow(
            ApiShapeError
        );
        expect(() => decodeRenamePreview({from: "a", to: "b", transactions: 1, postings: 1, declarations: 1, files: [], carriedTags: [1], base: "t"})).toThrow(
            ApiShapeError
        );
    });
});
