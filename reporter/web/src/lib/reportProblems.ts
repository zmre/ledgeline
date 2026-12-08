// What the open report and the folder put in the Problems drawer (plan 58
// U14, D8): one entry per problem or warning, with a one-line title and the
// full text as detail. Pure: the layout feeds these to `problems.set`.
import {isActionId, type ActionId} from "./keys/actions.js";
import type {Problem, ProblemFix} from "./problems.svelte.js";
import type {ReportDetail} from "./types.js";

/** The first line of `text`, at most `max` characters. */
export function oneLine(text: string, max = 120): string {
    const first = text.split("\n", 1)[0].trim();
    return first.length <= max ? first : `${first.slice(0, max - 1)}…`;
}

/** Whether the report has no journal to read (its blocks can't run). */
export function hasNoJournal(detail: ReportDetail | null): boolean {
    return detail !== null && detail.journals.length === 0 && detail.problems.some((p) => p.startsWith("no journal"));
}

/**
 * The open report's problems (errors) and warnings. A missing journal is one
 * short entry, with the long reason (every candidate journal) as its detail,
 * and `choose` as its fix when there is one.
 */
export function reportProblems(detail: ReportDetail | null, choose?: ProblemFix): Problem[] {
    if (detail === null) return [];
    const out: Problem[] = [];
    detail.problems.forEach((text, i) => {
        const noJournal = text.startsWith("no journal") && detail.journals.length === 0;
        out.push({
            id: `problem-${i}`,
            severity: "error",
            title: noJournal ? `${detail.title} has no journal` : oneLine(text),
            detail: noJournal || oneLine(text) !== text ? text : undefined,
            path: detail.path,
            ...(noJournal && choose !== undefined ? {fix: choose} : {}),
        });
    });
    detail.warnings.forEach((text, i) => {
        out.push({id: `warning-${i}`, severity: "warning", title: oneLine(text), detail: oneLine(text) !== text ? text : undefined, path: detail.path});
    });
    return out;
}

/** The folder's own problems (`GET /api/folder`): reports that don't read, journals that don't parse. */
export function folderProblems(texts: readonly string[]): Problem[] {
    return texts.map((text, i) => ({id: `folder-${i}`, severity: "warning", title: oneLine(text), detail: oneLine(text) !== text ? text : undefined}));
}

/**
 * What "Choose…" a journal runs: section B's action, when it has registered
 * one (MERGE SEAM (A): its id is one of these), else Edit source, where
 * `journal:` is written by hand.
 */
export function chooseJournalsAction(): ActionId {
    return (["choose-journals", "report-journals", "edit-journals"].find((id) => isActionId(id)) as ActionId | undefined) ?? "edit-source";
}
