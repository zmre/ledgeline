// j/k beside the arrows: the bindings a keymap list registers, and a radio
// group's j/k, which choose as ↓/↑ do and leave a list's j/k alone.
import {fireEvent} from "@testing-library/svelte";
import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap, registerKeys} from "#ui/keys/keymap.svelte.js";
import {PRIORITY} from "#ui/keys/types.js";
import {radioStep, upDownBindings} from "./upDown.js";

describe("UNIT upDownBindings", () => {
    it("binds j and ↓ down, k and ↑ up, the arrows off the sheet", () => {
        const move = vi.fn();
        const bindings = upDownBindings({group: "Track", next: "Next", previous: "Previous", move});
        expect(bindings.map((b) => [b.keys, b.label, b.help ?? true])).toEqual([
            ["j", "Next", true],
            ["ArrowDown", "Next", false],
            ["k", "Previous", true],
            ["ArrowUp", "Previous", false],
        ]);
        for (const binding of bindings) binding.run();
        expect(move.mock.calls).toEqual([[1], [1], [-1], [-1]]);
        expect(bindings.filter((b) => b.keys === "j" || b.keys === "k").every((b) => b.enabled === undefined)).toBe(true);
    });

    it("leaves the arrows to a focused radio button or slider, which they already drive, and keeps j/k", () => {
        const bindings = upDownBindings({group: "Track", next: "Next", previous: "Previous", enabled: () => true, move: () => {}});
        const enabledFor = (): string[] => bindings.filter((b) => b.enabled?.() ?? true).map((b) => b.keys);
        const control = document.createElement("input");
        document.body.append(control);
        try {
            expect(enabledFor()).toEqual(["j", "ArrowDown", "k", "ArrowUp"]);
            for (const type of ["radio", "range"]) {
                control.type = type;
                control.focus();
                expect(enabledFor()).toEqual(["j", "k"]);
            }
            control.type = "checkbox";
            control.focus();
            expect(enabledFor()).toEqual(["j", "ArrowDown", "k", "ArrowUp"]);
        } finally {
            control.remove();
        }
    });
});

describe("COMPONENT radioStep", () => {
    let root: HTMLElement;
    let stopList: () => void = () => {};
    const listMoves = vi.fn();

    beforeEach(() => {
        window.addEventListener("keydown", radioStep, {capture: true});
        window.addEventListener("keydown", keymap.handle);
        root = document.createElement("div");
        root.innerHTML = `
            <form>
                <input type="radio" name="shows" value="account" checked>
                <input type="radio" name="shows" value="day" disabled>
                <input type="radio" name="shows" value="day2">
                <input type="radio" name="shows" value="session">
                <input type="radio" name="other" value="x">
                <input type="radio" value="unnamed">
                <input type="text" name="note">
            </form>
            <form><input type="radio" name="shows" value="elsewhere"></form>`;
        document.body.append(root);
        // A list on the page with j/k of its own: it mustn't move while a radio has focus.
        stopList = $effect.root(() =>
            registerKeys({
                id: "test-list",
                priority: PRIORITY.widget,
                bindings: upDownBindings({group: "Track", next: "Next", previous: "Previous", move: listMoves}),
            })
        );
        flushSync();
    });

    afterEach(() => {
        window.removeEventListener("keydown", radioStep, {capture: true});
        window.removeEventListener("keydown", keymap.handle);
        stopList();
        keymap.reset();
        root.remove();
        listMoves.mockClear();
    });

    const radio = (value: string): HTMLInputElement => root.querySelector<HTMLInputElement>(`input[value="${value}"]`) as HTMLInputElement;

    it("chooses the next or previous enabled choice in the group, wrapping, and tells listeners", async () => {
        const changed = vi.fn();
        root.querySelector("form")?.addEventListener("change", (event) => changed((event.target as HTMLInputElement).value));
        radio("account").focus();
        await fireEvent.keyDown(radio("account"), {key: "j"});
        expect(document.activeElement).toBe(radio("day2"));
        expect(radio("day2").checked).toBe(true);
        await fireEvent.keyDown(radio("day2"), {key: "j"});
        await fireEvent.keyDown(radio("session"), {key: "j"});
        expect(document.activeElement).toBe(radio("account"));
        await fireEvent.keyDown(radio("account"), {key: "k"});
        expect(radio("session").checked).toBe(true);
        expect(changed.mock.calls).toEqual([["day2"], ["session"], ["account"], ["session"]]);
        expect(radio("elsewhere").checked).toBe(false);
        expect(listMoves).not.toHaveBeenCalled();
    });

    it("leaves j and k to the page from a radio alone in its group, a radio without a name, a field, or with a modifier", async () => {
        radio("x").focus();
        await fireEvent.keyDown(radio("x"), {key: "j"});
        radio("unnamed").focus();
        await fireEvent.keyDown(radio("unnamed"), {key: "k"});
        expect(listMoves.mock.calls).toEqual([[1], [-1]]);

        const note = root.querySelector<HTMLInputElement>('input[name="note"]') as HTMLInputElement;
        note.focus();
        expect(await fireEvent.keyDown(note, {key: "j"})).toBe(true);
        radio("account").focus();
        expect(await fireEvent.keyDown(radio("account"), {key: "j", metaKey: true})).toBe(true);
        expect(document.activeElement).toBe(radio("account"));
        expect(listMoves).toHaveBeenCalledTimes(2);
    });
});
