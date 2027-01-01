import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import DepthSlider from "./DepthSlider.svelte";

const slider = (): HTMLInputElement => screen.getByLabelText("Account depth");

describe("COMPONENT DepthSlider", () => {
    it.each([true, false])("offers the same range and value on one line or stacked (inline: %s)", (inline) => {
        render(DepthSlider, {depth: 2, max: 4, inline});
        expect([slider().min, slider().max, slider().value]).toEqual(["1", "4", "2"]);
    });

    it("says the depth in words on one line, where there is no scale under it", () => {
        render(DepthSlider, {depth: 2, max: 4, inline: true});
        expect(slider().parentElement?.textContent?.replace(/\s+/g, " ").trim()).toBe("Account depth 2 of 4");
    });

    it("never says a depth past the deepest account", () => {
        render(DepthSlider, {depth: 3, max: 1, inline: true});
        expect(slider().parentElement?.textContent).toMatch(/1\s*of 1/);
    });
});
