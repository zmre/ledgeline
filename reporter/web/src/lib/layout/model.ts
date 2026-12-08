// The dashboard layout editor's model (plan 58 E), on the client: the
// canvas's tracks and areas, drawing and keyboard moves, area names, and
// sections assigned to areas. Pure: the component holds the state, the
// server (reporter-core `layout`) checks it, compacts it and writes it.
//
// Tracks travel as text (`1fr`, `auto`, `200px`, `1.5rem`), as the server
// reads them; areas are 0-based rectangles.

/** The most columns or rows the canvas has. */
export const MAX_TRACKS = 12;

export interface Area {
    name: string;
    row: number;
    column: number;
    rows: number;
    columns: number;
}

export interface Layout {
    columns: string[];
    rows: string[];
    areas: Area[];
    gap: string | null;
}

export interface Cell {
    row: number;
    column: number;
}

export type Rect = Omit<Area, "name">;

/** A report section as the server lists it. */
export interface SectionInfo {
    index: number;
    title: string;
    source: "heading" | "block-title" | "command" | "text" | "none";
    blocks: number;
    area: string | null;
    explicit: string | null;
}

/** Which area each section is in (by section index; null: placed after the areas). */
export type Assignment = (string | null)[];

// ---- tracks -------------------------------------------------------------------

export type TrackKind = "fr" | "auto" | "px" | "rem";

/** A number as the server reads one: up to six digits, up to three decimals. */
const NUMBER = String.raw`(?:\d{1,6}(?:\.\d{1,3})?|\.\d{1,3})`;
const TRACK = new RegExp(`^(${NUMBER})(fr|px|rem)$`, "i");

/** A size as the server takes it (`auto`, or a positive number with fr, px or rem, at most three decimals), tidied; null when it isn't one. */
export function normalizeTrack(text: string): string | null {
    const value = text.trim().toLowerCase();
    if (value === "auto") return "auto";
    const match = TRACK.exec(value);
    if (match === null) return null;
    const n = Number(match[1]);
    if (!Number.isFinite(n) || n <= 0 || n > 100_000) return null;
    return `${n}${match[2]}`;
}

export function trackKind(track: string): TrackKind {
    if (track === "auto") return "auto";
    return (/(fr|px|rem)$/.exec(track)?.[1] ?? "fr") as TrackKind;
}

const GAP_LENGTH = new RegExp(`^(?:0|${NUMBER}(?:px|rem|em|%))$`, "i");

/** A gap (one or two lengths: 0, px, rem, em or %), tidied; null for none (blank); undefined when it isn't one. */
export function normalizeGap(text: string): string | null | undefined {
    const words = text.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length === 0) return null;
    if (words.length > 2 || !words.every((w) => GAP_LENGTH.test(w))) return undefined;
    return words.length === 2 && words[0] === words[1] ? words[0] : words.join(" ");
}

// ---- the canvas ------------------------------------------------------------------

/** The canvas a report without a template starts from: 12 × 12, `1fr` columns, `auto` rows. */
export function defaultLayout(): Layout {
    return {columns: Array<string>(MAX_TRACKS).fill("1fr"), rows: Array<string>(MAX_TRACKS).fill("auto"), areas: [], gap: null};
}

export function rectFrom(a: Cell, b: Cell): Rect {
    const row = Math.min(a.row, b.row);
    const column = Math.min(a.column, b.column);
    return {row, column, rows: Math.abs(a.row - b.row) + 1, columns: Math.abs(a.column - b.column) + 1};
}

export function contains(rect: Rect, cell: Cell): boolean {
    return cell.row >= rect.row && cell.row < rect.row + rect.rows && cell.column >= rect.column && cell.column < rect.column + rect.columns;
}

export function overlaps(a: Rect, b: Rect): boolean {
    return a.row < b.row + b.rows && b.row < a.row + a.rows && a.column < b.column + b.columns && b.column < a.column + a.columns;
}

export function areaAt(layout: Layout, cell: Cell): Area | undefined {
    return layout.areas.find((a) => contains(a, cell));
}

/** The first area `rect` would overlap (other than `except`). */
export function overlapping(layout: Layout, rect: Rect, except?: string): Area | undefined {
    return layout.areas.find((a) => a.name !== except && overlaps(a, rect));
}

/** Areas in first-appearance order (top-left corner, row by row): MBR's order for sections. */
export function sortAreas(areas: Area[]): Area[] {
    return [...areas].sort((a, b) => a.row - b.row || a.column - b.column);
}

/** `layout` with an area over `rect` named `name`, or why not. */
export function addArea(layout: Layout, rect: Rect, name: string): Layout | {error: string} {
    const clash = overlapping(layout, rect);
    if (clash !== undefined) return {error: `That overlaps “${clash.name}”: areas can't share cells.`};
    if (layout.areas.some((a) => a.name === name)) return {error: `There is already an area “${name}”.`};
    return {...layout, areas: sortAreas([...layout.areas, {name, ...rect}])};
}

/** `layout` with area `name` moved or resized to `rect` (inside the grid, overlapping no other area), or why not. */
export function reshapeArea(layout: Layout, name: string, rect: Rect): Layout | {error: string} {
    if (
        rect.row < 0 ||
        rect.column < 0 ||
        rect.rows < 1 ||
        rect.columns < 1 ||
        rect.row + rect.rows > layout.rows.length ||
        rect.column + rect.columns > layout.columns.length
    ) {
        return {error: "That goes outside the grid."};
    }
    const clash = overlapping(layout, rect, name);
    if (clash !== undefined) return {error: `That overlaps “${clash.name}”: areas can't share cells.`};
    return {...layout, areas: sortAreas(layout.areas.map((a) => (a.name === name ? {name, ...rect} : a)))};
}

/** Which edges a resize handle drags (a corner drags two). */
export interface Edges {
    top: boolean;
    bottom: boolean;
    left: boolean;
    right: boolean;
}

/** `rect` with the dragged `edges` moved to take in `cell`; the other edges stay put, and it never shrinks below one cell. */
export function resizeTo(rect: Rect, edges: Edges, cell: Cell): Rect {
    let top = rect.row;
    let left = rect.column;
    let bottom = rect.row + rect.rows - 1;
    let right = rect.column + rect.columns - 1;
    if (edges.top) top = Math.min(cell.row, bottom);
    if (edges.bottom) bottom = Math.max(cell.row, top);
    if (edges.left) left = Math.min(cell.column, right);
    if (edges.right) right = Math.max(cell.column, left);
    return {row: top, column: left, rows: bottom - top + 1, columns: right - left + 1};
}

/** `rect` moved by `rows` and `columns`, kept inside the grid. */
export function moveRect(layout: Layout, rect: Rect, rows: number, columns: number): Rect {
    return {
        ...rect,
        row: Math.max(0, Math.min(layout.rows.length - rect.rows, rect.row + rows)),
        column: Math.max(0, Math.min(layout.columns.length - rect.columns, rect.column + columns)),
    };
}

export function removeArea(layout: Layout, name: string): Layout {
    return {...layout, areas: layout.areas.filter((a) => a.name !== name)};
}

/**
 * `count` columns or rows: new ones take the default size (`1fr` columns,
 * `auto` rows); areas are clipped to the grid, and ones left with no cells
 * go (listed in `removed`).
 */
export function resize(layout: Layout, axis: "columns" | "rows", count: number): {layout: Layout; removed: string[]} {
    const n = Math.max(1, Math.min(MAX_TRACKS, Math.round(count)));
    const tracks = layout[axis].slice(0, n);
    while (tracks.length < n) tracks.push(axis === "columns" ? "1fr" : "auto");
    const removed: string[] = [];
    const areas = layout.areas.flatMap((a) => {
        const start = axis === "columns" ? a.column : a.row;
        if (start >= n) {
            removed.push(a.name);
            return [];
        }
        if (axis === "columns") return [{...a, columns: Math.min(a.columns, n - a.column)}];
        return [{...a, rows: Math.min(a.rows, n - a.row)}];
    });
    return {layout: {...layout, [axis]: tracks, areas}, removed};
}

export function setTrack(layout: Layout, axis: "columns" | "rows", index: number, size: string): Layout {
    const tracks = [...layout[axis]];
    tracks[index] = size;
    return {...layout, [axis]: tracks};
}

// ---- names --------------------------------------------------------------------------

/** Names CSS reads as keywords in `grid-area`. */
const RESERVED = new Set(["auto", "span", "none", "inherit", "initial", "unset", "revert", "revert-layer", "default"]);

/** Whether `name` can name an area: MBR's rule (letters, digits, - and _, not starting with a digit or --) less CSS keywords. */
export function isAreaName(name: string): boolean {
    return (
        name.length > 0 &&
        name.length <= 128 &&
        /^[A-Za-z0-9_-]+$/.test(name) &&
        !/^\d/.test(name) &&
        !name.startsWith("--") &&
        !/^-\d/.test(name) &&
        !RESERVED.has(name.toLowerCase())
    );
}

/** A title as an area name: lower case, words joined by `-`, at most 24 characters. */
export function slug(title: string): string {
    let s = title
        .normalize("NFKD")
        .replace(/[\u0300-\u036f]/g, "")
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-+|-+$/g, "")
        .slice(0, 24)
        .replace(/-+$/, "");
    if (s === "") s = "area";
    if (/^\d/.test(s)) s = `s-${s}`;
    if (RESERVED.has(s)) s = `${s}-area`;
    return s;
}

/** `base`, or `base-2`, `base-3`… when taken. */
export function uniqueName(base: string, taken: Iterable<string>): string {
    const used = new Set(taken);
    if (!used.has(base)) return base;
    for (let n = 2; ; n++) if (!used.has(`${base}-${n}`)) return `${base}-${n}`;
}

/** Rename an area (and its section's assignment), or why not. */
export function renameArea(layout: Layout, assignment: Assignment, from: string, to: string): {layout: Layout; assignment: Assignment} | {error: string} {
    const name = to.trim();
    if (name === from) return {layout, assignment};
    if (!isAreaName(name)) return {error: "Use letters, digits, - and _, starting with a letter."};
    if (layout.areas.some((a) => a.name === name)) return {error: `There is already an area “${name}”.`};
    return {
        layout: {...layout, areas: layout.areas.map((a) => (a.name === from ? {...a, name} : a))},
        assignment: assignment.map((a) => (a === from ? name : a)),
    };
}

// ---- sections --------------------------------------------------------------------------

/** What MBR gives each section today, as the starting assignment (areas the layout lacks become null). */
export function initialAssignment(layout: Layout, sections: SectionInfo[]): Assignment {
    const names = new Set(layout.areas.map((a) => a.name));
    return sections.map((s) => (s.area !== null && names.has(s.area) ? s.area : null));
}

/** Put section `index` in `area` (null: none); whoever had that area loses it. */
export function assign(assignment: Assignment, index: number, area: string | null): Assignment {
    return assignment.map((a, i) => (i === index ? area : area !== null && a === area ? null : a));
}

/** Drop assignments to areas the layout no longer has. */
export function pruneAssignment(layout: Layout, assignment: Assignment): Assignment {
    const names = new Set(layout.areas.map((a) => a.name));
    return assignment.map((a) => (a !== null && names.has(a) ? a : null));
}

/**
 * A newly drawn area's name and section: the first section without an area
 * takes it, and the area is named after it (slugged); with every section
 * placed, it is `area-N`.
 */
export function nameForNewArea(layout: Layout, assignment: Assignment, sections: SectionInfo[]): {name: string; section: number | null} {
    const taken = layout.areas.map((a) => a.name);
    const free = sections.find((s) => assignment[s.index] === null || assignment[s.index] === undefined);
    if (free === undefined) return {name: uniqueName(`area-${layout.areas.length + 1}`, taken), section: null};
    return {name: uniqueName(slug(free.title), taken), section: free.index};
}

/** The section in `area`, if any. */
export function sectionIn(assignment: Assignment, area: string): number | null {
    const at = assignment.indexOf(area);
    return at === -1 ? null : at;
}

// ---- keyboard ----------------------------------------------------------------------------

export interface Cursor {
    /** Where the keyboard is. */
    cursor: Cell;
    /** The other corner of the selection (the cursor itself when nothing is being marked). */
    anchor: Cell;
}

export type KeyCommand =
    | {kind: "move"; cursor: Cursor}
    | {kind: "commit"; rect: Rect}
    | {kind: "edit"; area: Area}
    | {kind: "delete"; area: Area}
    | {kind: "reshape"; area: Area; rect: Rect}
    | {kind: "collapse"; cursor: Cursor};

const STEPS: Record<string, [number, number]> = {ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1]};

const clamp = (n: number, max: number): number => Math.max(0, Math.min(max - 1, n));

/**
 * What a key does on the canvas: arrows move (shift+arrows extend the
 * selection from where it started), Enter commits the selection as an area
 * (or, on one cell of an existing area, edits that area), Delete or
 * Backspace removes the area under the cursor, Escape collapses a
 * selection. On an area, alt+arrows move it a cell and alt+shift+arrows
 * resize it (right and down grow, left and up shrink). Null: the key
 * isn't the canvas's (Tab cycling is {@link cycleArea}).
 */
export function canvasKey(layout: Layout, at: Cursor, key: string, shift: boolean, alt = false): KeyCommand | null {
    const step = STEPS[key];
    if (step !== undefined && alt) {
        const area = areaAt(layout, at.cursor);
        if (area === undefined) return null;
        const rect = shift
            ? {...area, rows: Math.max(1, area.rows + step[0]), columns: Math.max(1, area.columns + step[1])}
            : moveRect(layout, area, step[0], step[1]);
        return {kind: "reshape", area, rect: {row: rect.row, column: rect.column, rows: rect.rows, columns: rect.columns}};
    }
    if (step !== undefined) {
        const cursor = {row: clamp(at.cursor.row + step[0], layout.rows.length), column: clamp(at.cursor.column + step[1], layout.columns.length)};
        return {kind: "move", cursor: {cursor, anchor: shift ? at.anchor : cursor}};
    }
    const single = at.anchor.row === at.cursor.row && at.anchor.column === at.cursor.column;
    if (key === "Enter") {
        const under = areaAt(layout, at.cursor);
        if (single && under !== undefined) return {kind: "edit", area: under};
        return {kind: "commit", rect: rectFrom(at.anchor, at.cursor)};
    }
    if (key === "Delete" || key === "Backspace") {
        const under = areaAt(layout, at.cursor);
        return under === undefined ? null : {kind: "delete", area: under};
    }
    if (key === "Escape" && !single) return {kind: "collapse", cursor: {cursor: at.cursor, anchor: at.cursor}};
    return null;
}

/** The area after (or before) the one at the cursor, in first-appearance order; null past either end (Tab then leaves the canvas). */
export function cycleArea(layout: Layout, cell: Cell, back: boolean): Area | null {
    const areas = sortAreas(layout.areas);
    if (areas.length === 0) return null;
    const current = areaAt(layout, cell);
    if (current === undefined) {
        // From an empty cell: the next area after it in reading order.
        const order = (a: Cell) => a.row * MAX_TRACKS + a.column;
        const here = order(cell);
        const found = back ? [...areas].reverse().find((a) => order(a) < here) : areas.find((a) => order(a) > here);
        return found ?? null;
    }
    const at = areas.findIndex((a) => a.name === current.name);
    return areas[at + (back ? -1 : 1)] ?? null;
}

// ---- preview -------------------------------------------------------------------------------

/** A template as CSS reads it, uncompacted (the preview's until the server answers with the compact one). */
export function cssTemplate(layout: Layout): string {
    const cells: string[][] = layout.rows.map(() => layout.columns.map(() => "."));
    for (const a of layout.areas) for (let r = a.row; r < a.row + a.rows; r++) for (let c = a.column; c < a.column + a.columns; c++) cells[r][c] = a.name;
    const rows = cells.map((row, r) => `"${row.join(" ")}"${layout.rows[r] === "auto" ? "" : ` ${layout.rows[r]}`}`);
    return `${rows.join(" ")} / ${layout.columns.join(" ")}`;
}

/** The order cards appear in the preview: sections in areas, then the rest (placed automatically, after the areas). */
export function previewCards(sections: SectionInfo[], assignment: Assignment): {section: SectionInfo; area: string | null}[] {
    return sections.map((section) => ({section, area: assignment[section.index] ?? null}));
}

/** A stable colour slot (0–7) for an area, by its first-appearance index. */
export function colourSlot(layout: Layout, name: string): number {
    const at = sortAreas(layout.areas).findIndex((a) => a.name === name);
    return at < 0 ? 0 : at % 8;
}

/** Whether two layouts (and assignments) say the same thing. */
export function sameLayout(a: Layout, b: Layout): boolean {
    return JSON.stringify({...a, areas: sortAreas(a.areas)}) === JSON.stringify({...b, areas: sortAreas(b.areas)});
}

/** Dashboard presets in the new-report dialog (their `grid` is set). */
export function isDashboardPreset(presets: readonly {id: string; grid: string | null}[], id: string): boolean {
    return presets.some((p) => p.id === id && p.grid !== null);
}
