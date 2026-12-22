// The invoicer's native menu, built from what the sidebar is
// built from (lib/nav.ts): the sections in the sidebar's order with the ids
// the Swift side knows, the title per route, the New menu's choices as
// actions (a page's own New winning over the menu's link to it), and the
// tracker's lamp as one action.
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {addActionProvider, currentActions, resetNativeBridge} from "#ui/native/bridge.svelte.js";
import {MESSAGE_HANDLER} from "#ui/native/detect.js";
import {libraryGroup, sectionLinks, type NavHrefs, type NavInput, type SidebarLink} from "#lib/nav.js";
import type {TrackState} from "#lib/time/types.js";
import {
    INVOICER_SECTION_IDS,
    NEW_ACTION_ORDER,
    PAGE_NEW_ORDER,
    newActionId,
    newMenuActions,
    nativeSections,
    nativeTitle,
    trackerAction,
    type NewChoice,
} from "./menu.js";

const hrefs: NavHrefs = {
    home: "/app/",
    invoices: "/app/invoices",
    toBill: "/app/to-bill",
    time: "/app/time",
    timeAccounts: "/app/time/accounts",
    customers: "/app/customers",
    catalog: "/app/catalog",
    snippets: "/app/snippets",
    templates: "/app/templates",
};

/** What the root layout hands the menu for `path`. */
function sidebarAt(path: string): {links: SidebarLink[]; groups: ReturnType<typeof libraryGroup>[]; settings: SidebarLink} {
    const input: NavInput = {path, hrefs, books: null, unbilledCustomers: null};
    return {
        links: sectionLinks(input),
        groups: [libraryGroup(input, false, () => undefined)],
        settings: {id: "settings", href: "/app/settings", label: "Settings", active: path.startsWith("/app/settings")},
    };
}

const sectionsAt = (path: string) => {
    const {links, groups, settings} = sidebarAt(path);
    return nativeSections(links, groups, settings);
};
const titleAt = (path: string, fallback = "Invoicer"): string => {
    const {links, groups, settings} = sidebarAt(path);
    return nativeTitle(links, groups, settings, fallback);
};

describe("UNIT the native menu's sections", () => {
    it("are the sidebar's sections in its order, Settings last, with the contract's ids", () => {
        const sections = sectionsAt("/app/");
        expect(sections.map((s) => s.id)).toEqual([...INVOICER_SECTION_IDS]);
        expect(sections.map((s) => s.label)).toEqual([
            "Home",
            "Invoices",
            "To bill",
            "Time",
            "Customers",
            "Catalog",
            "Snippets",
            "Templates",
            "Time accounts",
            "Settings",
        ]);
        expect(sections.map((s) => s.href)).toEqual([
            "/app/",
            "/app/invoices",
            "/app/to-bill",
            "/app/time",
            "/app/customers",
            "/app/catalog",
            "/app/snippets",
            "/app/templates",
            "/app/time/accounts",
            "/app/settings",
        ]);
    });

    it("include Time accounts (no Time page links to it), and leave out one the sidebar doesn't show", () => {
        const {links, groups, settings} = sidebarAt("/app/time/accounts");
        expect(nativeSections(links, groups, settings).find((s) => s.id === "time-accounts")?.active).toBe(true);
        // Were the sidebar to drop To bill and Time, so would the menu.
        const fewer = links.filter((l) => l.id !== "to-bill" && l.id !== "time");
        expect(nativeSections(fewer, groups, settings).map((s) => s.id)).toEqual([
            "home",
            "invoices",
            "customers",
            "catalog",
            "snippets",
            "templates",
            "time-accounts",
            "settings",
        ]);
    });

    it("mark the current one active, a page under it included", () => {
        const active = (path: string) =>
            sectionsAt(path)
                .filter((s) => s.active)
                .map((s) => s.id);
        expect(active("/app/")).toEqual(["home"]);
        expect(active("/app/invoices/108/edit")).toEqual(["invoices"]);
        expect(active("/app/customers/acme")).toEqual(["customers"]);
        expect(active("/app/templates/plain")).toEqual(["templates"]);
        expect(active("/app/time/track")).toEqual(["time"]);
        expect(active("/app/settings")).toEqual(["settings"]);
        expect(active("/app/time/accounts")).toEqual(["time-accounts"]);
        expect(active("/app/new")).toEqual([]);
    });

    it("keep the first of a repeated id", () => {
        const {links, groups, settings} = sidebarAt("/app/");
        const twice = [...links, {id: "home", href: "/elsewhere", label: "Another home", active: false}];
        expect(nativeSections(twice, groups, settings).filter((s) => s.id === "home")).toEqual([{id: "home", label: "Home", active: true, href: "/app/"}]);
    });
});

describe("UNIT the native bar's title", () => {
    it("is the current sidebar link's name, else the page's own", () => {
        expect(titleAt("/app/")).toBe("Home");
        expect(titleAt("/app/invoices/108")).toBe("Invoices");
        expect(titleAt("/app/to-bill")).toBe("To bill");
        expect(titleAt("/app/time/entries")).toBe("Time");
        expect(titleAt("/app/time/accounts")).toBe("Time accounts");
        expect(titleAt("/app/snippets")).toBe("Snippets");
        expect(titleAt("/app/settings")).toBe("Settings");
        expect(titleAt("/app/new", "New invoice")).toBe("New invoice");
    });
});

const CHOICES: NewChoice[] = [
    {id: "invoice", label: "New invoice", href: "/app/new"},
    {id: "deposit-invoice", label: "New deposit invoice", href: "/app/new?deposit=1"},
    {id: "customer", label: "New customer", href: "/app/customers/new"},
    {id: "catalog-item", label: "New catalog item", href: "/app/catalog?new=1"},
    {id: "snippet", label: "New snippet", href: "/app/snippets?new=1"},
    {id: "template", label: "New template", href: "/app/templates?new=1"},
    {id: "log-time", label: "Log time…", href: "/app/time/entries?add=1"},
    {id: "bill-time", label: "Bill time…", href: "/app/to-bill?bill=all"},
];

describe("UNIT the New menu as actions", () => {
    it("has an id per choice, the time ones as themselves, each following its link", () => {
        const went: string[] = [];
        const actions = newMenuActions(CHOICES, (href) => went.push(href));
        expect(actions.map((a) => a.id)).toEqual([
            "new-invoice",
            "new-deposit-invoice",
            "new-customer",
            "new-catalog-item",
            "new-snippet",
            "new-template",
            "log-time",
            "bill-time",
        ]);
        expect(actions.every((a) => a.icon !== undefined)).toBe(true);
        expect(actions.find((a) => a.id === "log-time")?.icon).toBe("plus.circle");
        for (const action of actions) action.run();
        expect(went).toEqual(CHOICES.map((c) => c.href));
        expect(newActionId("anything")).toBe("new-anything");
        expect(newActionId("start-timer")).toBe("start-timer");
    });

    it("runs a choice that isn't a page away (Start timer…) instead of following its link", () => {
        const went: string[] = [];
        let started = 0;
        const start = {id: "start-timer", label: "Start timer…", href: "/app/time/track?pick=0", run: () => (started += 1)};
        const [action] = newMenuActions([start], (href) => went.push(href));
        expect(action).toMatchObject({id: "start-timer", label: "Start timer…", icon: "stopwatch"});
        action.run();
        expect([started, went]).toEqual([1, []]);
    });
});

describe("UNIT the menu's order and dedupe, through the bridge", () => {
    beforeEach(() => {
        vi.stubGlobal("window", {
            __LEDGELINE_NATIVE__: {platform: "ios", idiom: "phone", version: 1},
            webkit: {messageHandlers: {[MESSAGE_HANDLER]: {postMessage: () => {}}}},
        });
        vi.stubGlobal("document", {documentElement: {classList: {contains: () => false}}});
        resetNativeBridge();
    });
    afterEach(() => {
        resetNativeBridge();
        vi.unstubAllGlobals();
    });

    it("puts the New choices before the page's own, and a page's in-place New wins over the menu's link", () => {
        let linked = 0;
        let inPlace = 0;
        addActionProvider(() => [{id: "save", label: "Save", run: () => {}}]);
        addActionProvider(() => newMenuActions(CHOICES, () => (linked += 1)), NEW_ACTION_ORDER);
        addActionProvider(() => [{id: "new-catalog-item", label: "New catalog item", run: () => (inPlace += 1)}], PAGE_NEW_ORDER);

        const actions = currentActions();
        expect(actions.map((a) => a.id)).toEqual([
            "new-catalog-item",
            "new-invoice",
            "new-deposit-invoice",
            "new-customer",
            "new-snippet",
            "new-template",
            "log-time",
            "bill-time",
            "save",
        ]);
        actions[0].run();
        expect([inPlace, linked]).toEqual([1, 0]);
    });
});

/** A tracker state with only what the lamp's action reads. */
const trackState = (over: Partial<TrackState>): TrackState => ({configured: true, running: null, ...over}) as TrackState;

describe("UNIT the lamp as an action", () => {
    it("says what the lamp says, without the ticking time, and opens Track", () => {
        let opened = 0;
        const open = () => (opened += 1);
        expect(trackerAction(null, open)).toBeNull();
        expect(trackerAction(trackState({configured: false}), open)?.label).toBe("Set up time tracking");
        expect(trackerAction(trackState({}), open)?.label).toBe("Time tracker");
        const running = trackerAction(trackState({running: {label: "Acme:Support"} as TrackState["running"]}), open);
        expect(running).toMatchObject({id: "time-tracker", label: "Timer: Acme:Support running", icon: "timer"});
        running?.run();
        expect(opened).toBe(1);
    });
});
