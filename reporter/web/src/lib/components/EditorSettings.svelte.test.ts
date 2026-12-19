// Settings → General's "Editor": shown only where the engine can launch
// programs; it reads and saves the two global keys, and a failed save says so.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {app} from "#lib/app.svelte.js";
import {UiPrefs, type UiPrefsApi, type UiPrefsWire} from "#lib/uiPrefs.svelte.js";

const prefs = vi.hoisted(() => ({current: null as unknown}));

vi.mock("#lib/uiPrefs.svelte.js", async (importOriginal) => {
    const real = await importOriginal<typeof import("#lib/uiPrefs.svelte.js")>();
    return {
        ...real,
        get uiPrefs() {
            return prefs.current;
        },
    };
});

const EditorSettings = (await import("./EditorSettings.svelte")).default;

/** The engine's `GET /api/external-editor` answer. */
let status: Record<string, unknown>;
const fetchMock = vi.fn((url: string) =>
    Promise.resolve(url === "/api/external-editor" ? new Response(JSON.stringify(status), {status: 200}) : new Response(null, {status: 404}))
);

function fakeApi(wire: UiPrefsWire): UiPrefsApi & {patch: ReturnType<typeof vi.fn>} {
    let current = wire;
    return {
        load: vi.fn(async () => current),
        patch: vi.fn(async (values: Record<string, unknown>) => {
            current = {...current, prefs: {...current.prefs, ...values}};
            return current;
        }),
    };
}

async function settle(): Promise<void> {
    for (let i = 0; i < 10; i++) await tick();
}

beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    fetchMock.mockClear();
    status = {supported: true, enabled: false, available: false, program: "/usr/bin/nvim", problem: null};
    app.notice = null;
});
afterEach(() => vi.unstubAllGlobals());

describe("the Editor settings", () => {
    it("hides where the engine can't launch programs", async () => {
        status = {supported: false, enabled: false, available: false, program: null, problem: null};
        prefs.current = new UiPrefs(fakeApi({prefs: {}, localKeys: []}));
        render(EditorSettings);
        await settle();
        expect(fetchMock).toHaveBeenCalledWith("/api/external-editor", expect.anything());
        expect(screen.queryByTestId("editor-settings-section")).toBeNull();
    });

    it("shows the saved values and saves a change to the global keys", async () => {
        const api = fakeApi({prefs: {externalEditor: false, externalEditorCommand: "neovide {filename}"}, localKeys: []});
        const store = new UiPrefs(api);
        await store.load();
        prefs.current = store;
        render(EditorSettings);
        await settle();
        expect(screen.getByTestId("editor-settings-section").querySelector("h3")?.textContent).toBe("Editor");
        const toggle = screen.getByTestId<HTMLInputElement>("external-editor-toggle");
        expect(toggle.checked).toBe(false);
        expect(screen.getByTestId<HTMLInputElement>("external-editor-command").value).toBe("neovide {filename}");

        await fireEvent.click(toggle);
        await settle();
        expect(api.patch).toHaveBeenCalledWith({externalEditor: true});
        expect(toggle.checked).toBe(true);

        const command = screen.getByTestId<HTMLInputElement>("external-editor-command");
        await fireEvent.input(command, {target: {value: ""}});
        await fireEvent.blur(command);
        await settle();
        expect(api.patch).toHaveBeenLastCalledWith({externalEditorCommand: null});
        expect(store.externalEditorCommand).toBeNull();
    });

    it("reads an odd flag as off and an empty command as none", async () => {
        const store = new UiPrefs(fakeApi({prefs: {externalEditor: "yes", externalEditorCommand: ""}, localKeys: []}));
        await store.load();
        expect([store.externalEditor, store.externalEditorCommand]).toEqual([false, null]);
    });

    it("says when a save fails, and keeps the old value", async () => {
        const api = fakeApi({prefs: {}, localKeys: []});
        api.patch.mockRejectedValueOnce(new Error("PATCH /api/ui-prefs: HTTP 500"));
        const store = new UiPrefs(api);
        prefs.current = store;
        render(EditorSettings);
        await settle();
        await fireEvent.click(screen.getByTestId("external-editor-toggle"));
        await settle();
        expect(app.notice).toEqual({kind: "error", text: "The setting wasn't saved: PATCH /api/ui-prefs: HTTP 500"});
        expect(store.externalEditor).toBe(false);
    });
});
