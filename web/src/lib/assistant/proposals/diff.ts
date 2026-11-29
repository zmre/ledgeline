// A unified diff as lines to colour (plan 49 §7.3). Pure classification: the
// card renders each line as a text node, so a hostile line (`+<img onerror>`)
// is shown as the text it is.

export type DiffLineKind = "add" | "del" | "hunk" | "meta" | "context";

export interface DiffLine {
    kind: DiffLineKind;
    text: string;
}

/** Each line of a unified diff, classified. A trailing newline adds no empty line. */
export function diffLines(diff: string): DiffLine[] {
    const lines = diff.replace(/\r\n?/g, "\n").split("\n");
    if (lines.at(-1) === "") lines.pop();
    // Header lines (`--- a/x`, `+++ b/x`) only come before the first hunk:
    // inside one, a removed line that happens to start "-- " is still a removal.
    let inHunk = false;
    return lines.map((text): DiffLine => {
        if (text.startsWith("@@")) {
            inHunk = true;
            return {kind: "hunk", text};
        }
        if (!inHunk || text.startsWith("\\")) return {kind: "meta", text};
        if (text.startsWith("+")) return {kind: "add", text};
        if (text.startsWith("-")) return {kind: "del", text};
        return {kind: "context", text};
    });
}

/** Lines added and removed, for the file's header. */
export function diffStats(lines: readonly DiffLine[]): {added: number; removed: number} {
    return {added: lines.filter((l) => l.kind === "add").length, removed: lines.filter((l) => l.kind === "del").length};
}
