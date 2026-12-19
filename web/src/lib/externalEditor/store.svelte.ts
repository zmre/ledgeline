// Ledgeline's external editor: the shared `ExternalEditor`
// (packages/ui/src/externalEditor) over this app's engine address, the `E`
// open the Journal, Projections and Budget tabs share, and the brief notice
// that says what it did. The layout refreshes the status once a ledger is
// open; Settings → General refreshes it after each save.

import {settings} from "#lib/stores/settings.svelte.js";
import {updateCheckReachable} from "#lib/update/store.svelte.js";
import {ExternalEditor} from "#ui/externalEditor/store.svelte.js";

/**
 * The app's one instance. Asked only of Ledgeline's own engine, the same test
 * the update checker makes: never the iOS app, never a plain hledger-web
 * (which has no such route).
 */
export const editor = new ExternalEditor({base: () => (updateCheckReachable() ? settings.serverUrl : null)});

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
    dismiss: () => show(null),
};

/**
 * Open `target` (the engine resolves its file and line) and say what
 * happened. Never throws: a refusal is the notice. Quiet while another open is
 * under way.
 */
export async function openInEditor(target: Readonly<Record<string, unknown>>): Promise<void> {
    try {
        const opened = await editor.open(target);
        if (opened !== null) show({tone: "info", text: `Opened ${opened.file} at line ${opened.line}.`});
    } catch (cause) {
        show({tone: "error", text: cause instanceof Error ? cause.message : String(cause)});
    }
}
