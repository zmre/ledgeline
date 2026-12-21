// The root layout's time tracking parts, over a stubbed fetch (no engine, so
// no ui-prefs.toml is read or written): once time tracking is set up, the
// New menu's time choices, together and in order (Start timer…, Log time…,
// Bill time…); Start timer… opening the lamp's panel on the account search;
// the round timer button on every screen unless Settings turned it off.
import {fireEvent, render, screen, waitFor, within} from "@testing-library/svelte";
import {createRawSnippet} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";

vi.mock("$app/state", () => ({
    page: {url: new URL("http://localhost/app/invoices"), route: {id: "/invoices"}, params: {}, state: {}},
}));
vi.mock("$app/navigation", () => ({goto: vi.fn(), afterNavigate: vi.fn(), beforeNavigate: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => `/app${path}`, asset: (path: string) => `/app/${path}`}));
vi.mock("#lib/api.js", async (original) => ({
    ...(await original<object>()),
    ensureSession: () => Promise.resolve(),
    fetchBooks: () => new Promise(() => {}),
}));
vi.mock("#ui/events/live.js", () => ({listenForChanges: () => () => {}}));

import type {TrackState} from "#lib/time/types.js";
import {trackState} from "#lib/time/track/fixtures.js";
import Layout from "./+layout.svelte";

/** What the stubbed engine answers: the saved prefs and the tracker's state. */
let saved: Record<string, unknown> = {};
let state: TrackState = trackState();

const json = (body: unknown): Promise<Response> => Promise.resolve(new Response(JSON.stringify(body), {status: 200}));
const fetchMock = vi.fn((url: string) => {
    if (url === "/api/ui-prefs") return json({prefs: saved, storage: "files", localKeys: []});
    if (url === "/api/time/state") return json(state);
    return Promise.reject(new Error("offline"));
});

const mountLayout = () => render(Layout, {props: {children: createRawSnippet(() => ({render: () => "<p>page</p>"}))}});

/** The New menu's items, opened from its arrow. */
async function newMenuItems(): Promise<HTMLElement[]> {
    await fireEvent.click(screen.getByTestId("new-toggle"));
    return within(screen.getByRole("menu")).getAllByRole("menuitem");
}

beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    vi.spyOn(console, "warn").mockImplementation(() => {});
    fetchMock.mockClear();
    saved = {timerButton: true};
    state = trackState();
});

afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
});

describe("COMPONENT the root layout and time tracking", () => {
    it("offers Start timer…, Log time… and Bill time…, together and in that order, once time tracking is set up", async () => {
        mountLayout();
        await screen.findByTestId("time-lamp-stopped");
        const items = await newMenuItems();
        const time = items.slice(-3);
        expect(time.map((i) => i.textContent?.trim())).toEqual(["Start timer…", "Log time…", "Bill time…"]);
        expect(time.map((i) => i.getAttribute("href"))).toEqual(["/app/time/track?pick=0", "/app/time/entries?add=1", "/app/to-bill?bill=all"]);
    });

    it("leaves the time choices out before time tracking is set up, but still shows the timer button", async () => {
        state = trackState({configured: false});
        mountLayout();
        await screen.findByTestId("time-lamp-setup");
        const labels = (await newMenuItems()).map((i) => i.textContent?.trim());
        for (const label of ["Start timer…", "Log time…", "Bill time…"]) expect(labels).not.toContain(label);
        expect(await screen.findByTestId("timer-button")).toBeTruthy();
    });

    it("Start timer… opens the lamp's panel on the account search", async () => {
        mountLayout();
        await screen.findByTestId("time-lamp-stopped");
        await newMenuItems();
        await fireEvent.click(screen.getByTestId("new-menu-start-timer"));
        expect(await screen.findByTestId("time-picker")).toBeTruthy();
        expect(screen.queryByRole("menu")).toBeNull();
        const panels = screen.getAllByTestId("time-lamp-panel");
        expect(panels.map((p) => p.dataset.placement)).toEqual(["lamp"]);
        expect(screen.getByTestId("timer-button").getAttribute("aria-expanded")).toBe("false");
    });

    it("shows the timer button unless Settings turned it off", async () => {
        const shown = mountLayout();
        expect(await screen.findByTestId("timer-button")).toBeTruthy();
        shown.unmount();

        saved = {timerButton: false};
        mountLayout();
        await screen.findByTestId("time-lamp-stopped");
        await waitFor(() => expect(fetchMock.mock.calls.some(([url]) => url === "/api/ui-prefs")).toBe(true));
        await new Promise((done) => setTimeout(done, 20));
        expect(screen.queryByTestId("timer-button")).toBeNull();
    });
});
