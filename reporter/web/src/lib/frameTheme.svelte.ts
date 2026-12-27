// The report frame's theme, kept in step with the app's.
import {systemPrefersDark} from "#ui/theme/appearance.svelte.js";
import type {ReporterApp} from "./app.svelte.js";
import {postToFrame} from "./frame.js";

/**
 * Tell the frame the theme at once when it changes (its page picks it up on
 * reload), and again when the system switches between light and dark: the
 * page resolves the theme only when told. Call during init.
 */
export function followTheme(app: ReporterApp, prefs: {readonly theme: string}): void {
    $effect(() => {
        const theme = prefs.theme;
        void systemPrefersDark();
        postToFrame(app.frame, {lr: 1, type: "theme", theme});
    });
}
