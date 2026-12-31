// The global layer: help, and `g`-prefixed route jumps.
//
// Ledgeline's own bindings (the engine is `#ui/keys/`). Imports `$app/*` — keeping the router out of
// `keymap.svelte.ts` is what lets the core be tested in the node project with no
// SvelteKit around it.
//
// Plain `.ts`, not `.svelte.ts`: it READS runes-backed state (`page`,
// `rulesStore`) but declares none, so the naming rule does not apply.

import {goto} from "$app/navigation";
import {resolve} from "$app/paths";
import {page} from "$app/state";
import {assistantChat, assistantStatus} from "#lib/assistant/app.svelte.js";
import {assistantBindings} from "#ui/assistant/keys.js";
import {rulesStore} from "#lib/imports/rulesStore.svelte.js";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {isNative} from "#ui/native/detect.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {zoomBindings} from "#ui/keys/zoomBindings.js";
import {settingsBindings} from "#lib/keys/settingsKeys.js";
import {PRIORITY, type Layer} from "#ui/keys/types.js";

type Route = "/" | "/holdings" | "/budget" | "/projections" | "/reports" | "/imports" | "/settings" | "/assistant" | "/reconcile";

/** Go to a page, as its link in the header does. Its query-string TABS are page state written directly, never a navigation. */
function to(path: Route): () => void {
    return () => {
        const target = resolve(path);
        // Same guard as ProblemsDrawer.jumpTo: re-navigating to where you
        // already are resets scroll for nothing.
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- `target` IS a resolved route; the filter is appended
        if (page.url.pathname !== target) void goto(reportFilter.linkTo(target));
    };
}

/** Settings, from `g ,`, Cmd/Ctrl+, and the desktop menu's Settings… item. */
export const goToSettings: () => void = to("/settings");

/**
 * `g j` for the journal rather than `g g`, because `g g` is vim's "top of
 * document" and binding it to a route would fight muscle memory hard. `g g` and
 * `G` stay reserved for whichever surface owns the current scroll container.
 */
export function globalLayer(): Layer {
    return {
        id: "global",
        priority: PRIORITY.page,
        bindings: [
            {keys: "?", label: "Show keyboard shortcuts", group: "Global", run: () => keymap.toggleHelp()},
            // Interface scale: Cmd/Ctrl + = - 0, shared with the
            // invoicer (`#ui/keys/zoomBindings.ts` says why they are `always`).
            ...zoomBindings("Global"),
            {keys: "g j", label: "Go to Journal", group: "Navigation", run: to("/")},
            {keys: "g c", label: "Go to Reconcile", group: "Navigation", run: to("/reconcile")},
            {keys: "g r", label: "Go to Reports", group: "Navigation", run: to("/reports")},
            {keys: "g h", label: "Go to Holdings", group: "Navigation", run: to("/holdings")},
            {
                keys: "g i",
                label: "Go to Imports",
                group: "Navigation",
                run: to("/imports"),
                // Mirrors the nav item, which is hidden on an engine with no
                // `/api/rules` route, and in the iOS app, which has no Imports.
                // A hidden destination should not be reachable.
                enabled: () => rulesStore.available && !isNative(),
            },
            {keys: "g b", label: "Go to Budget", group: "Navigation", run: to("/budget")},
            {keys: "g p", label: "Go to Projections", group: "Navigation", run: to("/projections")},
            // `g ,` and Cmd/Ctrl+, (the desktop menu's Settings… key too).
            ...settingsBindings(goToSettings),
            // The assistant: absent unless the engine says it is on.
            ...assistantBindings({
                enabled: () => assistantStatus.enabled,
                onFullView: () => page.url.pathname === resolve("/assistant"),
                togglePanel: () => assistantChat.togglePanel(),
                focusInput: () => assistantChat.requestFocus(),
                openFullView: () => {
                    assistantChat.closePanel();
                    to("/assistant")();
                    assistantChat.requestFocus();
                },
            }),
        ],
    };
}
