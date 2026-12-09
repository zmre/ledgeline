// Which keydowns in a report frame go to the SPA (plan 57 §7.1: in a report
// frame Reporter owns every key). Typing in a field, MBR's open panels and
// Reveal's slide keys stay on the page; chart arrow keys are the widget's.

export interface KeyTarget {
    tagName?: string;
    isContentEditable?: boolean;
    closest?: (selector: string) => unknown;
}

const EDITABLE = new Set(["INPUT", "TEXTAREA", "SELECT"]);

/** Whether `target` is somewhere the user types. */
export function isEditable(target: KeyTarget | null): boolean {
    if (target === null) return false;
    if (target.isContentEditable === true) return true;
    return target.tagName !== undefined && EDITABLE.has(target.tagName.toUpperCase());
}

/** Whether MBR has a panel open that owns its keys (search, a dialog). */
export function inMbrPanel(target: KeyTarget | null): boolean {
    const closest = target?.closest;
    if (typeof closest !== "function") return false;
    return closest.call(target, "dialog[open], [role=dialog], mbr-search, .mbr-search-panel") !== null;
}

export interface KeyEventLike {
    key: string;
    ctrlKey: boolean;
    metaKey: boolean;
    altKey: boolean;
    shiftKey: boolean;
    isComposing?: boolean;
}

/** Modifier keys alone are never forwarded. */
const MODIFIERS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock", "Dead", "Unidentified"]);

/**
 * Whether a keydown goes to the SPA. `inChart`: focus is on a chart, whose
 * arrow keys, Home/End, Enter and Escape the widget handles. `revealActive`:
 * slides are playing, and Reveal keeps its keys, but Escape: the app takes
 * it to leave the slides (plan 58 U8, `leave-slides`).
 */
export function forwards(event: KeyEventLike, target: KeyTarget | null, opts: {inChart: boolean; revealActive: boolean}): boolean {
    if (event.isComposing === true || MODIFIERS.has(event.key)) return false;
    if (isEditable(target) || inMbrPanel(target)) return false;
    const bare = !event.ctrlKey && !event.metaKey && !event.altKey;
    if (opts.inChart && bare && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "Enter", "Escape"].includes(event.key)) return false;
    if (
        opts.revealActive &&
        bare &&
        ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", " ", "PageUp", "PageDown", "Home", "End", "n", "p", "f", "o", "b", "."].includes(event.key)
    ) {
        return false;
    }
    return true;
}

/** The claim token for a key: packages/ui's own chord spelling, so the SPA's claim list matches. */
export {chordToken as claimToken} from "#ui/keys/chord.js";
