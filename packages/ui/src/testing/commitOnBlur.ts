// jsdom fires `change` only when a test does. A browser fires it when a
// field the user edited loses focus, which is how the editors' fields commit.

/** Fire `change` as an edited field blurs, as a browser does. Returns the undo. */
export function commitOnBlur(): () => void {
    const edited = new Set<EventTarget>();
    const oninput = (event: Event): void => void (event.target !== null && edited.add(event.target));
    const onchange = (event: Event): void => void (event.target !== null && edited.delete(event.target));
    const onblur = (event: Event): void => {
        if (event.target !== null && edited.delete(event.target)) event.target.dispatchEvent(new Event("change", {bubbles: true}));
    };
    document.addEventListener("input", oninput, true);
    document.addEventListener("change", onchange, true);
    document.addEventListener("blur", onblur, true);
    return () => {
        document.removeEventListener("input", oninput, true);
        document.removeEventListener("change", onchange, true);
        document.removeEventListener("blur", onblur, true);
    };
}
