import {describe, expect, it} from "vitest";
import {buildLineLayout, lineGeometry, modeLines, runLinesAt, type LayoutRun, type PositionOverride, type RowsMode} from "./lineGeometry";
import {listGeometry, TRANSFER_HALVES, transferOverrides} from "./rowModel";

// ---------------------------------------------------------------------------
// The oracle: rowModel.ts's fixed-pitch functions exactly as they were before
// posting lines, copied verbatim. Compact mode must reproduce every number.
// ---------------------------------------------------------------------------
const old = {
    computeWindow(scrollTop: number, viewportHeight: number, rowPitch: number, total: number, overscan = 10) {
        if (total <= 0) return {start: 0, end: 0, padTop: 0, padBottom: 0};
        const top = Math.max(0, scrollTop);
        const start = Math.min(Math.max(0, Math.floor(top / rowPitch) - overscan), total);
        const end = Math.min(total, Math.max(start, Math.ceil((top + Math.max(0, viewportHeight)) / rowPitch) + overscan));
        return {start, end, padTop: start * rowPitch, padBottom: (total - end) * rowPitch};
    },
    centerOffset(position: number, pitch: number, viewportHeight: number, topInset = 0): number {
        return Math.max(0, topInset + position * pitch - Math.max(0, viewportHeight - pitch) / 2);
    },
    nearestOffset(scrollTop: number, position: number, pitch: number, rowHeight: number, viewportHeight: number, total: number, headroom = 0, topInset = 0) {
        const rowsStart = topInset + headroom;
        const max = Math.max(0, rowsStart + total * pitch - viewportHeight);
        const top = rowsStart + position * pitch;
        const bottom = top + rowHeight;
        if (top - headroom < scrollTop) return Math.min(max, Math.max(0, top - headroom));
        if (bottom > scrollTop + viewportHeight) return Math.max(0, Math.min(max, bottom - viewportHeight));
        return scrollTop;
    },
    halfPageRows(viewportHeight: number, pitch: number): number {
        if (pitch <= 0) return 1;
        return Math.max(1, Math.floor(viewportHeight / pitch / 2));
    },
    displayTotal(total: number, expanded: readonly number[]): number {
        return total + TRANSFER_HALVES * expanded.length;
    },
    slotAt(slot: number, expanded: readonly number[]) {
        let shift = 0;
        for (const position of expanded) {
            const at = position + shift;
            if (slot <= at) break;
            if (slot <= at + TRANSFER_HALVES) return {position, half: slot - at - 1};
            shift += TRANSFER_HALVES;
        }
        return {position: slot - shift, half: null};
    },
    slotOf(position: number, expanded: readonly number[]): number {
        return position + TRANSFER_HALVES * expanded.filter((open) => open < position).length;
    },
};

/** mulberry32: a seeded PRNG, so a failing case reproduces. */
function rng(seed: number): () => number {
    let a = seed >>> 0;
    return () => {
        a = (a + 0x6d2b79f5) >>> 0;
        let t = a;
        t = Math.imul(t ^ (t >>> 15), t | 1);
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}
const int = (r: () => number, below: number): number => Math.floor(r() * below);

/** Random runs covering exactly `total` positions. */
function randomRuns(r: () => number, total: number): LayoutRun[] {
    const runs: LayoutRun[] = [];
    let left = total;
    while (left > 0) {
        const count = Math.min(left, 1 + int(r, 6));
        runs.push([int(r, 5) === 0 ? 2 : 1 + int(r, 9), r() < 0.6, count]);
        left -= count;
    }
    return runs;
}

/** Random sorted distinct positions in [0, total). */
function randomPositions(r: () => number, total: number, odds: number): number[] {
    const out: number[] = [];
    for (let position = 0; position < total; position += 1) if (r() < odds) out.push(position);
    return out;
}

/** Per-position posting lines the runs give in `mode`, the slow way. */
function expand(runs: readonly LayoutRun[], mode: RowsMode, total: number): number[] {
    const out: number[] = [];
    for (const [lines, compact, count] of runs) for (let i = 0; i < count; i += 1) out.push(modeLines(lines, compact, mode));
    while (out.length < total) out.push(0);
    return out.slice(0, total);
}

// Pitches the UI really produces: 100 %, 110 % and 200 % scale, table and card.
const ROOTS = [16, 17.6, 14.4, 32, 11.2];

describe("UNIT lineGeometry: compact mode is today's fixed pitch, exactly", () => {
    it("reproduces computeWindow, centerOffset, nearestOffset and halfPageRows for table and card pitches", () => {
        const r = rng(52);
        for (const root of ROOTS) {
            for (const width of [375, 1024]) {
                const g = listGeometry(width, root);
                for (const total of [0, 1, 3, 37, 1000, 200_000]) {
                    const geo = lineGeometry(buildLineLayout({total}), {header: g.pitch, line: 1.75 * root, rowHeight: g.rowHeight});
                    expect(geo.totalHeight).toBe(total * g.pitch);
                    for (let trial = 0; trial < 60; trial += 1) {
                        const scrollTop = trial < 3 ? [0, total * g.pitch, total * g.pitch + 500][trial] : r() * (total + 5) * g.pitch - 100;
                        const viewport = [0, 600, 800.5, r() * 2000][trial % 4];
                        const overscan = int(r, 15);
                        expect(geo.window(scrollTop, viewport, overscan)).toEqual(old.computeWindow(scrollTop, viewport, g.pitch, total, overscan));
                        const position = int(r, Math.max(1, total));
                        const headroom = [0, 36, 37.5][trial % 3];
                        expect(geo.centerOffset(position, viewport, g.topInset + headroom)).toBe(
                            old.centerOffset(position, g.pitch, viewport, g.topInset + headroom)
                        );
                        expect(geo.nearestOffset(scrollTop, position, viewport, headroom, g.topInset)).toBe(
                            old.nearestOffset(scrollTop, position, g.pitch, g.rowHeight, viewport, total, headroom, g.topInset)
                        );
                        expect(geo.halfPageSlots(position, 1, viewport)).toBe(old.halfPageRows(viewport, g.pitch));
                        expect(geo.halfPageSlots(position, -1, viewport)).toBe(old.halfPageRows(viewport, g.pitch));
                    }
                }
            }
        }
    });

    it("ignores the runs in compact mode, and allocates no per-slot array", () => {
        const runs: LayoutRun[] = [[4, false, 10]];
        const layout = buildLineLayout({total: 10, runs, mode: "compact"});
        expect(layout.lineCount).toBe(0);
        expect(lineGeometry(layout, {header: 40, line: 28}).totalHeight).toBe(400);
    });

    it("reproduces the transfer-half slot mapping, with the same pitch for every slot", () => {
        const r = rng(35);
        for (let trial = 0; trial < 200; trial += 1) {
            const total = int(r, 60);
            const open = randomPositions(r, total, 0.2);
            const layout = buildLineLayout({total, overrides: transferOverrides(open)});
            expect(layout.slots).toBe(old.displayTotal(total, open));
            for (let slot = 0; slot < layout.slots; slot += 1) expect(layout.positionAt(slot)).toEqual(old.slotAt(slot, open));
            for (let position = 0; position < total; position += 1) expect(layout.slotOf(position)).toBe(old.slotOf(position, open));
            const geo = lineGeometry(layout, {header: 40, line: 28});
            const shown = layout.slots;
            for (const scrollTop of [0, 123, shown * 40]) expect(geo.window(scrollTop, 600, 12)).toEqual(old.computeWindow(scrollTop, 600, 40, shown, 12));
        }
    });
});

describe("UNIT lineGeometry: properties over random layouts", () => {
    const modes: RowsMode[] = ["compact", "auto", "detail"];

    it("offsets sum to totalHeight, slotAt inverts offsetOf, and every px lands in the slot that covers it", () => {
        const r = rng(7);
        for (let trial = 0; trial < 150; trial += 1) {
            const total = int(r, 120);
            const mode = modes[trial % 3];
            const runs = randomRuns(r, total);
            const overrides = new Map<number, PositionOverride>();
            for (const position of randomPositions(r, total, 0.15)) {
                const kind = int(r, 3);
                overrides.set(
                    position,
                    kind === 0 ? {extraSlots: [int(r, 3), int(r, 3)]} : kind === 1 ? {lines: int(r, 6)} : {lines: int(r, 4), extraSlots: [0, 1]}
                );
            }
            const layout = buildLineLayout({total, runs, mode, overrides});
            const geo = lineGeometry(layout, {header: 40, line: 28});
            let sum = 0;
            for (let slot = 0; slot < layout.slots; slot += 1) {
                expect(geo.offsetOf(slot)).toBe(sum);
                expect(geo.slotAt(geo.offsetOf(slot))).toBe(slot);
                expect(geo.slotAt(geo.offsetOf(slot) + geo.heightOf(slot) - 0.5)).toBe(slot);
                sum += geo.heightOf(slot);
            }
            expect(geo.totalHeight).toBe(sum);
            // Slot mapping round-trips through the overrides' extra slots.
            for (let position = 0; position < total; position += 1) expect(layout.positionAt(layout.slotOf(position))).toEqual({position, half: null});
            // The window conserves the scroll height and covers the viewport.
            for (let probe = 0; probe < 20; probe += 1) {
                const scrollTop = r() * (sum + 200);
                const viewport = 100 + r() * 900;
                const overscan = int(r, 4);
                const w = geo.window(scrollTop, viewport, overscan);
                let rendered = 0;
                for (let slot = w.start; slot < w.end; slot += 1) rendered += geo.heightOf(slot);
                expect(w.padTop + rendered + w.padBottom).toBeCloseTo(sum, 6);
                if (scrollTop < sum) {
                    expect(w.padTop).toBeLessThanOrEqual(scrollTop);
                    expect(w.padTop + rendered).toBeGreaterThanOrEqual(Math.min(sum, scrollTop + viewport));
                }
            }
        }
    });

    it("composes transfer halves with posting-line overrides", () => {
        // Positions 0..4 with 3 lines each in detail; position 1 is an expanded
        // transfer whose halves have 2 lines each; position 3 is collapsed by `l`.
        const overrides = new Map<number, PositionOverride>([
            [1, {extraSlots: [2, 2]}],
            [3, {lines: 0}],
        ]);
        const layout = buildLineLayout({total: 5, runs: [[3, false, 5]], mode: "detail", overrides});
        const geo = lineGeometry(layout, {header: 40, line: 28});
        expect(layout.slots).toBe(7);
        expect(Array.from({length: 7}, (_, s) => layout.linesOf(s))).toEqual([3, 3, 2, 2, 3, 0, 3]);
        expect(Array.from({length: 7}, (_, s) => layout.positionAt(s))).toEqual([
            {position: 0, half: null},
            {position: 1, half: null},
            {position: 1, half: 0},
            {position: 1, half: 1},
            {position: 2, half: null},
            {position: 3, half: null},
            {position: 4, half: null},
        ]);
        expect(layout.slotOf(4)).toBe(6);
        expect(geo.offsetOf(5)).toBe(5 * 40 + 13 * 28);
        expect(geo.heightOf(5)).toBe(40);
        expect(geo.totalHeight).toBe(7 * 40 + 16 * 28);
    });

    it("auto expands only non-compact positions; detail expands all", () => {
        const runs: LayoutRun[] = [
            [2, true, 3],
            [5, false, 2],
            [2, true, 1],
            [7, false, 1],
        ];
        const heights = (mode: RowsMode): number[] => {
            const geo = lineGeometry(buildLineLayout({total: 7, runs, mode}), {header: 40, line: 28});
            return Array.from({length: 7}, (_, s) => geo.heightOf(s));
        };
        expect(heights("compact")).toEqual([40, 40, 40, 40, 40, 40, 40]);
        expect(heights("auto")).toEqual([40, 40, 40, 180, 180, 40, 236]);
        expect(heights("detail")).toEqual([96, 96, 96, 180, 180, 96, 236]);
        const r = rng(11);
        for (let trial = 0; trial < 50; trial += 1) {
            const total = int(r, 200);
            const random = randomRuns(r, total);
            for (const mode of modes) {
                const layout = buildLineLayout({total, runs: random, mode});
                const want = expand(random, mode, total);
                for (let slot = 0; slot < total; slot += 1) expect(layout.linesOf(slot)).toBe(want[slot]);
            }
        }
    });

    it("clips runs that disagree with total, and bad counts", () => {
        const short = buildLineLayout({total: 5, runs: [[3, false, 2]], mode: "detail"});
        expect([0, 1, 2, 3, 4].map((s) => short.linesOf(s))).toEqual([3, 3, 0, 0, 0]);
        const long = buildLineLayout({total: 2, runs: [[3, false, 9]], mode: "detail"});
        expect(long.lineCount).toBe(6);
        const bad = buildLineLayout({
            total: 3,
            runs: [
                [-4, false, 1],
                [Number.NaN, false, 1],
                [2.7, false, -1],
                [2.7, false, 1],
            ],
            mode: "detail",
        });
        expect([0, 1, 2].map((s) => bad.linesOf(s))).toEqual([0, 0, 2]);
        const outside = buildLineLayout({
            total: 3,
            overrides: new Map([
                [7, {extraSlots: [0, 0]}],
                [-1, {lines: 4}],
            ]),
        });
        expect(outside.slots).toBe(3);
        expect(outside.lineCount).toBe(0);
    });
});

describe("UNIT lineGeometry: reveal and half pages with tall bands", () => {
    // Slot 2 is a 10-line band (40 + 280 = 320px) in a 300px viewport.
    const runs: LayoutRun[] = [
        [0, true, 2],
        [10, false, 1],
        [0, true, 50],
    ];
    const geo = lineGeometry(buildLineLayout({total: 53, runs, mode: "auto"}), {header: 40, line: 28});

    it("centres a band shorter than the viewport and tops one taller", () => {
        expect(geo.centerOffset(3, 600)).toBe(3 * 40 + 280 - (600 - 40) / 2);
        expect(geo.centerOffset(2, 300, 10)).toBe(10 + 80);
    });

    it("reveals a tall band's header line rather than its last posting", () => {
        expect(geo.nearestOffset(0, 2, 300)).toBe(80);
        expect(geo.nearestOffset(0, 2, 300, 36)).toBe(80);
        // A band that fits is revealed by its bottom, as a row was.
        expect(geo.nearestOffset(0, 10, 300)).toBe(10 * 40 + 280 + 40 - 300);
    });

    it("moves about half a viewport, never less than one slot", () => {
        expect(geo.halfPageSlots(0, 1, 300)).toBe(2); // 150px from slot 0 lands in the band
        expect(geo.halfPageSlots(2, 1, 300)).toBe(1); // the band is taller than half a page
        expect(geo.halfPageSlots(3, -1, 300)).toBe(1);
        expect(geo.halfPageSlots(10, 1, 400)).toBe(5);
        expect(geo.halfPageSlots(52, 1, 400)).toBe(1);
    });
});

describe("UNIT runLinesAt: a position's lines before any l or L", () => {
    const runs: LayoutRun[] = [
        [3, false, 2],
        [2, true, 1],
        [0, true, 1],
    ];

    it("reads the run the position falls in, by mode", () => {
        expect(runLinesAt(runs, 0, "auto")).toBe(3);
        expect(runLinesAt(runs, 1, "detail")).toBe(3);
        expect(runLinesAt(runs, 2, "auto")).toBe(0);
        expect(runLinesAt(runs, 2, "detail")).toBe(2);
        expect(runLinesAt(runs, 3, "detail")).toBe(0);
    });

    it("is 0 in compact mode, with no runs, and outside the list", () => {
        expect(runLinesAt(runs, 0, "compact")).toBe(0);
        expect(runLinesAt(null, 0, "detail")).toBe(0);
        expect(runLinesAt(runs, 4, "detail")).toBe(0);
        expect(runLinesAt(runs, -1, "detail")).toBe(0);
    });

    it("agrees with the built layout at every position", () => {
        for (const mode of ["compact", "auto", "detail"] as RowsMode[]) {
            const layout = buildLineLayout({total: 4, runs, mode});
            for (let position = 0; position < 4; position += 1) expect(runLinesAt(runs, position, mode)).toBe(layout.linesOf(position));
        }
    });
});
