// Moving between the shell's places (plan 58 U1, U2): the two tabs share the
// root route (`?tab=`), Settings is its own page.
import {goto} from "$app/navigation";
import {resolve} from "$app/paths";
import {tabQuery, type Tab} from "./shell.js";

/** The URL of `tab` with `params`. */
export function tabHref(tab: Tab, params: Record<string, string> = {}): string {
    return `${resolve("/")}${tabQuery(tab, params)}`;
}

/** Go to `tab` with `params`. */
export function goTab(tab: Tab, params: Record<string, string> = {}): void {
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- tabHref resolve()s the path; only the query is added
    void goto(tabHref(tab, params));
}

/** The Settings sections. */
export type SettingsSection = "general" | "accounts" | "assistant";

/** The URL of Settings, on `section`. */
export function settingsHref(section: SettingsSection = "general"): string {
    return section === "general" ? resolve("/settings") : `${resolve("/settings")}?section=${section}`;
}

export function goSettings(section: SettingsSection = "general"): void {
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- settingsHref resolve()s the path; only the query is added
    void goto(settingsHref(section));
}
