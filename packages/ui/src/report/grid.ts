// A report block's table as text (reporter-core's `to_grid_json`): what the
// expanded view's sheet shows.

/** One cell of a block's text grid; amounts carry their exact quantity. */
export interface GridCell {
    text: string;
    quantity?: string;
    commodity?: string;
    precision?: number;
}

export interface GridRow {
    cells: GridCell[];
    strong: boolean;
    depth: number | null;
}

export interface Grid {
    header: string[];
    rows: GridRow[];
}
