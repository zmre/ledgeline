import {render} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import Spark from "./Spark.svelte";

/** Each bar's top and bottom edge, in order. */
function bars(values: readonly number[]): readonly {top: number; bottom: number}[] {
    const {container} = render(Spark, {values, kind: "bar"});
    return [...container.querySelectorAll("rect")].map((rect) => {
        const top = Number(rect.getAttribute("y"));
        return {top, bottom: top + Number(rect.getAttribute("height"))};
    });
}

describe("COMPONENT Spark bars", () => {
    it("grow up from the bottom when nothing is negative", () => {
        const [small, large] = bars([50, 100]);
        expect(small!.bottom).toBeCloseTo(26);
        expect(large).toEqual({top: 2, bottom: 26});
        expect(small!.top).toBeGreaterThan(large!.top);
    });

    it("hang down from zero for a month below it", () => {
        const [up, down, flat] = bars([100, -100, 0]);
        expect(up).toEqual({top: 2, bottom: 14});
        expect(down).toEqual({top: 14, bottom: 26});
        expect(flat).toEqual({top: 14, bottom: 15});
    });
});
