// Books in a protected file: the shared store (packages/ui/src/lockedBooks)
// over this app's engine and pages. The layout mounts its layer and padlock.

import {resolve} from "$app/paths";
import {refreshEverything} from "#lib/stores/refreshAll.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {isNative} from "#ui/native/detect.js";
import {LockedBooks} from "#ui/lockedBooks/store.svelte.js";

export const UNLOCK_PAGE = resolve("/unlock");

export const lockedBooks = new LockedBooks({
    base: () => (isNative() ? null : settings.serverUrl),
    home: resolve("/"),
    unlockPage: UNLOCK_PAGE,
    // What is typed on the page that was up stays: an unsaved form's resource
    // isn't read again.
    refresh: () => void refreshEverything(),
});
