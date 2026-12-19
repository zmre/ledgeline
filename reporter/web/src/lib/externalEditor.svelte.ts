// The external editor in Reporter: when it is on (Settings → General) and
// the engine found the program, "Edit markdown" and `E` open the report's
// file in the user's own editor, at the focused block's opening fence,
// instead of the built-in source view. The layout refreshes the status at
// startup; the settings controls refresh it after each save.

import {ExternalEditor} from "#ui/externalEditor/store.svelte.js";
import {app} from "./app.svelte.js";

/** The engine serves this page: same origin, so "". */
export const externalEditor = new ExternalEditor({base: () => ""});

/**
 * Edit the shown report's markdown: in the external editor when it is
 * available, else (or when it fails to open) with `fallback`, the built-in
 * source view, so the report can still be edited.
 */
export async function editMarkdown(block: string | null, fallback: () => Promise<void>, editor: ExternalEditor = externalEditor): Promise<void> {
    const path = app.path;
    if (!editor.available || path === null) {
        await fallback();
        return;
    }
    try {
        const opened = await editor.open({path, block});
        // Another open is under way (a held `E`): that one says what it did.
        if (opened === null) return;
        app.say(`Opened ${opened.file} at line ${opened.line} in your editor.`);
    } catch (error) {
        app.say(error instanceof Error ? error.message : String(error), "error");
        await fallback();
    }
}
