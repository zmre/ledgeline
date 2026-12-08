// How the reader is moving through the page (plan 58 D2): the focus ring on
// a block or chart is drawn only during keyboard navigation, the same way
// for every block. `html[data-lr-nav="keys"]` turns it on (widget.css); the
// last input decides, and the SPA says which when it moves the focus itself
// (j/k, or the block a write just made).

const MODIFIERS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock"]);

/** Mark the page as navigated by keyboard (`keys`) or by pointer. */
export function setNavigation(doc: Document, keys: boolean): void {
    doc.documentElement.dataset.lrNav = keys ? "keys" : "pointer";
}

/** Follow the reader's own input on the page: keys turn the ring on, the pointer off. */
export function trackNavigation(win: Window): void {
    const doc = win.document;
    win.addEventListener(
        "keydown",
        (event) => {
            if (!MODIFIERS.has(event.key)) setNavigation(doc, true);
        },
        {capture: true}
    );
    win.addEventListener("pointerdown", () => setNavigation(doc, false), {capture: true});
}
