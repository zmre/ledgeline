// Moving between Metrics cards by where they are on screen (plan 58 U13):
// `hjkl` go to the nearest card in that direction, `1`–`9` follow reading
// order (rows top to bottom, each left to right). Pure: the page measures
// the cards' rects and hands them in, so this works at any width and with
// any layout (a grid, a wrap, a masonry).

export interface Rect {
    left: number;
    top: number;
    width: number;
    height: number;
}

export type Direction = "left" | "down" | "up" | "right";

const centre = (r: Rect): {x: number; y: number} => ({x: r.left + r.width / 2, y: r.top + r.height / 2});

/** Whether two rects share some of their vertical extent (they sit on one row). */
function sameRow(a: Rect, b: Rect): boolean {
    const overlap = Math.min(a.top + a.height, b.top + b.height) - Math.max(a.top, b.top);
    return overlap > Math.min(a.height, b.height) / 2;
}

/**
 * The indices of `rects` in reading order: rows top to bottom (a card joins
 * a row when it shares most of its height with the row's first card), each
 * row left to right.
 */
export function readingOrder(rects: readonly Rect[]): number[] {
    const byTop = rects.map((rect, index) => ({rect, index})).sort((a, b) => a.rect.top - b.rect.top || a.rect.left - b.rect.left);
    const rows: {first: Rect; items: {rect: Rect; index: number}[]}[] = [];
    for (const item of byTop) {
        const row = rows.find((r) => sameRow(r.first, item.rect));
        if (row === undefined) rows.push({first: item.rect, items: [item]});
        else row.items.push(item);
    }
    return rows.flatMap((row) => row.items.sort((a, b) => a.rect.left - b.rect.left).map((item) => item.index));
}

/**
 * The card to go to from `from` in `direction`: among the cards whose centre
 * lies that way, the nearest, distance across the direction weighing double
 * (so `l` prefers the card beside over one diagonally nearer). Null at an
 * edge.
 */
export function neighbour(rects: readonly Rect[], from: number, direction: Direction): number | null {
    const origin = rects[from];
    if (origin === undefined) return null;
    const o = centre(origin);
    let best: {index: number; score: number} | null = null;
    rects.forEach((rect, index) => {
        if (index === from) return;
        const c = centre(rect);
        const dx = c.x - o.x;
        const dy = c.y - o.y;
        // Along the direction, and across it.
        const [along, across] = direction === "left" ? [-dx, dy] : direction === "right" ? [dx, dy] : direction === "up" ? [-dy, dx] : [dy, dx];
        // Half a pixel of slack: a card exactly level isn't "up".
        if (along <= 0.5) return;
        const score = along + 2 * Math.abs(across);
        if (best === null || score < best.score) best = {index, score};
    });
    return (best as {index: number; score: number} | null)?.index ?? null;
}
