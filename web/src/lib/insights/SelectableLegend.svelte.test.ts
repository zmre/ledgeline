// The chart legend's buttons. Where it stands and how names shorten need a
// layout, so those are the browser's; what a press and a hover report is here.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import SelectableLegend from "./SelectableLegend.svelte";

const ENTRIES = [
    {key: "expenses:housing", color: "red", amount: "$45,900.00"},
    {key: "expenses:taxes", color: "green", amount: "$33,720.00"},
];

function mount(selected: string[] = []) {
    const onToggle = vi.fn();
    const onHighlight = vi.fn();
    render(SelectableLegend, {entries: ENTRIES, selected, onToggle, onHighlight});
    return {onToggle, onHighlight, buttons: screen.getAllByRole("button")};
}

describe("COMPONENT SelectableLegend", () => {
    it("names each account with its amount", () => {
        const {buttons} = mount();
        expect(buttons.map((button) => button.getAttribute("title"))).toEqual(["expenses:housing", "expenses:taxes"]);
        expect(buttons[0].textContent).toContain("$45,900.00");
    });

    it("reports a click as a toggle of that account", async () => {
        const {buttons, onToggle} = mount();
        await fireEvent.click(buttons[1]);
        expect(onToggle).toHaveBeenCalledExactlyOnceWith("expenses:taxes");
    });

    it("marks the accounts shown alone as pressed, and none while everything shows", () => {
        const pressed = (buttons: HTMLElement[]) => buttons.map((button) => button.getAttribute("aria-pressed"));
        expect(pressed(mount().buttons)).toEqual(["false", "false"]);
        document.body.innerHTML = "";
        expect(pressed(mount(["expenses:taxes"]).buttons)).toEqual(["false", "true"]);
    });

    it("picks an account out while the pointer or the focus is on it", async () => {
        const {buttons, onHighlight} = mount();
        await fireEvent.pointerEnter(buttons[0]);
        await fireEvent.pointerLeave(buttons[0]);
        await fireEvent.focus(buttons[1]);
        await fireEvent.blur(buttons[1]);
        expect(onHighlight.mock.calls.map(([key]) => key as string | null)).toEqual(["expenses:housing", null, "expenses:taxes", null]);
    });
});
