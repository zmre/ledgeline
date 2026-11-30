// Escape for keyboards that have none (the iOS/iPadOS apps, plan 51).
//
// Apple's iPad keyboards (Magic Keyboard, Smart Keyboard) have no Esc key, yet
// both SPAs lean on Escape everywhere: closing dialogs, popovers and
// comboboxes, cancelling an edit, disarming a chord. In the app two keys stand
// in for it:
//
// - **⌘.** — the system's own "cancel" shortcut on Apple platforms. Always,
//   even while typing (no field types it).
// - **`** — Patrick's ask: the key where Esc sits on a full keyboard. Only
//   while NOT typing (`isTypingTarget`), so a backtick still types in a field.
//
// The alias re-dispatches a synthetic Escape `keydown` at the key's own
// target, in the capture phase before anything else sees the original. Every
// Escape handler in the apps is a JS listener reading `event.key` (none checks
// `isTrusted`), so they all answer it as they answer a real Esc. A modal
// `<dialog>`'s built-in cancel does not run for a synthetic event, so when no
// listener took the Escape, the topmost open dialog gets the `cancel` event
// and closes as Esc would close it.
//
// Installed by the native bridge (`installNativeBridge`): inert outside the app.

import {isTypingTarget, type TargetLike} from "./target.js";

/** The parts of a keydown the decision reads. */
export interface AliasKey {
    key: string;
    metaKey: boolean;
    ctrlKey: boolean;
    altKey: boolean;
    shiftKey: boolean;
}

/** Whether this keydown stands in for Escape (see the module docs). */
export function isEscapeAlias(event: AliasKey, target: TargetLike | null | undefined): boolean {
    if (event.key === "." && event.metaKey && !event.ctrlKey && !event.altKey) return true;
    if (event.key !== "`" || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return false;
    return !isTypingTarget(target);
}

function asTarget(node: EventTarget | null): (TargetLike & EventTarget) | null {
    return node instanceof Element ? (node as unknown as TargetLike & EventTarget) : null;
}

/**
 * Listens on `win` (capture phase) and turns each alias into an Escape.
 * Returns the cleanup.
 */
export function installEscapeAlias(win: Window = window): () => void {
    // The bridge's node tests hand it a bare object for a window.
    if (typeof win.addEventListener !== "function") return () => {};
    const onKeydown = (event: KeyboardEvent): void => {
        const target = asTarget(event.target) ?? asTarget(win.document.activeElement) ?? win.document.body;
        if (!isEscapeAlias(event, target as TargetLike)) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        const escape = new KeyboardEvent("keydown", {
            key: "Escape",
            code: "Escape",
            bubbles: true,
            cancelable: true,
            composed: true,
        });
        const taken = !target.dispatchEvent(escape);
        if (taken) return;
        const dialogs = Array.from(win.document.querySelectorAll<HTMLDialogElement>("dialog[open]"));
        const top = dialogs.at(-1);
        if (top === undefined || !top.dispatchEvent(new Event("cancel", {cancelable: true}))) return;
        // `close()` everywhere the apps run; jsdom has no dialog methods.
        if (typeof top.close === "function") top.close();
        else top.removeAttribute("open");
    };
    win.addEventListener("keydown", onKeydown, {capture: true});
    return () => win.removeEventListener("keydown", onKeydown, {capture: true});
}
