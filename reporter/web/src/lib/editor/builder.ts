// The guided block builder's logic (plan 58 B): how its steps read and
// change a `SourceForm`. Every form it makes still goes to the server
// (`POST /api/editor/source`), whose validator is the only judge of a source;
// these functions only choose fields.
import type {BookAccount, SourceForm} from "./types.js";

// ---- steps ----

export const STEPS = ["what", "measure", "when", "group", "commodity"] as const;
export type Step = (typeof STEPS)[number];

export const STEP_LABELS: Record<Step, string> = {
    what: "What",
    measure: "Measure",
    when: "When",
    group: "Group by",
    commodity: "Commodity",
};

/** The step `delta` away from `step`, clamped to the ends. */
export function stepBy(step: Step, delta: number): Step {
    const at = STEPS.indexOf(step);
    return STEPS[Math.min(STEPS.length - 1, Math.max(0, at + delta))];
}

// ---- measure ----

export type Measure = "change" | "balance" | "count" | "budget";

export const MEASURES: readonly {id: Measure; label: string; flag: string | null; describe: string}[] = [
    {id: "change", label: "Change", flag: null, describe: "what moved in each period"},
    {id: "balance", label: "Balance", flag: "historical", describe: "the running total, from the start of the books (-H)"},
    {id: "count", label: "Count", flag: "count", describe: "how many postings (--count)"},
    {id: "budget", label: "Against goals", flag: "budget", describe: "actuals beside the ~ goals (--budget)"},
];

/** What a form measures. Budget wins over count over balance (the server never writes two). */
export function measureOf(form: SourceForm): Measure {
    if (form.budget) return "budget";
    if (form.count) return "count";
    if (form.historical) return "balance";
    return "change";
}

/** `form` measuring `measure`: the one flag set, the others cleared. */
export function withMeasure(form: SourceForm, measure: Measure): SourceForm {
    return {
        ...form,
        historical: measure === "balance",
        count: measure === "count",
        budget: measure === "budget",
        budgetArg: measure === "budget" ? form.budgetArg : null,
    };
}

// ---- when ----

/** A preset the When step offers: a named period (`-p`) or a start (`-b`, open end). */
export interface WhenPreset {
    id: string;
    label: string;
    period: string | null;
    begin: string | null;
}

export function whenPresets(periods: readonly string[], begins: readonly string[]): WhenPreset[] {
    return [
        ...begins.map((b) => ({id: `begin:${b}`, label: `Since ${b}`, period: null, begin: b})),
        ...periods.map((p) => ({id: `period:${p}`, label: capitalise(p), period: p, begin: null})),
    ];
}

/** The preset `form`'s dates are, or "" (custom or none). */
export function whenPresetOf(form: SourceForm, presets: readonly WhenPreset[]): string {
    return (
        presets.find((p) =>
            p.period !== null
                ? form.period === p.period && form.begin === null && form.end === null
                : form.begin === p.begin && form.period === null && form.end === null
        )?.id ?? ""
    );
}

/** `form` with `preset`'s dates (the other date fields cleared). */
export function withWhen(form: SourceForm, preset: WhenPreset): SourceForm {
    return {...form, period: preset.period, begin: preset.begin, end: null};
}

const capitalise = (text: string): string => text.charAt(0).toUpperCase() + text.slice(1);

// ---- group by ----

export type Grouping = "none" | "pivot" | "depth";

export function groupingOf(form: SourceForm): Grouping {
    if (form.pivot !== null && form.pivot !== "") return "pivot";
    if (form.depth !== null && form.depth !== "") return "depth";
    return "none";
}

/** `form` grouped as `grouping`; `value` is the pivot field or the depth. */
export function withGrouping(form: SourceForm, grouping: Grouping, value: string | null = null): SourceForm {
    const v = value === null || value.trim() === "" ? null : value.trim();
    switch (grouping) {
        case "none":
            return {...form, pivot: null, depth: null};
        case "pivot":
            return {...form, pivot: v ?? form.pivot ?? "payee", depth: null};
        case "depth":
            return {...form, depth: v ?? form.depth ?? "1", pivot: null};
    }
}

// ---- commodity ----

const REGEX_SPECIAL = /[\\^$.*+?()[\]{}|]/g;

/**
 * The query term that keeps one commodity: hledger's `cur:` takes a regular
 * expression matched against the whole symbol, so `$` is written `cur:\$`.
 */
export function commodityTerm(commodity: string): string {
    return `cur:${commodity.replace(REGEX_SPECIAL, (c) => `\\${c}`)}`;
}

/** The commodity a `cur:` term keeps, when it names exactly one (no regex left once unescaped). */
export function commodityOfTerm(term: string): string | null {
    const m = /^cur:(.*)$/i.exec(term);
    if (m === null) return null;
    const raw = m[1];
    let out = "";
    for (let i = 0; i < raw.length; i += 1) {
        const c = raw[i];
        if (c === "\\" && i + 1 < raw.length) {
            out += raw[i + 1];
            i += 1;
        } else if (/[\^$.*+?()[\]{}|]/.test(c)) {
            return null;
        } else {
            out += c;
        }
    }
    return out === "" ? null : out;
}

/** The one commodity `form` keeps, or null (all, or a pattern the builder didn't write). */
export function commodityOf(form: SourceForm): string | null {
    const terms = form.filters.filter((t) => /^cur:/i.test(t));
    return terms.length === 1 ? commodityOfTerm(terms[0]) : null;
}

/** `form` keeping only `commodity` (null: every commodity). Other filters stay in order. */
export function withCommodity(form: SourceForm, commodity: string | null): SourceForm {
    const others = form.filters.filter((t) => !/^cur:/i.test(t));
    return {...form, filters: commodity === null ? others : [...others, commodityTerm(commodity)]};
}

/** The commodity `form` converts to (`-X`), or null. */
export function convertOf(form: SourceForm): string | null {
    return form.valuation === "exchange" && form.valuationArg !== null && form.valuationArg !== "" ? form.valuationArg : null;
}

/** `form` converting to `commodity` (`-X`), or as recorded (null; another valuation is kept). */
export function withConvert(form: SourceForm, commodity: string | null): SourceForm {
    if (commodity !== null) return {...form, valuation: "exchange", valuationArg: commodity};
    if (form.valuation === "exchange") return {...form, valuation: null, valuationArg: null};
    return form;
}

/** Whether a renderer warning is about commodities (the drawer offers the Commodity step for it). */
export function isCommodityWarning(warning: string): boolean {
    return /choose with commodity=|the table has no .+; showing/.test(warning);
}

// ---- what: the account tree ----

export interface AccountRow {
    name: string;
    /** The last segment. */
    leaf: string;
    depth: number;
    kind: string | null;
    postings: number;
}

/**
 * The accounts as tree rows, in name order (parents before children). With
 * `filter`, the accounts whose full name contains every word, and their
 * parents so each match keeps its place in the tree.
 */
export function accountRows(accounts: readonly BookAccount[], filter = ""): AccountRow[] {
    const words = filter
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "");
    const sorted = [...accounts].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    let keep: Set<string> | null = null;
    if (words.length > 0) {
        keep = new Set();
        for (const account of sorted) {
            const name = account.name.toLowerCase();
            if (!words.every((w) => name.includes(w))) continue;
            const parts = account.name.split(":");
            for (let i = 1; i <= parts.length; i += 1) keep.add(parts.slice(0, i).join(":"));
        }
    }
    return sorted
        .filter((a) => keep === null || keep.has(a.name))
        .map((a) => {
            const parts = a.name.split(":");
            return {name: a.name, leaf: parts[parts.length - 1], depth: parts.length - 1, kind: a.kind, postings: a.postings};
        });
}

/** `accounts` with `name` added, or removed when it is there. */
export function toggleAccount(accounts: readonly string[], name: string): string[] {
    return accounts.includes(name) ? accounts.filter((a) => a !== name) : [...accounts, name];
}

/** A safe test id for a name (`expenses:food` → `expenses:food`, spaces → `-`). */
export const testIdPart = (name: string): string => name.replace(/\s+/g, "-");
