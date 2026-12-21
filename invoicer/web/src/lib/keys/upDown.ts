// j/k beside ↓/↑, for a list whose keys are keymap bindings: the same pair
// Ledgeline's lists bind (packages/ui's accounts list, the holdings tables).
// The `?` sheet lists j and k; the arrows are their alternate spellings. Bare
// keys, so in a field j and k type and the arrows move the caret, as ever;
// and the arrows stay with a radio button or a slider that has the focus,
// which they already drive.
//
// Two more kinds of list take j/k without the keymap: a menu, in its own
// keydown (NewMenu), and a native radio group (`radioStep`). A list with a
// search field (the account picker) keeps j/k for the field and moves with
// the arrows alone.
import type {Binding} from "#ui/keys/types.js";
import type {InvoicerKeyGroup} from "./groups.js";

export interface UpDown {
    group: InvoicerKeyGroup;
    /** The `?` sheet's rows for j and k. */
    next: string;
    previous: string;
    enabled?: () => boolean;
    /** One row down (1) or up (-1). */
    move: (by: 1 | -1) => void;
}

/** Whether the focus is on a control the arrows already drive natively: a radio button (its group) or a slider. */
function arrowsOwned(): boolean {
    const focused = document.activeElement;
    return focused instanceof HTMLInputElement && (focused.type === "radio" || focused.type === "range");
}

/** j and ↓ move down a row, k and ↑ up one. */
export function upDownBindings({group, next, previous, enabled, move}: UpDown): Binding[] {
    const when = enabled === undefined ? {} : {enabled};
    const arrows = {enabled: (): boolean => !arrowsOwned() && (enabled?.() ?? true)};
    const down = (): void => move(1);
    const up = (): void => move(-1);
    return [
        {keys: "j", label: next, group, ...when, run: down},
        {keys: "ArrowDown", label: next, group, help: false, ...arrows, run: down},
        {keys: "k", label: previous, group, ...when, run: up},
        {keys: "ArrowUp", label: previous, group, help: false, ...arrows, run: up},
    ];
}

/**
 * j/k on a focused radio button: the next or previous choice in its group
 * (same name, same form), chosen, wrapping round, as ↓/↑ do. A window
 * keydown listener in the capture phase, so it acts before any list's j/k
 * (the keymap leaves an event already handled alone). A radio without a name
 * has no group, so the arrows don't move from it either, and nor does this.
 */
export function radioStep(event: KeyboardEvent): void {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
    const by = event.key === "j" ? 1 : event.key === "k" ? -1 : 0;
    const from = event.target;
    if (by === 0 || !(from instanceof HTMLInputElement) || from.type !== "radio" || from.name === "") return;
    const scope: ParentNode = from.form ?? from.ownerDocument;
    const group = [...scope.querySelectorAll<HTMLInputElement>('input[type="radio"]')].filter(
        (radio) => radio.name === from.name && radio.form === from.form && !radio.disabled
    );
    const at = group.indexOf(from);
    if (at === -1 || group.length < 2) return;
    event.preventDefault();
    const to = group[(at + by + group.length) % group.length];
    to?.focus();
    // A click checks it and tells `bind:group`, as the arrows' choice does.
    if (to !== undefined && !to.checked) to.click();
}
