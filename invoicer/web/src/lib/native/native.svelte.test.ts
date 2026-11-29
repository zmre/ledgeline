// The invoicer in the iOS app (plan 51), mounted: the root layout draws no
// sidebar there and posts the page to the native bar instead (title,
// sections, the New menu's choices, back), answers `navigate` and `refresh`;
// outside the app it draws the sidebar and posts nothing. Overlays close on
// the app's back button before history moves, and the Send panel's buttons
// are menu actions.
import {render, screen} from "@testing-library/svelte";
import {createRawSnippet, flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";

const nav = vi.hoisted(() => ({url: new URL("http://localhost/app/invoices"), route: "/invoices", goto: vi.fn()}));
vi.mock("$app/state", () => ({
    page: {
        get url() {
            return nav.url;
        },
        get route() {
            return {id: nav.route};
        },
        params: {},
        state: {},
    },
}));
vi.mock("$app/navigation", () => ({goto: nav.goto, afterNavigate: vi.fn(), beforeNavigate: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => `/app${path}`, asset: (path: string) => `/app/${path}`}));
// Nothing reaches a server: no books, no session, no change stream.
vi.mock("#lib/api.js", async (original) => ({
    ...(await original<object>()),
    ensureSession: () => Promise.resolve(),
    fetchBooks: () => new Promise(() => {}),
}));
vi.mock("#lib/events.js", () => ({listenForChanges: () => () => {}}));

import {back, currentActions, openOverlays, resetNativeBridge, type NativeApi, type PageMessage} from "#ui/native/bridge.svelte.js";
import {MESSAGE_HANDLER, NATIVE_CLASS} from "#ui/native/detect.js";
import {changes} from "#lib/changes.svelte.js";
import {DELIVERY_105} from "#lib/components/fixtures.js";
import SaveDiscardDialog from "#lib/components/SaveDiscardDialog.svelte";
import SendPanel from "#lib/components/SendPanel.svelte";
import Layout from "../../routes/+layout.svelte";
import {INVOICER_SECTION_IDS} from "./menu.js";

let posted: PageMessage[];

function setNative(on: boolean): void {
    document.documentElement.classList.toggle(NATIVE_CLASS, on);
    const win = window as Window & {webkit?: unknown};
    if (on) win.webkit = {messageHandlers: {[MESSAGE_HANDLER]: {postMessage: (m: PageMessage) => posted.push(m)}}};
    else delete win.webkit;
}

function at(path: string, route: string): void {
    nav.url = new URL(`http://localhost/app${path}`);
    nav.route = route;
}

/** The layout around a stand-in page. */
const mountLayout = () => render(Layout, {props: {children: createRawSnippet(() => ({render: () => "<p>page</p>"}))}});

const api = (): NativeApi => window.ledgelineNative!;
const lastPage = (): PageMessage => posted[posted.length - 1];

beforeEach(() => {
    posted = [];
    nav.goto.mockReset();
    vi.stubGlobal(
        "fetch",
        vi.fn(() => Promise.reject(new Error("offline")))
    );
    resetNativeBridge();
});

afterEach(() => {
    setNative(false);
    resetNativeBridge();
    vi.unstubAllGlobals();
});

describe("COMPONENT the root layout outside the app", () => {
    it("draws the sidebar and posts nothing", () => {
        at("/invoices", "/invoices");
        mountLayout();
        flushSync();
        expect(screen.getByTestId("sidebar")).toBeTruthy();
        expect(posted).toEqual([]);
        expect(window.ledgelineNative).toBeUndefined();
        expect(currentActions()).toEqual([]);
    });
});

describe("COMPONENT the root layout in the app", () => {
    beforeEach(() => setNative(true));

    it("draws no sidebar (nor its narrow top bar) and posts the page instead", () => {
        at("/invoices", "/invoices");
        mountLayout();
        flushSync();
        expect(screen.queryByTestId("sidebar")).toBeNull();
        expect(screen.queryByTestId("time-lamp")).toBeNull();

        const message = lastPage();
        expect(message.type).toBe("page");
        expect(message.title).toBe("Invoices");
        expect(message.sections.map((s) => s.id)).toEqual([...INVOICER_SECTION_IDS]);
        expect(message.sections.filter((s) => s.active).map((s) => s.id)).toEqual(["invoices"]);
        // The New menu's choices; Bill time… only once time tracking is set up.
        expect(message.actions.map((a) => a.id)).toEqual([
            "new-invoice",
            "new-deposit-invoice",
            "new-customer",
            "new-catalog-item",
            "new-snippet",
            "new-template",
        ]);
        expect(message.canGoBack).toBe(false);
    });

    it("titles a page outside every section by its own name", () => {
        at("/new", "/new");
        mountLayout();
        flushSync();
        expect(lastPage().title).toBe("New invoice");
        expect(lastPage().sections.some((s) => s.active)).toBe(false);
    });

    it("navigates to a section the menu lists, and nowhere else", () => {
        at("/invoices", "/invoices");
        mountLayout();
        flushSync();
        expect(api().navigate("customers")).toBe(true);
        expect(nav.goto).toHaveBeenLastCalledWith("/app/customers");
        expect(api().navigate("to-bill")).toBe(true);
        expect(nav.goto).toHaveBeenLastCalledWith("/app/to-bill");
        // Already there: nothing to do, but it is a section.
        expect(api().navigate("invoices")).toBe(true);
        expect(nav.goto).toHaveBeenCalledTimes(2);
        expect(api().navigate("journal")).toBe(false);
        expect(api().navigate("time-accounts")).toBe(false);
    });

    it("follows a New choice's link, and re-reads everything on refresh()", () => {
        at("/", "/");
        mountLayout();
        flushSync();
        expect(api().action("new-deposit-invoice")).toBe(true);
        expect(nav.goto).toHaveBeenLastCalledWith("/app/new?deposit=1");

        const before = changes.seq;
        expect(api().refresh()).toBe(true);
        expect(changes.seq).toBe(before + 1);
        expect(changes.paths).toEqual([]);
    });
});

describe("COMPONENT overlays and page actions in the app", () => {
    beforeEach(() => setNative(true));

    it("closes the leave-unsaved dialog on back() (its Cancel), and forgets it once gone", () => {
        let cancelled = 0;
        const {unmount} = render(SaveDiscardDialog, {props: {message: "Unsaved.", onSave: () => {}, onDiscard: () => {}, onCancel: () => (cancelled += 1)}});
        flushSync();
        expect(openOverlays()).toBe(1);
        expect(back()).toBe(true);
        expect(cancelled).toBe(1);
        unmount();
        expect(openOverlays()).toBe(0);
        expect(back()).toBe(false);
    });

    it("offers the Send panel's Export PDF and Share… as actions, and back() answers its prompt with Cancel", async () => {
        const onExport = vi.fn();
        const onShare = vi.fn();
        render(SendPanel, {
            props: {
                delivery: {...DELIVERY_105, status: "draft"},
                onExport,
                onSendAndExport: vi.fn(),
                onShare,
                onCopyFile: vi.fn(),
                onOpenFile: vi.fn(),
                onOpenPortal: vi.fn(),
                onCopyText: vi.fn(),
            },
        });
        flushSync();
        expect(currentActions().map(({id, label}) => ({id, label}))).toEqual([
            {id: "export-pdf", label: "Export PDF…"},
            {id: "share", label: "Share…"},
        ]);

        // A draft's export asks "Mark as sent?" first: an overlay for back().
        currentActions()[0].run();
        await Promise.resolve();
        flushSync();
        expect(screen.getByTestId("send-prompt")).toBeTruthy();
        expect(openOverlays()).toBe(1);
        expect(back()).toBe(true);
        flushSync();
        expect(screen.queryByTestId("send-prompt")).toBeNull();
        expect(onExport).not.toHaveBeenCalled();

        currentActions()[1].run();
        expect(onShare).toHaveBeenCalledWith("kept", DELIVERY_105.exports[0].file, expect.objectContaining({y: 0}));
    });

    it("registers nothing outside the app", () => {
        setNative(false);
        render(SaveDiscardDialog, {props: {message: "Unsaved.", onSave: () => {}, onDiscard: () => {}, onCancel: () => {}}});
        flushSync();
        expect(openOverlays()).toBe(0);
    });
});
