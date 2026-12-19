// The invoicer's external editor: the shared `ExternalEditor`
// (packages/ui/src/externalEditor) over this app's engine, the `E` binding
// each page adds to its own layer, and the brief notice that says what it
// did. `E` opens the file behind what's on screen or under the row cursor
// (an invoice's markdown, a customer note, a catalog, a snippet, a template,
// a time file at an entry's line). The layout refreshes the status once
// books are open; Settings refreshes it after each save. Never asked in the
// iOS app, which can't launch programs.

import type {Binding} from "#ui/keys/types.js";
import {isNative} from "#ui/native/detect.js";
import {ExternalEditor} from "#ui/externalEditor/store.svelte.js";
import type {InvoicerKeyGroup} from "./keys/groups.js";

/** The engine serves this page: same origin, so "". */
export const externalEditor = new ExternalEditor({base: () => (isNative() ? null : "")});

/**
 * What `E` opens: a file in the books folder (relative, `/`-separated, as the
 * API gave it) and its line (1 when omitted). The engine resolves it inside
 * the open books and refuses anything else.
 */
export interface EditorTarget {
    readonly path: string;
    readonly line?: number;
}

/** What the last open said, for the toast. */
export interface EditorNotice {
    readonly tone: "info" | "error";
    readonly text: string;
}

/** How long a success stays up. A failure stays until dismissed: it says what to fix. */
export const OPENED_NOTICE_MS = 4000;

let notice = $state<EditorNotice | null>(null);
let timer: ReturnType<typeof setTimeout> | null = null;

function show(next: EditorNotice | null): void {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    notice = next;
    if (next?.tone === "info") timer = setTimeout(() => show(null), OPENED_NOTICE_MS);
}

export const editorNotice = {
    get current(): EditorNotice | null {
        return notice;
    },
    dismiss: (): void => show(null),
};

/**
 * The open's body for `target`. A template's path is written books-rooted
 * (`/invoices/tpl/modern.html`, as `template:` names it); the engine takes
 * only relative paths, so the root's slash goes.
 */
export function openBody(target: EditorTarget): {path: string; line?: number} {
    const path = target.path.replace(/^\/+/, "");
    return target.line === undefined ? {path} : {path, line: Math.max(1, Math.trunc(target.line))};
}

/**
 * Open `target` and say what happened. Never throws: a refusal is the
 * notice. Quiet while another open is under way.
 */
export async function openInEditor(target: EditorTarget): Promise<void> {
    const body = openBody(target);
    try {
        const opened = await externalEditor.open(body);
        if (opened !== null) show({tone: "info", text: `Opened ${opened.file} at line ${opened.line}.`});
    } catch (cause) {
        show({tone: "error", text: cause instanceof Error ? cause.message : String(cause)});
    }
}

/** The key: capital E, beside the `e` that edits in the app. */
export const EDITOR_KEY = "E";

/**
 * `E` for a layer whose current file is `target()`, or null when nothing on
 * screen has one (no row under the cursor, a shipped starter not copied into
 * the books). Enabled only while the editor is available and there is a
 * target, so it neither fires nor shows on the `?` sheet otherwise; never in
 * a field (the keymap's default), once per press.
 */
export function editorBinding(group: InvoicerKeyGroup, target: () => EditorTarget | null): Binding {
    return {
        keys: EDITOR_KEY,
        label: "Open in your editor",
        group,
        // A held key opens one window, not a stack of them.
        once: true,
        enabled: () => externalEditor.available && target() !== null,
        run: () => {
            const body = target();
            if (body !== null) void openInEditor(body);
        },
    };
}
