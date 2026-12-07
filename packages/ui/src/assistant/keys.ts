// The assistant's two shortcuts (plan 49 A8): `mod+j` shows or hides the chat
// panel, `g a` opens the full view. Both are `enabled` only while the engine
// says the assistant is on (A1), so when it is off they neither fire nor
// appear on the `?` sheet, and `g` does not arm on their behalf.
//
// Pure (no `$app`, no stores): the root layout passes the effects in, and the
// unit test drives the real dispatcher with fakes.

import type {Binding} from "#ui/keys/types.js";

export interface AssistantKeyDeps {
    /** `assistantStatus.enabled`: a pure runes read. */
    enabled: () => boolean;
    /** The full view is showing (there, `mod+j` focuses its input instead of opening a second chat). */
    onFullView: () => boolean;
    togglePanel: () => void;
    focusInput: () => void;
    openFullView: () => void;
}

export function assistantBindings(deps: AssistantKeyDeps): Binding[] {
    return [
        {
            keys: "mod+j",
            label: "Show or hide the assistant",
            group: "Global",
            enabled: deps.enabled,
            // From the chat's own input too, so the key that opened the panel closes it.
            fields: true,
            run: () => (deps.onFullView() ? deps.focusInput() : deps.togglePanel()),
        },
        {keys: "g a", label: "Go to Assistant", group: "Navigation", enabled: deps.enabled, run: deps.openFullView},
    ];
}
