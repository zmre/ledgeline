import {describe, expect, it} from "vitest";
import type {ChartBars} from "#lib/journalView/types.js";
import {barName, barScale, otherName, partOf} from "./chartBars";

const bars = (...values: number[]): ChartBars => ({
    by: "payee",
    total: {value: values.reduce((sum, value) => sum + value, 0), formatted: ""},
    rows: values.map((value, i) => ({name: `p${i}`, value, formatted: "", transactions: 1})),
    other: null,
    rest: [],
});

describe("UNIT chart bars", () => {
    it("starts every bar at the left edge while none is below zero", () => {
        const scale = barScale([200, 50]);
        expect(scale.zero).toBe(0);
        expect(scale.span(200)).toEqual({left: 0, width: 100});
        expect(scale.span(50)).toEqual({left: 0, width: 25});
    });

    it("sends a bar below zero left of a zero the others start at", () => {
        const scale = barScale([300, -100]);
        expect(scale.zero).toBe(25);
        expect(scale.span(300)).toEqual({left: 25, width: 75});
        expect(scale.span(-100)).toEqual({left: 0, width: 25});
        // All refunds: they end at the right edge.
        expect(barScale([-10]).span(-10)).toEqual({left: 0, width: 100});
    });

    it("draws nothing for no values", () => {
        expect(barScale([]).span(0)).toEqual({left: 0, width: 0});
    });

    it("gives each bar's part of the total, and none at all when one is below zero", () => {
        const part = partOf(bars(75, 24.5, 0.5));
        expect([part(75), part(24.5), part(0.5)]).toEqual(["75%", "25%", "<1%"]);
        expect(partOf(bars(75, -5))(75)).toBeNull();
        const folded = {...bars(75), rest: bars(-5).rows};
        expect(partOf(folded)(75)).toBeNull();
    });

    it("names what has no name", () => {
        expect(barName("Corner Cafe", "payee")).toBe("Corner Cafe");
        expect(barName(null, "payee")).toBe("(no payee)");
        expect(barName(null, "tag:trip")).toBe("(no tag)");
        expect(barName("", "tag:trip")).toBe("(no value)");
        expect(otherName(37, "payee")).toBe("Other (37 payees)");
        expect(otherName(4, "tag:trip")).toBe("Other (4 values)");
    });
});
