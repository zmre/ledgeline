// The Projections PAGE: what opens on mount, and what survives a revisit,
// mounted for real in jsdom against a stubbed
// `fetch` (`#lib/testing/fakeEngine`).
//
// Page-level because the property is the page's: `start()` decides between the
// default, the last file and a seed, and whether to do anything at all. A
// store test would prove the stores can each do their part, which was never
// the question — the revisit bug was two correct stores driven in the wrong
// order.
//
// Every test gets a FRESH module graph (`vi.resetModules` and dynamic imports),
// because "the first mount after the page loads" is a property of module
// state: `scenarioStore.adopted` is what a page load resets. Within one test,
// the same graph is reused across mounts, exactly as a tab switch reuses it.

import {afterEach, beforeAll, beforeEach, describe, expect, it, vi} from "vitest";
import {rawProjectionRun} from "#lib/testing/projectionFixture.js";

// The URL mirror writes through SvelteKit's router, which a bare mount has not
// started. What the URL says is not under test here.
vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn()}));

const A = "projection-a.journal";
const B = "projection-b.journal";

const amount = (mantissa: string) => ({commodity: "$", quantity: {mantissa, places: 2}, precision: 2});

/** A scenario body with one rent line at `mantissa`. */
const scenarioBody = (name: string, mantissa: string) => ({
    name,
    created: "2026-10-01",
    updated: "2026-10-01",
    lines: [
        {
            id: "rule:0:0",
            group: "rule:0",
            role: "flow",
            account: "expenses:rent",
            amount: amount(mantissa),
            period: {raw: "monthly", simple: "monthly", base: null, from: null, to: null},
            growth: null,
            opening: null,
            note: "",
            counter: null,
            gains: null,
            source: "journal",
            comment: "",
            ruleComment: "",
        },
    ],
    events: [],
    cash: null,
    autoRules: [],
    accountTypes: {},
    declarations: "",
    layout: [],
    comments: [],
    fixed: [],
});

const fileBody = (id: string, revision: string, isDefault = false) => ({
    id,
    label: id.replace(/^projection-/, "").replace(/\.journal$/, ""),
    revision,
    writable: true,
    isDefault,
    scenario: scenarioBody(id === A ? "Alpha" : "Beta", id === A ? "100000" : "200000"),
});

const listed = (id: string, isDefault: boolean) => ({
    id,
    label: id.replace(/^projection-/, "").replace(/\.journal$/, ""),
    name: id === A ? "Alpha" : "Beta",
    created: null,
    updated: null,
    isProjection: true,
    sizeBytes: 100,
    writable: true,
    isDefault,
});

/** What the fake engine holds: which file is marked, each file's revision, and a GET answer override. */
interface Disk {
    marked: string | null;
    revisions: Record<string, string>;
    /** A non-200 answer for a file's GET. */
    broken: Record<string, Response>;
}

let disk: Disk;
/** `METHOD path` for every engine request the page made, in order. */
let requests: string[] = [];
/** Every PUT body, by path. */
let puts: {path: string; body: unknown}[] = [];
/** Every external-editor open's body. */
let opens: unknown[] = [];
/** Every run body, when the engine answers runs (null: it does not). */
let runs: Record<string, unknown>[] | null = null;
/** A Show in the engine refuses on a run, as it does one nothing converts into (null: none). */
let refusedShowIn: string | null = null;
/** The engine's `GET /api/ui-prefs` answer (null: no such route, as before a test asks). */
let uiPrefs: unknown = null;

const json = (body: unknown) => Response.json(body);

function engine(url: string, init?: RequestInit): Response {
    const path = new URL(url).pathname;
    const method = init?.method ?? "GET";
    requests.push(`${method} ${path}`);
    if (method === "PUT") {
        const body: unknown = JSON.parse(String(init?.body));
        puts.push({path, body});
        if (path === "/api/projections/default") {
            // The engine's default marking in miniature: unmark the old, mark the new.
            const id = (body as {id: string | null}).id;
            const changed = [];
            for (const file of [A, B]) {
                const on = file === id;
                if ((disk.marked === file) === on) continue;
                const before = disk.revisions[file];
                const after = `${before}+${on ? "star" : "unstar"}`;
                disk.revisions[file] = after;
                changed.push({id: file, before, after, isDefault: on});
            }
            disk.marked = id;
            return json({changed});
        }
        const id = path.replace("/api/projections/", "");
        const sent = (body as {revision: string}).revision;
        if (sent !== disk.revisions[id]) return new Response(`"${id}" changed on disk since you opened it`, {status: 409});
        disk.revisions[id] = `${sent}+saved`;
        return json(fileBody(id, disk.revisions[id], disk.marked === id));
    }
    if (path === "/api/projections") {
        return json({
            rootLabel: "books",
            editable: true,
            truncated: false,
            files: [listed(A, disk.marked === A), listed(B, disk.marked === B)],
            directories: [""],
            warnings: [],
        });
    }
    if (path === "/api/projections/seed") return json(scenarioBody("", "50000"));
    // No `/api/projections/run` unless a test asks: the projection below the
    // table answers with an error, so jsdom never has to draw a chart (it has
    // no layout engine).
    if (path === "/api/projections/run" && runs !== null) {
        const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
        runs.push(body);
        if (refusedShowIn !== null && body.valueIn === refusedShowIn) {
            const message = `cannot show this report in '${refusedShowIn}': no price directive or cost connects any commodity on it to it`;
            return new Response(message, {status: 400, headers: {"x-ledgeline-error": "unconvertible"}});
        }
        return json(rawProjectionRun());
    }
    const id = path.replace("/api/projections/", "");
    if (id === A || id === B) return disk.broken[id] ?? json(fileBody(id, disk.revisions[id], disk.marked === id));
    if (path === "/api/external-editor/open" && method === "POST") {
        opens.push(JSON.parse(String(init?.body)));
        return json({file: "projection-a.journal", line: 1});
    }
    if (path === "/api/ui-prefs" && uiPrefs !== null) return json(uiPrefs);
    if (path === "/version") return json("1.52");
    if (path === "/api/journal") return json(FAKE_JOURNAL_INFO);
    if (path === "/api/diagnostics") return json({count: 0, maxSeverity: null, diagnostics: []});
    return new Response(`no route for ${url}`, {status: 404});
}

let FAKE_JOURNAL_INFO: Record<string, unknown>;
/** The current graph's testing-library `cleanup`. */
let unmountAll = (): void => {};

/** A fresh page load: new stores, `lastProjectionId` as given, connected to the fake engine. */
async function pageLoad(lastProjectionId: string | null) {
    vi.resetModules();
    const fake = await import("#lib/testing/fakeEngine.js");
    FAKE_JOURNAL_INFO = fake.FAKE_JOURNAL_INFO;
    const {settings} = await import("#lib/stores/settings.svelte.js");
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => engine(String(url), init));
    await settings.setServerUrl(fake.FAKE_ENGINE);
    settings.lastProjectionId = lastProjectionId;
    const {fileStore} = await import("#lib/projections/fileStore.svelte.js");
    const {scenarioStore} = await import("#lib/projections/scenarioStore.svelte.js");
    const {default: Page} = await import("./+page.svelte");
    // From the SAME fresh graph: a `render` bound to the previous Svelte
    // runtime would mount the page outside any component context.
    const {render, cleanup} = await import("@testing-library/svelte");
    // Its own cleanup, too: the setup file's auto-cleanup belongs to the
    // original instance and never sees these mounts.
    unmountAll = cleanup;
    // The same graph's keymap and editor, for `E`.
    const {keymap} = await import("#ui/keys/keymap.svelte.js");
    const {editor} = await import("#lib/externalEditor/store.svelte.js");
    return {settings, fileStore, scenarioStore, keymap, editor, fake, mount: () => render(Page)};
}

const gets = (path: string) => requests.filter((request) => request === `GET ${path}`).length;

// Compile the page's import graph ONCE, outside every test's 5 s budget.
// `vi.resetModules` drops evaluated modules but not Vite's transform cache, so
// the first `import("./+page.svelte")` in a test paid for compiling the page
// and every component under it (~0.6 s alone, 5 s+ when the full unit run has
// every worker contending for the one Vite server) and timed out; later
// imports only re-evaluate (~30 ms). The compile is real work, so it gets a
// hook with a generous timeout instead of a test's.
beforeAll(async () => {
    await import("./+page.svelte");
}, 60_000);

beforeEach(() => {
    localStorage.clear();
    disk = {marked: null, revisions: {[A]: "ra-1", [B]: "rb-1"}, broken: {}};
    requests = [];
    puts = [];
    opens = [];
    runs = null;
    refusedShowIn = null;
    uiPrefs = null;
});

afterEach(() => {
    unmountAll();
    vi.unstubAllGlobals();
    window.history.replaceState(null, "", "/");
});

describe("COMPONENT Projections page — the answer first, then what makes it", () => {
    it("draws the readings' controls above the scenario list, which has its own heading", async () => {
        const page = await pageLoad(A);
        const view = page.mount();
        await vi.waitFor(() => expect(page.scenarioStore.scenario.name).toBe("Alpha"));
        const controls = view.getByTestId("projection-controls");
        const list = await view.findByTestId("projection-list-section");
        // DOCUMENT_POSITION_FOLLOWING: the list comes after the controls and the readings.
        expect(controls.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        expect(view.getByRole("heading", {level: 2, name: "Scenario entries"})).toBeDefined();
    });
});

describe("COMPONENT Projections page — what opens, and what a revisit keeps", () => {
    it("a revisit keeps the open file's unsaved edits and does not re-read it", async () => {
        const page = await pageLoad(A);
        const first = page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(A));
        await vi.waitFor(() => expect(page.scenarioStore.scenario.name).toBe("Alpha"));

        page.scenarioStore.commit({...page.scenarioStore.scenario, name: "Alpha, edited"});
        expect(page.scenarioStore.dirty).toBe(true);
        first.unmount();

        // Another tab, then back: a new page component over the same stores.
        page.mount();
        await new Promise((resolve) => setTimeout(resolve, 50));
        expect(page.scenarioStore.scenario.name).toBe("Alpha, edited");
        expect(page.scenarioStore.dirty).toBe(true);
        expect(gets(`/api/projections/${A}`)).toBe(1);
    });

    it("the default wins on the first mount, and the last file is never asked for", async () => {
        disk.marked = B;
        const page = await pageLoad(A);
        page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(B));
        expect(gets(`/api/projections/${A}`)).toBe(0);
        expect(page.settings.lastProjectionId).toBe(B);
    });

    it("a default that cannot be opened says so, then opens the last file, which is not forgotten", async () => {
        disk.marked = B;
        disk.broken[B] = new Response(`"${B}" cannot be opened as a projection: line 3`, {status: 400});
        const page = await pageLoad(A);
        const view = page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(A));
        const error = await view.findByTestId("projection-file-error");
        expect(error.textContent).toContain("Your default scenario couldn't be opened");
        expect(error.textContent).toContain(B);
        expect(page.settings.lastProjectionId).toBe(A);
        expect(gets("/api/projections/seed")).toBe(0);
    });

    it("with no default: the last file, as today", async () => {
        const page = await pageLoad(A);
        page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(A));
        expect(gets(`/api/projections/${B}`)).toBe(0);
        expect(gets("/api/projections/seed")).toBe(0);
    });

    it("with no default and no last file: a seed, as today", async () => {
        const page = await pageLoad(null);
        page.mount();
        await vi.waitFor(() => expect(gets("/api/projections/seed")).toBe(1));
        await vi.waitFor(() => expect(page.scenarioStore.adopted).toBe(true));
        expect(page.fileStore.currentId).toBeNull();
        expect(requests.filter((request) => request.startsWith("GET /api/projections/projection-"))).toEqual([]);
    });

    it("with no default and a last file that no longer opens: forgotten, then a seed, as today", async () => {
        disk.broken[A] = new Response(`"${A}" cannot be opened as a projection: line 1`, {status: 400});
        const page = await pageLoad(A);
        page.mount();
        await vi.waitFor(() => expect(gets("/api/projections/seed")).toBe(1));
        expect(page.settings.lastProjectionId).toBeNull();
    });

    it("with a last file that is not beside this journal (404): forgotten quietly, then a seed — never 'not the engine'", async () => {
        // The bug: an id remembered from another ledger 404s, and that 404 was
        // read as "this server doesn't provide Ledgeline's report API", kept
        // the id, and showed the same false sentence on every visit.
        const page = await pageLoad("projection-elsewhere.journal");
        const view = page.mount();
        await vi.waitFor(() => expect(gets("/api/projections/seed")).toBe(1));
        await vi.waitFor(() => expect(page.scenarioStore.adopted).toBe(true));
        expect(gets("/api/projections/projection-elsewhere.journal")).toBe(1);
        expect(page.settings.lastProjectionId).toBeNull();
        expect(page.fileStore.available).toBe(true);
        expect(view.queryByTestId("projection-file-error")).toBeNull();
        expect(view.container.textContent).not.toContain("report API");
    });

    it("an edit made while a save is on its way stays unsaved work", async () => {
        const page = await pageLoad(B);
        const view = page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(B));
        page.scenarioStore.commit({...page.scenarioStore.scenario, name: "Beta, edited"});

        (await view.findByTestId("projection-save")).click();
        page.scenarioStore.commit({...page.scenarioStore.scenario, name: "Beta, edited again"});
        await vi.waitFor(() => expect(page.fileStore.saving).toBe(false));

        expect(puts).toHaveLength(1);
        expect(page.scenarioStore.scenario.name).toBe("Beta, edited again");
        expect(page.scenarioStore.dirty).toBe(true);
    });

    it("starring a file with unsaved edits keeps them, and the next save carries the star's revision", async () => {
        const page = await pageLoad(B);
        const view = page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(B));
        page.scenarioStore.commit({...page.scenarioStore.scenario, name: "Beta, edited"});

        const star = await view.findByTestId("projection-default-toggle");
        expect(star.getAttribute("aria-pressed")).toBe("false");
        star.click();
        await vi.waitFor(() => expect(star.getAttribute("aria-pressed")).toBe("true"));
        expect(page.scenarioStore.dirty).toBe(true);
        expect(page.scenarioStore.scenario.name).toBe("Beta, edited");
        expect(puts.map((put) => put.path)).toEqual(["/api/projections/default"]);

        (await view.findByTestId("projection-save")).click();
        await vi.waitFor(() => expect(puts).toHaveLength(2));
        expect(puts[1]).toEqual({path: `/api/projections/${B}`, body: expect.objectContaining({revision: "rb-1+star"})});
        await vi.waitFor(() => expect(page.scenarioStore.dirty).toBe(false));
        expect(view.queryByTestId("projection-file-error")).toBeNull();
    });
});

describe("COMPONENT Projections page — E opens the scenario file in your editor", () => {
    const embedded = window as {__LEDGELINE_EMBEDDED__?: boolean};
    beforeEach(() => (embedded.__LEDGELINE_EMBEDDED__ = true));
    afterEach(() => Reflect.deleteProperty(embedded, "__LEDGELINE_EMBEDDED__"));

    const AVAILABLE = {supported: true, enabled: true, available: true, program: "/usr/bin/nvim", problem: null};
    const listed = (page: Awaited<ReturnType<typeof pageLoad>>) =>
        page.keymap.help.some((section) => section.rows.some((row) => row.keys === "E" && row.label === "Open in your editor"));
    const pressE = (page: Awaited<ReturnType<typeof pageLoad>>) =>
        page.keymap.handle(new KeyboardEvent("keydown", {key: "E", shiftKey: true, cancelable: true}));

    it("opens the open file by its id", async () => {
        const page = await pageLoad(A);
        page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(A));
        await vi.waitFor(() => expect(page.fileStore.index.value).not.toBeNull());
        page.editor.status = AVAILABLE;
        await vi.waitFor(() => expect(listed(page)).toBe(true));
        pressE(page);
        await vi.waitFor(() => expect(opens).toEqual([{projection: A}]));
        page.keymap.reset();
    });

    it("has nothing to open on a seed, which is no file on disk", async () => {
        const page = await pageLoad(null);
        page.mount();
        await vi.waitFor(() => expect(page.scenarioStore.adopted).toBe(true));
        expect(page.fileStore.currentId).toBeNull();
        page.editor.status = AVAILABLE;
        expect(listed(page)).toBe(false);
        pressE(page);
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(opens).toEqual([]);
        page.keymap.reset();
    });

    it("neither fires nor shows while the editor isn't available", async () => {
        const page = await pageLoad(A);
        page.mount();
        await vi.waitFor(() => expect(page.fileStore.currentId).toBe(A));
        page.editor.status = {...AVAILABLE, enabled: false, available: false};
        expect(listed(page)).toBe(false);
        pressE(page);
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(opens).toEqual([]);
        page.keymap.reset();
    });
});

describe("COMPONENT Projections page — the income statement's Commodities control", () => {
    it("offers the held statement's commodities, rides the choice on the run, and remembers it", async () => {
        runs = [];
        // The income statement, where jsdom draws a table rather than a chart.
        window.history.replaceState(null, "", "/projections?tab=is");
        const page = await pageLoad(null);
        const view = page.mount();
        const {fireEvent} = await import("@testing-library/svelte");
        // As recorded: the body says nothing about commodities.
        await vi.waitFor(() => expect(runs!.length).toBeGreaterThan(0));
        for (const key of ["value", "valueIn", "atCost", "only", "except"]) expect(key in runs![0]!).toBe(false);

        // The golden statement holds $ and EUR, so the control is offered.
        await view.findByTestId("projection-commodities");
        await fireEvent.click(await view.findByTestId("projection-commodities-show-in-$"));
        await vi.waitFor(() => expect(runs!.at(-1)).toMatchObject({valueIn: "$"}));
        expect(page.settings.reportCommodities.projections).toEqual({showIn: "$", atCost: false, except: []});
        expect(view.getByTestId("projection-commodities-label").textContent).toContain("$");
    });

    it("a link's choice is used without being remembered", async () => {
        runs = [];
        window.history.replaceState(null, "", "/projections?tab=is&only=EUR");
        const page = await pageLoad(null);
        page.mount();
        await vi.waitFor(() => expect(runs!.at(-1)).toMatchObject({only: ["EUR"]}));
        expect(page.settings.reportCommodities.projections).toEqual({showIn: null, atCost: false, except: []});
    });

    it("a link's choice outlives a reconnect that reads the same remembered choice", async () => {
        runs = [];
        window.history.replaceState(null, "", "/projections?tab=is&only=EUR");
        const page = await pageLoad(null);
        page.mount();
        await vi.waitFor(() => expect(runs!.at(-1)).toMatchObject({only: ["EUR"]}));
        // The layout's reconnect: the engine's view state read again, the same
        // choice under a new object.
        const before = page.settings.reportCommodities.projections;
        uiPrefs = page.fake.uiPrefsBody();
        await page.settings.loadUiPrefs(page.fake.FAKE_ENGINE);
        expect(page.settings.reportCommodities.projections).not.toBe(before);
        await new Promise((resolve) => setTimeout(resolve, 300));
        expect(runs!.at(-1)).toMatchObject({only: ["EUR"]});
    });

    it("a Show in the engine refuses keeps the control, says why, and As recorded gets the statement back", async () => {
        runs = [];
        refusedShowIn = "CHF";
        window.history.replaceState(null, "", "/projections?tab=is&in=CHF");
        const page = await pageLoad(null);
        const view = page.mount();
        const {fireEvent} = await import("@testing-library/svelte");
        await vi.waitFor(() => expect(runs!.at(-1)).toMatchObject({valueIn: "CHF"}));
        // No statement came back, so nothing offered the control: it stays for the refused choice.
        expect((await view.findByTestId("projection-commodities-refused")).textContent).toContain("cannot show this report in 'CHF'");
        await fireEvent.click(view.getByTestId("projection-commodities-show-in-recorded"));
        await vi.waitFor(() => expect("valueIn" in runs!.at(-1)!).toBe(false));
        await vi.waitFor(() => expect(view.queryByTestId("projection-commodities-refused")).toBeNull());
    });
});
