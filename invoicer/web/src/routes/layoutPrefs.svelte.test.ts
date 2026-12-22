// The root layout and the shared prefs on disk, over a stubbed fetch and a
// captured events listener (no engine, so no ui-prefs.toml is read or
// written): a running timer's figure waits for the saved prefs rather than
// count by the default first; the server's `prefs` event (ui-prefs.toml saved
// by Ledgeline Timer or Ledgeline) reads the prefs and the tracker again, so
// the Timer's running-time choice and its pins show at once; a change to the
// books' ledgeline.toml (a pin) reads the prefs again, another file doesn't.
//
// Its own file: the layout's stores are the app's singletons, and only a
// fresh module has prefs not read yet.
import {render, screen, waitFor} from "@testing-library/svelte";
import {createRawSnippet} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import type {ChangeListener} from "#ui/events/live.js";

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
const live = vi.hoisted(() => ({listener: null as ChangeListener | null}));
vi.mock("#ui/events/live.js", () => ({
    listenForChanges: (listener: ChangeListener) => {
        live.listener = listener;
        return () => {};
    },
}));

import type {TrackState} from "#lib/time/types.js";
import {qty, running, trackState} from "#lib/time/track/fixtures.js";
import Layout from "./+layout.svelte";

/** What the stubbed engine answers: the saved prefs and the tracker's state. */
let saved: Record<string, unknown> = {};
let state: TrackState = trackState();
/** Holds `GET /api/ui-prefs` until released. */
let prefsGate: Promise<void> = Promise.resolve();

const json = (body: unknown): Promise<Response> => Promise.resolve(new Response(JSON.stringify(body), {status: 200}));
const fetchMock = vi.fn(async (url: string) => {
    if (url === "/api/ui-prefs") {
        await prefsGate;
        return json({prefs: saved, storage: "files", localKeys: []});
    }
    if (url === "/api/time/state") return json(state);
    return Promise.reject(new Error("offline"));
});
const calls = (path: string): number => fetchMock.mock.calls.filter(([url]) => url === path).length;

const mountLayout = () => render(Layout, {props: {children: createRawSnippet(() => ({render: () => "<p>page</p>"}))}});

beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    vi.spyOn(console, "warn").mockImplementation(() => {});
    fetchMock.mockClear();
});

afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
});

describe("COMPONENT the root layout and the shared prefs on disk", () => {
    it("waits for the saved prefs to count a running figure, then follows another app's save", async () => {
        // Slot 2 has run 10m 30s, on 1h banked today; all of today is 1h 15m.
        state = running(trackState(), 2, 630);
        saved = {timerButton: true, time: {"running-shows": "session"}};
        let release!: () => void;
        prefsGate = new Promise((done) => (release = done));
        mountLayout();
        const figure = await screen.findByTestId("time-lamp-elapsed");
        // Not the default's 1h 10m while the prefs are on their way.
        expect(figure.textContent).toBe("…");
        release();
        await waitFor(() => expect(screen.getByTestId("time-lamp-elapsed").textContent).toBe("10m"));

        // Ledgeline Timer saves another choice and a new pin: the `prefs` event.
        saved = {timerButton: true, time: {"running-shows": "day"}};
        state = running(trackState({slots: trackState().slots.map((s) => (s.key === 2 ? {...s, label: "Acme · advisory (pinned in the Timer)"} : s))}), 2, 630);
        const [prefsBefore, stateBefore] = [calls("/api/ui-prefs"), calls("/api/time/state")];
        live.listener?.onPrefs?.();
        await waitFor(() => expect(screen.getByTestId("time-lamp-elapsed").textContent).toBe("1h 25m"));
        expect(calls("/api/ui-prefs")).toBe(prefsBefore + 1);
        expect(calls("/api/time/state")).toBe(stateBefore + 1);
        await waitFor(() => expect(screen.getByTestId("time-lamp-running").textContent).toContain("pinned in the Timer"));
    });

    it("reads the prefs again for a change to the books' ledgeline.toml or a reconnect, not for another file", async () => {
        state = trackState({banked_today: qty(0)});
        saved = {timerButton: true};
        mountLayout();
        await screen.findByTestId("time-lamp-stopped");
        await waitFor(() => expect(calls("/api/ui-prefs")).toBe(1));
        live.listener?.onChange(["invoices/105.md"]);
        await waitFor(() => expect(calls("/api/time/state")).toBe(2));
        expect(calls("/api/ui-prefs")).toBe(1);
        live.listener?.onChange(["ledgeline.toml"]);
        await waitFor(() => expect(calls("/api/ui-prefs")).toBe(2));
        live.listener?.onChange([]);
        await waitFor(() => expect(calls("/api/ui-prefs")).toBe(3));
    });
});
