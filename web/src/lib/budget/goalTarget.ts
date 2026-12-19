// Which budget goal the user is on, for `E` (open it in their own editor).
// The Budget tab has no row cursor: a goal row carries its file and line as
// data attributes, and the page reads them from the row that holds focus or,
// failing that, the one under the pointer.

/** The attributes a goal row carries. */
export const GOAL_FILE_ATTR = "data-goal-file";
export const GOAL_LINE_ATTR = "data-goal-line";

/** The open's body for a goal: its file and its 1-based line. */
export interface GoalTarget {
    readonly journalId: string;
    readonly line: number;
}

/** The goal row `node` is inside, or null. */
export function goalTargetOf(node: EventTarget | null): GoalTarget | null {
    const closest = (node as {closest?: (selector: string) => Element | null} | null)?.closest;
    if (typeof closest !== "function") return null;
    const row = closest.call(node, `[${GOAL_FILE_ATTR}]`);
    const journalId = row?.getAttribute(GOAL_FILE_ATTR) ?? "";
    const line = Number(row?.getAttribute(GOAL_LINE_ATTR));
    return journalId !== "" && Number.isSafeInteger(line) && line >= 1 ? {journalId, line} : null;
}
