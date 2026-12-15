// Sources on Imports → Accounts: fetchers and watched folders. The form's
// draft, its checks, the bodies it sends, and the row's one-line summary.
//
// Pure — the clock comes in as an argument — so every wording and every check
// is unit-tested without a component. The server guards every path again;
// these checks only say early, beside the field, what it would refuse.

import {plural, when} from "./format";
import type {SourceFileKind, SourceKind, WireSourceCreate, WireSourcePatch, WireSourceStatus} from "./types";

export const KIND_LABELS: Record<SourceKind, string> = {
    fetcher: "Fetcher",
    csv: "CSV files",
    "apple-email": "Apple receipts",
};

/** Where the bundled Apple receipts rules file goes when the form creates it. */
export const APPLE_RULES_DEFAULT = "apple-receipts.csv.rules";

/** The fields a source form edits. Every path is books-relative text, as typed. */
export interface SourceDraft {
    kind: SourceKind;
    label: string;
    recipe: string;
    watch: string;
    rules: string;
    target: string;
    enabled: boolean;
}

export type DraftField = "label" | "recipe" | "watch" | "rules" | "target";
export type DraftErrors = Partial<Record<DraftField, string>>;

export function emptyDraft(kind: SourceKind, target: string): SourceDraft {
    return {kind, label: "", recipe: "", watch: "", rules: "", target, enabled: true};
}

export function draftOf(source: WireSourceStatus): SourceDraft {
    return {
        kind: source.kind,
        label: source.label,
        recipe: source.recipe ?? "",
        watch: source.watch ?? "",
        rules: source.rules,
        target: source.target,
        enabled: source.enabled,
    };
}

/** A fetcher reads a recipe; the others watch a folder or glob. */
export const isFetcher = (kind: SourceKind): boolean => kind === "fetcher";

/** What a source reads, for its row: the recipe, or the folder/glob it watches. */
export function sourceReads(source: WireSourceStatus): string {
    return (isFetcher(source.kind) ? source.recipe : source.watch) ?? "";
}

/** The picker suggestions each field asks the engine for. */
export function fileKindFor(kind: SourceKind, field: "recipe" | "watch" | "rules"): SourceFileKind {
    if (field === "recipe") return "largs";
    if (field === "rules") return "rules";
    return kind === "apple-email" ? "eml" : "csv";
}

const GLOB = /[*?[\]{}]/;

/**
 * Why `text` can't be a books-folder path, or null when it can. Absolute
 * paths (`/…`, `\…`, `C:…`, `~…`), any `..` and hidden (`.name`) parts are
 * refused; glob characters only where `glob` allows them. Both `/` and `\`
 * count as separators, as they do on Windows.
 */
export function checkBooksPath(text: string, options: {glob?: boolean} = {}): string | null {
    const path = text.trim();
    if (path === "") return "Required.";
    if (/^[/\\]/.test(path) || /^[A-Za-z]:/.test(path) || path.startsWith("~") || /^[a-z][a-z0-9+.-]*:\/\//i.test(path)) {
        return "Use a path inside your books folder, like imports/bank.csv, not a full path.";
    }
    const parts = path.split(/[/\\]+/);
    if (parts.includes("..")) return "Paths can't step out of your books folder with “..”.";
    if (parts.some((p) => p.startsWith(".") && p !== ".")) return "Hidden files and folders (names starting with “.”) can't be used.";
    if (!options.glob && GLOB.test(path)) return "This one has to be a single file, without * or ?.";
    return null;
}

/** Every check the form makes before it sends anything. Empty when it may be saved. */
export function validateDraft(draft: SourceDraft): DraftErrors {
    const errors: DraftErrors = {};
    if (draft.label.trim() === "") errors.label = "Give it a name.";
    if (isFetcher(draft.kind)) {
        const recipe = checkBooksPath(draft.recipe);
        if (recipe !== null) errors.recipe = recipe;
        else if (!draft.recipe.trim().toLowerCase().endsWith(".largs")) errors.recipe = "A fetcher recipe is a .largs file.";
    } else {
        const watch = checkBooksPath(draft.watch, {glob: true});
        if (watch !== null) errors.watch = watch;
    }
    const rules = checkBooksPath(draft.rules);
    if (rules !== null) errors.rules = rules;
    const target = checkBooksPath(draft.target);
    if (target !== null) errors.target = target;
    return errors;
}

export const hasErrors = (errors: DraftErrors): boolean => Object.keys(errors).length > 0;

/** `POST /api/sync/sources`: only the fields the kind uses, trimmed. */
export function createBody(draft: SourceDraft): WireSourceCreate {
    const body: WireSourceCreate = {
        kind: draft.kind,
        label: draft.label.trim(),
        rules: draft.rules.trim(),
        target: draft.target.trim(),
        enabled: draft.enabled,
    };
    if (isFetcher(draft.kind)) body.recipe = draft.recipe.trim();
    else body.watch = draft.watch.trim();
    return body;
}

/** `PATCH /api/sync/sources/{id}`: only what changed. Empty when nothing did. */
export function patchBody(source: WireSourceStatus, draft: SourceDraft): WireSourcePatch {
    const next = createBody(draft);
    const patch: WireSourcePatch = {};
    if (next.label !== source.label) patch.label = next.label;
    if (next.kind !== source.kind) patch.kind = next.kind;
    if (next.recipe !== undefined && next.recipe !== (source.recipe ?? "")) patch.recipe = next.recipe;
    if (next.watch !== undefined && next.watch !== (source.watch ?? "")) patch.watch = next.watch;
    if (next.rules !== source.rules) patch.rules = next.rules;
    if (next.target !== source.target) patch.target = next.target;
    if (next.enabled !== source.enabled) patch.enabled = next.enabled;
    return patch;
}

/**
 * Suggestions for a watch field from the files the engine found: each
 * folder, the folder's `*.ext` glob, then the files themselves. A watch
 * usually wants the folder or the glob, so those come first.
 */
export function watchSuggestions(paths: readonly string[], ext: string): string[] {
    const folders: string[] = [];
    for (const path of paths) {
        const cut = path.lastIndexOf("/");
        const folder = cut < 0 ? "" : path.slice(0, cut);
        if (!folders.includes(folder)) folders.push(folder);
    }
    const out: string[] = [];
    for (const folder of folders) {
        if (folder !== "") out.push(folder);
        out.push(folder === "" ? `*.${ext}` : `${folder}/*.${ext}`);
    }
    for (const path of paths) if (!out.includes(path)) out.push(path);
    return out;
}

/** An ISO timestamp as epoch seconds, or null when it isn't one. */
export function isoSeconds(iso: string | undefined): number | null {
    if (iso === undefined) return null;
    const ms = Date.parse(iso);
    return Number.isNaN(ms) ? null : Math.floor(ms / 1000);
}

/** `"Last run 7:12 AM · 3 new from 1 file"`, `"Paused · Not run yet"`. */
export function sourceLine(source: WireSourceStatus, now: number): string {
    const parts: string[] = [];
    if (!source.enabled) parts.push("Paused");
    const at = isoSeconds(source.lastRun);
    if (at === null) {
        parts.push("Not run yet");
    } else {
        parts.push(`Last run ${when(at, now)}`);
        const r = source.lastResult;
        if (r !== undefined) {
            const added = r.imported === 0 ? "nothing new" : `${r.imported} new`;
            parts.push(isFetcher(source.kind) ? added : `${added} from ${plural(r.files, "file")}`);
            if (r.warnings.length > 0) parts.push(plural(r.warnings.length, "warning"));
        }
    }
    return parts.join(" · ");
}

/**
 * The command a needs-login hint asks to be run, for the Copy button: the
 * part in backticks when there is one, else the whole hint.
 */
export function hintCommand(hint: string | undefined): string | null {
    if (hint === undefined || hint.trim() === "") return null;
    const quoted = /`([^`]+)`/.exec(hint);
    return (quoted === null ? hint : quoted[1]).trim();
}
