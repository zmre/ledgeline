// Space and Enter bindings leave a focused control its own press.
import {afterEach, describe, expect, it, vi} from "vitest";
import {activateFocused} from "./activateFocused";

afterEach(() => document.body.replaceChildren());

function focus(html: string): {el: HTMLElement; clicked: ReturnType<typeof vi.fn>} {
    document.body.innerHTML = `<div id="root">${html}</div>`;
    const el = document.querySelector<HTMLElement>("#root > *") as HTMLElement;
    const clicked = vi.fn();
    el.addEventListener("click", clicked);
    el.focus();
    return {el, clicked};
}

describe("activateFocused", () => {
    it.each(["<button>Save</button>", '<a href="#x">Link</a>', '<input type="checkbox">', '<input type="radio">'])("presses %s", (html) => {
        const {clicked} = focus(html);
        expect(activateFocused()).toBe(true);
        expect(clicked).toHaveBeenCalledOnce();
    });

    it("leaves other elements alone", () => {
        const {clicked} = focus('<div tabindex="0">Row</div>');
        expect(activateFocused()).toBe(false);
        expect(clicked).not.toHaveBeenCalled();
    });

    it("skips what the caller handles itself, and controls outside its root", () => {
        const {clicked} = focus('<button data-row="1">Row</button>');
        expect(activateFocused({skip: "[data-row]"})).toBe(false);
        expect(activateFocused({root: document.createElement("div")})).toBe(false);
        expect(clicked).not.toHaveBeenCalled();
    });
});
