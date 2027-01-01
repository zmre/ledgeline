import {describe, expect, it} from "vitest";
import {isReadTag, readComment} from "./comments";

describe("UNIT comments", () => {
    it.each([
        ["", ""],
        ["Weekly shop, id: qif-3f1c0a9d", "Weekly shop"],
        ["id: qif-3f1c0a9d, Weekly shop", "Weekly shop"],
        ["Weekly shop, id: qif-3f1c0a9d, trip: munich", "Weekly shop, trip: munich"],
        ["id:st-1, id:st-2", ""],
        // The tag's value is everything up to the comma; the words before it stay.
        ["Weekly shop id: qif-3f1c, and bread", "Weekly shop, and bread"],
        ["Weekly shop - id:7", "Weekly shop"],
        ["; id:7", ""],
        ["\n\nid: st-1", ""],
        ["Weekly shop\nid: st-1\nand bread", "Weekly shop\nand bread"],
        // A value with a space in it is a person's own note.
        ["id: ask Anna about this", "id: ask Anna about this"],
        ["wire id:123 from Bob", "wire id:123 from Bob"],
        ["id: ask Anna, id: qif-3f1c0a9d ", "id: ask Anna"],
        // Only a tag named exactly `id`.
        ["paid:cash, ID:7, invoice-id:8, _id:9", "paid:cash, ID:7, invoice-id:8, _id:9"],
        // A comment with no id is left exactly as written.
        ["  two  spaces ,, kept, \n\n note", "  two  spaces ,, kept, \n\n note"],
        ["no id here", "no id here"],
        ["Rent - unit id : 7", "Rent - unit id : 7"],
    ])("%j reads as %j", (comment, read) => {
        expect(readComment(comment)).toBe(read);
    });

    it("leaves out id alone", () => {
        expect(["id", "Id", "ids", "original", "statement", "invoice"].filter((name) => !isReadTag(name, "st-1"))).toEqual(["id"]);
        expect(isReadTag("id", "")).toBe(false);
        expect(isReadTag("id", "ask Anna about this")).toBe(true);
    });
});
