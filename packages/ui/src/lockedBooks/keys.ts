// Lock Books' keys and the desktop menu's half of it.
import {IS_MAC} from "#ui/keys/chord.js";

/** As the menu shows them. Only a Mac can open protected books so far. */
export const LOCK_KEYS = IS_MAC ? "ctrl+meta+l" : "ctrl+alt+l";

/** What File > Lock Books sends the page (`gui/protected.rs` pins the same name). */
export const LOCK_EVENT = "ledgeline:lock-books";

/** Run `lock` for the desktop menu's Lock Books, until the returned function is called. */
export function listenForMenuLock(lock: () => void, target: Pick<Window, "addEventListener" | "removeEventListener"> = window): () => void {
    target.addEventListener(LOCK_EVENT, lock);
    return () => target.removeEventListener(LOCK_EVENT, lock);
}
