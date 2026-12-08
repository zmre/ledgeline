// Talking to the report frame (plan 57 §7.1): keys the widget forwards are
// replayed into the SPA's keymap, and the SPA's answers go back as messages.
import {steps} from "#ui/keys/chord.js";
import {ACTIONS, type ActionDef} from "./keys/actions.js";
import type {HostMessage, KeyMessage} from "./protocol.js";

/** A keydown the keymap can handle, rebuilt from a forwarded key. */
export function keyEventFrom(message: KeyMessage): KeyboardEvent {
    return new KeyboardEvent("keydown", {
        key: message.key,
        code: message.code,
        ctrlKey: message.ctrl,
        metaKey: message.meta,
        altKey: message.alt,
        shiftKey: message.shift,
        cancelable: true,
        bubbles: false,
    });
}

/**
 * Every key token an action's keys start with, plus the steps of chords:
 * the widget stops the page from also acting on these (MBR's own handlers,
 * the browser's find for Ctrl+F).
 */
// MERGE SEAM (track): Track's keys (space, Enter, digits) are never live over a report.
export function claimedKeys(actions: readonly ActionDef[] = (ACTIONS as readonly ActionDef[]).filter((a) => a.scope !== "track"), mac?: boolean): string[] {
    const tokens = new Set<string>();
    for (const action of actions) for (const keys of action.keys) for (const step of steps(keys, mac)) tokens.add(step);
    return [...tokens].sort();
}

/** Post `message` into `frame`, same-origin only. */
export function postToFrame(frame: HTMLIFrameElement | null, message: HostMessage): void {
    const target = frame?.contentWindow;
    if (target === null || target === undefined) return;
    target.postMessage(message, window.location.origin);
}
