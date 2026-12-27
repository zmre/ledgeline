// A checkbox whose change is written somewhere that may refuse it.

import type {Attachment} from "svelte/attachments";

/**
 * Keeps a one-way `checked={stored}` box on the stored value once a write is
 * over: `{@attach storedChecked(stored, busy)}`. The click has already flipped
 * the box, and Svelte sets `checked` again only when `stored` changes, so a
 * refused write would otherwise leave the box showing what was not saved.
 */
export function storedChecked(stored: boolean, busy: boolean): Attachment<HTMLInputElement> {
    return (box) => {
        if (!busy) box.checked = stored;
    };
}
