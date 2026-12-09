// A block body from its parts (plan 57 §2): the source lines, a blank line,
// then each display block, `Type` and its indented `key=value` options. The
// server parses and checks what this writes (inspect, preview); this only
// spells it.
import type {DisplaySpec} from "./types.js";

/** A value as the grammar reads it back: bare when it can be, else double-quoted (shlex). */
export function quoteValue(value: string): string {
    if (value !== "" && /^[^\s"'\\#]+$/.test(value)) return value;
    return `"${value.replace(/["\\]/g, (c) => `\\${c}`)}"`;
}

/** One option: a bare key for `yes`, else `key=value`. */
export function optionText(key: string, value: string): string {
    return value.toLowerCase() === "yes" ? key : `${key}=${quoteValue(value)}`;
}

/** A display block's lines. */
export function displayText(display: DisplaySpec): string {
    const options = display.options.filter((o) => o.key.trim() !== "" && o.value.trim() !== "");
    if (options.length === 0) return display.type;
    return `${display.type}\n  ${options.map((o) => optionText(o.key.trim(), o.value.trim())).join(" ")}`;
}

/** The whole body. No displays means a table. */
export function composeBody(source: string, displays: readonly DisplaySpec[]): string {
    const head = source.trim();
    if (displays.length === 0) return `${head}\n`;
    return `${head}\n\n${displays.map(displayText).join("\n\n")}\n`;
}

/** `value` set for `key` (removed when empty), order kept. */
export function setOption(display: DisplaySpec, key: string, value: string): DisplaySpec {
    const options = display.options.filter((o) => o.key !== key || value !== "");
    const at = options.findIndex((o) => o.key === key);
    if (value === "") return {...display, options};
    if (at >= 0) options[at] = {key, value};
    else options.push({key, value});
    return {...display, options};
}

/** The value given for `key`, or "". */
export function optionValue(display: DisplaySpec, key: string): string {
    return [...display.options].reverse().find((o) => o.key === key)?.value ?? "";
}

/** Words typed in a list field (spaces or commas), quoted words kept whole. */
export function splitTerms(text: string): string[] {
    const out: string[] = [];
    for (const m of text.matchAll(/"([^"]*)"|'([^']*)'|([^\s,]+)/g)) out.push(m[1] ?? m[2] ?? m[3]);
    return out.filter((w) => w !== "");
}

/** A list field's text for `terms`. */
export function joinTerms(terms: readonly string[]): string {
    return terms.map((t) => (/[\s,]/.test(t) ? `"${t}"` : t)).join(" ");
}
