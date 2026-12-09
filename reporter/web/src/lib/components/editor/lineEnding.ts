// A report's line ending survives the source editor. CodeMirror (by default)
// and a browser textarea both hand back "\n"-only text, so a CRLF report
// would be saved as LF and show up as a whole-file change. Kept apart from
// codeView.ts so the textarea fallback needn't load CodeMirror.

export type LineEnding = "\n" | "\r\n";

/** "\r\n" when the text has any CRLF line break, else "\n". */
export function lineEndingOf(text: string): LineEnding {
    return text.includes("\r\n") ? "\r\n" : "\n";
}

/** Every line break in `text` (CRLF, lone LF or lone CR) as `eol`. */
export function withLineEnding(text: string, eol: LineEnding): string {
    return text.replace(/\r\n|\r|\n/g, eol);
}
