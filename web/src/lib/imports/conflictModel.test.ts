import {describe, expect, it} from "vitest";
import {txnFixture} from "#lib/testing/reviewFixture.js";
import {carriesId, choiceSummary, conflictHeading, conflictListTitle, diffSegments, fieldLabel, notUpdatableReason} from "./conflictModel";
import type {QbConflict} from "./importTypes";

const TODAY = "2026-12-11";

function conflict(overrides: Partial<QbConflict> = {}): QbConflict {
    return {id: "441", index: 3, date: "2026-11-17", description: "Ridgeline Partners, LP", updatable: true, diffs: [], ...overrides};
}

describe("UNIT conflictModel — labels", () => {
    it("capitalises a diff's field for its row", () => {
        expect(fieldLabel("posting 2 amount")).toBe("Posting 2 amount");
        expect(fieldLabel("date")).toBe("Date");
        expect(fieldLabel("id")).toBe("Id");
        expect(fieldLabel(" ")).toBe("Field");
    });

    it("heads a row with its date and description, the year only when it is not this one", () => {
        expect(conflictHeading(conflict(), TODAY)).toBe("Nov 17 · Ridgeline Partners, LP");
        expect(conflictHeading(conflict({date: "2025-11-17"}), TODAY)).toBe("Nov 17, 2025 · Ridgeline Partners, LP");
        expect(conflictHeading({id: "FIT1", index: 2, diffs: []}, TODAY)).toBe("");
    });

    it("says how many rows there are, and when the list was capped", () => {
        expect(conflictListTitle(1, 1)).toBe("1 row your journal holds differently");
        expect(conflictListTitle(200, 340)).toBe("340 rows your journal holds differently (first 200 shown)");
    });
});

describe("UNIT conflictModel — diffSegments", () => {
    it("highlights only the words that differ", () => {
        const {existing, incoming} = diffSegments("assets:bank  $70000.00", "assets:bank  $74999.71");
        expect(existing).toEqual([
            {text: "assets:bank  ", changed: false},
            {text: "$70000.00", changed: true},
        ]);
        expect(incoming.filter((part) => part.changed).map((part) => part.text)).toEqual(["$74999.71"]);
    });

    it("keeps a shared ending plain too", () => {
        const {existing, incoming} = diffSegments("Coffee Shop Downtown", "Coffee Bar Downtown");
        expect(existing.map((part) => [part.text, part.changed])).toEqual([
            ["Coffee ", false],
            ["Shop", true],
            [" Downtown", false],
        ]);
        expect(incoming.find((part) => part.changed)?.text).toBe("Bar");
    });

    it("highlights a whole value with nothing in common, and an added word alone", () => {
        expect(diffSegments("-35.60", "-32.10").existing).toEqual([{text: "-35.60", changed: true}]);
        const added = diffSegments("Deposit", "Deposit 2");
        expect(added.existing).toEqual([{text: "Deposit", changed: false}]);
        expect(added.incoming).toEqual([
            {text: "Deposit", changed: false},
            {text: " 2", changed: true},
        ]);
    });

    it("gives an empty side no segments", () => {
        expect(diffSegments("", "x").existing).toEqual([]);
    });
});

describe("UNIT conflictModel — choices", () => {
    it("says why a row cannot take the export's version", () => {
        expect(notUpdatableReason(conflict())).toBeNull();
        expect(notUpdatableReason(conflict({updatable: false, diffs: [{field: "id", existing: "2 transactions", incoming: "one row"}]}))).toMatch(
            /More than one/
        );
        expect(notUpdatableReason(conflict({updatable: false, diffs: [{field: "status", existing: "*", incoming: ""}]}))).toMatch(/status/);
        expect(notUpdatableReason(conflict({updatable: false, diffs: [{field: "postings", existing: "2", incoming: "3"}]}))).toMatch(/twice/);
    });

    it("summarises what Import will do", () => {
        const rows = [conflict({id: "a"}), conflict({id: "b"}), conflict({id: "c", updatable: false})];
        expect(choiceSummary(rows, () => false)).toBe("Import keeps your version of every one.");
        expect(choiceSummary(rows, (id) => id === "a")).toBe("Import replaces 1 with the export's version and keeps yours for 2.");
        expect(choiceSummary(rows.slice(0, 2), () => true)).toBe("Import replaces all 2 with the export's version.");
        expect(choiceSummary(rows.slice(0, 1), () => true)).toBe("Import replaces it with the export's version.");
        // A chosen row that cannot be replaced is not counted as replaced.
        expect(choiceSummary(rows.slice(2), () => true)).toBe("Import keeps your version of every one.");
    });

    it("checks a fetched transaction still carries the row's id", () => {
        const txn = {...txnFixture(3, "Ridgeline"), tags: [["id", "441"]] as [string, string][]};
        expect(carriesId(txn, "441")).toBe(true);
        expect(carriesId(txn, "442")).toBe(false);
        expect(carriesId(txnFixture(3, "x"), "441")).toBe(false);
    });
});
