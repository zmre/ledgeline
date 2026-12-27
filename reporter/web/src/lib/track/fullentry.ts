// Full entry's pure helpers: the draft a form edits (rows of
// account, amount, commodity, level and real), drafts from a template or
// from what the quick line read, rows added, moved and removed, the tags
// field (`name:value, name:value`, as hledger writes them), and the request
// the server reads back. The entry itself is checked by the server (one
// writer: reporter-core's `track::full`), which says why it can't be written.

import type {EntryInput, EntryRowInput} from "./api.js";
import type {EntryAccount, QuickPreview, Template} from "./types.js";

/** One row as the form edits it. */
export interface RowDraft {
    /** Stable across moves, for the keyed list and focus. */
    id: number;
    account: string;
    amount: string;
    commodity: string;
    level: boolean;
    real: boolean;
    comment: string;
    /** The template's own amount, shown as the placeholder. */
    hint: string | null;
}

/** The whole form. */
export interface EntryDraft {
    description: string;
    /** `name:value, name:value`. */
    tags: string;
    note: string;
    rows: RowDraft[];
    /** "Save as template named …". */
    saveAs: boolean;
    saveName: string;
    /** The template it was made from (its file), or null. */
    template: string | null;
    /** The journal it goes to, when known (a template's, or a row account's). */
    journal: string | null;
}

let nextId = 1;

/** A fresh row id. */
export const rowId = (): number => nextId++;

/** An empty row. */
export function blankRow(): RowDraft {
    return {id: rowId(), account: "", amount: "", commodity: "", level: false, real: false, comment: "", hint: null};
}

/** An empty form: one row. */
export function blankDraft(): EntryDraft {
    return {description: "", tags: "", note: "", rows: [blankRow()], saveAs: false, saveName: "", template: null, journal: null};
}

/** What `draft` says, for telling whether it was changed (row ids aside). */
export const draftText = (draft: EntryDraft): string => JSON.stringify({...draft, rows: draft.rows.map((row) => ({...row, id: 0}))});

/** The commodity a row in `account` starts with: its `unit:` tag, else its last-used commodity. */
export function defaultCommodity(account: string, accounts: readonly EntryAccount[], journal: string | null = null): string {
    const found = accounts.find((a) => a.account === account && (journal === null || a.journal === journal)) ?? accounts.find((a) => a.account === account);
    return found?.unit ?? "";
}

/** The form a template prefills: its description, tags but `template:`, and rows with empty amounts, its own as hints. */
export function draftFromTemplate(template: Template): EntryDraft {
    return {
        description: template.description,
        tags: tagsText(template.tags),
        note: "",
        rows: template.rows.map((row) => ({
            id: rowId(),
            account: row.account,
            amount: "",
            commodity: row.commodity ?? "",
            level: row.level,
            real: row.real,
            comment: "",
            hint: row.amount,
        })),
        saveAs: false,
        saveName: "",
        template: template.name,
        journal: template.journal,
    };
}

/** The number a quick-log value starts with (`3.1 mi` → `3.1`), or "" (`done`, a time range). */
function leadingNumber(value: string): string {
    return /^-?\d+(?:\.\d+)?(?=\s|$)/.exec(value.trim())?.[0] ?? "";
}

/** The form the quick line's reading becomes when `Tab` opens full entry: a tracker's row, or the money pair's two real rows. */
export function draftFromPreview(preview: QuickPreview): EntryDraft {
    const draft = blankDraft();
    draft.tags = tagsText(preview.tags);
    draft.description = preview.note;
    draft.journal = preview.journal;
    if (preview.type === "money") {
        const amount = /-?\d+(?:[.,]\d+)?/.exec(preview.amount)?.[0]?.replace(",", ".") ?? "";
        draft.rows = [
            {...blankRow(), account: preview.to, amount, commodity: preview.commodity, real: true},
            {...blankRow(), account: preview.from, real: true},
        ];
    } else {
        const amount = preview.kind === "check" ? "1" : leadingNumber(preview.value);
        draft.rows = [{...blankRow(), account: preview.tracker, amount, commodity: preview.unit ?? "", level: preview.kind === "level"}];
    }
    return draft;
}

/** `rows` with row `at` moved by `delta` (`alt+↑`/`alt+↓`); unchanged at an end. */
export function moveRow<T>(rows: readonly T[], at: number, delta: -1 | 1): T[] {
    const to = at + delta;
    if (at < 0 || at >= rows.length || to < 0 || to >= rows.length) return [...rows];
    const next = [...rows];
    [next[at], next[to]] = [next[to], next[at]];
    return next;
}

/** `rows` with a blank row after `at` (`mod+Enter`); at the end when `at` is out of range. */
export function insertRow(rows: readonly RowDraft[], at: number): RowDraft[] {
    const where = at < 0 || at >= rows.length ? rows.length : at + 1;
    return [...rows.slice(0, where), blankRow(), ...rows.slice(where)];
}

/** `rows` without row `at` (`mod+Backspace`); the last row stays, emptied. */
export function removeRow(rows: readonly RowDraft[], at: number): RowDraft[] {
    if (rows.length <= 1) return [blankRow()];
    return rows.filter((_, i) => i !== at);
}

/** Tags as the field shows them: `author:Le Guin, format:audio`. */
export function tagsText(tags: readonly {name: string; value: string}[]): string {
    return tags.map((t) => `${t.name}:${t.value}`).join(", ");
}

/** The tags field read: `name:value` pairs split on commas, or what isn't one. */
export function parseTags(text: string): {tags: {name: string; value: string}[]} | {error: string} {
    const tags: {name: string; value: string}[] = [];
    for (const part of text.split(",")) {
        const piece = part.trim();
        if (piece === "") continue;
        const colon = piece.indexOf(":");
        const name = colon < 0 ? "" : piece.slice(0, colon).trim();
        if (colon < 0 || name === "" || /\s/.test(name)) return {error: `“${piece}” is not a tag (name:value, comma between tags)`};
        tags.push({name, value: piece.slice(colon + 1).trim()});
    }
    return {tags};
}

/** `text` with tag `name` set to `value` (a chip picked), or removed when it has that value already. */
export function toggleTag(text: string, name: string, value: string): string {
    const read = parseTags(text);
    if ("error" in read) return text;
    const at = read.tags.findIndex((t) => t.name === name);
    if (at >= 0 && read.tags[at].value === value) read.tags.splice(at, 1);
    else if (at >= 0) read.tags[at] = {name, value};
    else read.tags.push({name, value});
    return tagsText(read.tags);
}

/** Whether a row says nothing (no account, amount or comment): left out of the request. */
const isEmptyRow = (row: RowDraft): boolean => row.account.trim() === "" && row.amount.trim() === "" && row.comment.trim() === "";

/** The journal `draft` goes to: its template's, else the one that knows its first row's account. */
export function journalOf(draft: EntryDraft, accounts: readonly EntryAccount[]): string | null {
    if (draft.journal !== null) return draft.journal;
    const first = draft.rows.find((r) => !isEmptyRow(r));
    return accounts.find((a) => a.account === first?.account.trim())?.journal ?? null;
}

/** The request for `draft`, or why the form can't make one yet. */
export function entryInput(
    draft: EntryDraft,
    options: {date: string; today: string; log: boolean; accounts: readonly EntryAccount[]}
): {input: EntryInput} | {error: string} {
    const tags = parseTags(draft.tags);
    if ("error" in tags) return tags;
    const rows: EntryRowInput[] = draft.rows
        .filter((r) => !isEmptyRow(r))
        .map((r) => {
            const row: EntryRowInput = {account: r.account.trim(), level: r.level, real: r.real};
            if (r.amount.trim() !== "") row.amount = r.amount.trim();
            if (r.commodity.trim() !== "") row.commodity = r.commodity.trim();
            if (r.comment.trim() !== "") row.comment = r.comment.trim();
            return row;
        });
    if (rows.length === 0) return {error: "Give a row an account and an amount."};
    if (draft.saveAs && draft.saveName.trim() === "") return {error: "Name the template, or untick “Save as template”."};
    const input: EntryInput = {
        description: draft.description.trim(),
        tags: tags.tags,
        note: draft.note.trim(),
        rows,
        today: options.today,
        log: options.log,
    };
    if (options.date.trim() !== "") input.date = options.date.trim();
    const journal = journalOf(draft, options.accounts);
    if (journal !== null) input.journal = journal;
    if (draft.saveAs) input.saveAs = draft.saveName.trim();
    if (draft.template !== null) input.template = draft.template;
    return {input};
}

/** Templates whose name has every word of `line` (any case), for the quick line. */
export function matchTemplates(line: string, templates: readonly Template[], max = 6): Template[] {
    const words = line
        .split(";")[0]
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "");
    if (words.length === 0) return [];
    return templates.filter((t) => words.every((w) => t.name.toLowerCase().includes(w))).slice(0, max);
}

/** The index of the next row with a template hint after `at`, for `Tab` walking the amounts, or null. */
export function nextHinted(rows: readonly RowDraft[], at: number): number | null {
    if (rows[at]?.hint === null || rows[at]?.hint === undefined) return null;
    const next = rows.findIndex((r, i) => i > at && r.hint !== null);
    return next < 0 ? null : next;
}
