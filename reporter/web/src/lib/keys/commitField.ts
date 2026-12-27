// The editors' text fields commit on `change`, which a browser fires when
// the field loses focus. A shortcut leaves the focus where it is, so Save and
// Escape would act on the draft without what was just typed.

/** Commit the field being typed in, as leaving it would, and keep the focus there. */
export function commitField(): void {
    // No page in a store's unit test.
    if (typeof document === "undefined") return;
    const field = document.activeElement;
    if (!(field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)) return;
    field.blur();
    if (field.isConnected) field.focus({preventScroll: true});
}
