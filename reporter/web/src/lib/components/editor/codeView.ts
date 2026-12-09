// CodeMirror 6 behind CodeEditor.svelte (plan 57 §7: the report source in
// CodeMirror). Only CodeEditor imports this, through `import()`, so
// CodeMirror is its own chunk, fetched when the source view opens. The same
// packages and versions as invoicer/web's template editor; no language
// package: a light overlay marks what matters in a report (frontmatter,
// `ledgeline-report` fences, `---` rules, snapshot markers).
//
// Colours are daisyUI's variables, so the editor follows the app's theme.
import {defaultKeymap, history, historyKeymap, indentWithTab} from "@codemirror/commands";
import {indentUnit} from "@codemirror/language";
import {highlightSelectionMatches, search, searchKeymap} from "@codemirror/search";
import {Compartment, EditorState, RangeSetBuilder} from "@codemirror/state";
import {
    Decoration,
    drawSelection,
    EditorView,
    highlightActiveLine,
    highlightActiveLineGutter,
    highlightSpecialChars,
    keymap,
    lineNumbers,
    ViewPlugin,
    type DecorationSet,
    type ViewUpdate,
} from "@codemirror/view";
import {lineEndingOf, withLineEnding, type LineEnding} from "./lineEnding";

export interface CodeViewOptions {
    doc: string;
    label: string;
    testid: string;
    onChange: (text: string) => void;
}

export interface CodeView {
    setValue(text: string): void;
    focusAt(offset: number): void;
    destroy(): void;
}

export type LineKind = "frontmatter" | "fence" | "block" | "rule" | "marker" | "heading";

/** What each line of a report is, for colouring (exported for the tests). */
export function lineKinds(text: string): (LineKind | null)[] {
    const lines = text.split("\n");
    const out: (LineKind | null)[] = [];
    let inFront = lines[0]?.trimEnd() === "---";
    let fence: string | null = null;
    lines.forEach((raw, i) => {
        const line = raw.trimEnd();
        if (inFront) {
            out.push("frontmatter");
            if (i > 0 && (line === "---" || line === "...")) inFront = false;
            return;
        }
        if (fence !== null) {
            if (line.trim().startsWith(fence) && line.trim().replaceAll(fence[0], "") === "") {
                fence = null;
                out.push("fence");
            } else out.push("block");
            return;
        }
        const open = /^\s{0,3}(`{3,}|~{3,})\s*ledgeline-report\s*$/.exec(line);
        if (open !== null) {
            fence = open[1];
            out.push("fence");
        } else if (/^\s{0,3}---(\s+\{.*\})?\s*$/.test(line)) out.push("rule");
        else if (/^<!-- \/?ledgeline-report:/.test(line)) out.push("marker");
        else if (/^#{1,6}\s/.test(line)) out.push("heading");
        else out.push(null);
    });
    return out;
}

const marks: Record<LineKind, Decoration> = {
    frontmatter: Decoration.line({class: "cm-lr-front"}),
    fence: Decoration.line({class: "cm-lr-fence"}),
    block: Decoration.line({class: "cm-lr-block"}),
    rule: Decoration.line({class: "cm-lr-rule"}),
    marker: Decoration.line({class: "cm-lr-marker"}),
    heading: Decoration.line({class: "cm-lr-heading"}),
};

function decorate(view: EditorView): DecorationSet {
    const builder = new RangeSetBuilder<Decoration>();
    const kinds = lineKinds(view.state.doc.toString());
    kinds.forEach((kind, i) => {
        if (kind !== null) builder.add(view.state.doc.line(i + 1).from, view.state.doc.line(i + 1).from, marks[kind]);
    });
    return builder.finish();
}

const overlay = ViewPlugin.fromClass(
    class {
        decorations: DecorationSet;
        constructor(view: EditorView) {
            this.decorations = decorate(view);
        }
        update(update: ViewUpdate) {
            if (update.docChanged) this.decorations = decorate(update.view);
        }
    },
    {decorations: (v) => v.decorations}
);

const faint = (name: string, pct: number): string => `color-mix(in oklab, var(--color-${name}) ${pct}%, transparent)`;

const theme = EditorView.theme({
    "&": {height: "100%", backgroundColor: "var(--color-base-100)", color: "var(--color-base-content)"},
    "&.cm-focused": {outline: "none"},
    ".cm-scroller": {fontFamily: "inherit", lineHeight: "inherit", overflow: "auto"},
    ".cm-content": {padding: "0.5rem 0", caretColor: "var(--color-base-content)"},
    ".cm-line": {padding: "0 0.75rem"},
    ".cm-cursor, .cm-dropCursor": {borderLeftColor: "var(--color-base-content)"},
    "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
        backgroundColor: `${faint("primary", 30)} !important`,
    },
    ".cm-activeLine": {backgroundColor: faint("base-content", 5)},
    ".cm-gutters": {backgroundColor: "var(--color-base-200)", color: faint("base-content", 50), borderRight: "1px solid var(--color-base-300)"},
    ".cm-activeLineGutter": {backgroundColor: faint("base-content", 8), color: "var(--color-base-content)"},
    ".cm-searchMatch": {backgroundColor: faint("warning", 30)},
    ".cm-panels": {backgroundColor: "var(--color-base-200)", color: "var(--color-base-content)"},
    ".cm-lr-front": {color: faint("base-content", 65)},
    ".cm-lr-fence": {color: "var(--color-primary)", fontWeight: "600"},
    ".cm-lr-block": {backgroundColor: faint("primary", 7)},
    ".cm-lr-rule": {color: "var(--color-secondary)", fontWeight: "600"},
    ".cm-lr-marker": {color: faint("base-content", 45), fontStyle: "italic"},
    ".cm-lr-heading": {fontWeight: "600"},
});

/** The editor's line separator for a text: CRLF reports keep CRLF on save. */
function separator(eol: LineEnding) {
    return eol === "\r\n" ? EditorState.lineSeparator.of("\r\n") : [];
}

/** A text as the editor holds it: with a CRLF separator, every break as CRLF
 * (CodeMirror then splits on CRLF only, so a stray lone LF would otherwise
 * sit inside a line). */
function normalised(text: string): {doc: string; eol: LineEnding} {
    const eol = lineEndingOf(text);
    return {doc: eol === "\r\n" ? withLineEnding(text, eol) : text, eol};
}

export function createCodeView(parent: HTMLElement, opts: CodeViewOptions): CodeView {
    let applying = false;
    const lineSep = new Compartment();
    const initial = normalised(opts.doc);
    let eol = initial.eol;
    const view = new EditorView({
        parent,
        state: EditorState.create({
            doc: initial.doc,
            extensions: [
                lineSep.of(separator(eol)),
                lineNumbers(),
                highlightActiveLineGutter(),
                highlightSpecialChars(),
                history(),
                drawSelection(),
                indentUnit.of("  "),
                EditorState.tabSize.of(2),
                highlightActiveLine(),
                highlightSelectionMatches(),
                search({top: true}),
                // Tab indents; Escape then Tab moves focus on (CodeMirror's rule).
                keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
                overlay,
                theme,
                EditorView.lineWrapping,
                EditorView.contentAttributes.of({
                    "aria-label": opts.label,
                    "data-testid": `${opts.testid}-text`,
                    spellcheck: "false",
                    autocapitalize: "off",
                    autocorrect: "off",
                }),
                EditorView.updateListener.of((update) => {
                    // sliceDoc joins lines with the state's separator (CRLF for
                    // a CRLF report); doc.toString() would always use "\n".
                    if (update.docChanged && !applying) opts.onChange(update.state.sliceDoc());
                }),
            ],
        }),
    });
    return {
        setValue(text) {
            if (text === view.state.sliceDoc()) return;
            const next = normalised(text);
            applying = true;
            try {
                // The separator first: a change's text is split into lines by
                // the separator of the state it applies to.
                if (next.eol !== eol) view.dispatch({effects: lineSep.reconfigure(separator(next.eol))});
                eol = next.eol;
                view.dispatch({changes: {from: 0, to: view.state.doc.length, insert: next.doc}});
            } finally {
                applying = false;
            }
        },
        focusAt(offset) {
            const at = Math.max(0, Math.min(offset, view.state.doc.length));
            view.focus();
            view.dispatch({selection: {anchor: at}, effects: EditorView.scrollIntoView(at, {y: "center"})});
        },
        destroy: () => view.destroy(),
    };
}
