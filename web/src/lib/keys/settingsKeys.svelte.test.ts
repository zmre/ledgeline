// The ways to Settings that are not a click: `g ,`, Cmd/Ctrl+, (the platform's
// Preferences key, on macOS, iPadOS and the desktop apps), and the desktop
// menu's `ledgeline:settings` event.
import {render} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import KeysProbe from "#ui/testing/fixtures/KeysProbe.svelte";
import {IS_MAC} from "#ui/keys/chord.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {PRIORITY, type Layer} from "#ui/keys/types.js";
import {listenForMenuSettings, SETTINGS_EVENT, settingsBindings} from "./settingsKeys";

afterEach(() => {
    keymap.reset();
});

/** Cmd+, on macOS, Ctrl+, elsewhere: whatever `mod+` means where the suite runs. */
function pressModComma(target: EventTarget = document.body): KeyboardEvent {
    const event = new KeyboardEvent("keydown", {key: ",", code: "Comma", bubbles: true, cancelable: true, metaKey: IS_MAC, ctrlKey: !IS_MAC});
    target.dispatchEvent(event);
    keymap.handle(event);
    return event;
}

function mountGlobal(open: () => void): void {
    render(KeysProbe, {props: {layerOf: (): Layer => ({id: "global", priority: PRIORITY.app, bindings: settingsBindings(open)})}});
}

describe("COMPONENT settingsBindings", () => {
    it("lists `g ,` and Cmd/Ctrl+, as Go to Settings under Navigation", () => {
        const bindings = settingsBindings(() => {});
        expect(bindings.map((b) => b.keys)).toEqual(["g ,", "mod+,"]);
        expect(bindings.every((b) => b.label === "Go to Settings" && b.group === "Navigation")).toBe(true);
    });

    it("opens Settings on Cmd/Ctrl+, and keeps the key from the browser and the menu", () => {
        const open = vi.fn();
        mountGlobal(open);

        const event = pressModComma();

        expect(open).toHaveBeenCalledTimes(1);
        expect(event.defaultPrevented).toBe(true);
    });

    it("opens Settings from inside a text field, where Cmd/Ctrl+, types nothing", () => {
        const open = vi.fn();
        mountGlobal(open);
        const input = document.createElement("input");
        document.body.append(input);

        pressModComma(input);
        input.remove();

        expect(open).toHaveBeenCalledTimes(1);
    });

    it("stays shut under an open dialog, unlike the zoom keys", () => {
        const open = vi.fn();
        mountGlobal(open);
        render(KeysProbe, {props: {layerOf: (): Layer => ({id: "dialog", priority: PRIORITY.overlay, modal: true, bindings: []})}});

        pressModComma();

        expect(open).not.toHaveBeenCalled();
    });

    it("does not answer a bare comma", () => {
        const open = vi.fn();
        mountGlobal(open);

        const event = new KeyboardEvent("keydown", {key: ",", code: "Comma", bubbles: true, cancelable: true});
        document.body.dispatchEvent(event);
        keymap.handle(event);

        expect(open).not.toHaveBeenCalled();
    });
});

describe("COMPONENT listenForMenuSettings", () => {
    it("opens Settings on the desktop menu's event until torn down", () => {
        // The Rust side (`SETTINGS_SCRIPT` in crates/ledgeline-server/src/gui.rs)
        // pins the same name.
        expect(SETTINGS_EVENT).toBe("ledgeline:settings");
        const open = vi.fn();
        const stop = listenForMenuSettings(open);

        window.dispatchEvent(new CustomEvent(SETTINGS_EVENT));
        stop();
        window.dispatchEvent(new CustomEvent(SETTINGS_EVENT));

        expect(open).toHaveBeenCalledTimes(1);
    });
});
