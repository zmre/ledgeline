// Reporter's half of the iOS app's native bar (over the bridge in
// #ui/native/bridge.svelte.ts). In the app the top bar and the Reports bar
// are not drawn; the native bar has the title, and its menu holds what the
// two bars did:
//
//   - the sections: the two tabs and Settings, with ids the Swift side knows
//     (apple/ios/Reporter/ReporterSections.swift; the contract test checks
//     every one);
//   - the open report's actions, each a registered action (lib/keys/actions.ts).
//
// Pure: the root layout hands in where the page is, so the node tests can
// call all of it.
import type {NativeActionInfo, NativeSection} from "#ui/native/bridge.svelte.js";
import type {ActionId} from "#lib/keys/actions.js";
import {TABS, type Tab} from "#lib/shell.js";
import type {View} from "#lib/types.js";
import {VIEW_LABELS} from "#lib/views.js";

/** Every section the menu can show, in menu order. Spelled out in Swift too: change both together. */
export const REPORTER_SECTION_IDS = ["reports", "metrics", "settings"] as const;
export type ReporterSectionId = (typeof REPORTER_SECTION_IDS)[number];

/** Where the page is: a tab, or Settings. */
export type Place = Tab | "settings";

export function nativeSections(place: Place): (NativeSection & {id: ReporterSectionId})[] {
    return [...TABS, {id: "settings" as const, label: "Settings"}].map(({id, label}) => ({id, label, active: id === place}));
}

/** The native bar's title: the open report's or tracker's name, else the section's. */
export function nativeTitle(place: Place, report: string | null, tracker: string | null): string {
    const named = place === "reports" ? report : place === "metrics" ? tracker : null;
    return named ?? nativeSections(place).find((s) => s.active)?.label ?? "Reporter";
}

/** A menu action that runs the registered action `action`. */
export interface NativeMenuEntry extends NativeActionInfo {
    id: ActionId;
}

/** What the menu's actions depend on. */
export interface MenuInput {
    place: Place;
    /** The open report's view, or null with none open. */
    view: View | null;
    /** Problems the drawer lists. */
    problems: number;
    assistant: boolean;
    /** Room to arrange a dashboard's cells: not on an iPhone. */
    wide: boolean;
}

const VIEW_ENTRIES: readonly {view: View; id: ActionId; icon: string}[] = [
    {view: "dashboard", id: "view-dashboard", icon: "square.grid.2x2"},
    {view: "document", id: "view-document", icon: "doc.text"},
    {view: "slides", id: "view-slides", icon: "play.rectangle"},
];

/** The menu's actions, in order. The caller leaves out the ones that can't run now. */
export function menuEntries({place, view, problems, assistant, wide}: MenuInput): NativeMenuEntry[] {
    const report: NativeMenuEntry[] =
        view === null
            ? []
            : [
                  ...VIEW_ENTRIES.filter((v) => v.view !== view).map(({view: v, id, icon}) => ({id, label: `Show as ${VIEW_LABELS[v].toLowerCase()}`, icon})),
                  {id: "new-block", label: "Add block…", icon: "plus.square"},
                  ...(wide ? [{id: "report.layout" as const, label: "Layout…", icon: "rectangle.3.group"}] : []),
                  {id: "edit-source", label: "Edit markdown…", icon: "chevron.left.forwardslash.chevron.right"},
                  {id: "report.rename", label: "Rename or move…", icon: "folder"},
                  {id: "export-pdf", label: "Export as PDF", icon: "square.and.arrow.up"},
                  {id: "export-xlsx", label: "Export as Excel", icon: "tablecells"},
              ];
    return [
        {id: "quick-log", label: "Log…", icon: "square.and.pencil"},
        ...(place === "reports"
            ? [
                  {id: "browse" as const, label: "Browse reports…", icon: "list.bullet"},
                  ...report,
                  {id: "new-report" as const, label: "New report…", icon: "doc.badge.plus"},
              ]
            : []),
        ...(assistant ? [{id: "assistant" as const, label: "Assistant", icon: "bubble.left.and.text.bubble.right"}] : []),
        ...(problems > 0 ? [{id: "problems" as const, label: problems === 1 ? "1 problem" : `${problems} problems`, icon: "exclamationmark.triangle"}] : []),
    ];
}
