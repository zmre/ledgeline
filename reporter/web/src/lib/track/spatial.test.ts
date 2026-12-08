import {describe, expect, it} from "vitest";
import {neighbour, readingOrder, type Rect} from "./spatial";

/** A grid of `cols` columns, cards 100×80 with a 10px gap, in DOM order. */
function grid(count: number, cols: number): Rect[] {
    return Array.from({length: count}, (_, i) => ({left: (i % cols) * 110, top: Math.floor(i / cols) * 90, width: 100, height: 80}));
}

describe("readingOrder", () => {
    it("reads rows top to bottom, each left to right", () => {
        expect(readingOrder(grid(7, 3))).toEqual([0, 1, 2, 3, 4, 5, 6]);
        expect(readingOrder(grid(4, 1))).toEqual([0, 1, 2, 3]);
    });

    it("follows the screen, not the DOM order (a column-flow layout)", () => {
        // DOM order runs down two columns: 0,1,2 on the left, 3,4,5 on the right.
        const rects: Rect[] = [0, 1, 2, 3, 4, 5].map((i) => ({left: i < 3 ? 0 : 110, top: (i % 3) * 90, width: 100, height: 80}));
        expect(readingOrder(rects)).toEqual([0, 3, 1, 4, 2, 5]);
    });

    it("keeps cards of different heights on one row while they share most of it", () => {
        const rects: Rect[] = [
            {left: 0, top: 0, width: 100, height: 120},
            {left: 110, top: 0, width: 100, height: 80},
            {left: 220, top: 4, width: 100, height: 100},
            {left: 110, top: 90, width: 100, height: 80},
        ];
        expect(readingOrder(rects)).toEqual([0, 1, 2, 3]);
    });
});

describe("neighbour", () => {
    const g = grid(7, 3); // 0 1 2 / 3 4 5 / 6

    it("moves by screen position in each direction", () => {
        expect(neighbour(g, 4, "left")).toBe(3);
        expect(neighbour(g, 4, "right")).toBe(5);
        expect(neighbour(g, 4, "up")).toBe(1);
        expect(neighbour(g, 4, "down")).toBe(6);
        expect(neighbour(g, 1, "down")).toBe(4);
    });

    it("stops at the edges", () => {
        expect(neighbour(g, 0, "left")).toBeNull();
        expect(neighbour(g, 0, "up")).toBeNull();
        expect(neighbour(g, 2, "right")).toBeNull();
        expect(neighbour(g, 6, "down")).toBeNull();
    });

    it("prefers the card beside over one diagonally nearer", () => {
        // From 5, left is 4 (beside) rather than 6 (below-left).
        expect(neighbour(g, 5, "left")).toBe(4);
        // From 6 (alone on the last row), up is the card straight above.
        expect(neighbour(g, 6, "up")).toBe(3);
    });

    it("works on one column", () => {
        const col = grid(3, 1);
        expect(neighbour(col, 0, "down")).toBe(1);
        expect(neighbour(col, 1, "right")).toBeNull();
    });

    it("answers null for an unknown card", () => {
        expect(neighbour(g, 42, "left")).toBeNull();
    });
});
