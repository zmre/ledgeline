// A page's Space and Enter bindings, and a focused button that wants the same
// key. The keymap prevents the browser's own press, and a binding's `enabled`
// can't look at the focus (it isn't reactive, so the answer goes stale), so
// the binding's `run` asks here first.

/**
 * Press the focused button, link, checkbox, radio or fold's summary, as its own
 * key press would have. False when none has the focus, or when it matches `skip`: a
 * control the binding handles itself.
 */
export function activateFocused(skip?: string): boolean {
    const focused = document.activeElement;
    const pressable =
        (focused instanceof HTMLElement && focused.tagName === "SUMMARY") ||
        focused instanceof HTMLButtonElement ||
        (focused instanceof HTMLAnchorElement && focused.hasAttribute("href")) ||
        (focused instanceof HTMLInputElement && (focused.type === "checkbox" || focused.type === "radio"));
    if (!pressable) return false;
    if (skip !== undefined && focused.matches(skip)) return false;
    focused.click();
    return true;
}
