// Settings → General: the update check and the external editor each show only
// where the engine offers them, and the editor's settings save to the engine
// before its status is asked again (the engine reads them itself).

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {keepUiPrefsOnFakeEngine, uiPrefsBody} from "#lib/testing/fakeEngine.js";
import GeneralSettingsPanel from "./GeneralSettingsPanel.svelte";

const updates = vi.hoisted(() => ({
    available: false,
    outcome: null,
    pref: "off",
    checking: false,
    appName: "Ledgeline",
    setEnabled: async () => {},
    check: async () => {},
}));
vi.mock("#lib/update/store.svelte.js", () => ({updates}));
const editor = vi.hoisted(() => ({supported: false, available: false, status: null as unknown, refresh: vi.fn(async () => {})}));
vi.mock("#lib/externalEditor/store.svelte.js", () => ({editor}));

afterEach(() => {
    updates.available = false;
    editor.supported = false;
    editor.status = null;
    editor.refresh.mockClear();
    vi.unstubAllGlobals();
});

describe("COMPONENT GeneralSettingsPanel", () => {
    it("with neither, says so instead of an empty page", () => {
        render(GeneralSettingsPanel);
        expect(screen.queryByRole("heading", {name: "Updates"})).toBeNull();
        expect(screen.queryByRole("heading", {name: "External editor"})).toBeNull();
        expect(screen.getByText(/doesn't check for updates/)).toBeDefined();
    });

    it("shows the external editor alone where updates aren't checked (a nix install)", () => {
        editor.supported = true;
        render(GeneralSettingsPanel);
        expect(screen.getByRole("heading", {name: "External editor"})).toBeDefined();
        expect(screen.getByTestId("external-editor-settings")).toBeDefined();
        expect(screen.queryByRole("heading", {name: "Updates"})).toBeNull();
        expect(screen.queryByText(/doesn't check for updates/)).toBeNull();
    });

    it("hides the external editor where the engine can't launch programs", () => {
        updates.available = true;
        render(GeneralSettingsPanel);
        expect(screen.getByRole("heading", {name: "Updates"})).toBeDefined();
        expect(screen.queryByTestId("external-editor-settings")).toBeNull();
    });

    it("shows both when both are offered", () => {
        updates.available = true;
        editor.supported = true;
        render(GeneralSettingsPanel);
        expect(screen.getByRole("heading", {name: "Updates"})).toBeDefined();
        expect(screen.getByRole("heading", {name: "External editor"})).toBeDefined();
    });

    it("saves the switch and the command to the engine, then asks for the status again", async () => {
        await keepUiPrefsOnFakeEngine();
        const patches: Record<string, unknown>[] = [];
        let held: Record<string, unknown> = {};
        vi.stubGlobal("fetch", (_input: RequestInfo | URL, init?: RequestInit) => {
            if (init?.method === "PATCH") {
                const patch = JSON.parse(String(init.body)) as Record<string, unknown>;
                patches.push(patch);
                held = {...held, ...patch};
            }
            return Promise.resolve(Response.json(uiPrefsBody(held)));
        });
        editor.supported = true;
        render(GeneralSettingsPanel);

        await fireEvent.click(screen.getByTestId("external-editor-toggle"));
        await vi.waitFor(() => expect(editor.refresh).toHaveBeenCalledTimes(1));
        expect(patches).toContainEqual({externalEditor: true});
        expect(settings.externalEditor).toBe(true);

        const field = screen.getByTestId("external-editor-command") as HTMLInputElement;
        await fireEvent.input(field, {target: {value: "neovide {filename} +{linenum}"}});
        await fireEvent.blur(field);
        await vi.waitFor(() => expect(editor.refresh).toHaveBeenCalledTimes(2));
        expect(patches).toContainEqual({externalEditorCommand: "neovide {filename} +{linenum}"});
        expect(settings.externalEditorCommand).toBe("neovide {filename} +{linenum}");

        await settings.setExternalEditor(false);
        await settings.setExternalEditorCommand(null);
    });
});
