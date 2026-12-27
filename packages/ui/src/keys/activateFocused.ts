// A page's Space and Enter bindings, and a focused button that wants the same
// key. The keymap prevents the browser's own press, and a binding's `enabled`
// can't look at the focus (it isn't reactive, so the answer goes stale), so
// the binding's `run` asks here first.

export interface ActivateOptions {
    /** Only a control inside this element counts. */
    root?: HTMLElement | null;
    /** A selector for controls the binding handles itself. */
    skip?: string;
}

/** Press the focused button, link, checkbox or radio, as its own key press would have. False when none has the focus. */
export function activateFocused({root, skip}: ActivateOptions = {}): boolean {
    const focused = document.activeElement;
    const pressable =
        focused instanceof HTMLButtonElement ||
        (focused instanceof HTMLAnchorElement && focused.hasAttribute("href")) ||
        (focused instanceof HTMLInputElement && (focused.type === "checkbox" || focused.type === "radio"));
    if (!pressable) return false;
    if (root !== undefined && root?.contains(focused) !== true) return false;
    if (skip !== undefined && focused.matches(skip)) return false;
    focused.click();
    return true;
}
