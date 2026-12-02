// Ledgeline's update checker (plan 53 WP4): the shared `UpdateChecker`
// (packages/ui/src/update) over this app's settings store and engine address.
// The layout starts it and mounts its dialogs; Settings → General shows its
// toggle and Check now.

import {settings} from "#lib/stores/settings.svelte.js";
import {isNative} from "#ui/native/detect.js";
import {UpdateChecker} from "#ui/update/checker.svelte.js";

/**
 * Whether this page may ask the engine about updates at all. Never in the iOS
 * app (the App Store updates it, U6). Otherwise only from Ledgeline's own
 * engine: the page it serves itself (`__LEDGELINE_EMBEDDED__`), or a
 * cross-origin one (`just dev`, the e2e harness) that keeps the UI prefs in
 * its files, which hledger-web never does. So a plain hledger-web is never
 * asked for a route it doesn't have.
 */
export function updateCheckReachable(): boolean {
    if (isNative() || typeof window === "undefined") return false;
    const embedded = (window as {__LEDGELINE_EMBEDDED__?: boolean}).__LEDGELINE_EMBEDDED__ === true;
    return embedded || settings.canPinToLedger;
}

export const updates = new UpdateChecker({
    base: () => (updateCheckReachable() ? settings.serverUrl : null),
    prefs: {
        get checkForUpdates() {
            return settings.checkForUpdates;
        },
        setCheckForUpdates: (pref) => settings.setCheckForUpdates(pref),
        setSkippedUpdateVersion: (version) => settings.setSkippedUpdateVersion(version),
    },
    appName: "Ledgeline",
    crate: "ledgeline",
});
