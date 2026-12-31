// The words and highlights for an import's list of rows the journal already
// holds differently (`ui/ConflictList.svelte`), shared by the CSV dry run and
// the whole-book (QuickBooks, QIF …) import. Pure: no Svelte, no fetch.

import type {Transaction} from "#lib/domain/types.js";
import {dayMonthYear, shortDay} from "#lib/format/dates.js";
import type {Conflict, QbConflict} from "./importTypes";

/** The tag an import writes a row's id under (`reimport::ID_TAG` on the engine side). */
export const ID_TAG = "id";

/** A diff's field as a column label: `posting 2 amount` → "Posting 2 amount". */
export function fieldLabel(field: string): string {
    const trimmed = field.trim();
    if (trimmed === "") return "Field";
    if (trimmed === "id") return "Id";
    return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
}

/** The per-row Keep mine / Use the export's choice, held by the import's store. */
export interface ConflictChoices {
    isUpdating(id: string): boolean;
    set(id: string, use: boolean): void;
    setAll(use: boolean): void;
    /** A write is running: the choices wait for it. */
    readonly disabled: boolean;
}

/** A run of a cell's text, and whether it is part of what differs. */
export interface Segment {
    readonly text: string;
    readonly changed: boolean;
}

/** Split into words and the spaces between them, so a highlight never cuts a word in half. */
function tokens(text: string): string[] {
    return text.split(/(\s+)/).filter((token) => token !== "");
}

function segment(parts: readonly string[], from: number, to: number): Segment[] {
    const out: Segment[] = [];
    const head = parts.slice(0, from).join("");
    const middle = parts.slice(from, to).join("");
    const tail = parts.slice(to).join("");
    if (head !== "") out.push({text: head, changed: false});
    if (middle !== "") out.push({text: middle, changed: true});
    if (tail !== "") out.push({text: tail, changed: false});
    return out;
}

/**
 * The two sides of one diff, each split into what they share and what
 * differs: the words in common at the start and the end stay plain, the rest
 * is highlighted. Two values with nothing in common are highlighted whole.
 */
export function diffSegments(existing: string, incoming: string): {existing: Segment[]; incoming: Segment[]} {
    const a = tokens(existing);
    const b = tokens(incoming);
    let start = 0;
    while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
    let end = 0;
    while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end += 1;
    return {existing: segment(a, start, a.length - end), incoming: segment(b, start, b.length - end)};
}

/** A row's heading: "Nov 17 · Ridgeline Partners, LP", the year shown when it is not this one. Empty when the engine sent neither. */
export function conflictHeading(conflict: Conflict | QbConflict, today: string): string {
    if (!("date" in conflict)) return "";
    const parts = [conflict.date === "" ? "" : shortDay(conflict.date, today), conflict.description].filter((part) => part !== "");
    return parts.join(" · ");
}

/** The same date, always with its year: for a tooltip. */
export function conflictDateTitle(conflict: Conflict | QbConflict): string | undefined {
    return "date" in conflict && conflict.date !== "" ? dayMonthYear(conflict.date) : undefined;
}

/** Why "Use the export's" is not offered for a row, or null when it is. */
export function notUpdatableReason(conflict: QbConflict): string | null {
    if (conflict.updatable) return null;
    if (conflict.diffs.some((diff) => diff.field === ID_TAG)) {
        return "More than one transaction in your journal carries this id, so there's no telling which one to replace.";
    }
    if (conflict.diffs.some((diff) => diff.field === "postings")) {
        return "Your journal has a part of this in another entry, or more in this one, so an update would count money twice or lose some.";
    }
    return "Only the status, code or note differs, and an update keeps yours.";
}

/** Whether `txn` still carries import id `id`: an index is only good for the journal it came from. */
export function carriesId(txn: Transaction, id: string): boolean {
    return txn.tags.some(([name, value]) => name === ID_TAG && value.trim() === id);
}

/** The list's heading: how many rows, and how many of them are shown when the engine capped the list. */
export function conflictListTitle(shown: number, total: number): string {
    const rows = `${total} row${total === 1 ? "" : "s"} your journal holds differently`;
    return shown < total ? `${rows} (first ${shown} shown)` : rows;
}

/** What Import will do with the rows, for the line beside the choices. */
export function choiceSummary(conflicts: readonly QbConflict[], updating: (id: string) => boolean): string {
    const chosen = conflicts.filter((conflict) => conflict.updatable && updating(conflict.id)).length;
    const kept = conflicts.length - chosen;
    if (chosen === 0) return "Import keeps your version of every one.";
    if (kept === 0) return `Import replaces ${chosen === 1 ? "it" : `all ${chosen}`} with the export's version.`;
    return `Import replaces ${chosen} with the export's version and keeps yours for ${kept}.`;
}
