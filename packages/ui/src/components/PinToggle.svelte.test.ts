// A pin the engine refuses leaves the setting as it was, and the box has to say so.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import PinToggle from "./PinToggle.svelte";

const box = (): HTMLInputElement => screen.getByTestId("pin");

describe("COMPONENT PinToggle", () => {
    it("goes back to the stored value when the pin was refused", async () => {
        const onChange = vi.fn();
        const {rerender} = render(PinToggle, {pinned: false, busy: false, onChange, testid: "pin"});
        await fireEvent.click(box());
        expect(onChange).toHaveBeenCalledWith(true);
        await rerender({busy: true});
        expect(box().checked).toBe(true);
        await rerender({busy: false});
        expect(box().checked).toBe(false);
    });

    it("stays where it was put when the pin was taken", async () => {
        const {rerender} = render(PinToggle, {pinned: false, busy: false, onChange: vi.fn(), testid: "pin"});
        await fireEvent.click(box());
        await rerender({busy: true});
        await rerender({pinned: true, busy: false});
        expect(box().checked).toBe(true);
    });
});
