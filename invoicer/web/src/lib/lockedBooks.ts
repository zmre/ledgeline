// Books in a protected file: the shared store (packages/ui/src/lockedBooks)
// over this app's pages. The layout mounts its layer and padlock.

import {resolve} from "$app/paths";
import {LockedBooks} from "#ui/lockedBooks/store.svelte.js";
import {isNative} from "#ui/native/detect.js";
import {noteChange} from "./changes.svelte.js";

export const UNLOCK_PAGE = resolve("/unlock");

export const lockedBooks = new LockedBooks({
    // The engine serves this page: same origin, so "".
    base: () => (isNative() ? null : ""),
    home: resolve("/"),
    unlockPage: UNLOCK_PAGE,
    refresh: () => noteChange([]),
});
