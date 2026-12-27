// Reporter's action registry: every action has a keyboard path.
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
// MERGE SEAM (track): "Metrics" and "Accounts" groups.
export const REPORTER_KEY_GROUPS = ["Global", "Go to", "Report", "Block", "Export", "Metrics", "Accounts"] as const;
export type ReporterKeyGroup = (typeof REPORTER_KEY_GROUPS)[number];

/**
 * Where an action applies: everywhere, while a report is shown, or in the
 * Track area. Report and Track are never shown together, so one key may
 * mean a thing in each (`y`: copy the command, or log for yesterday).
 */
// MERGE SEAM (track): the "track" scope.
export type ActionScope = "global" | "report" | "track";

/** Scopes whose keys are live at the same time (keys must be unique within each). */
export const ACTIVE_TOGETHER: readonly (readonly ActionScope[])[] = [
    ["global", "report"],
    ["global", "track"],
];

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
    /** Also fires while typing in a field (the assistant's key closes the panel from its own input). */
    fields?: boolean;
    /** It writes to the books: a held key logs once, not once per auto-repeat. */
    writes?: boolean;
}

export const ACTIONS = [
    // Global
    {id: "help", label: "Show keyboard shortcuts", group: "Global", scope: "global", keys: ["?"]},
    {id: "palette", label: "Open the command palette", group: "Global", scope: "global", keys: ["mod+P"], palette: false},
    {id: "chooser", label: "Find a report", group: "Global", scope: "global", keys: ["/", "mod+k"]},
    {id: "open-folder", label: "Open folder…", group: "Global", scope: "global", keys: ["mod+o"]},
    // MERGE SEAM (samples): palette and File menu.
    {id: "open-sample", label: "Open sample…", group: "Global", scope: "global", keys: []},
    // MERGE SEAM (shell): the top bar's actions. "Open in
    // Ledgeline" is gone; Settings is a page with Accounts in it.
    {id: "settings", label: "Settings", group: "Global", scope: "global", keys: ["mod+,"]},
    {id: "browse", label: "Browse reports", group: "Global", scope: "global", keys: ["b"]},
    {id: "toggle-chrome", label: "Hide or show the bars", group: "Global", scope: "global", keys: ["mod+."], fields: true},
    {id: "problems", label: "Show problems", group: "Global", scope: "global", keys: ["g p"]},
    {id: "prev-report", label: "Previous report in the folder", group: "Go to", scope: "global", keys: ["H"]},
    {id: "next-report", label: "Next report in the folder", group: "Go to", scope: "global", keys: ["L"]},
    {id: "go-reports", label: "Go to Reports", group: "Go to", scope: "global", keys: ["g r"]},
    {id: "go-metrics", label: "Go to Metrics", group: "Go to", scope: "global", keys: ["g m"]},
    {id: "go-accounts", label: "Go to Settings → Accounts", group: "Go to", scope: "global", keys: ["g a"]},
    // MERGE SEAM (editor): the block editor's actions.
    {id: "new-report", label: "New report…", group: "Global", scope: "global", keys: ["mod+n"]},
    // MERGE SEAM (track): Track's global actions. MERGE SEAM (shell): `g t` / `g a`
    // became the shell's `go-metrics` / `go-accounts` (above).
    // MERGE SEAM (metrics): quick log moves from `l` to `q`; `⌘⌥1`–`⌘⌥0` pick a favourite from anywhere.
    {id: "quick-log", label: "Quick log", group: "Global", scope: "global", keys: ["q", "mod+l"]},
    // The quick logger opened as a full entry (`Tab` from its line does the same).
    {id: "full-entry", label: "Full entry", group: "Global", scope: "global", keys: ["Q"]},
    {
        id: "quick-log-slot",
        label: "Quick log favourite 1–0",
        group: "Global",
        scope: "global",
        keys: ["mod+alt+1", "mod+alt+2", "mod+alt+3", "mod+alt+4", "mod+alt+5", "mod+alt+6", "mod+alt+7", "mod+alt+8", "mod+alt+9", "mod+alt+0"],
        palette: false,
        fields: true,
    },
    // MERGE SEAM (sync): Ledgeline's sync, run from Reporter (the top bar's button).
    {id: "sync-now", label: "Sync now", group: "Global", scope: "global", keys: ["mod+S"], writes: true},
    // MERGE SEAM (assistant): the assistant's action, promoted from PLANNED_ACTIONS.
    {id: "assistant", label: "Open the assistant", group: "Global", scope: "global", keys: ["mod+j"], fields: true},
    // Report
    {id: "next-block", label: "Next block", group: "Report", scope: "report", keys: ["j"]},
    {id: "prev-block", label: "Previous block", group: "Report", scope: "report", keys: ["k"]},
    {id: "half-down", label: "Scroll half a page down", group: "Report", scope: "report", keys: ["ctrl+d"]},
    {id: "half-up", label: "Scroll half a page up", group: "Report", scope: "report", keys: ["ctrl+u"]},
    {id: "page-down", label: "Scroll a page down", group: "Report", scope: "report", keys: ["ctrl+f"]},
    {id: "page-up", label: "Scroll a page up", group: "Report", scope: "report", keys: ["ctrl+b"]},
    {id: "top", label: "Go to the top", group: "Report", scope: "report", keys: ["g g"]},
    {id: "bottom", label: "Go to the bottom", group: "Report", scope: "report", keys: ["G"]},
    {id: "cycle-view", label: "Next view (dashboard, document, slides)", group: "Report", scope: "report", keys: ["v"]},
    {id: "view-document", label: "Show as a document", group: "Report", scope: "report", keys: []},
    {id: "view-dashboard", label: "Show as a dashboard", group: "Report", scope: "report", keys: []},
    {id: "view-slides", label: "Show as slides", group: "Report", scope: "report", keys: []},
    {id: "present", label: "Present as slides", group: "Report", scope: "report", keys: ["p"]},
    // MERGE SEAM (shell): slides play at once and Escape leaves them.
    {id: "leave-slides", label: "Leave the slides", group: "Report", scope: "report", keys: ["Escape"]},
    // MERGE SEAM (app fixes): slides advance on their own; `a` is free in Reveal (its autoslide key, unused here).
    {id: "slides-play", label: "Play or pause the slides", group: "Report", scope: "report", keys: ["a"]},
    // Block
    {id: "expand", label: "Expand the block", group: "Block", scope: "report", keys: ["f"]},
    {id: "copy-command", label: "Copy the hledger command", group: "Block", scope: "report", keys: ["y"]},
    // MERGE SEAM (editor): block and report editing.
    {id: "edit-block", label: "Edit the block", group: "Block", scope: "report", keys: ["e"]},
    {id: "new-block", label: "Add a block at the end", group: "Block", scope: "report", keys: ["n"]},
    {id: "move-block-up", label: "Move the block up", group: "Block", scope: "report", keys: ["alt+ArrowUp"]},
    {id: "move-block-down", label: "Move the block down", group: "Block", scope: "report", keys: ["alt+ArrowDown"]},
    {id: "delete-block", label: "Delete the block", group: "Block", scope: "report", keys: ["mod+Backspace"]},
    {id: "edit-source", label: "Edit the report's markdown", group: "Report", scope: "report", keys: ["E"]},
    {id: "refresh-snapshots", label: "Refresh snapshots", group: "Report", scope: "report", keys: ["R"]},
    {id: "duplicate-report", label: "Duplicate the report", group: "Report", scope: "report", keys: []},
    // MERGE SEAM (authoring): the shell's Reports bar finds these by id.
    {id: "report.rename", label: "Rename or move the report…", group: "Report", scope: "report", keys: []},
    {id: "choose-journals", label: "Choose the report's journals…", group: "Report", scope: "report", keys: []},
    // MERGE SEAM (layout): the dashboard layout editor (the options bar shows it by id).
    {id: "report.layout", label: "Layout", group: "Report", scope: "report", keys: []},
    // Export
    {id: "blocks-menu", label: "Blocks menu", group: "Block", scope: "report", keys: []},
    {id: "export-menu", label: "Export…", group: "Export", scope: "report", keys: ["mod+e"], palette: false},
    {id: "export-pdf", label: "Export as PDF", group: "Export", scope: "report", keys: []},
    {id: "export-xlsx", label: "Export as Excel", group: "Export", scope: "report", keys: []},
    // MERGE SEAM (track): the Track area.
    // MERGE SEAM (metrics): Metrics keys: hjkl by screen position, 1–9
    // in reading order, o/Enter detail, f the filter, s the sort; the
    // Today/Yesterday keys are gone (the date lives in the quick logger).
    {id: "track-card", label: "Focus tracker card 1–9", group: "Metrics", scope: "track", keys: ["1", "2", "3", "4", "5", "6", "7", "8", "9"], palette: false},
    {id: "track-left", label: "Card to the left", group: "Metrics", scope: "track", keys: ["h"], palette: false},
    {id: "track-down", label: "Card below", group: "Metrics", scope: "track", keys: ["j"], palette: false},
    {id: "track-up", label: "Card above", group: "Metrics", scope: "track", keys: ["k"], palette: false},
    {id: "track-right", label: "Card to the right", group: "Metrics", scope: "track", keys: ["l"], palette: false},
    {id: "track-filter", label: "Filter trackers", group: "Metrics", scope: "track", keys: ["f"]},
    {id: "track-sort", label: "Change the sort order", group: "Metrics", scope: "track", keys: ["s"]},
    {id: "track-check", label: "Check off", group: "Metrics", scope: "track", keys: [" "], writes: true},
    {id: "track-input", label: "Type a value to log", group: "Metrics", scope: "track", keys: ["i"]},
    {id: "track-undo", label: "Undo the last entry", group: "Metrics", scope: "track", keys: ["mod+z"], writes: true},
    {id: "track-detail", label: "Open tracker detail", group: "Metrics", scope: "track", keys: ["o", "Enter"]},
    {id: "track-new", label: "New tracker", group: "Metrics", scope: "track", keys: ["N"]},
    {id: "track-back", label: "Back to Metrics", group: "Metrics", scope: "track", keys: ["Escape"]},
    {id: "track-day", label: "Show by day", group: "Metrics", scope: "track", keys: ["D"]},
    {id: "track-week", label: "Show by week", group: "Metrics", scope: "track", keys: ["W"]},
    {id: "track-month", label: "Show by month", group: "Metrics", scope: "track", keys: ["M"]},
    {id: "track-year", label: "Show by year", group: "Metrics", scope: "track", keys: ["Y"]},
    {id: "track-goal", label: "Set a goal", group: "Metrics", scope: "track", keys: ["G"]},
    {id: "track-save-report", label: "Save as report", group: "Metrics", scope: "track", keys: ["S"]},
    // Tag one of the detail's recent entries `template:NAME`.
    {id: "track-use-template", label: "Use an entry as a template…", group: "Metrics", scope: "track", keys: ["T"]},
] as const satisfies readonly ActionDef[];

export type ActionId = (typeof ACTIONS)[number]["id"];

/**
 * The actions the desktop app's menus run (`ledgeline-reporter:action`
 * events, `detail` = the id), so a menu, its accelerator, the keys and the
 * palette share one registration. The menu's accelerators are these actions'
 * keys: mod+, settings, mod+e export (the menu exports a PDF; the SPA's key
 * opens the export menu).
 */
export const MENU_ACTIONS: readonly ActionId[] = ["settings", "export-pdf", "export-xlsx"];

/** The menu event's name. */
export const MENU_EVENT = "ledgeline-reporter:action";

/** The action a menu event asks for, if it is one the menus may run. */
export function menuAction(detail: unknown): ActionId | null {
    return typeof detail === "string" && (MENU_ACTIONS as readonly string[]).includes(detail) ? (detail as ActionId) : null;
}

/**
 * Actions not built yet, with the keys they will take. Not
 * built, not bound, not shown: listed so no built action takes their keys.
 */
export const PLANNED_ACTIONS: readonly {id: string; label: string; phase: string; keys: readonly string[]}[] = [
    // MERGE SEAM (assistant): "assistant" (mod+j) is built now, in ACTIONS.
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
    /** `keys`: the binding that fired (`"3"` for `track-card`); none from a button or the palette. */
    run: (keys?: string) => void;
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
                ...(def.fields === true ? {fields: true} : {}),
                ...(def.writes === true ? {once: true} : {}),
                enabled: () => isEnabled(lookup, id),
                run: () => lookup(id)?.run(keys),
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
