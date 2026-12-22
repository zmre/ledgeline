// The invoicer's half of the iOS app's native bar (over Ledgeline's
// bridge in #ui/native/bridge.svelte.ts). In the app the sidebar (and the
// narrow top bar it becomes) is collapsed, and its contents move to the
// native bar's hamburger menu:
//
//   - the sections: the sidebar's own links, in its order, with ids the
//     Swift side knows (apple/ios/Invoicer/InvoicerSections.swift; the
//     contract test checks every one), Settings last;
//   - the New menu's choices, as actions at the top of the page's own;
//   - the time tracker's lamp, as one action that opens Track.
//
// Pure: the root layout hands in what the sidebar is drawn from (lib/nav.ts)
// and a router hook, so the node tests can call all of it.

import type {NativeAction, NativeSection} from "#ui/native/bridge.svelte.js";
import type {SidebarGroup, SidebarLink} from "#lib/nav.js";
import type {TrackState} from "#lib/time/types.js";

/**
 * Every section the invoicer's menu can show, in menu order. These ARE the
 * sidebar's link ids (lib/nav.ts), so a section is simply a sidebar link
 * whose id is listed here. Time accounts is one: no Time page links to it,
 * so without the sidebar it would be unreachable. Spelled out in Swift too:
 * change both together.
 */
export const INVOICER_SECTION_IDS = [
    "home",
    "invoices",
    "to-bill",
    "time",
    "customers",
    "catalog",
    "snippets",
    "templates",
    "time-accounts",
    "settings",
] as const;
export type InvoicerSectionId = (typeof INVOICER_SECTION_IDS)[number];

export function isInvoicerSectionId(id: string): id is InvoicerSectionId {
    return (INVOICER_SECTION_IDS as readonly string[]).includes(id);
}

/** A menu section with the sidebar link's resolved path, for `navigate`. */
export interface InvoicerSection extends NativeSection {
    id: InvoicerSectionId;
    href: string;
}

/** Every link the sidebar shows, in its order: the main ones, each group's, then Settings. */
function sidebarOrder(links: readonly SidebarLink[], groups: readonly SidebarGroup[], settings: SidebarLink | null): SidebarLink[] {
    return [...links, ...groups.flatMap((g) => g.links), ...(settings === null ? [] : [settings])];
}

/**
 * The menu's sections: exactly the sidebar's links that are sections, so the
 * two never disagree on what is offered (To bill and Time included, whenever
 * the sidebar shows them). The first id wins should one repeat.
 */
export function nativeSections(links: readonly SidebarLink[], groups: readonly SidebarGroup[], settings: SidebarLink | null): InvoicerSection[] {
    const out: InvoicerSection[] = [];
    for (const link of sidebarOrder(links, groups, settings)) {
        const id = link.id;
        if (!isInvoicerSectionId(id) || out.some((s) => s.id === id)) continue;
        out.push({id, label: link.label, active: link.active, href: link.href});
    }
    return out;
}

/**
 * The native bar's title: the current sidebar link's name (a section, or
 * one that is not), else `fallback` (the page's own
 * name, for pages outside every section: New invoice, a note).
 */
export function nativeTitle(links: readonly SidebarLink[], groups: readonly SidebarGroup[], settings: SidebarLink | null, fallback: string): string {
    return sidebarOrder(links, groups, settings).find((l) => l.active)?.label ?? fallback;
}

// ---------------------------------------------------------------------------
// Actions

/** The New menu's choices come first, before the page's own (order 0). */
export const NEW_ACTION_ORDER = -20;
/**
 * A page that makes one of those things in place (the catalog's New item)
 * registers it under the same id with this order: the first of a repeated id
 * wins, so the page's own runs instead of the menu's link to the page.
 */
export const PAGE_NEW_ORDER = -30;
/** A running timer heads the menu, as the lamp heads the sidebar. */
export const RUNNING_TIMER_ORDER = -40;

/**
 * One of the New menu's choices: NewMenu.svelte's `NewChoice`, restated
 * because `tsc` can't read a type out of a `.svelte` module.
 */
export interface NewChoice {
    id: string;
    label: string;
    href: string;
    /** Done instead of following `href` (Start timer… opens the tracker's panel). */
    run?: () => void;
}

/** The SF Symbol for each New choice (lib/components/NewMenu's ids); none for one not listed. */
const NEW_ICONS: Record<string, string> = {
    invoice: "doc.badge.plus",
    "deposit-invoice": "banknote",
    customer: "person.badge.plus",
    "catalog-item": "shippingbox",
    snippet: "text.badge.plus",
    template: "doc.richtext",
    "start-timer": "stopwatch",
    "log-time": "plus.circle",
    "bill-time": "clock.badge.checkmark",
};

/** The time choices, which make no new thing: their action ids are their own. */
const TIME_CHOICES: ReadonlySet<string> = new Set(["start-timer", "log-time", "bill-time"]);

/** A New choice's action id: `new-<choice>` (`new-invoice`, …), except the time choices (`start-timer`, `log-time`, `bill-time`). */
export function newActionId(choiceId: string): string {
    return TIME_CHOICES.has(choiceId) ? choiceId : `new-${choiceId}`;
}

/** The New menu's choices as menu actions; `go` follows a choice's (resolved) link, unless the choice runs instead. */
export function newMenuActions(choices: readonly NewChoice[], go: (href: string) => void): NativeAction[] {
    return choices.map((choice) => {
        const icon = NEW_ICONS[choice.id];
        return {id: newActionId(choice.id), label: choice.label, ...(icon === undefined ? {} : {icon}), run: choice.run ?? (() => go(choice.href))};
    });
}

/** The time tracker's lamp's action id. */
export const TRACKER_ACTION = "time-tracker";

/**
 * The lamp, as one action that opens Track (the lamp's panel, with its
 * slots, needs the sidebar the app hides). Its label says what the lamp
 * says, minus the live elapsed time (which would re-post the menu every
 * second). Null while the tracker's state is unknown, when the lamp shows
 * nothing either.
 */
export function trackerAction(state: TrackState | null, open: () => void): NativeAction | null {
    if (state === null) return null;
    const label = !state.configured ? "Set up time tracking" : state.running !== null ? `Timer: ${state.running.label} running` : "Time tracker";
    return {id: TRACKER_ACTION, label, icon: state.running !== null ? "timer" : "stopwatch", run: open};
}
