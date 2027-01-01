// Books in a protected file: the shared store (packages/ui/src/lockedBooks)
// over this app's pages. The layout mounts its layer; the top bar, its padlock.

import {resolve} from "$app/paths";
import {LockedBooks} from "#ui/lockedBooks/store.svelte.js";
import {isNative} from "#ui/native/detect.js";
import {app} from "./app.svelte.js";
import {track} from "./track/store.svelte.js";

export const UNLOCK_PAGE = resolve("/unlock");

export const lockedBooks = new LockedBooks({
    // The engine serves this page: same origin, so "".
    base: () => (isNative() ? null : ""),
    home: resolve("/"),
    unlockPage: UNLOCK_PAGE,
    refresh: () => {
        app.onChange([]);
        track.onChange([]);
    },
});
