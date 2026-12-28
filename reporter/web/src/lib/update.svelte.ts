// Reporter's update checker: the shared `UpdateChecker`
// (packages/ui/src/update) over the shared UI prefs, so an answer given here,
// in Ledgeline or in the Invoicer covers them all. The layout starts it and
// mounts its dialogs; Settings → General shows its toggle and Check now. Never
// in the iOS app, which the App Store updates.
import {isNative} from "#ui/native/detect.js";
import {UpdateChecker} from "#ui/update/checker.svelte.js";
import {app} from "./app.svelte.js";
import {uiPrefs} from "./uiPrefs.svelte.js";

/** A save that failed is said, not thrown: the dialogs and controls have nowhere to show it. */
async function saving(save: Promise<void>): Promise<void> {
    try {
        await save;
    } catch (error) {
        app.say(`The setting wasn't saved: ${error instanceof Error ? error.message : String(error)}`, "error");
    }
}

/** The engine serves this page: same origin, so "". Null (never asked) in the iOS app. */
export const updates = new UpdateChecker({
    base: () => (isNative() ? null : ""),
    prefs: {
        get checkForUpdates() {
            return uiPrefs.checkForUpdates;
        },
        setCheckForUpdates: (pref) => saving(uiPrefs.setCheckForUpdates(pref)),
        setSkippedUpdateVersion: (version) => saving(uiPrefs.setSkippedUpdateVersion(version)),
    },
    appName: "Ledgeline Reporter",
    crate: "ledgeline-reporter",
});
