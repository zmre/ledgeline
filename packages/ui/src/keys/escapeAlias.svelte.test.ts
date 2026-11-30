import {afterEach, describe, expect, it} from "vitest";
import {installEscapeAlias, isEscapeAlias} from "./escapeAlias.js";

const key = (k: string, mods: Partial<{metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean}> = {}) => ({
    key: k,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    ...mods,
});
const plain = {tagName: "DIV", closest: () => null};
const field = {tagName: "INPUT", type: "text", closest: () => null};

describe("isEscapeAlias", () => {
    it("takes a bare backtick outside a field", () => {
        expect(isEscapeAlias(key("`"), plain)).toBe(true);
    });

    it("leaves a backtick to a field that types it", () => {
        expect(isEscapeAlias(key("`"), field)).toBe(false);
    });

    it("leaves a modified backtick alone", () => {
        expect(isEscapeAlias(key("`", {metaKey: true}), plain)).toBe(false);
        expect(isEscapeAlias(key("`", {shiftKey: true}), plain)).toBe(false);
    });

    it("takes ⌘. everywhere, even while typing", () => {
        expect(isEscapeAlias(key(".", {metaKey: true}), plain)).toBe(true);
        expect(isEscapeAlias(key(".", {metaKey: true}), field)).toBe(true);
    });

    it("leaves a plain period and other keys alone", () => {
        expect(isEscapeAlias(key("."), plain)).toBe(false);
        expect(isEscapeAlias(key("Escape"), plain)).toBe(false);
    });
});

describe("installEscapeAlias", () => {
    let cleanup = (): void => {};
    afterEach(() => {
        cleanup();
        document.body.innerHTML = "";
    });

    it("turns a backtick into an Escape at its target, and swallows the backtick", () => {
        cleanup = installEscapeAlias(window);
        const button = document.createElement("button");
        document.body.append(button);
        const seen: string[] = [];
        button.addEventListener("keydown", (e) => seen.push(e.key));
        const original = new KeyboardEvent("keydown", {key: "`", bubbles: true, cancelable: true});
        button.dispatchEvent(original);
        expect(seen).toEqual(["Escape"]);
        expect(original.defaultPrevented).toBe(true);
    });

    it("lets a backtick type in a field", () => {
        cleanup = installEscapeAlias(window);
        const input = document.createElement("input");
        document.body.append(input);
        const seen: string[] = [];
        input.addEventListener("keydown", (e) => seen.push(e.key));
        input.dispatchEvent(new KeyboardEvent("keydown", {key: "`", bubbles: true, cancelable: true}));
        expect(seen).toEqual(["`"]);
    });

    it("cancels the topmost open dialog when no listener took the Escape", () => {
        cleanup = installEscapeAlias(window);
        const dialog = document.createElement("dialog");
        dialog.setAttribute("open", "");
        document.body.append(dialog);
        let cancelled = false;
        dialog.addEventListener("cancel", () => (cancelled = true));
        document.body.dispatchEvent(new KeyboardEvent("keydown", {key: ".", metaKey: true, bubbles: true, cancelable: true}));
        expect(cancelled).toBe(true);
        expect(dialog.hasAttribute("open")).toBe(false);
    });

    it("leaves the dialog to a listener that handled the Escape", () => {
        cleanup = installEscapeAlias(window);
        const dialog = document.createElement("dialog");
        dialog.setAttribute("open", "");
        document.body.append(dialog);
        document.body.addEventListener("keydown", (e) => {
            if (e.key === "Escape") e.preventDefault();
        });
        document.body.dispatchEvent(new KeyboardEvent("keydown", {key: "`", bubbles: true, cancelable: true}));
        expect(dialog.hasAttribute("open")).toBe(true);
    });
});
