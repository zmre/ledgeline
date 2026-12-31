// "Fill in missing details": what an import would add to entries imported
// before, from a file that is read again. The engine finds it (`FillCounts`)
// and adds only where nothing is written; this says it in words.

import {counted} from "./bookMapping";
import type {BookFill, FillCounts, FoundAccount, FoundDetail} from "./importTypes";

type Fill = FillCounts & Partial<Pick<BookFill, "accounts" | "marked">>;

/** Whether filling in changes anything. */
export function canFill(fill: Fill | null): fill is Fill {
    return fill !== null && fill.entries + (fill.accounts ?? 0) + (fill.marked ?? 0) > 0;
}

/** Whether there is anything to say, even when nothing can be added. */
export function hasFill(fill: Fill | null): fill is Fill {
    return fill !== null && (canFill(fill) || leftWords(fill).length > 0);
}

/** `a, b and c`. */
function listed(parts: readonly string[]): string {
    return parts.length < 2 ? parts.join("") : `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`;
}

const part = (count: number, one: string, many?: string): string | null => (count === 0 ? null : counted(count, one, many));
const said = (parts: readonly (string | null)[]): readonly string[] => parts.filter((words) => words !== null);

/** What the entries themselves gain: `812 notes`, `64 check numbers`. */
function entryParts(fill: Fill): readonly string[] {
    return said([part(fill.notes, "note"), part(fill.checkNumbers, "check number"), part(fill.classes, "class", "classes"), part(fill.tags, "tag")]);
}

/** What there is to add, before it is. */
export function fillOffer(fill: Fill, file: string): string {
    const accounts = part(fill.accounts ?? 0, "account");
    const missing = listed([...entryParts(fill), ...said([part(fill.marked ?? 0, "reconciled mark"), accounts === null ? null : `details of ${accounts}`])]);
    return `What you imported before is missing ${missing} that this ${file} has.`;
}

/** What was added, or null when nothing was. */
export function filledWords(fill: Fill | null): string | null {
    if (!canFill(fill)) return null;
    const marked = part(fill.marked ?? 0, "line");
    const accounts = part(fill.accounts ?? 0, "account");
    return said([
        fill.entries === 0 ? null : `Filled in ${listed(entryParts(fill))} in ${counted(fill.entries, "entry", "entries")} you had already.`,
        marked === null ? null : `Marked ${marked} reconciled.`,
        accounts === null ? null : `Added details to ${accounts}.`,
    ]).join(" ");
}

/** What the file says and isn't added, and why. */
export function leftWords(fill: Fill): readonly string[] {
    const {kept, notEditable} = fill;
    return [
        kept === 0
            ? null
            : `${counted(kept, "detail")} of the file ${kept === 1 ? "isn't" : "aren't"} added, because the entry has something else there. Yours stays.`,
        notEditable === 0
            ? null
            : `${counted(notEditable, "entry", "entries")} ${notEditable === 1 ? "stays" : "stay"} as ${notEditable === 1 ? "it is" : "they are"}, because this import doesn't change the file ${notEditable === 1 ? "it is" : "they are"} in.`,
    ].filter((said) => said !== null);
}

const KIND_WORDS: Readonly<Record<FoundDetail["kind"], string>> = Object.freeze({note: "Note", "check-number": "Check number", class: "Class", tag: "Tag"});

/** `Note, on expenses:food: lunch with the choir`. */
export function detailWords({kind, text, account}: FoundDetail): string {
    return `${KIND_WORDS[kind]}${account === null ? "" : `, on ${account}`}: ${text}`;
}

/** What an account gets: `Tag: tax: Schedule A`. */
export function accountWords({note, tags}: Pick<FoundAccount, "note" | "tags">): readonly string[] {
    return [...(note === null ? [] : [`Note: ${note}`]), ...tags.map((tag) => `Tag: ${tag}`)];
}

/** What the button that writes says. */
export function importLabel(adding: number, filling: boolean): "Import" | "Fill in" | "Import and fill in" {
    if (!filling) return "Import";
    return adding === 0 ? "Fill in" : "Import and fill in";
}
