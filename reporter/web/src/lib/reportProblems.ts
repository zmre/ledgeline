// The shell's side of the Problems drawer (plan 58 U14, D8): the folder's
// own problems, and the report's no-journal state. The open report's
// entries are lib/editor/reportProblems.ts (published by EditorOverlays).
import {isActionId, type ActionId} from "./keys/actions.js";
import type {Problem} from "./problems.svelte.js";
import type {ReportDetail} from "./types.js";

/** The first line of `text`, at most `max` characters. */
export function oneLine(text: string, max = 120): string {
    const first = text.split("\n", 1)[0].trim();
    return first.length <= max ? first : `${first.slice(0, max - 1)}…`;
}

/** Whether the report has no journal to read (its blocks can't run). */
export function hasNoJournal(detail: ReportDetail | null): boolean {
    return detail !== null && detail.noJournal === true;
}

/** The folder's own problems (`GET /api/folder`): reports that don't read, journals that don't parse. */
export function folderProblems(texts: readonly string[]): Problem[] {
    return texts.map((text, i) => ({id: `folder-${i}`, severity: "warning", title: oneLine(text), detail: oneLine(text) !== text ? text : undefined}));
}

/**
 * What "Choose…" a journal runs: section B's action, when it has registered
 * one (MERGE SEAM (A): its id is one of these), else Edit markdown, where
 * `journal:` is written by hand.
 */
export function chooseJournalsAction(): ActionId {
    return (["choose-journals", "report-journals", "edit-journals"].find((id) => isActionId(id)) as ActionId | undefined) ?? "edit-source";
}
