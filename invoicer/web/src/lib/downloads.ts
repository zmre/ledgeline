// The iOS app's "Downloading…" notice (plan 51 V11): the books open without
// the notes and templates a cloud provider has not downloaded yet, and the
// server names them (`GET /api/books` `downloading`) until a refresh reads
// them in. This words it.

/** How many names the notice shows before "and N more". */
export const NAMES_SHOWN = 3;

/** A file's name without its folder or extension: `customers/Bluebird Bakery.md` → `Bluebird Bakery`. */
export function shownName(path: string): string {
    const name = path.split("/").pop() ?? path;
    const dot = name.lastIndexOf(".");
    return dot > 0 ? name.slice(0, dot) : name;
}

/**
 * The notice's line for `paths` (books-relative), from `provider` ("iCloud",
 * or null when the folder doesn't say): null when nothing is downloading.
 */
export function downloadingText(paths: readonly string[] | undefined, provider: string | null | undefined): string | null {
    if (paths === undefined || paths.length === 0) return null;
    const from = provider ? ` from ${provider}` : "";
    const names = paths.slice(0, NAMES_SHOWN).map(shownName);
    const more = paths.length - names.length;
    if (paths.length === 1) return `Downloading “${names[0]}”${from}…`;
    const list = names.join(", ") + (more > 0 ? `, and ${more} more` : "");
    return `Downloading ${paths.length} files${from}: ${list}.`;
}
