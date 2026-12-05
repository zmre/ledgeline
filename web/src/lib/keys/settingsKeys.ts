// The ways to Settings that are not a click: `g ,`, the platform's own
// Preferences key (Cmd+, on macOS and iPadOS, Ctrl+, elsewhere), and the
// desktop app's Settings… menu item, which arrives as a `ledgeline:settings`
// event on `window` (`crates/ledgeline-server/src/gui.rs`).
//
// Kept out of `navBindings.ts`, which imports `$app/*`, so the node and jsdom
// test projects can exercise it with no SvelteKit around it.
//
// Which route a Cmd+, press takes, per platform:
// - macOS app: WKWebView offers the key to the page first; the keymap takes it
//   and `preventDefault`s it, so the menu item fires only when clicked (or
//   when a modal overlay leaves the key unhandled, as with the menu's Back).
// - iOS/iPadOS: there is no native key command, so the web view gets the key.
// - Windows app: the menu's accelerator table takes Ctrl+, before the page.
// - Linux app: the menu takes it while the menu bar shows; hidden (the
//   default), the page does.
// - A browser: the page; no browser binds Ctrl+, or Cmd+, to anything a page
//   can see.
// Either way the result is one navigation, and navigating to where you
// already are is a no-op, so no de-dupe is needed (unlike zoom).

import type {Binding} from "#ui/keys/types.js";

/** The desktop menu's event name. Public on `window`, so its detail is ignored. */
export const SETTINGS_EVENT = "ledgeline:settings";

/** `g ,` and Cmd/Ctrl+, , both running `open`, under Navigation on the `?` sheet. */
export function settingsBindings(open: () => void): Binding[] {
    return [
        // `g ,` as in the invoicer.
        {keys: "g ,", label: "Go to Settings", group: "Navigation", run: open},
        // `fields`: like the menu's key equivalent it works while typing, since
        // Cmd+, types nothing; unlike zoom, an open dialog still blinds it.
        {keys: "mod+,", label: "Go to Settings", group: "Navigation", run: open, fields: true},
    ];
}

/**
 * Listen for the desktop menu's `ledgeline:settings` on `target`. Returns the
 * teardown, so it slots straight into an `$effect`.
 */
export function listenForMenuSettings(open: () => void, target: Pick<Window, "addEventListener" | "removeEventListener"> = window): () => void {
    const onSettings = (): void => open();
    target.addEventListener(SETTINGS_EVENT, onSettings);
    return () => target.removeEventListener(SETTINGS_EVENT, onSettings);
}
