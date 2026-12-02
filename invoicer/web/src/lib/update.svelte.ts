// The invoicer's update checker (plan 53 U12): the shared `UpdateChecker`
// (packages/ui/src/update) over the shared UI prefs, so an answer given here
// or in Ledgeline covers both apps. The layout starts it and mounts its
// dialogs; Settings → Appearance shows its toggle and Check now. Never in the
// iOS app, which the App Store updates (U6).

import {isNative} from "#ui/native/detect.js";
import {UpdateChecker} from "#ui/update/checker.svelte.js";
import {uiPrefs} from "./uiPrefs.svelte.js";

/** The engine serves this page: same origin, so "". Null (never asked) in the iOS app. */
export const updates = new UpdateChecker({
    base: () => (isNative() ? null : ""),
    prefs: uiPrefs,
    appName: "Ledgeline Invoicer",
    crate: "ledgeline-invoicer",
});
