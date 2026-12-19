// Which goal `E` opens on the Budget tab: the row's file and line attributes.

import {describe, expect, it} from "vitest";
import {goalTargetOf} from "./goalTarget";

/** A node whose nearest goal row carries `attrs` (none: not in a goal row). */
function inside(attrs: Record<string, string> | null) {
    const row = attrs === null ? null : {getAttribute: (name: string) => attrs[name] ?? null};
    return {closest: () => row} as unknown as EventTarget;
}

describe("UNIT goalTargetOf", () => {
    it("reads the row's file and line", () => {
        expect(goalTargetOf(inside({"data-goal-file": "budget.journal", "data-goal-line": "14"}))).toEqual({journalId: "budget.journal", line: 14});
    });

    it("is null outside a goal row, without a usable line, or for a target that isn't an element", () => {
        expect(goalTargetOf(inside(null))).toBeNull();
        expect(goalTargetOf(inside({"data-goal-file": "budget.journal", "data-goal-line": "0"}))).toBeNull();
        expect(goalTargetOf(inside({"data-goal-file": "budget.journal", "data-goal-line": "x"}))).toBeNull();
        expect(goalTargetOf(inside({"data-goal-file": "", "data-goal-line": "3"}))).toBeNull();
        expect(goalTargetOf(null)).toBeNull();
        expect(goalTargetOf({} as EventTarget)).toBeNull();
    });
});
