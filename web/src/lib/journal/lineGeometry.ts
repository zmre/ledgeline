// Variable-height geometry for the virtualized journal list (plan 52 D9–D14).
//
// Two layers, so a zoom never rebuilds anything:
//
// - `buildLineLayout` is the pitch-free part, built once per (total, runs,
//   mode, overrides): where each engine position's slots are, and how many
//   posting lines sit under each slot, as integer prefix sums. O(n) to build.
// - `lineGeometry` puts px pitches on a layout. O(1) to build; every lookup is
//   O(1) or a binary search, and none allocates.
//
// A SLOT is a cursor stop: one per engine position, plus any extra slots an
// expanded position shows under itself (a transfer's two halves, plan 35
// D11). Posting lines are never slots (D14): they only make a slot taller.
// A slot's height is `header + lines × line`, and its offset is
// `slot × header + linesBefore(slot) × line`. With no posting lines anywhere
// that is `slot × header`, the old fixed-pitch arithmetic to the last bit, so
// compact mode reproduces today's numbers exactly (D10).

/** One run of the engine's `/api/journal/layout`: `count` consecutive positions with `lines` posting lines and the D8 `compact` flag. */
export type LayoutRun = readonly [lines: number, compact: boolean, count: number];

/** What the list draws: `compact` is today's one line per row; `auto` expands non-compact rows; `detail` expands every row. */
export type RowsMode = "compact" | "auto" | "detail";

/**
 * A loaded position's local change (D10): `lines` replaces the posting lines the
 * mode gave it (`l` expand or collapse, `L` grouping); `extraSlots` adds a
 * slot under it per entry, each with that many posting lines (a transfer's
 * two halves are `[0, 0]` in compact mode).
 */
export interface PositionOverride {
    readonly lines?: number;
    readonly extraSlots?: readonly number[];
}

export interface LayoutInput {
    /** Positions the filter keeps. */
    readonly total: number;
    /** The engine's runs, in display order. Absent (or compact mode): every position is one header line. */
    readonly runs?: readonly LayoutRun[] | null;
    readonly mode?: RowsMode;
    /** By engine position. Positions outside `[0, total)` are ignored. */
    readonly overrides?: ReadonlyMap<number, PositionOverride> | null;
}

/** What one display slot shows: engine row `position`, or the `half`-th extra slot under it. */
export interface DisplaySlot {
    position: number;
    half: number | null;
}

/** The pitch-free layout: slot mapping and posting-line prefix sums. */
export interface LineLayout {
    /** Engine positions. */
    readonly total: number;
    /** Cursor stops: positions plus extra slots. */
    readonly slots: number;
    /** Posting lines over the whole list; 0 means every slot is one header line. */
    readonly lineCount: number;
    /** Posting lines under `slot`; 0 outside the list. */
    linesOf(slot: number): number;
    /** Posting lines above `slot` (clamped to the list's ends). */
    linesBefore(slot: number): number;
    /** The slot of engine position `position` itself. */
    slotOf(position: number): number;
    /** The engine position (and extra slot) at `slot`. */
    positionAt(slot: number): DisplaySlot;
}

/** The posting lines a position with the engine's `lines` and `compact` shows in `mode`. */
export function modeLines(lines: number, compact: boolean, mode: RowsMode): number {
    if (mode === "compact" || (mode === "auto" && compact)) return 0;
    return wholeLines(lines);
}

/**
 * The posting lines the engine's runs give `position` in `mode`, before any
 * override: what a position shows when nobody has pressed `l` or `L` on it.
 * O(runs); for the few positions a user has toggled, not for windowing.
 */
export function runLinesAt(runs: readonly LayoutRun[] | null, position: number, mode: RowsMode): number {
    if (runs === null || mode === "compact" || position < 0) return 0;
    let start = 0;
    for (const [lines, compact, count] of runs) {
        const size = Number.isFinite(count) && count > 0 ? Math.floor(count) : 0;
        if (position < start + size) return modeLines(lines, compact, mode);
        start += size;
    }
    return 0;
}

/** A non-negative integer line count; anything else (NaN, negative, fractional) is clipped, never trusted. */
function wholeLines(lines: number | undefined): number {
    return lines === undefined || !(lines > 0) ? 0 : Math.min(Math.floor(lines), 0xffff);
}

/** Index of the last element of `sorted[0, length)` that is `<= value`, or -1. */
function lastAtOrBelow(sorted: Int32Array, length: number, value: number): number {
    let lo = 0;
    let hi = length;
    while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (sorted[mid] <= value) lo = mid + 1;
        else hi = mid;
    }
    return lo - 1;
}

/**
 * Build the layout. O(total + k log k) for k overrides; when nothing has a
 * posting line no per-slot array is allocated at all, so the compact list
 * costs what the old arithmetic did.
 */
export function buildLineLayout({total: rawTotal, runs = null, mode = "compact", overrides = null}: LayoutInput): LineLayout {
    const total = Number.isFinite(rawTotal) && rawTotal > 0 ? Math.floor(rawTotal) : 0;

    // Overrides in position order, inside the list.
    const keys: number[] = [];
    if (overrides !== null) for (const position of overrides.keys()) if (Number.isInteger(position) && position >= 0 && position < total) keys.push(position);
    keys.sort((a, b) => a - b);

    // Positions with extra slots, sparse: their position, their own slot, and
    // how many extra slots they have.
    const extraPos = new Int32Array(keys.length);
    const extraSlot = new Int32Array(keys.length);
    const extraCount = new Int32Array(keys.length);
    let extras = 0;
    let shift = 0;
    let anyLines = false;
    for (const position of keys) {
        const override = overrides?.get(position);
        const count = override?.extraSlots?.length ?? 0;
        if (wholeLines(override?.lines) > 0 || override?.extraSlots?.some((lines) => wholeLines(lines) > 0) === true) anyLines = true;
        if (count === 0) continue;
        extraPos[extras] = position;
        extraSlot[extras] = position + shift;
        extraCount[extras] = count;
        extras += 1;
        shift += count;
    }
    const slots = total + shift;
    const shownRuns = mode === "compact" || runs === null ? [] : runs;
    if (shownRuns.some(([lines, compact, count]) => count > 0 && modeLines(lines, compact, mode) > 0)) anyLines = true;

    // Posting lines above each slot; null when there are none anywhere.
    let before: Float64Array | null = null;
    if (anyLines) {
        before = new Float64Array(slots + 1);
        let slot = 0;
        let acc = 0;
        let run = 0;
        let runLeft = 0;
        let runLines = 0;
        let next = 0; // index into `keys`
        for (let position = 0; position < total; position += 1) {
            while (runLeft === 0 && run < shownRuns.length) {
                const [lines, compact, count] = shownRuns[run];
                run += 1;
                runLeft = Number.isFinite(count) && count > 0 ? Math.floor(count) : 0;
                runLines = modeLines(lines, compact, mode);
            }
            let lines = 0;
            if (runLeft > 0) {
                lines = runLines;
                runLeft -= 1;
            }
            const override = next < keys.length && keys[next] === position ? overrides?.get(position) : undefined;
            if (override !== undefined) {
                next += 1;
                if (override.lines !== undefined) lines = wholeLines(override.lines);
            }
            acc += lines;
            slot += 1;
            before[slot] = acc;
            if (override?.extraSlots !== undefined) {
                for (const extra of override.extraSlots) {
                    acc += wholeLines(extra);
                    slot += 1;
                    before[slot] = acc;
                }
            }
        }
    }
    const lineCount = before === null ? 0 : before[slots];
    const linesBefore = (slot: number): number => (before === null || slot <= 0 ? 0 : before[Math.min(slot, slots)]);

    return {
        total,
        slots,
        lineCount,
        linesBefore,
        linesOf: (slot) => (before === null || slot < 0 || slot >= slots ? 0 : before[slot + 1] - before[slot]),
        slotOf(position) {
            // Every extra slot of a position strictly above this one.
            const i = lastAtOrBelow(extraPos, extras, position - 1);
            return i === -1 ? position : position + (extraSlot[i] - extraPos[i]) + extraCount[i];
        },
        positionAt(slot) {
            const i = lastAtOrBelow(extraSlot, extras, slot);
            if (i === -1) return {position: slot, half: null};
            const offset = slot - extraSlot[i];
            if (offset === 0) return {position: extraPos[i], half: null};
            if (offset <= extraCount[i]) return {position: extraPos[i], half: offset - 1};
            const shiftThrough = extraSlot[i] - extraPos[i] + extraCount[i];
            return {position: slot - shiftThrough, half: null};
        },
    };
}

export interface RowWindow {
    start: number; // first rendered slot (inclusive)
    end: number; // one past the last rendered slot
    padTop: number; // px spacer above the rendered slice
    padBottom: number; // px spacer below the rendered slice
}

/** px pitches: a header line's pitch, a posting line's, and the header's drawn height (a card is shorter than its pitch). */
export interface LinePitches {
    readonly header: number;
    readonly line: number;
    /** Defaults to `header`. */
    readonly rowHeight?: number;
}

/** A layout in px. Slots outside the list extend it at the header pitch. */
export interface LineGeometry {
    readonly layout: LineLayout;
    /** The list's full height: the scroll height the spacers keep. */
    readonly totalHeight: number;
    /** px from the list's top to `slot`'s top. */
    offsetOf(slot: number): number;
    /** `slot`'s pitch: its header plus its posting lines. */
    heightOf(slot: number): number;
    /** The slot covering `px`, clamped to the list (-1 when it is empty). */
    slotAt(px: number): number;
    /**
     * The rendered slice for a viewport at `scrollTop`, ± `overscan` slots.
     * Invariant: `padTop + Σ heightOf(start..end) + padBottom === totalHeight`.
     */
    window(scrollTop: number, viewportHeight: number, overscan?: number): RowWindow;
    /** Scroll offset that centres `slot`'s band (or tops it, when it is taller than the viewport). `origin` is where slot 0 begins. */
    centerOffset(slot: number, viewportHeight: number, origin?: number): number;
    /**
     * Smallest scroll offset that brings `slot`'s band into view, or `scrollTop`
     * unchanged when it already is. `headroom` is the sticky header's height,
     * `topInset` the padding above slot 0 (see rowModel.ts `nearestOffset`).
     */
    nearestOffset(scrollTop: number, slot: number, viewportHeight: number, headroom?: number, topInset?: number): number;
    /** Slots in a Ctrl-d / Ctrl-u step from `from`: about half a viewport, always at least 1. */
    halfPageSlots(from: number, direction: 1 | -1, viewportHeight: number): number;
}

export function lineGeometry(layout: LineLayout, {header, line, rowHeight = header}: LinePitches): LineGeometry {
    if (!(header > 0)) throw new RangeError(`lineGeometry: header pitch must be positive, got ${header}`);
    if (!(line >= 0) || !Number.isFinite(line)) throw new RangeError(`lineGeometry: line pitch must be a finite non-negative number, got ${line}`);
    const {slots} = layout;
    // No posting lines: every formula below takes the old fixed-pitch path,
    // and the arithmetic is `n × header` exactly as it was.
    const uniform = layout.lineCount === 0 || line === 0;
    const offsetOf = (slot: number): number => slot * header + layout.linesBefore(slot) * line;
    const totalHeight = offsetOf(slots);

    /** px between the tops of slots `from` and `to` (`from <= to`), as one product per pitch. */
    const span = (from: number, to: number): number => (to - from) * header + (layout.linesBefore(to) - layout.linesBefore(from)) * line;

    /** The largest s (unclamped above, extended at the header pitch) with offsetOf(s) <= px. */
    function floorSlot(px: number): number {
        if (uniform || px < 0) return Math.floor(px / header);
        if (px >= totalHeight) return slots + Math.floor((px - totalHeight) / header);
        let lo = 0;
        let hi = slots; // offsetOf(lo) <= px < offsetOf(hi)
        while (hi - lo > 1) {
            const mid = (lo + hi) >>> 1;
            if (offsetOf(mid) <= px) lo = mid;
            else hi = mid;
        }
        return lo;
    }

    /** The smallest s (extended at the header pitch) with offsetOf(s) >= px. */
    function ceilSlot(px: number): number {
        if (uniform || px <= 0) return Math.ceil(px / header);
        if (px > totalHeight) return slots + Math.ceil((px - totalHeight) / header);
        let lo = 0;
        let hi = slots; // offsetOf(lo) < px <= offsetOf(hi)
        while (hi - lo > 1) {
            const mid = (lo + hi) >>> 1;
            if (offsetOf(mid) < px) lo = mid;
            else hi = mid;
        }
        return hi;
    }

    const heightOf = (slot: number): number => header + layout.linesOf(slot) * line;

    return {
        layout,
        totalHeight,
        offsetOf,
        heightOf,
        slotAt: (px) => (slots === 0 ? -1 : Math.min(slots - 1, Math.max(0, floorSlot(px)))),
        window(scrollTop, viewportHeight, overscan = 10) {
            if (slots <= 0) return {start: 0, end: 0, padTop: 0, padBottom: 0};
            const top = Math.max(0, scrollTop);
            const start = Math.min(Math.max(0, floorSlot(top) - overscan), slots);
            const end = Math.min(slots, Math.max(start, ceilSlot(top + Math.max(0, viewportHeight)) + overscan));
            return {start, end, padTop: offsetOf(start), padBottom: span(end, slots)};
        },
        centerOffset(slot, viewportHeight, origin = 0) {
            return Math.max(0, origin + offsetOf(slot) - Math.max(0, viewportHeight - heightOf(slot)) / 2);
        },
        nearestOffset(scrollTop, slot, viewportHeight, headroom = 0, topInset = 0) {
            // `headroom` counts twice: rows begin `headroom` px into the
            // content (the sticky header's flow space), and the header paints
            // over the top `headroom` px of the viewport (rowModel.ts has the
            // whole story).
            const rowsStart = topInset + headroom;
            const max = Math.max(0, rowsStart + totalHeight - viewportHeight);
            const top = rowsStart + offsetOf(slot);
            const lines = layout.linesOf(slot);
            const bottom = top + rowHeight + lines * line;
            if (top - headroom < scrollTop) return Math.min(max, Math.max(0, top - headroom));
            if (bottom > scrollTop + viewportHeight) {
                // A band taller than the viewport shows its header line, not
                // its last posting. One-line slots keep the old arithmetic.
                const target = lines > 0 ? Math.min(bottom - viewportHeight, top - headroom) : bottom - viewportHeight;
                return Math.max(0, Math.min(max, target));
            }
            return scrollTop;
        },
        halfPageSlots(from, direction, viewportHeight) {
            if (uniform) return Math.max(1, Math.floor(viewportHeight / header / 2));
            const at = Math.min(Math.max(0, from), Math.max(0, slots - 1));
            const to = Math.min(Math.max(0, floorSlot(offsetOf(at) + (direction * viewportHeight) / 2)), Math.max(0, slots - 1));
            return Math.max(1, Math.abs(to - at));
        },
    };
}
