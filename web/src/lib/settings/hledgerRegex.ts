// hledger's regular expressions in the browser. Pure.
//
// hledger's are POSIX extended ones plus `\b`, `\B`, `\<` and `\>`, so a
// pattern can't go to `RegExp` as written: `\d` is the letter d there, and
// `[[:alpha:]]` is a letter. The engine's reader is `rules/exec/regex.rs`; this
// one answers the same for what a `--depth REGEX=N` can hold.

const CLASSES: Readonly<Record<string, string>> = {
    alnum: "0-9A-Za-z",
    alpha: "A-Za-z",
    blank: "\\t ",
    cntrl: "\\x00-\\x1f\\x7f",
    digit: "0-9",
    graph: "!-~",
    lower: "a-z",
    print: " -~",
    punct: "!-\\/:-@\\[-`\\{-~",
    space: "\\t\\n\\v\\f\\r ",
    upper: "A-Z",
    xdigit: "0-9A-Fa-f",
};

const literal = (char: string): string => char.replace(/[\\^$.*+?()[\]{}|/]/, "\\$&");

/** The bracket expression starting at `at`, as RegExp text, and where it ends; null when it doesn't read. */
function bracket(pattern: string, at: number): {text: string; end: number} | null {
    const open = /^\[\^?/.exec(pattern.slice(at))![0];
    let text = open;
    let i = at + open.length;
    // A `]` right after the opening is one of its characters.
    for (let first = true; first || pattern[i] !== "]"; first = false) {
        if (i >= pattern.length) return null;
        const named = /^\[:([a-z]+):\]/.exec(pattern.slice(i));
        if (named !== null) {
            const chars = CLASSES[named[1]!];
            if (chars === undefined) return null;
            text += chars;
            i += named[0].length;
        } else if (/^\[[.=:]/.test(pattern.slice(i))) {
            return null;
        } else {
            // A backslash is an ordinary character here.
            text += /[\\\][^]/.test(pattern[i]!) ? `\\${pattern[i]!}` : pattern[i]!;
            i++;
        }
    }
    return {text: `${text}]`, end: i + 1};
}

/** `pattern` as hledger reads it, case-insensitive and unanchored; null when hledger refuses it. */
export function hledgerRegExp(pattern: string): RegExp | null {
    let out = "";
    // What the next character may do: only an atom can be repeated, and only once, and only something can stand beside a `|`.
    let last: "nothing" | "atom" | "anchor" | "repeat" = "nothing";
    let alternatives = false;
    for (let i = 0; i < pattern.length;) {
        const char = pattern[i]!;
        const bound = char === "{" && /\d/.test(pattern[i + 1] ?? "");
        if (bound || "*+?".includes(char)) {
            const written = bound ? /^\{(\d+)(?:,(\d*))?\}/.exec(pattern.slice(i)) : null;
            if (last !== "atom" || (bound && written === null)) return null;
            out += written?.[0] ?? char;
            i += written?.[0].length ?? 1;
            last = "repeat";
        } else if (char === "[") {
            const read = bracket(pattern, i);
            if (read === null) return null;
            out += read.text;
            i = read.end;
            last = "atom";
        } else if (char === "\\") {
            const next = pattern[i + 1];
            if (next === undefined) return null;
            const boundary = {b: "\\b", B: "\\B", "<": "\\b(?=\\w)", ">": "\\b(?<=\\w)"}[next];
            out += boundary ?? literal(next);
            i += 2;
            last = boundary === undefined ? "atom" : "anchor";
        } else if (char === "|") {
            if (last === "nothing") return null;
            alternatives = true;
            out += char;
            i++;
            last = "nothing";
        } else if (char === "(") {
            if (pattern[i + 1] === "?") return null;
            out += char;
            i++;
            last = "nothing";
        } else if (char === ")") {
            // `()` reads; `(a|)` doesn't.
            if (last === "nothing" && pattern[i - 1] === "|") return null;
            out += char;
            i++;
            last = "atom";
        } else if (char === "^" || char === "$") {
            out += char;
            i++;
            last = "anchor";
        } else {
            out += char === "." ? char : literal(char);
            i++;
            last = "atom";
        }
    }
    if (alternatives && last === "nothing") return null;
    try {
        return new RegExp(out, "im");
    } catch {
        return null; // An unbalanced parenthesis, or a bound or range the wrong way round.
    }
}
