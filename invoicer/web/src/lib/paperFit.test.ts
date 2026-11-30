import {describe, expect, it} from "vitest";
import {paperFit, scaledHeight} from "./paperFit";

describe("paperFit", () => {
    it("leaves a page that fits unscaled, as wide as the room", () => {
        expect(paperFit(369, 369)).toEqual({width: 369, scale: 1});
        expect(paperFit(1024, 816)).toEqual({width: 1024, scale: 1});
    });

    it("ignores sub-pixel spill", () => {
        expect(paperFit(368.6, 369)).toEqual({width: 368.6, scale: 1});
    });

    it("lays a wider page out at its own width and scales it down to the room", () => {
        const fit = paperFit(345, 816);
        expect(fit.width).toBe(816);
        expect(fit.scale).toBeCloseTo(345 / 816, 6);
        expect(fit.width * fit.scale).toBeCloseTo(345, 6);
    });

    it("rounds a fractional page width up, so nothing is cut", () => {
        expect(paperFit(400, 816.2).width).toBe(817);
    });

    it("changes nothing before there is anything to measure", () => {
        expect(paperFit(0, 816)).toEqual({width: 0, scale: 1});
        expect(paperFit(Number.NaN, 816)).toEqual({width: 0, scale: 1});
        expect(paperFit(400, 0)).toEqual({width: 400, scale: 1});
        expect(paperFit(400, Number.NaN)).toEqual({width: 400, scale: 1});
    });
});

describe("scaledHeight", () => {
    it("scales the page's height and rounds up", () => {
        expect(scaledHeight(1000, 0.5)).toBe(500);
        expect(scaledHeight(1001, 0.5)).toBe(501);
        expect(scaledHeight(1100, 1)).toBe(1100);
    });

    it("is zero with no height and unscaled with no scale", () => {
        expect(scaledHeight(0, 0.5)).toBe(0);
        expect(scaledHeight(Number.NaN, 0.5)).toBe(0);
        expect(scaledHeight(800, 0)).toBe(800);
    });
});
