// What is typed in the app and not saved, so that Lock Books can ask about it
// first. Each editor says so for as long as it is on screen.
//
// A plain list, not `$state`: it is written from effects and read when
// somebody locks, never while drawing.

/** One thing being edited. */
export interface Unsaved {
    /** In the user's words, to go in a list: "the invoice". */
    readonly what: string;
    readonly dirty: () => boolean;
    /** Save it, and say whether that worked. Without one the user goes back to save it. */
    readonly save?: () => Promise<boolean>;
    /** Forget it: the books it is in are locked now. */
    readonly discard?: () => void;
}

const held: Unsaved[] = [];

/** Ask about `edit` before locking, until the returned function is called. */
export function holdUnsaved(edit: Unsaved): () => void {
    held.push(edit);
    return () => {
        const at = held.indexOf(edit);
        if (at !== -1) held.splice(at, 1);
    };
}

/** What would be lost now. */
export function unsavedNow(): readonly Unsaved[] {
    return held.filter((edit) => edit.dirty());
}
