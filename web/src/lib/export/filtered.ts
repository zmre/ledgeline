// How a workbook says it holds only what a filter picked: in its title, in the
// line under it, and in its file's name, so neither the sheet nor the file can
// be taken for the whole books.

/** A workbook's title, the line under it, and its file's name. */
export interface ExportNames {
    readonly title: string;
    readonly params: string;
    readonly filename: string;
}

/** `names` for figures held to `filter`; unchanged without one. */
export function filteredNames<T extends ExportNames>(names: T, filter: string | undefined): T {
    if (filter === undefined) return names;
    return {
        ...names,
        title: `${names.title} (filtered)`,
        params: [`Only: ${filter}`, names.params].filter((part) => part !== "").join(" · "),
        // After the report's own name, before its dates.
        filename: names.filename.replace(/(?=-\d{4}-|\.[a-z]+$)/, "-filtered"),
    };
}
