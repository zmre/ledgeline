// Tags inside an entry's comment, and which of them a reader is shown. Pure,
// no imports, so the row model and the edit mapping can both use it.

/**
 * The name of the tag in one comma segment, or null: the text touching the
 * first `:` that has any before it (`parse.rs tag_name_span`), so `ref : 5`
 * is not a tag.
 */
export function tagName(segment: string): string | null {
    return /([^\s:]+):/.exec(segment)?.[1] ?? null;
}

/**
 * Tags an entry is shown without wherever it is only read (the journal's list,
 * its posting lines and the detail sheet): an importer's `id:` is long and
 * tells a person nothing. One with a space in its value is a person's own note
 * and is shown. The editor shows every tag, and what is saved never comes from
 * here.
 */
const UNREAD_TAGS: ReadonlySet<string> = new Set(["id"]);

/** Whether a tag is shown where an entry is only read. */
export function isReadTag(name: string, value: string): boolean {
    return !UNREAD_TAGS.has(name) || /\s/.test(value.trim());
}

/** A comma segment without its tag, when that is one a reader isn't shown: the words before it, or null for none. */
function readSegment(segment: string): string | null {
    const name = tagName(segment);
    if (name === null) return segment;
    const start = segment.indexOf(`${name}:`);
    if (isReadTag(name, segment.slice(start + name.length + 1))) return segment;
    const words = segment.slice(0, start).replace(/[\s;|·–—-]+$/, "");
    return words === "" ? null : words;
}

/** A comment as it is read: as written, without the tags {@link isReadTag} leaves out or a line that held only those. */
export function readComment(comment: string): string {
    const lines = comment.split("\n").flatMap((line) => {
        const segments = line.split(",");
        const read = segments.map(readSegment);
        if (read.every((segment, i) => segment === segments[i])) return [line];
        const text = read
            .filter((segment) => segment !== null)
            .join(",")
            .trim();
        return text === "" ? [] : [text];
    });
    return lines.every((line) => line.trim() === "") ? "" : lines.join("\n");
}
