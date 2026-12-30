import {describe, expect, it} from "vitest";
import {listInPlace, pageShift} from "./listInPage.js";

const COVER = 64;
const WINDOW = 800;

describe("UNIT pageShift", () => {
    it("leaves the page alone when the row is on screen", () => {
        expect(pageShift({top: 700, bottom: 740}, 600, COVER, WINDOW)).toBe(0);
    });

    it("brings the whole list in, not just the row, when the row is below the window", () => {
        expect(pageShift({top: 840, bottom: 880}, 768, COVER, WINDOW)).toBe(768 - COVER);
    });

    it("does the same for a row cut by the window's bottom edge", () => {
        expect(pageShift({top: 780, bottom: 820}, 700, COVER, WINDOW)).toBe(700 - COVER);
    });

    it("scrolls back up to a list that has gone under the header", () => {
        expect(pageShift({top: 20, bottom: 60}, -50, COVER, WINDOW)).toBe(-50 - COVER);
    });

    it("goes on to the row when the window is shorter than the list", () => {
        // The list at the cover leaves the row at 330..370 of a 300px window.
        const shift = pageShift({top: 666, bottom: 706}, 400, COVER, 300);

        expect(706 - shift).toBe(300);
    });

    it("never scrolls a row taller than the window past its first line", () => {
        const shift = pageShift({top: 500, bottom: 1500}, 400, COVER, 300);

        expect(500 - shift).toBe(COVER);
    });

    it("ignores a fraction of a pixel", () => {
        expect(pageShift({top: 760.4, bottom: 800.4}, 600, COVER, WINDOW)).toBe(0);
    });
});

describe("UNIT listInPlace", () => {
    it("is true on a page with nothing left to scroll, wherever the list is", () => {
        expect(listInPlace(300, COVER, 0)).toBe(true);
    });

    it("is false while the page can still bring the list up", () => {
        expect(listInPlace(300, COVER, 200)).toBe(false);
    });

    it("is true once the list is at the header, even with page left below it", () => {
        expect(listInPlace(COVER, COVER, 200)).toBe(true);
    });
});
