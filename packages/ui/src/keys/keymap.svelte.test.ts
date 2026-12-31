// The store half of the keymap: registration tied to component lifetime, and
// the guard chain in `handle`. The decision logic itself is covered in
// `dispatch.test.ts` (node project); what needs a DOM is the lifecycle and the
// `event.target` inspection.

import {render} from "@testing-library/svelte";
import {flushSync} from "svelte";
import {afterEach, describe, expect, it} from "vitest";
import KeysProbe from "#ui/testing/fixtures/KeysProbe.svelte";
import {IS_MAC} from "./chord";
import {keymap} from "./keymap.svelte";
import {PRIORITY, type Layer} from "./types";

// Module-level runes state is shared across a test file, so a layer registered
// by a component that Testing Library has not yet unmounted would leak into the
// next test.
afterEach(() => keymap.reset());

function layer(id: string, keys: string, run: () => void, extra: Partial<Layer> = {}): Layer {
    return {id, bindings: [{keys, label: id, group: "Journal", run}], ...extra};
}

/** Dispatch a real keydown at the document, the way the window listener sees it. */
function press(key: string, target: EventTarget = document.body, init: KeyboardEventInit = {}): KeyboardEvent {
    const event = new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true, ...init});
    target.dispatchEvent(event);
    keymap.handle(event);
    return event;
}

describe("COMPONENT keymap registration", () => {
    it("registers a layer on mount and unregisters it on unmount", () => {
        let fired = 0;
        const view = render(KeysProbe, {props: {layerOf: () => layer("probe", "j", () => (fired += 1))}});

        press("j");
        expect(fired).toBe(1);

        view.unmount();
        // `$effect` cleanup is QUEUED, not synchronous, so without this the
        // layer is still registered when the next keystroke arrives. Harmless in
        // the app (an unmount and a keypress are frames apart) but it would make
        // this assertion test the flush schedule rather than the unregistration.
        flushSync();
        press("j");
        // Asserted as a COUNT, not as "nothing happened": with
        // `expect.requireAssertions` a test that merely unmounts and looks away
        // would pass while proving nothing.
        expect(fired).toBe(1);
    });

    it("lets a later, higher-priority layer shadow an earlier one", () => {
        let low = 0;
        let high = 0;
        render(KeysProbe, {props: {layerOf: () => layer("table", "j", () => (low += 1), {priority: PRIORITY.widget})}});
        render(KeysProbe, {props: {layerOf: () => layer("tree", "j", () => (high += 1), {priority: PRIORITY.transient})}});

        press("j");

        expect({low, high}).toEqual({low: 0, high: 1});
    });
});

describe("COMPONENT keymap guards", () => {
    it("does not fire while focus is in a text field", () => {
        // The whole basis of a non-modal keymap: typing `j` into the search box
        // must type a `j`.
        let fired = 0;
        render(KeysProbe, {props: {layerOf: () => layer("probe", "j", () => (fired += 1))}});
        const input = document.createElement("input");
        document.body.append(input);

        press("j", input);

        expect(fired).toBe(0);
        input.remove();
    });

    it("still fires when focus is on a checkbox, which does not swallow letters", () => {
        // The column menu is checkboxes; `j` has to keep working there.
        let fired = 0;
        render(KeysProbe, {props: {layerOf: () => layer("probe", "j", () => (fired += 1))}});
        const box = document.createElement("input");
        box.type = "checkbox";
        document.body.append(box);

        press("j", box);

        expect(fired).toBe(1);
        box.remove();
    });

    it("leaves the arrows to a focused radio, and takes the other keys", () => {
        const fired: string[] = [];
        const bindings = ["ArrowUp", "j"].map((keys) => ({keys, label: keys, group: "Journal" as const, run: () => fired.push(keys)}));
        render(KeysProbe, {props: {layerOf: () => ({id: "list", bindings})}});
        const radio = document.createElement("input");
        radio.type = "radio";
        document.body.append(radio);

        // Not prevented either, or the browser wouldn't move the choice.
        expect(press("ArrowUp", radio).defaultPrevented).toBe(false);
        press("j", radio);
        press("ArrowUp");

        expect(fired).toEqual(["j", "ArrowUp"]);
        radio.remove();
    });

    it("defers to a handler that already claimed the key", () => {
        // `<svelte:window>` is the bubble phase, so the four pre-existing
        // element-scoped handlers run first. `defaultPrevented` is how they say
        // "mine" without this codebase ever needing `stopPropagation`.
        let fired = 0;
        render(KeysProbe, {props: {layerOf: () => layer("probe", "Escape", () => (fired += 1))}});

        const event = new KeyboardEvent("keydown", {key: "Escape", cancelable: true});
        event.preventDefault();
        keymap.handle(event);

        expect(fired).toBe(0);
    });

    it("ignores a keystroke that is mid-IME-composition", () => {
        let fired = 0;
        render(KeysProbe, {props: {layerOf: () => layer("probe", "j", () => (fired += 1))}});

        keymap.handle(new KeyboardEvent("keydown", {key: "j", isComposing: true, cancelable: true}));

        expect(fired).toBe(0);
    });

    it("leaves a field's composing Escape to the input method, as Safari reports it", () => {
        let fired = 0;
        const bindings = [{keys: "Escape", label: "close", group: "Journal" as const, fields: true, run: () => (fired += 1)}];
        render(KeysProbe, {props: {layerOf: () => ({id: "probe", bindings})}});
        const field = document.body.appendChild(document.createElement("input"));
        const press = (init: KeyboardEventInit): void => {
            const event = new KeyboardEvent("keydown", {key: "Escape", bubbles: true, cancelable: true, ...init});
            field.dispatchEvent(event);
            keymap.handle(event);
        };

        press({keyCode: 229});
        expect(fired).toBe(0);
        press({});
        field.remove();

        expect(fired).toBe(1);
    });

    it("fires a `once` binding on the first press of a held key, not on its repeats", () => {
        let once = 0;
        let held = 0;
        render(KeysProbe, {
            props: {
                layerOf: () => ({
                    id: "probe",
                    bindings: [
                        {keys: " ", label: "write", group: "Journal", once: true, run: () => (once += 1)},
                        {keys: "j", label: "move", group: "Journal", run: () => (held += 1)},
                    ],
                }),
            },
        });

        press(" ");
        const repeat = press(" ", document.body, {repeat: true});
        press("j");
        press("j", document.body, {repeat: true});

        expect(once).toBe(1);
        expect(repeat.defaultPrevented).toBe(true);
        expect(held).toBe(2);
    });

    it("preventDefaults a key it claims, so `/` does not type into the field it focuses", () => {
        render(KeysProbe, {props: {layerOf: () => layer("probe", "/", () => {})}});

        expect(press("/").defaultPrevented).toBe(true);
    });
});

describe("COMPONENT keymap chords", () => {
    it("arms a prefix, shows it, then completes it", () => {
        let fired = 0;
        render(KeysProbe, {props: {layerOf: () => layer("probe", "g j", () => (fired += 1))}});

        press("g");
        expect(keymap.pending).toBe("g");

        press("j");
        expect({fired, pending: keymap.pending}).toEqual({fired: 1, pending: ""});
    });

    it("disarms when focus moves into a field mid-chord", () => {
        // Otherwise: press `g`, click the search box, type `j` — and the `j`
        // vanishes into a chord completed minutes later.
        render(KeysProbe, {props: {layerOf: () => layer("probe", "g j", () => {})}});
        const input = document.createElement("input");
        document.body.append(input);

        press("g");
        press("j", input);

        expect(keymap.pending).toBe("");
        input.remove();
    });

    it("disarms on Escape", () => {
        render(KeysProbe, {props: {layerOf: () => layer("probe", "g j", () => {})}});

        press("g");
        press("Escape");

        expect(keymap.pending).toBe("");
    });
});

describe("COMPONENT always bindings (zoom)", () => {
    it("fires an `always` chord from inside a field and prevents the browser's default", () => {
        let zoomed = 0;
        let typed = 0;
        render(KeysProbe, {
            props: {
                layerOf: (): Layer => ({
                    id: "global",
                    bindings: [
                        {keys: "ctrl+0", label: "Actual size", group: "Global", run: () => (zoomed += 1), always: true},
                        {keys: "j", label: "down", group: "Journal", run: () => (typed += 1)},
                    ],
                }),
            },
        });
        const input = document.createElement("input");
        document.body.append(input);

        const zoom = press("0", input, {ctrlKey: true});
        const letter = press("j", input);
        input.remove();

        expect({zoomed, typed}).toEqual({zoomed: 1, typed: 0});
        expect(zoom.defaultPrevented).toBe(true);
        expect(letter.defaultPrevented).toBe(false);
    });
});

describe("COMPONENT field-scoped bindings", () => {
    it("fires a `fields` chord from a field inside its scope, and not from one outside", () => {
        let moved = 0;
        const grid = document.createElement("div");
        const cell = document.createElement("input");
        grid.append(cell);
        const other = document.createElement("input");
        document.body.append(grid, other);
        render(KeysProbe, {
            props: {
                layerOf: (): Layer => ({
                    id: "grid",
                    bindings: [{keys: "alt+ArrowUp", label: "Move up", group: "Bill table", run: () => (moved += 1), fields: true, within: () => grid}],
                }),
            },
        });

        const inGrid = press("ArrowUp", cell, {altKey: true});
        const elsewhere = press("ArrowUp", other, {altKey: true});
        grid.remove();
        other.remove();

        expect(moved).toBe(1);
        expect(inGrid.defaultPrevented).toBe(true);
        expect(elsewhere.defaultPrevented).toBe(false);
    });

    it("takes a macOS Option+Shift letter, dead key or not, as its Alt+Shift chord", () => {
        let added = 0;
        render(KeysProbe, {
            props: {
                layerOf: (): Layer => ({
                    id: "grid",
                    bindings: [{keys: "alt+E", label: "Add", group: "Bill table", run: () => (added += 1), fields: true}],
                }),
            },
        });
        const input = document.createElement("input");
        document.body.append(input);

        press("Dead", input, {altKey: true, shiftKey: true, code: "KeyE"});
        // Option+E alone is the acute accent's dead key: still the field's.
        const accent = press("Dead", input, {altKey: true, code: "KeyE"});
        input.remove();

        expect(added).toBe(1);
        expect(accent.defaultPrevented).toBe(false);
    });
});

// The time slot keys, through the real store and real
// KeyboardEvents. jsdom's platform is whatever the host says, so each press is
// the current platform's own spelling.
describe("COMPONENT per-platform digit chords", () => {
    const toggle = IS_MAC ? {key: "¡", altKey: true, metaKey: true, code: "Digit1"} : {key: "!", ctrlKey: true, shiftKey: true, code: "Digit1"};
    const adjust = IS_MAC ? {altKey: true, metaKey: true, code: "ArrowDown"} : {ctrlKey: true, shiftKey: true, code: "ArrowDown"};

    function slotLayer(onToggle: () => void, onAdjust: () => void): Layer {
        return {
            id: "time",
            bindings: [
                {keys: "ctrl+shift+1", macKeys: "meta+alt+1", label: "Toggle slot 1", group: "Time", run: onToggle},
                {keys: "ctrl+shift+ArrowDown", macKeys: "meta+alt+ArrowDown", label: "Adjust down", group: "Time", run: onAdjust},
            ],
        };
    }

    it("fires the platform's chord outside a field and claims it", () => {
        let toggled = 0;
        let adjusted = 0;
        render(KeysProbe, {
            props: {
                layerOf: () =>
                    slotLayer(
                        () => (toggled += 1),
                        () => (adjusted += 1)
                    ),
            },
        });
        const {key, ...mods} = toggle;

        const event = press(key, document.body, mods);
        press("ArrowDown", document.body, adjust);

        expect({toggled, adjusted, prevented: event.defaultPrevented}).toEqual({toggled: 1, adjusted: 1, prevented: true});
    });

    it("stays off inside a text field, where Ctrl+Shift+arrows extend the selection", () => {
        let toggled = 0;
        let adjusted = 0;
        render(KeysProbe, {
            props: {
                layerOf: () =>
                    slotLayer(
                        () => (toggled += 1),
                        () => (adjusted += 1)
                    ),
            },
        });
        const input = document.createElement("input");
        document.body.append(input);
        const {key, ...mods} = toggle;

        const event = press("ArrowDown", input, adjust);
        press(key, input, mods);

        expect({toggled, adjusted, prevented: event.defaultPrevented}).toEqual({toggled: 0, adjusted: 0, prevented: false});
        input.remove();
    });
});
