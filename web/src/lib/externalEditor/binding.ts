// The `E` binding each tab adds to its own layer: open what is selected in the
// user's editor. One builder, so the key, its label and its gate are the same
// on every tab.

import type {Binding} from "#ui/keys/types.js";
import {editor, openInEditor} from "./store.svelte.js";

/** The key: capital E, beside the `e` that edits in place. */
export const EDITOR_KEY = "E";

/**
 * `E` for a layer whose selection is `target()`: the open's body, or null when
 * nothing is selected that has a file. Enabled only while the editor is
 * available and something is selected, so it neither fires nor shows on the
 * `?` sheet otherwise.
 */
export function editorBinding(group: Binding["group"], target: () => Readonly<Record<string, unknown>> | null): Binding {
    return {
        keys: EDITOR_KEY,
        label: "Open in your editor",
        group,
        // A held key opens one window, not a stack of them.
        once: true,
        enabled: () => editor.available && target() !== null,
        run: () => {
            const body = target();
            if (body !== null) void openInEditor(body);
        },
    };
}
