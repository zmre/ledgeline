// The report page's theme (plan 57 N3). The server names the user's theme
// pref in `<meta name="ledgeline-reporter-theme">`; the widget resolves it to
// a variant (a family follows the OS) and sets `<html data-lr-theme>`, which
// widget.css keys every token on. Not `data-theme`: Pico (MBR's CSS) owns that
// attribute. The SPA's `theme` message swaps it live.
import {resolveTheme} from "#ui/theme/resolve.js";

export const THEME_META = "ledgeline-reporter-theme";
export const THEME_ATTRIBUTE = "data-lr-theme";

export function themePref(doc: Document): string {
    return doc.querySelector(`meta[name="${THEME_META}"]`)?.getAttribute("content") ?? "default";
}

/** Apply `pref`; `exporting` prints light (a PDF is paper). */
export function applyTheme(doc: Document, pref: string, prefersDark: boolean, exporting: boolean): string {
    const variant = resolveTheme(pref, exporting ? false : prefersDark);
    const light = exporting && variant.endsWith("-dark") ? resolveTheme(pref.replace(/-dark$/, ""), false) : variant;
    doc.documentElement.setAttribute(THEME_ATTRIBUTE, light);
    return light;
}
