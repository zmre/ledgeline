// CodeMirror 6 behind CodeEditor.svelte. Only
// CodeEditor imports this, and only through `import()`, so CodeMirror is its
// own chunk, fetched when a template is opened; nothing else in the bundle
// grows.
//
// HTML from @codemirror/lang-html (with its CSS and JavaScript inside
// <style> and <script>); Tera on top as a decoration overlay, not a parser:
// `{{ … }}`, `{% … %}` and `{# … #}` are found with one regular expression
// over the whole text (templates are a few kilobytes) and marked, the tag's
// keyword too. The HTML parser reads them as text, which it tolerates even
// inside a tag. No @codemirror/legacy-modes (its jinja2 mode would be a
// further package and still needs mixing with HTML).
//
// CSS is coloured three ways. Inside <style> and in `style="…"` attributes
// lang-html nests lang-css itself (its defaults; the tests check both). A
// child template's `{% block theme %}`, though, is CSS outside any <style>
// (the base wraps it), so HTML reads it as text: a second overlay
// (`cssRanges`) colours it, a small scanner rather than a parser mount,
// which would need @lezer/common and @codemirror/lang-css declared here.
//
// Colours are daisyUI's variables, so the editor follows the app's theme,
// light or dark, with no JavaScript when the theme changes.
import {lineEndingOf, withLineEnding} from "#ui/format/lineEnding.js";
import {defaultKeymap, history, historyKeymap, indentWithTab} from "@codemirror/commands";
import {html} from "@codemirror/lang-html";
import {bracketMatching, HighlightStyle, indentOnInput, indentUnit, syntaxHighlighting} from "@codemirror/language";
import {highlightSelectionMatches, search, searchKeymap} from "@codemirror/search";
import {Compartment, EditorState, RangeSetBuilder, StateEffect, StateField, type Extension} from "@codemirror/state";
import {
    Decoration,
    drawSelection,
    EditorView,
    GutterMarker,
    highlightActiveLine,
    highlightActiveLineGutter,
    highlightSpecialChars,
    keymap,
    lineNumberMarkers,
    lineNumbers,
    type DecorationSet,
} from "@codemirror/view";
import {tags as t} from "@lezer/highlight";

export interface CodeViewOptions {
    doc: string;
    /** The content's accessible name. */
    label: string;
    /** The id of the hint under the field (aria-describedby). */
    describedBy: string;
    readonly: boolean;
    problemLine: number | null;
    /** The test id prefix: `${testid}-text` on the content, `${testid}-problem-line` on the marked number. */
    testid: string;
    onChange: (text: string) => void;
}

/** What CodeEditor.svelte drives. */
export interface CodeView {
    /** Make the text `text`, changing only what differs (so the caret and undo survive). */
    setValue(text: string): void;
    setReadOnly(readonly: boolean): void;
    setProblem(line: number | null): void;
    /** Focus, put the caret at `offset` (in the page's text) and scroll it into view. */
    focusAt(offset: number): void;
    /** The caret's offset in the page's text. */
    caret(): number;
    destroy(): void;
}

// ---- Tera ------------------------------------------------------------------

/** `{{ … }}`, `{% … %}`, `{# … #}`, across lines; an unclosed one runs to the end. */
const TERA = /\{\{[\s\S]*?(?:\}\}|$)|\{%[\s\S]*?(?:%\}|$)|\{#[\s\S]*?(?:#\}|$)/g;
const TERA_KEYWORD = /^\{%-?\s*([a-z_]+)/;

const teraExpr = Decoration.mark({class: "cm-tera cm-tera-expr"});
const teraTag = Decoration.mark({class: "cm-tera cm-tera-tag"});
const teraComment = Decoration.mark({class: "cm-tera-comment"});
const teraKeyword = Decoration.mark({class: "cm-tera-keyword"});

/** The Tera marks over `text` (exported for the tests). */
export function teraRanges(text: string): {from: number; to: number; kind: "expr" | "tag" | "comment" | "keyword"}[] {
    const out: {from: number; to: number; kind: "expr" | "tag" | "comment" | "keyword"}[] = [];
    for (const m of text.matchAll(TERA)) {
        const from = m.index;
        const to = from + m[0].length;
        if (to === from) continue;
        const open = m[0][1];
        if (open === "#") {
            out.push({from, to, kind: "comment"});
            continue;
        }
        out.push({from, to, kind: open === "{" ? "expr" : "tag"});
        if (open === "%") {
            const kw = TERA_KEYWORD.exec(m[0]);
            if (kw !== null) {
                const at = from + m[0].indexOf(kw[1], 2);
                out.push({from: at, to: at + kw[1].length, kind: "keyword"});
            }
        }
    }
    return out;
}

function teraDecorations(state: EditorState): DecorationSet {
    const builder = new RangeSetBuilder<Decoration>();
    const marks = {expr: teraExpr, tag: teraTag, comment: teraComment, keyword: teraKeyword};
    // Already in document order: a keyword follows (and sits inside) its tag.
    for (const r of teraRanges(state.doc.toString())) builder.add(r.from, r.to, marks[r.kind]);
    return builder.finish();
}

const teraField = StateField.define<DecorationSet>({
    create: teraDecorations,
    update: (deco, tr) => (tr.docChanged ? teraDecorations(tr.state) : deco),
    provide: (f) => EditorView.decorations.from(f),
});

// ---- CSS in the theme block -------------------------------------------------

export type CssKind = "selector" | "atrule" | "property" | "number" | "string" | "comment";

/** `{% block theme %}` and the `{% endblock %}` after it. */
const THEME_OPEN = /\{%-?\s*block\s+theme\s*-?%\}/g;
const BLOCK_CLOSE = /\{%-?\s*endblock\b[^%]*%\}/g;
/** A number with its unit, or a hex colour; not a digit inside a name (`h1`). */
const CSS_NUMBER = /#[0-9a-fA-F]{3,8}\b|(?<![\w-])-?(?:\d+\.?\d*|\.\d+)(?:[a-zA-Z]+|%)?/g;

/** `text` with `[from, to)` ranges blanked, so offsets stay put. */
function blank(text: string, ranges: {from: number; to: number}[]): string {
    let out = text;
    for (const r of ranges) out = out.slice(0, r.from) + " ".repeat(r.to - r.from) + out.slice(r.to);
    return out;
}

/** The CSS marks in `css` (Tera already blanked), offset by `base`. */
function scanCss(css: string, base: number, out: {from: number; to: number; kind: CssKind}[]): void {
    // Comments and strings first: marked, then blanked for the rest.
    const quoted: {from: number; to: number}[] = [];
    for (const m of css.matchAll(/\/\*[\s\S]*?(?:\*\/|$)|"(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)*'?/g)) {
        if (m[0].length === 0) continue;
        quoted.push({from: m.index, to: m.index + m[0].length});
        out.push({from: base + m.index, to: base + m.index + m[0].length, kind: m[0].startsWith("/*") ? "comment" : "string"});
    }
    const plain = blank(css, quoted);
    const numbers = (from: number, to: number): void => {
        for (const m of plain.slice(from, to).matchAll(CSS_NUMBER))
            out.push({from: base + from + m.index, to: base + from + m.index + m[0].length, kind: "number"});
    };
    // Statements end at `{` (a selector or an at-rule's prelude), `;` or `}` (a declaration).
    let start = 0;
    for (let i = 0; i <= plain.length; i++) {
        const ch = plain[i];
        if (i < plain.length && ch !== "{" && ch !== ";" && ch !== "}") continue;
        const seg = plain.slice(start, i);
        const lead = seg.length - seg.trimStart().length;
        const from = start + lead;
        const to = start + seg.trimEnd().length;
        if (to > from) {
            const at = /^@[\w-]+/.exec(plain.slice(from, to));
            if (at !== null) {
                out.push({from: base + from, to: base + from + at[0].length, kind: "atrule"});
                numbers(from + at[0].length, to);
            } else if (ch === "{") {
                out.push({from: base + from, to: base + to, kind: "selector"});
            } else {
                const name = /^-{0,2}[a-zA-Z][\w-]*(?=\s*:)/.exec(plain.slice(from, to));
                if (name !== null) {
                    out.push({from: base + from, to: base + from + name[0].length, kind: "property"});
                    numbers(from + name[0].length, to);
                }
            }
        }
        start = i + 1;
    }
}

/**
 * The CSS marks in a template's `{% block theme %}` bodies (exported for the
 * tests). A theme block already inside <style> is lang-css's, so it is left
 * alone; Tera inside the block is the Tera overlay's.
 */
export function cssRanges(text: string): {from: number; to: number; kind: CssKind}[] {
    const out: {from: number; to: number; kind: CssKind}[] = [];
    const tera = teraRanges(text).filter((r) => r.kind !== "keyword");
    for (const open of text.matchAll(THEME_OPEN)) {
        const from = open.index + open[0].length;
        const before = text.slice(0, open.index);
        if (before.lastIndexOf("<style") > before.lastIndexOf("</style")) continue;
        BLOCK_CLOSE.lastIndex = from;
        const close = BLOCK_CLOSE.exec(text);
        const to = close === null ? text.length : close.index;
        const inside = tera.filter((r) => r.to > from && r.from < to).map((r) => ({from: Math.max(r.from, from) - from, to: Math.min(r.to, to) - from}));
        scanCss(blank(text.slice(from, to), inside), from, out);
    }
    return out.sort((a, b) => a.from - b.from || b.to - a.to);
}

const cssMarks: Record<CssKind, Decoration> = {
    selector: Decoration.mark({class: "cm-css-selector"}),
    atrule: Decoration.mark({class: "cm-css-atrule"}),
    property: Decoration.mark({class: "cm-css-property"}),
    number: Decoration.mark({class: "cm-css-number"}),
    string: Decoration.mark({class: "cm-css-string"}),
    comment: Decoration.mark({class: "cm-css-comment"}),
};

function cssDecorations(state: EditorState): DecorationSet {
    const builder = new RangeSetBuilder<Decoration>();
    for (const r of cssRanges(state.doc.toString())) builder.add(r.from, r.to, cssMarks[r.kind]);
    return builder.finish();
}

const cssField = StateField.define<DecorationSet>({
    create: cssDecorations,
    update: (deco, tr) => (tr.docChanged ? cssDecorations(tr.state) : deco),
    provide: (f) => EditorView.decorations.from(f),
});

// ---- The problem line --------------------------------------------------------

const setProblemEffect = StateEffect.define<number | null>();
const problemField = StateField.define<number | null>({
    create: () => null,
    update(line, tr) {
        for (const e of tr.effects) if (e.is(setProblemEffect)) return e.value;
        return line;
    },
});

/** The marked line's number, in the gutter in place of the plain one. */
class ProblemNumber extends GutterMarker {
    constructor(
        readonly line: number,
        readonly testid: string
    ) {
        super();
    }
    override eq(other: GutterMarker): boolean {
        return other instanceof ProblemNumber && other.line === this.line;
    }
    override toDOM(): Node {
        const el = document.createElement("span");
        el.className = "cm-problem-number";
        el.dataset.testid = `${this.testid}-problem-line`;
        el.textContent = String(this.line);
        return el;
    }
}

const problemLineDeco = Decoration.line({class: "cm-problem-line"});

function problemExtension(testid: string): Extension {
    /** The marked line's start, or null when there is none (or it is past the end). */
    const start = (state: EditorState): {line: number; from: number} | null => {
        const line = state.field(problemField);
        if (line === null || line < 1 || line > state.doc.lines) return null;
        return {line, from: state.doc.line(line).from};
    };
    return [
        problemField,
        lineNumberMarkers.compute([problemField, "doc"], (state) => {
            const at = start(state);
            const builder = new RangeSetBuilder<GutterMarker>();
            if (at !== null) builder.add(at.from, at.from, new ProblemNumber(at.line, testid));
            return builder.finish();
        }),
        EditorView.decorations.compute([problemField, "doc"], (state) => {
            const at = start(state);
            return at === null ? Decoration.none : Decoration.set([problemLineDeco.range(at.from)]);
        }),
    ];
}

// ---- Theme -----------------------------------------------------------------

/** A daisyUI colour pulled toward the text colour, so it reads on light and dark bases alike. */
const ink = (name: string, pct = 70): string => `color-mix(in oklab, var(--color-${name}) ${pct}%, var(--color-base-content))`;
const faint = (name: string, pct: number): string => `color-mix(in oklab, var(--color-${name}) ${pct}%, transparent)`;

const theme = EditorView.theme({
    "&": {height: "100%", backgroundColor: "var(--color-base-100)", color: "var(--color-base-content)"},
    "&.cm-focused": {outline: "none"},
    // Monospace, size and line height from the wrapper (rem-based, so it scales with the UI).
    ".cm-scroller": {fontFamily: "inherit", lineHeight: "inherit", overflow: "auto"},
    ".cm-content": {padding: "0.5rem 0", caretColor: "var(--color-base-content)"},
    ".cm-line": {padding: "0 0.75rem"},
    ".cm-cursor, .cm-dropCursor": {borderLeftColor: "var(--color-base-content)"},
    "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
        backgroundColor: `${faint("primary", 30)} !important`,
    },
    ".cm-activeLine": {backgroundColor: faint("base-content", 5)},
    ".cm-gutters": {
        backgroundColor: "var(--color-base-200)",
        color: faint("base-content", 50),
        borderRight: "1px solid var(--color-base-300)",
    },
    ".cm-lineNumbers .cm-gutterElement": {padding: "0 0.5rem 0 0.75rem", fontVariantNumeric: "tabular-nums"},
    ".cm-activeLineGutter": {backgroundColor: faint("base-content", 8), color: "var(--color-base-content)"},
    ".cm-problem-line": {backgroundColor: faint("error", 15)},
    ".cm-problem-number": {
        backgroundColor: "var(--color-error)",
        color: "var(--color-error-content)",
        borderRadius: "0.25rem",
        padding: "0 0.25rem",
    },
    ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": {backgroundColor: faint("success", 25), outline: `1px solid ${faint("success", 60)}`},
    ".cm-nonmatchingBracket, &.cm-focused .cm-nonmatchingBracket": {backgroundColor: faint("error", 25)},
    ".cm-searchMatch": {backgroundColor: faint("warning", 30), outline: `1px solid ${faint("warning", 70)}`},
    ".cm-searchMatch.cm-searchMatch-selected": {backgroundColor: faint("warning", 55)},
    ".cm-selectionMatch": {backgroundColor: faint("info", 20)},
    ".cm-panels": {backgroundColor: "var(--color-base-200)", color: "var(--color-base-content)"},
    ".cm-panels.cm-panels-top": {borderBottom: "1px solid var(--color-base-300)"},
    ".cm-panels.cm-panels-bottom": {borderTop: "1px solid var(--color-base-300)"},
    ".cm-panel.cm-search": {fontFamily: "var(--font-sans, sans-serif)", fontSize: "0.875rem", padding: "0.375rem 0.5rem"},
    ".cm-panel.cm-search input, .cm-panel.cm-search button": {fontSize: "inherit"},
    ".cm-textfield": {
        backgroundColor: "var(--color-base-100)",
        color: "var(--color-base-content)",
        border: "1px solid var(--color-base-300)",
        borderRadius: "0.25rem",
    },
    ".cm-button": {
        backgroundImage: "none",
        backgroundColor: "var(--color-base-300)",
        color: "var(--color-base-content)",
        border: "1px solid var(--color-base-300)",
        borderRadius: "0.25rem",
    },
    ".cm-panel.cm-search [name=close]": {color: "var(--color-base-content)"},
    // Tera: tinted, so the template language stands apart from the HTML. The
    // `*` beats the HTML highlighter's classes wherever the two nest.
    ".cm-tera, .cm-tera *": {color: ink("accent", 75)},
    ".cm-tera": {backgroundColor: faint("accent", 10), borderRadius: "0.2rem"},
    ".cm-tera-keyword, .cm-tera-keyword *": {fontWeight: "600"},
    ".cm-tera-comment, .cm-tera-comment *": {color: faint("base-content", 50), fontStyle: "italic"},
    // The theme block's CSS (`cssRanges`), in the colours lang-css gets below.
    ".cm-css-selector": {color: ink("info", 65)},
    ".cm-css-atrule": {color: ink("info", 65)},
    ".cm-css-property": {color: ink("secondary")},
    ".cm-css-number": {color: ink("warning", 60)},
    ".cm-css-string": {color: ink("success", 60)},
    ".cm-css-comment": {color: faint("base-content", 50), fontStyle: "italic"},
});

/** The HTML, CSS and JavaScript colours (exported for the tests). */
export const highlight = HighlightStyle.define([
    {tag: [t.tagName, t.standard(t.tagName)], color: ink("primary")},
    {tag: [t.angleBracket, t.processingInstruction, t.documentMeta], color: faint("base-content", 55)},
    {tag: [t.attributeName, t.propertyName], color: ink("secondary")},
    {tag: [t.attributeValue, t.string, t.special(t.string)], color: ink("success", 60)},
    {tag: [t.number, t.unit, t.bool, t.atom, t.color], color: ink("warning", 60)},
    {tag: [t.keyword, t.modifier, t.operatorKeyword, t.controlKeyword], color: ink("info", 65)},
    {tag: [t.className, t.labelName, t.typeName], color: ink("info", 65)},
    {tag: [t.variableName, t.definition(t.variableName)], color: "var(--color-base-content)"},
    {tag: t.comment, color: faint("base-content", 50), fontStyle: "italic"},
    {tag: t.invalid, color: "var(--color-error)"},
]);

// ---- The view --------------------------------------------------------------

export function createCodeView(parent: HTMLElement, opts: CodeViewOptions): CodeView {
    const readOnly = new Compartment();
    const readOnlyExt = (on: boolean): Extension => [EditorState.readOnly.of(on), EditorView.contentAttributes.of({"aria-readonly": String(on)})];
    // Set while we apply `setValue`, so the change isn't echoed back.
    let applying = false;
    // The text as the page has it. CodeMirror holds every line break as one
    // character, so a CRLF template's ending is put back on the way out and
    // the page's offsets are translated both ways.
    let text = opts.doc;
    let eol = lineEndingOf(text);
    const toView = (offset: number): number => withLineEnding(text.slice(0, offset), "\n").length;
    const toPage = (at: number): number => {
        let offset = 0;
        for (let n = 0; n < at; n++) offset += text.startsWith("\r\n", offset) ? 2 : 1;
        return offset;
    };

    const view = new EditorView({
        parent,
        state: EditorState.create({
            doc: opts.doc,
            extensions: [
                lineNumbers(),
                highlightActiveLineGutter(),
                highlightSpecialChars(),
                history(),
                drawSelection(),
                indentOnInput(),
                indentUnit.of("  "),
                EditorState.tabSize.of(2),
                // No auto-closing tags: typing `>` inserts only `>`, as Tera's tags sit between HTML's.
                html({autoCloseTags: false}),
                syntaxHighlighting(highlight),
                bracketMatching(),
                highlightActiveLine(),
                highlightSelectionMatches(),
                search({top: true}),
                // Tab indents. CodeMirror's own escape hatch keeps focus free:
                // Escape, then Tab within two seconds, moves on; Ctrl+M
                // (Shift+Alt+M on a Mac) makes Tab move focus until pressed again.
                keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
                teraField,
                cssField,
                problemExtension(opts.testid),
                readOnly.of(readOnlyExt(opts.readonly)),
                theme,
                EditorView.contentAttributes.of({
                    "aria-label": opts.label,
                    "aria-describedby": opts.describedBy,
                    "data-testid": `${opts.testid}-text`,
                    spellcheck: "false",
                    autocapitalize: "off",
                    autocorrect: "off",
                }),
                EditorView.updateListener.of((update) => {
                    if (!update.docChanged || applying) return;
                    text = withLineEnding(update.state.doc.toString(), eol);
                    opts.onChange(text);
                }),
            ],
        }),
    });
    view.dispatch({effects: setProblemEffect.of(opts.problemLine)});

    return {
        setValue(value) {
            if (value === text) return;
            text = value;
            eol = lineEndingOf(value);
            const current = view.state.doc.toString();
            const next = withLineEnding(value, "\n");
            if (next === current) return;
            // Only the span that differs, so the caret, the scroll and undo stay put.
            let start = 0;
            const max = Math.min(next.length, current.length);
            while (start < max && next.charCodeAt(start) === current.charCodeAt(start)) start++;
            let end = 0;
            while (end < max - start && next.charCodeAt(next.length - 1 - end) === current.charCodeAt(current.length - 1 - end)) end++;
            applying = true;
            try {
                view.dispatch({changes: {from: start, to: current.length - end, insert: next.slice(start, next.length - end)}});
            } finally {
                applying = false;
            }
        },
        setReadOnly(on) {
            view.dispatch({effects: readOnly.reconfigure(readOnlyExt(on))});
        },
        setProblem(line) {
            if (view.state.field(problemField) !== line) view.dispatch({effects: setProblemEffect.of(line)});
        },
        focusAt(offset) {
            const at = Math.min(toView(Math.max(0, offset)), view.state.doc.length);
            view.focus();
            view.dispatch({selection: {anchor: at}, effects: EditorView.scrollIntoView(at, {y: "center"})});
        },
        caret: () => toPage(view.state.selection.main.head),
        destroy: () => view.destroy(),
    };
}
