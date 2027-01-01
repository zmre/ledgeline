import {describe, expect, it} from "vitest";
import {accountWords, canFill, detailWords, filledWords, fillOffer, hasFill, importLabel, leftWords} from "./bookFill";
import type {BookFill} from "./importTypes";

const fill = (over: Partial<BookFill> = {}): BookFill => ({
    entries: 0,
    notes: 0,
    checkNumbers: 0,
    classes: 0,
    tags: 0,
    kept: 0,
    notEditable: 0,
    accounts: 0,
    marked: 0,
    reconciled: [],
    reconciledNotes: [],
    ...over,
});

describe("UNIT bookFill", () => {
    it("offers only what would change something", () => {
        expect(canFill(null)).toBe(false);
        expect(canFill(fill())).toBe(false);
        expect(canFill(fill({kept: 2}))).toBe(false);
        expect(hasFill(fill({kept: 2}))).toBe(true);
        expect(hasFill(fill())).toBe(false);
        for (const some of [{entries: 1, notes: 1}, {accounts: 1}, {marked: 1}]) expect(canFill(fill(some))).toBe(true);
    });

    it("says what is missing in one sentence", () => {
        expect(fillOffer(fill({entries: 1, notes: 1}), "file")).toBe("What you imported before is missing 1 note that this file has.");
        expect(fillOffer(fill({entries: 8000, notes: 8112, checkNumbers: 640, classes: 1, tags: 2, marked: 90, accounts: 3}), "file")).toBe(
            "What you imported before is missing 8,112 notes, 640 check numbers, 1 class, 2 tags, 90 reconciled marks and details of 3 accounts that this file has."
        );
    });

    it("says what was added, or nothing", () => {
        expect(filledWords(null)).toBeNull();
        expect(filledWords(fill({kept: 3}))).toBeNull();
        expect(filledWords(fill({entries: 2, notes: 2, checkNumbers: 1}))).toBe("Filled in 2 notes and 1 check number in 2 entries you had already.");
        expect(filledWords(fill({marked: 4, accounts: 1}))).toBe("Marked 4 lines reconciled. Added details to 1 account.");
    });

    it("says what stays, and why", () => {
        expect(leftWords(fill())).toEqual([]);
        expect(leftWords(fill({kept: 1, notEditable: 2}))).toEqual([
            "1 detail of the file isn't added, because the entry has something else there. Yours stays.",
            "2 entries stay as they are, because this import doesn't change the file they are in.",
        ]);
    });

    it("names each thing and where it goes", () => {
        expect(detailWords({kind: "note", text: "paid in cash", account: null})).toBe("Note: paid in cash");
        expect(detailWords({kind: "class", text: "Cabin", account: "expenses:repairs"})).toBe("Class, on expenses:repairs: Cabin");
        expect(accountWords({note: "Gas and water", tags: ["tax: Schedule A"]})).toEqual(["Note: Gas and water", "Tag: tax: Schedule A"]);
    });

    it("names the button for what it does", () => {
        expect(importLabel(3, false)).toBe("Import");
        expect(importLabel(0, false)).toBe("Import");
        expect(importLabel(0, true)).toBe("Fill in");
        expect(importLabel(3, true)).toBe("Import and fill in");
    });
});
