// Reporter's action registry (plan 57 §7.1: every action has a keyboard path).
//
// Each action is declared ONCE here, as data: its label, its help-sheet
// group, its keys and where it applies. That one declaration feeds the `?`
// sheet (through the keymap layers built from it), the command palette, and
// every button's label and tooltip (`ActionButton`). What an action DOES is
// supplied at run time by the component that owns it (`provideActions`), so
// an action with no handler mounted is simply off: it neither fires nor shows.
//
// Pure data and pure functions: the contract test reads this file without a
// DOM. Later phases' actions are reserved in `PLANNED_ACTIONS` with their keys,
// so nothing built now takes a key they need.

import {PRIORITY, type Binding, type Layer} from "#ui/keys/types.js";

/** The help sheet's sections, in order. */
export const REPORTER_KEY_GROUPS = ["Global", "Go to", "Report", "Block", "Export"] as const;
export type ReporterKeyGroup = (typeof REPORTER_KEY_GROUPS)[number];

/** Where an action applies: everywhere, or while a report is shown. */
export type ActionScope = "global" | "report";

export interface ActionDef {
    id: string;
    /** Imperative, sentence case: the button's label, the palette's row, the `?` row. */
    label: string;
    group: ReporterKeyGroup;
    scope: ActionScope;
    /** Its keys, the first shown in help and tooltips; `[]` for a palette-only action. */
    keys: readonly string[];
    /** Listed in the command palette (default true). */
    palette?: boolean;
}

export const ACTIONS = [
    // Global
    {id: "help", label: "Show keyboard shortcuts", group: "Global", scope: "global", keys: ["?"]},
    {id: "palette", label: "Open the command palette", group: "Global", scope: "global", keys: ["mod+P"], palette: false},
    {id: "chooser", label: "Find a report", group: "Global", scope: "global", keys: ["/", "mod+k"]},
    {id: "open-folder", label: "Open folder…", group: "Global", scope: "global", keys: ["mod+o"]},
    {id: "settings", label: "Appearance settings", group: "Global", scope: "global", keys: ["mod+,"]},
    {id: "open-in-ledgeline", label: "Open in Ledgeline", group: "Global", scope: "global", keys: ["mod+L"]},
    {id: "prev-report", label: "Previous report in the folder", group: "Go to", scope: "global", keys: ["H"]},
    {id: "next-report", label: "Next report in the folder", group: "Go to", scope: "global", keys: ["L"]},
    {id: "go-reports", label: "Go to Reports", group: "Go to", scope: "global", keys: ["g r"]},
    // MERGE SEAM (editor): phase 5's actions.
    {id: "new-report", label: "New report…", group: "Global", scope: "global", keys: ["mod+n"]},
    // Report
    {id: "next-block", label: "Next block", group: "Report", scope: "report", keys: ["j"]},
    {id: "prev-block", label: "Previous block", group: "Report", scope: "report", keys: ["k"]},
    {id: "half-down", label: "Scroll half a page down", group: "Report", scope: "report", keys: ["ctrl+d"]},
    {id: "half-up", label: "Scroll half a page up", group: "Report", scope: "report", keys: ["ctrl+u"]},
    {id: "page-down", label: "Scroll a page down", group: "Report", scope: "report", keys: ["ctrl+f"]},
    {id: "page-up", label: "Scroll a page up", group: "Report", scope: "report", keys: ["ctrl+b"]},
    {id: "top", label: "Go to the top", group: "Report", scope: "report", keys: ["g g"]},
    {id: "bottom", label: "Go to the bottom", group: "Report", scope: "report", keys: ["G"]},
    {id: "cycle-view", label: "Next view (document, dashboard, slides)", group: "Report", scope: "report", keys: ["v"]},
    {id: "view-document", label: "Show as a document", group: "Report", scope: "report", keys: []},
    {id: "view-dashboard", label: "Show as a dashboard", group: "Report", scope: "report", keys: []},
    {id: "view-slides", label: "Show as slides", group: "Report", scope: "report", keys: []},
    {id: "present", label: "Present as slides", group: "Report", scope: "report", keys: ["p"]},
    // Block
    {id: "expand", label: "Expand the block", group: "Block", scope: "report", keys: ["f"]},
    {id: "copy-command", label: "Copy the hledger command", group: "Block", scope: "report", keys: ["y"]},
    // MERGE SEAM (editor): phase 5's block and report editing.
    {id: "edit-block", label: "Edit the block", group: "Block", scope: "report", keys: ["e"]},
    {id: "new-block", label: "New block after this one", group: "Block", scope: "report", keys: ["n"]},
    {id: "move-block-up", label: "Move the block up", group: "Block", scope: "report", keys: ["alt+ArrowUp"]},
    {id: "move-block-down", label: "Move the block down", group: "Block", scope: "report", keys: ["alt+ArrowDown"]},
    {id: "delete-block", label: "Delete the block", group: "Block", scope: "report", keys: ["mod+Backspace"]},
    {id: "edit-source", label: "Edit the report source", group: "Report", scope: "report", keys: ["E"]},
    {id: "refresh-snapshots", label: "Refresh snapshots", group: "Report", scope: "report", keys: ["R"]},
    {id: "duplicate-report", label: "Duplicate the report", group: "Report", scope: "report", keys: []},
    // Export
    {id: "export-menu", label: "Export…", group: "Export", scope: "report", keys: ["mod+e"], palette: false},
    {id: "export-pdf", label: "Export as PDF", group: "Export", scope: "report", keys: []},
    {id: "export-xlsx", label: "Export as Excel", group: "Export", scope: "report", keys: []},
] as const satisfies readonly ActionDef[];

export type ActionId = (typeof ACTIONS)[number]["id"];

/**
 * The actions the desktop app's menus run (`ledgeline-reporter:action`
 * events, `detail` = the id), so a menu, its accelerator, the keys and the
 * palette share one registration. The menu's accelerators are these actions'
 * keys: mod+, settings, mod+e export (the menu exports a PDF; the SPA's key
 * opens the export menu), mod+shift+L open in Ledgeline.
 */
export const MENU_ACTIONS: readonly ActionId[] = ["settings", "export-pdf", "export-xlsx", "open-in-ledgeline"];

/** The menu event's name. */
export const MENU_EVENT = "ledgeline-reporter:action";

/** The action a menu event asks for, if it is one the menus may run. */
export function menuAction(detail: unknown): ActionId | null {
    return typeof detail === "string" && (MENU_ACTIONS as readonly string[]).includes(detail) ? (detail as ActionId) : null;
}

/**
 * Later phases' actions (plan 57 §7.1) with the keys they will take. Not
 * built, not bound, not shown: listed so no phase-4 action takes their keys.
 */
export const PLANNED_ACTIONS: readonly {id: string; label: string; phase: string; keys: readonly string[]}[] = [
    {id: "go-track", label: "Go to Track", phase: "6b", keys: ["g t"]},
    {id: "go-accounts", label: "Go to accounts", phase: "6b", keys: ["g a"]},
    {id: "quick-log", label: "Quick log", phase: "6b", keys: ["l", "mod+l"]},
    {id: "assistant", label: "Open the assistant", phase: "8", keys: ["mod+j"]},
];

const BY_ID = new Map<string, ActionDef>(ACTIONS.map((a) => [a.id, a]));

export function actionDef(id: ActionId): ActionDef {
    const def = BY_ID.get(id);
    if (def === undefined) throw new Error(`unknown action ${id}`);
    return def;
}

export const isActionId = (id: string): id is ActionId => BY_ID.has(id);

/** What a mounted component does for an action. */
export interface ActionHandler {
    run: () => void;
    enabled?: () => boolean;
}

export type HandlerLookup = (id: ActionId) => ActionHandler | undefined;

/** Whether `id` can run now. */
export function isEnabled(lookup: HandlerLookup, id: ActionId): boolean {
    const handler = lookup(id);
    return handler !== undefined && (handler.enabled?.() ?? true);
}

/**
 * The keymap layer for one scope: a binding per key of every action in it,
 * the first key listed in help and the rest fired silently. `lookup` is read
 * at dispatch, so handlers can come and go.
 */
export function scopeLayer(scope: ActionScope, lookup: HandlerLookup): Layer {
    const bindings: Binding[] = [];
    for (const def of ACTIONS as readonly ActionDef[]) {
        if (def.scope !== scope) continue;
        const id = def.id as ActionId;
        def.keys.forEach((keys, index) => {
            bindings.push({
                keys,
                label: def.label,
                group: def.group,
                help: index === 0,
                enabled: () => isEnabled(lookup, id),
                run: () => lookup(id)?.run(),
            });
        });
    }
    return {id: `reporter-${scope}`, priority: scope === "global" ? PRIORITY.app : PRIORITY.page, bindings};
}

/** The palette's rows: every listed action that can run now, with its first key. */
export function paletteRows(lookup: HandlerLookup): {id: ActionId; label: string; group: string; keys: string | null}[] {
    return (ACTIONS as readonly ActionDef[])
        .filter((def) => def.palette !== false && isEnabled(lookup, def.id as ActionId))
        .map((def) => ({id: def.id as ActionId, label: def.label, group: def.group, keys: def.keys[0] ?? null}));
}

/** Palette filtering: every word of `query` appears in the label or group, in any order. */
export function filterRows<T extends {label: string; group: string}>(rows: readonly T[], query: string): T[] {
    const words = query
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "");
    if (words.length === 0) return [...rows];
    return rows.filter((row) => {
        const text = `${row.label} ${row.group}`.toLowerCase();
        return words.every((w) => text.includes(w));
    });
}
