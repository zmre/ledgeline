// Every decision the accounts editor makes, as pure functions: no Svelte, no
// DOM, no fetch, so the node test project covers them (a decision inside a
// component is untested by construction). Moved from Ledgeline's
// `web/src/lib/accounts/model.ts` to share it and reshaped for the new
// design: an account's form is ONE ordered list of its own tags plus a note,
// and every field (Type, Display name, Section, Clearing, Closed, the Track
// tags) is a view over that list. The Advanced tag table edits the same list
// directly, so a field and its raw row can never disagree.

import type {AccountEntry, AccountFile, AccountInfo, AccountTag, MainType, SaveAccountEdit, SaveAccountsBody, SaveAccountTag, TypeCode} from "./types";

// ---------------------------------------------------------------------------
// Vocabulary
// ---------------------------------------------------------------------------

/** One option a closed tag accepts. */
export interface SpecialTagOption {
    /** What gets written into the file. */
    readonly value: string;
    /** What the control shows. */
    readonly label: string;
}

/** Where a tag's field lives in the editor. */
export type TagSection = "basics" | "money" | "roles" | "tracking";

/**
 * One tag the apps read for meaning, not just carry as decoration.
 *
 * `kind: "closed"` mirrors a Rust `parse_*_tag` function's accepted
 * vocabulary, restated here because there is no codegen across this seam.
 * `kind: "free"` is a label the account chooses (a balance-sheet line), or a
 * value with its own shape (a date, a unit), offered as a plain field.
 */
export interface SpecialTagSpec {
    /** The tag name, lowercase. Matched against a declaration case-insensitively. */
    readonly key: string;
    readonly label: string;
    /** One or two sentences: what the tag does and which report reads it. */
    readonly help: string;
    readonly kind: "closed" | "free";
    readonly section: TagSection;
    /** What reads it, for Advanced → "Read by". */
    readonly readBy: string;
    /** For `kind: "closed"`: the complete accepted vocabulary, in display order. */
    readonly options?: readonly SpecialTagOption[];
    /** For `kind: "free"`: example values offered as a datalist, not a constraint. */
    readonly suggestions?: readonly string[];
}

/** The type codes and their names. */
export const TYPE_LABELS: Readonly<Record<TypeCode, string>> = {
    A: "Asset",
    L: "Liability",
    E: "Equity",
    R: "Revenue",
    X: "Expense",
    C: "Cash",
    G: "Gain",
    V: "Conversion",
};

/** The five main types, in the order the Type control shows them, with the key that picks each. */
export const MAIN_TYPES: readonly MainType[] = ["A", "L", "E", "R", "X"];

/** A subtype's main type: Cash is an Asset, Gain is Revenue, Conversion is Equity. */
export const MAIN_OF: Readonly<Partial<Record<TypeCode, MainType>>> = {C: "A", G: "R", V: "E"};

/** The subtype a main type can carry, its name and what it does. */
export const SUBTYPE_OF: Readonly<Partial<Record<MainType, {code: TypeCode; label: string; help: string}>>> = {
    A: {code: "C", label: "Cash", help: "Counts as cash on the cash flow statement and in Insights."},
    R: {code: "G", label: "Gain", help: "Investment gains, kept apart from operating revenue."},
    E: {code: "V", label: "Conversion", help: "Holds the other side of currency or commodity conversions."},
};

/** The main type of any code. */
export function mainOf(code: TypeCode): MainType {
    return MAIN_OF[code] ?? (code as MainType);
}

/** `kpi:` choices by main type: an expense only offers the expense roles. */
export const KPI_BY_MAIN: Readonly<Record<MainType, readonly SpecialTagOption[]>> = {
    R: [
        {value: "recurring", label: "Recurring revenue"},
        {value: "usage", label: "Usage revenue"},
    ],
    X: [
        {value: "sales-marketing", label: "Sales & marketing"},
        {value: "rnd", label: "Research & development"},
        {value: "ga", label: "General & administrative"},
    ],
    A: [
        {value: "receivable", label: "Receivable"},
        {value: "prepaid", label: "Prepaid expense"},
    ],
    L: [
        {value: "payable", label: "Payable"},
        {value: "deferred-revenue", label: "Deferred revenue"},
    ],
    E: [],
};

/** The tracker kinds, with what an entry looks like. */
export const TRACK_KINDS: readonly {value: string; label: string; help: string; example: string}[] = [
    {value: "sum", label: "Sum", help: "Adds up per day, week or month.", example: "(fitness:run)  3.1 mi"},
    {value: "level", label: "Level", help: "A reading; the latest one is the value.", example: "(body:weight)  = 181.0 lb"},
    {value: "check", label: "Check", help: "Done or not done, once a day.", example: "(habits:meditate)  1"},
    {value: "duration", label: "Duration", help: "Time spent, from timedot or timeclock.", example: "projects:writing  0.75"},
    {value: "score", label: "Score", help: "A rating, averaged per period.", example: "(mood)  4 pts"},
    {value: "money", label: "Money", help: "Spending, as a normal two-leg transaction.", example: "expenses:coffee  $4.50"},
];

/** The value-less tag that marks a clearing account. Exact name, like the engine's. */
export const CLEARING_TAG = "clearing";

/** The tag that closes an account: hidden from pickers after the date, later postings warned about. */
export const CLOSED_TAG = "closed";

/**
 * Every tag the apps read, in the order a save writes them: what the account
 * IS, what reports call it, where it lands on each statement, its holdings and
 * roles, then the Track tags. Every other tag follows, in file
 * order.
 *
 * Sourced from `reports/account_types.rs::parse_account_type_tag`,
 * `reports/outline.rs`, `reports/income_statement.rs::parse_is_section_tag`,
 * `reports/account_groups.rs::parse_bs_term_tag`,
 * `reports/cash_flow_statement.rs::parse_cf_section_tag`,
 * `holdings/classify.rs::parse_holdings_tag` and `::parse_valuation_tag`,
 * `reports/kpi.rs::parse_kpi_tag`, and Reporter's Track tags.
 */
export const SPECIAL_TAGS: readonly SpecialTagSpec[] = [
    {
        key: "type",
        label: "Type",
        help: "What the account fundamentally is. Every report sorts by it, and guesses it from the name when it isn't set.",
        kind: "closed",
        section: "basics",
        readBy: "every report",
        options: (["A", "L", "E", "R", "X", "C", "V", "G"] as const).map((value) => ({value, label: TYPE_LABELS[value]})),
    },
    {
        key: "name",
        label: "Display name",
        help: "Shown in reports instead of the account name. Not passed down to subaccounts.",
        kind: "free",
        section: "basics",
        readBy: "statements, Holdings",
    },
    {
        key: "issection",
        label: "Income statement section",
        help: "Which box of the income statement this account's activity is grouped into.",
        kind: "closed",
        section: "money",
        readBy: "income statement",
        options: [
            {value: "revenue", label: "Revenue"},
            {value: "cogs", label: "Cost of revenue (COGS)"},
            {value: "opex", label: "Operating expenses"},
            {value: "depreciation", label: "Depreciation & amortization"},
            {value: "interest", label: "Interest"},
            {value: "tax", label: "Taxes"},
            {value: "other", label: "Other (non-operating)"},
        ],
    },
    {
        key: "isgroup",
        label: "Income statement line",
        help: "Accounts with the same label share a line within their section.",
        kind: "free",
        section: "money",
        readBy: "income statement",
    },
    {
        key: "bsgroup",
        label: "Balance sheet line",
        help: "The label this account's balance prints under on the balance sheet.",
        kind: "free",
        section: "money",
        readBy: "balance sheet",
        suggestions: ["Cash and cash equivalents", "Accounts receivable", "Investments", "Credit cards", "Accounts payable"],
    },
    {
        key: "bsterm",
        label: "Balance sheet term",
        help: "Whether this is a current (short-term) or non-current (long-term) item.",
        kind: "closed",
        section: "money",
        readBy: "balance sheet, cash flow",
        options: [
            {value: "current", label: "Current"},
            {value: "noncurrent", label: "Non-current"},
        ],
    },
    {
        key: "cfsection",
        label: "Cash flow section",
        help: "Which section of the cash flow statement this account's change lands in. Unset, it follows the account's type and term.",
        kind: "closed",
        section: "money",
        readBy: "cash flow",
        options: [
            {value: "operating", label: "Operating"},
            {value: "investing", label: "Investing"},
            {value: "financing", label: "Financing"},
            {value: "cash", label: "Cash (counts as cash)"},
        ],
    },
    {
        key: "cfgroup",
        label: "Cash flow line",
        help: "Accounts with the same label share a line on the cash flow statement.",
        kind: "free",
        section: "money",
        readBy: "cash flow",
    },
    {
        key: "holdings",
        label: "Holdings tab",
        help: "Which Holdings tab this account's balance appears on.",
        kind: "closed",
        section: "money",
        readBy: "Holdings",
        options: [
            {value: "stock", label: "Stocks"},
            {value: "other", label: "Other"},
            {value: "none", label: "None (exclude from Holdings)"},
        ],
    },
    {
        key: "valuation",
        label: "Valuation role",
        help: "What this account's balance represents: money paid in, or a valuation adjustment on top of it.",
        kind: "closed",
        section: "money",
        readBy: "Holdings, cash flow",
        options: [
            {value: "cost", label: "Cost (money paid in)"},
            {value: "unrealized", label: "Unrealized gain/loss"},
            {value: "depreciation", label: "Depreciation"},
            {value: "adjustment", label: "Adjustment"},
            {value: "mark", label: "Mark"},
        ],
    },
    {
        key: "kpi",
        label: "Role",
        help: "Marks the account's role in startup metrics on Insights, aging, customer balances and revenue and expense recognition. Changes no statement.",
        kind: "closed",
        section: "roles",
        readBy: "Insights, recognition, aging",
        options: [...KPI_BY_MAIN.R, ...KPI_BY_MAIN.L, ...KPI_BY_MAIN.X, ...KPI_BY_MAIN.A],
    },
    {
        key: "closed",
        label: "Closed",
        help: "After this date the account is hidden from account pickers, and a posting dated later gets a warning in Problems.",
        kind: "free",
        section: "roles",
        readBy: "pickers, Problems",
    },
    {
        key: "track",
        label: "Kind",
        help: "Shows the account in Ledgeline Reporter's Track.",
        kind: "closed",
        section: "tracking",
        readBy: "Track",
        options: TRACK_KINDS.map(({value, label}) => ({value, label})),
    },
    {key: "unit", label: "Unit", help: "The commodity entries are written in.", kind: "free", section: "tracking", readBy: "Track"},
    {
        key: "better",
        label: "Better when it goes",
        help: "Colours a change green or red in charts and cards.",
        kind: "closed",
        section: "tracking",
        readBy: "Track",
        options: [
            {value: "up", label: "Up"},
            {value: "down", label: "Down"},
        ],
    },
    {
        key: "target",
        label: "Target",
        help: "hledger can't express a level target as a budget; Reporter reads it itself.",
        kind: "free",
        section: "tracking",
        readBy: "Track",
    },
    {key: "scale", label: "Scale", help: "The range a score is given in, such as 1-5.", kind: "free", section: "tracking", readBy: "Track"},
    {key: "from", label: "Paid from", help: "The other leg quick log writes.", kind: "free", section: "tracking", readBy: "Track"},
    {
        key: "file",
        label: "Entries go to",
        help: "Unset, entries go to the file with the latest entry, then the file declaring the account, then the main journal.",
        kind: "free",
        section: "tracking",
        readBy: "Track",
    },
    {
        key: "tags",
        label: "Chips when logging",
        help: "Tags offered as chips in quick log. Space-separated in the file.",
        kind: "free",
        section: "tracking",
        readBy: "Track",
    },
];

/** Tags something reads that have no field of their own, for "Read by". */
const OTHER_READERS: Readonly<Record<string, string>> = {
    [CLEARING_TAG]: "Find Matches",
    yahoo: "price fetch",
    lots: "lots (hledger 2)",
    qif: "QIF export",
};

/** The order a save writes known tags in. Every other tag follows, in file order. */
export const WRITE_ORDER: readonly string[] = (() => {
    const keys = SPECIAL_TAGS.map((spec) => spec.key);
    // `clearing` sits with the roles, after `kpi` and before `closed`.
    keys.splice(keys.indexOf(CLOSED_TAG), 0, CLEARING_TAG);
    return keys;
})();

/** The Track tags. */
export const TRACK_KEYS: readonly string[] = SPECIAL_TAGS.filter((spec) => spec.section === "tracking").map((spec) => spec.key);

/** The money tags a section summary and the Money tab read. */
export const MONEY_KEYS: readonly string[] = SPECIAL_TAGS.filter((spec) => spec.section === "money" || spec.section === "roles")
    .map((spec) => spec.key)
    .concat(CLEARING_TAG);

export function specFor(key: string): SpecialTagSpec | undefined {
    return SPECIAL_TAGS.find((spec) => spec.key === key.toLowerCase());
}

/** What reads a tag, for the Advanced table. */
export function readBy(name: string): string {
    if (name === CLEARING_TAG) return OTHER_READERS[CLEARING_TAG] ?? "";
    return specFor(name)?.readBy ?? OTHER_READERS[name.toLowerCase()] ?? "nothing in the app";
}

/** `tag: value`, or `tag:` for a marker tag. */
export function tagText(tag: AccountTag): string {
    return tag.value === "" ? `${tag.name}:` : `${tag.name}: ${tag.value}`;
}

/** A closed tag's value the engine won't read, or null when it's fine (or not a closed tag). */
export function unknownValue(tag: AccountTag): string | null {
    const spec = specFor(tag.name);
    if (spec?.kind !== "closed" || tag.value.trim() === "") return null;
    const known = spec.options ?? [];
    if (known.some((option) => option.value.toLowerCase() === tag.value.trim().toLowerCase())) return null;
    return `Not a ${spec.key} value: ${known.map((option) => option.value).join(", ")}. Kept as written.`;
}

// ---------------------------------------------------------------------------
// Rows: every account the journal knows, with its declaration and what the engine knows of it
// ---------------------------------------------------------------------------

/** One row of the account table. */
export interface AccountRow {
    readonly name: string;
    /** `null` when the account is known only from postings, never declared. */
    readonly entry: AccountEntry | null;
    /** `null` from an older engine, or for a name only just typed. */
    readonly info: AccountInfo | null;
}

/** Every declaration by account name. A name declared more than once keeps its first declaration. */
export function declarations(files: readonly AccountFile[]): Map<string, AccountEntry> {
    // An account may be declared more than once (each year's file declaring
    // the same accounts is legal hledger). The entry that counts is the FIRST
    // declaration, the one hledger takes the account's position from: the
    // engine marks every later one `repeat`. Without that mark (an older
    // engine, a save's answer), the first in listing order.
    const declared = new Map<string, AccountEntry>();
    for (const file of files) {
        for (const entry of file.accounts) {
            const held = declared.get(entry.name);
            if (held === undefined || (held.repeat === true && entry.repeat !== true)) declared.set(entry.name, entry);
        }
    }
    return declared;
}

/**
 * Every declaration of `name`, the one {@link declarations} picks first: more
 * than one when the account is declared twice (a warning in Problems).
 */
export function declarationsOf(name: string, files: readonly AccountFile[]): AccountEntry[] {
    const all = files.flatMap((file) => file.accounts.filter((entry) => entry.name === name));
    const first = declarations(files).get(name);
    return first === undefined ? all : [first, ...all.filter((entry) => entry !== first)];
}

/**
 * Every account name the journal knows about, merged with its declaration and
 * the engine's facts. `allNames` is any extra list the host has (posted-to
 * names from an older engine); `infos` is the listing's own.
 */
export function mergedRows(allNames: readonly string[], files: readonly AccountFile[], infos: readonly AccountInfo[] = []): AccountRow[] {
    const declared = declarations(files);
    const known = new Map<string, AccountInfo>();
    for (const info of infos) known.set(info.name, info);
    const names = new Set<string>(allNames);
    for (const name of declared.keys()) names.add(name);
    for (const name of known.keys()) names.add(name);
    return [...names].sort((a, b) => a.localeCompare(b)).map((name) => ({name, entry: declared.get(name) ?? null, info: known.get(name) ?? null}));
}

/** The parent of `name`, or null for a top-level account. */
export function parentOf(name: string): string | null {
    const cut = name.lastIndexOf(":");
    return cut <= 0 ? null : name.slice(0, cut);
}

/** `name`'s ancestors, nearest first. */
export function ancestors(name: string): string[] {
    const out: string[] = [];
    for (let parent = parentOf(name); parent !== null; parent = parentOf(parent)) out.push(parent);
    return out;
}

/** The last segment of an account name. */
export function leafOf(name: string): string {
    return name.slice(name.lastIndexOf(":") + 1);
}

/** The leaf, title-cased, as a Display name placeholder. */
export function titleCase(name: string): string {
    const leaf = leafOf(name).replace(/[-_]/g, " ");
    return leaf.charAt(0).toUpperCase() + leaf.slice(1);
}

/** A tag value `name` inherits: its nearest declared ancestor's. */
export interface Inherited {
    readonly value: string;
    readonly from: string;
}

/**
 * The value `name` inherits for tag `key` from its nearest declared ancestor
 * that carries it, as hledger inherits account tags. `name:` is not passed
 * down, so it never inherits.
 */
export function inheritedTag(name: string, key: string, declared: ReadonlyMap<string, AccountEntry>): Inherited | null {
    if (key === "name") return null;
    for (const ancestor of ancestors(name)) {
        const entry = declared.get(ancestor);
        if (entry === undefined) continue;
        const tag = findTag(entry.tags, key);
        if (tag !== undefined) return {value: tag.value, from: ancestor};
    }
    return null;
}

/** The nearest declared ancestor of `name` that carries `clearing:`, or null. */
export function inheritedClearing(name: string, files: readonly AccountFile[]): string | null {
    return inheritedTag(name, CLEARING_TAG, declarations(files))?.from ?? null;
}

// ---------------------------------------------------------------------------
// The form
// ---------------------------------------------------------------------------

/** The editable state of one account: its own tags in file order, and its note. */
export interface AccountForm {
    readonly name: string;
    readonly tags: readonly AccountTag[];
    readonly note: string;
}

/** Whether tag `name` is the tag `key` (case-insensitive, except `clearing`, which the engine matches exactly). */
function isKey(name: string, key: string): boolean {
    return key === CLEARING_TAG ? name === CLEARING_TAG : name.toLowerCase() === key;
}

function findTag(tags: readonly AccountTag[], key: string): AccountTag | undefined {
    return tags.find((tag) => isKey(tag.name, key));
}

/** The form `entry` (or nothing, for an undeclared account) starts from. */
export function toForm(name: string, entry: AccountEntry | null): AccountForm {
    return {name, tags: (entry?.tags ?? []).map((tag) => ({...tag})), note: entry?.note ?? ""};
}

/** The account's own value for `key`, or null when it doesn't set it. */
export function getTag(form: AccountForm, key: string): string | null {
    return findTag(form.tags, key)?.value ?? null;
}

/**
 * `form` with tag `key` set to `value` (in place when it has one, else at the
 * end), or removed when `value` is null. Setting a closed tag to "" removes it
 * too: "Not set" in a dropdown means no tag. `clearing` keeps "" (it is a
 * marker), and so does any tag the Advanced table edits through `setRow`.
 */
export function setTag(form: AccountForm, key: string, value: string | null): AccountForm {
    const remove = value === null || (value === "" && key !== CLEARING_TAG);
    const at = form.tags.findIndex((tag) => isKey(tag.name, key));
    if (remove) return at === -1 ? form : {...form, tags: form.tags.filter((_, i) => i !== at)};
    const tag = {name: key, value};
    if (at === -1) return {...form, tags: [...form.tags, tag]};
    return {...form, tags: form.tags.map((old, i) => (i === at ? {name: old.name, value} : old))};
}

/** `form` with its Advanced row `at` changed. */
export function setRow(form: AccountForm, at: number, patch: Partial<AccountTag>): AccountForm {
    return {...form, tags: form.tags.map((tag, i) => (i === at ? {...tag, ...patch} : tag))};
}

/** `form` without row `at`. */
export function removeRow(form: AccountForm, at: number): AccountForm {
    return {...form, tags: form.tags.filter((_, i) => i !== at)};
}

/** `form` with a blank row at the end, for "Add a tag". */
export function addRow(form: AccountForm, tag: AccountTag = {name: "", value: ""}): AccountForm {
    return {...form, tags: [...form.tags, {...tag}]};
}

/**
 * `tags` in the order a save writes them: known tags in {@link WRITE_ORDER}
 * (their names lowercased, as the engine reads them case-insensitively), then
 * every other tag in file order. A blank row is not yet a tag and is dropped.
 * A known key's second occurrence ranks as an ordinary tag, so it keeps its
 * place among the rest rather than jumping ahead.
 */
export function ordered(tags: readonly AccountTag[]): AccountTag[] {
    const seen = new Set<string>();
    const ranked = tags
        .filter((tag) => tag.name.trim() !== "")
        .map((tag, at) => {
            const key = WRITE_ORDER.find((candidate) => isKey(tag.name, candidate));
            if (key === undefined || seen.has(key)) return {tag: {...tag}, rank: WRITE_ORDER.length, at};
            seen.add(key);
            return {tag: {name: key, value: tag.value}, rank: WRITE_ORDER.indexOf(key), at};
        });
    return ranked.sort((a, b) => a.rank - b.rank || a.at - b.at).map((item) => item.tag);
}

function sameTags(a: readonly AccountTag[], b: readonly AccountTag[]): boolean {
    return a.length === b.length && a.every((tag, i) => tag.name === b[i]?.name && tag.value === b[i]?.value);
}

/** Whether two readings of one account's declaration say the same thing, wherever its line is now. */
export function sameDeclaration(a: AccountEntry | null, b: AccountEntry | null): boolean {
    if (a === null || b === null) return a === b;
    return a.journalId === b.journalId && a.note === b.note && sameTags(a.tags, b.tags);
}

/** Whether `form` differs from what `entry` (or an undeclared account) holds: whether a save would write anything. */
export function isDirty(entry: AccountEntry | null, form: AccountForm): boolean {
    const base = toForm(form.name, entry);
    return !sameTags(ordered(base.tags), ordered(form.tags)) || base.note !== form.note;
}

// ---------------------------------------------------------------------------
// Types and trackers, effective
// ---------------------------------------------------------------------------

function isTypeCode(value: string): value is TypeCode {
    return Object.hasOwn(TYPE_LABELS, value);
}

/** The account's own `type:` as a code, when it is one the engine reads. */
export function ownType(form: AccountForm): TypeCode | null {
    const value = getTag(form, "type")?.trim().toUpperCase() ?? "";
    return isTypeCode(value) ? value : null;
}

/** Where the account's effective type comes from, as the editor shows it. */
export interface EffectiveType {
    readonly code: TypeCode | null;
    readonly source: "own" | "inherited" | "name" | "children" | "none";
    readonly from: string | null;
}

/**
 * The type the form gives the account: its own `type:` when set (an unsaved
 * pick counts), else what the engine resolved (inherited, guessed from the
 * name, or agreed by its children), else a declared parent's.
 */
export function effectiveType(form: AccountForm, info: AccountInfo | null, declared: ReadonlyMap<string, AccountEntry>): EffectiveType {
    const own = ownType(form);
    if (own !== null) return {code: own, source: "own", from: null};
    if (info !== null && info.typeSource !== "own" && info.type !== null) return {code: info.type, source: info.typeSource, from: info.typeFrom};
    const inherited = inheritedTag(form.name, "type", declared);
    const code = inherited?.value.trim().toUpperCase() ?? "";
    if (inherited !== null && isTypeCode(code)) return {code, source: "inherited", from: inherited.from};
    return {code: null, source: "none", from: null};
}

/** A tracker kind and how the editor came by it. */
export interface TrackerKind {
    readonly kind: string;
    readonly source: "own" | "inherited" | "inferred";
    /** For an inferred kind: the evidence, in words. */
    readonly evidence: string;
}

/**
 * The kind Reporter infers from an account's postings when nothing tags
 * it: assertions mean a level; a time file means duration (or check, when
 * every entry is 1); unbalanced virtual postings mean check (all 1) or sum.
 * A money account is a tracker only when tagged.
 */
export function inferTracker(info: AccountInfo | null): {kind: string; evidence: string} | null {
    if (info === null || info.postings === 0) return null;
    const n = `${info.postings} posting${info.postings === 1 ? "" : "s"}`;
    if (info.timeSource) {
        return info.allOnes ? {kind: "check", evidence: `${n} in a time file, every one of them 1`} : {kind: "duration", evidence: `${n} in a time file`};
    }
    if (!info.virtualOnly) return null;
    if (info.assertions) return {kind: "level", evidence: `${n} with balance assertions`};
    if (info.allOnes) return {kind: "check", evidence: `${info.postings} virtual posting${info.postings === 1 ? "" : "s"}, every one of them 1`};
    return {kind: "sum", evidence: `${info.postings} virtual posting${info.postings === 1 ? "" : "s"}`};
}

/** The account's tracker kind: its own `track:`, a parent's, or the inference. */
export function trackerKind(form: AccountForm, info: AccountInfo | null, declared: ReadonlyMap<string, AccountEntry>): TrackerKind | null {
    const own = getTag(form, "track");
    if (own !== null && own.trim() !== "") return {kind: own.trim().toLowerCase(), source: "own", evidence: ""};
    const inherited = inheritedTag(form.name, "track", declared);
    if (inherited !== null && inherited.value.trim() !== "") return {kind: inherited.value.trim().toLowerCase(), source: "inherited", evidence: inherited.from};
    const inferred = inferTracker(info);
    return inferred === null ? null : {kind: inferred.kind, source: "inferred", evidence: inferred.evidence};
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/**
 * Whether comma-segment `segment` would be read back as a `name:value` tag:
 * the predicate `ledgeline_core::parse::tag_in_segment` applies, so a note
 * that would misparse is caught before the round trip.
 */
function looksLikeTag(segment: string): boolean {
    const colon = segment.indexOf(":");
    if (colon === -1) return false;
    return segment.slice(0, colon).trim() !== "";
}

/** The first comma-segment of `note` that would misparse as a tag, or null. */
export function noteWouldMisparse(note: string): string | null {
    for (const segment of note.split(",")) {
        if (looksLikeTag(segment)) return segment.trim();
    }
    return null;
}

function containsWhitespaceRun(text: string): boolean {
    return /[ \t]{2}/.test(text);
}

function hasControlCharacter(text: string): boolean {
    for (const ch of text) {
        const code = ch.codePointAt(0) ?? 0;
        if (code < 0x20 || code === 0x7f) return true;
    }
    return false;
}

/** Mirrors `ledgeline_core::accounts::check_name`. `null` when `name` is fine to declare. */
export function validateName(name: string): string | null {
    if (name === "") return "An account name may not be empty.";
    if (name.trim() !== name) return "An account name may not begin or end with whitespace.";
    if (hasControlCharacter(name)) return "An account name may not contain a control character.";
    if (name.includes(";") || name.includes("#")) return 'An account name may not contain ";" or "#".';
    if (containsWhitespaceRun(name)) {
        return "An account name may not contain two consecutive spaces or tabs. hledger would read that as the end of the name.";
    }
    return null;
}

/** Whether `text` is a YYYY-MM-DD calendar date. Integer math, no `Date`: no time zone can move it. */
export function isIsoDate(text: string): boolean {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
    if (match === null) return false;
    const [year, month, day] = [Number(match[1]), Number(match[2]), Number(match[3])];
    if (month < 1 || month > 12 || day < 1) return false;
    const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
    const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1] ?? 0;
    return day <= days;
}

/** One problem with a form, and the tag it is about (for showing it under that field). */
export interface FormProblem {
    readonly key: string | null;
    readonly message: string;
}

/** Client-side validation mirroring `ledgeline_core::accounts`'s own checks, so a bad value is caught before a round trip. */
export function validateForm(form: AccountForm): FormProblem[] {
    const problems: FormProblem[] = [];
    const nameProblem = validateName(form.name);
    if (nameProblem !== null) problems.push({key: null, message: nameProblem});

    const seen = new Set<string>();
    for (const tag of form.tags) {
        if (tag.name.trim() === "") continue; // a blank row is not yet a tag; dropped on save
        const spec = specFor(tag.name);
        const key = tag.name === CLEARING_TAG ? CLEARING_TAG : (spec?.key ?? null);
        if (key !== null) {
            if (seen.has(key)) problems.push({key, message: `"${key}:" is set twice. Remove one of them.`});
            seen.add(key);
        }
        if (/\s/.test(tag.name)) problems.push({key, message: `Tag name "${tag.name}" may not contain whitespace.`});
        if (tag.name.includes(",") || tag.name.includes(":")) problems.push({key, message: `Tag name "${tag.name}" may not contain "," or ":".`});
        if (tag.value.includes(",")) {
            problems.push({key, message: spec === undefined ? `Tag "${tag.name}"'s value may not contain ",".` : `"${spec.label}" may not contain ",".`});
        }
        if (key === CLOSED_TAG && tag.value.trim() !== "" && !isIsoDate(tag.value.trim())) {
            problems.push({key, message: '"Closed" must be a date, written YYYY-MM-DD.'});
        }
    }
    const badSegment = form.note === "" ? null : noteWouldMisparse(form.note);
    if (badSegment !== null) problems.push({key: "note", message: `The note "${badSegment}" would be read back as a tag. Remove the comma or the colon.`});
    return problems;
}

// ---------------------------------------------------------------------------
// Saves
// ---------------------------------------------------------------------------

function wireTags(form: AccountForm): SaveAccountTag[] {
    return ordered(form.tags).map((tag) => ({name: tag.name, value: tag.value}));
}

/** The one edit `form` implies, against `entry` (or none, for a new declaration). */
export function toEdit(entry: AccountEntry | null, form: AccountForm): SaveAccountEdit {
    const tags = wireTags(form);
    return entry === null ? {kind: "declare", name: form.name, tags, note: form.note} : {kind: "replace", index: entry.index, tags, note: form.note};
}

export function toSaveRequest(revision: string, entry: AccountEntry | null, form: AccountForm): SaveAccountsBody {
    return {revision, edits: [toEdit(entry, form)]};
}

/** A `delete` request removing one declaration. */
export function deleteSaveRequest(revision: string, index: number): SaveAccountsBody {
    return {revision, edits: [{kind: "delete", index}]};
}

/**
 * The file new declarations go into, absent a better choice: the LAST file
 * the listing offers. Mirrors `budget_api::budget_lines`'s tie-break: a
 * freshly created `accounts.journal` is exactly that file, so it becomes the
 * default the moment it exists, with no special-casing of its name.
 */
export function defaultTargetFile(files: readonly AccountFile[]): AccountFile | null {
    return files.length === 0 ? null : (files[files.length - 1] ?? null);
}

/**
 * Where a new declaration of `name` goes: the writable file that declares its
 * nearest declared ancestor (so a new customer account lands beside its
 * siblings), else {@link defaultTargetFile}.
 */
export function targetFileFor(name: string, files: readonly AccountFile[], declared: ReadonlyMap<string, AccountEntry>): AccountFile | null {
    for (const ancestor of ancestors(name)) {
        const entry = declared.get(ancestor);
        if (entry === undefined) continue;
        const file = files.find((f) => f.journalId === entry.journalId && f.writable);
        if (file !== undefined) return file;
    }
    return defaultTargetFile(files.filter((f) => f.writable)) ?? defaultTargetFile(files);
}

/** A tag shown in Advanced as inherited: the account doesn't set it, a declared parent does. */
export interface InheritedRow {
    readonly name: string;
    readonly value: string;
    readonly from: string;
}

/** Every tag `name` inherits and doesn't set itself, nearest parent first. `name:` is never passed down. */
export function inheritedRows(name: string, own: readonly AccountTag[], declared: ReadonlyMap<string, AccountEntry>): InheritedRow[] {
    const out: InheritedRow[] = [];
    const seen = new Set(own.map((tag) => tag.name.toLowerCase()));
    for (const ancestor of ancestors(name)) {
        for (const tag of declared.get(ancestor)?.tags ?? []) {
            const key = tag.name.toLowerCase();
            if (seen.has(key) || key === "name") continue;
            seen.add(key);
            out.push({name: tag.name, value: tag.value, from: ancestor});
        }
    }
    return out;
}

/**
 * One save that writes `form` (against `entry`, into `own`) together with the
 * edits suggestions made to other accounts (`extra`), grouped by file with
 * each file's revision: the body `PUT /api/accounts` writes all or nothing.
 */
export function combinedSave(
    form: AccountForm,
    entry: AccountEntry | null,
    own: AccountFile,
    extra: ReadonlyMap<string, AccountForm>,
    files: readonly AccountFile[],
    declared: ReadonlyMap<string, AccountEntry>
): {ok: true; body: {files: {journalId: string; revision: string; edits: SaveAccountEdit[]}[]}} | {ok: false; message: string} {
    const byFile = new Map<string, SaveAccountEdit[]>([[own.journalId, [toEdit(entry, form)]]]);
    for (const [name, other] of extra) {
        const theirs = declared.get(name) ?? null;
        const file = theirs === null ? targetFileFor(name, files, declared) : (files.find((f) => f.journalId === theirs.journalId) ?? null);
        if (file === null) return {ok: false, message: "No journal file is available to write to."};
        byFile.set(file.journalId, [...(byFile.get(file.journalId) ?? []), toEdit(theirs, other)]);
    }
    return {
        ok: true,
        body: {files: [...byFile].map(([journalId, edits]) => ({journalId, revision: files.find((f) => f.journalId === journalId)?.revision ?? "", edits}))},
    };
}

/** `map` with `key` set to `value`: a new map, so a `$state` holding it sees the change. */
export function withEntry<K, V>(map: ReadonlyMap<K, V>, key: K, value: V): ReadonlyMap<K, V> {
    return new Map(map).set(key, value);
}

/** `set` with `item` added or removed: a new set. */
export function toggled<T>(set: ReadonlySet<T>, item: T): ReadonlySet<T> {
    const next = new Set(set);
    if (next.has(item)) next.delete(item);
    else next.add(item);
    return next;
}

// ---------------------------------------------------------------------------
// The directive
// ---------------------------------------------------------------------------

/** The `account` line a save writes for `name`. */
export function directiveText(name: string, tags: readonly AccountTag[], note: string): string {
    const parts = ordered(tags).map(tagText);
    if (note !== "") parts.push(note);
    return `account ${name}` + (parts.length > 0 ? `  ; ${parts.join(", ")}` : "");
}

/** One piece of the directive preview: kept, added, or removed. */
export interface DiffPiece {
    readonly kind: "same" | "ins" | "del" | "note";
    readonly text: string;
}

/**
 * The preview's pieces: every tag the save writes (added ones marked), every
 * tag it drops, and the note. A changed value is its old tag removed and its
 * new one added, side by side.
 */
export function directiveDiff(before: readonly AccountTag[], after: readonly AccountTag[], note: string): DiffPiece[] {
    const was = ordered(before);
    const now = ordered(after);
    const pieces: DiffPiece[] = [];
    const oldOf = (name: string) => was.find((tag) => tag.name === name);
    for (const tag of now) {
        const old = oldOf(tag.name);
        if (old === undefined) pieces.push({kind: "ins", text: tagText(tag)});
        else if (old.value !== tag.value) pieces.push({kind: "del", text: tagText(old)}, {kind: "ins", text: tagText(tag)});
        else pieces.push({kind: "same", text: tagText(tag)});
    }
    for (const tag of was) if (!now.some((other) => other.name === tag.name)) pieces.push({kind: "del", text: tagText(tag)});
    if (note !== "") pieces.push({kind: "note", text: note});
    return pieces;
}

/**
 * Read an edited directive back into tags and a note. The account name must
 * stay as it is (Rename changes names); every comma-segment that reads as a
 * tag is one, and the rest make up the note.
 */
export function parseDirective(text: string, name: string): {ok: true; tags: AccountTag[]; note: string} | {ok: false; message: string} {
    const line = text.replace(/\r?\n/g, " ").trim();
    const match = /^account\s+(.+?)(?:(?:\s{2,}|\t)\s*;(.*))?$/.exec(line);
    if (match === null) return {ok: false, message: "A directive starts with “account” and the account name."};
    const written = (match[1] ?? "").trim();
    if (written !== name) return {ok: false, message: `The line names ${written}. Use Rename to change the account's name.`};
    const comment = match[2] ?? "";
    const tags: AccountTag[] = [];
    const note: string[] = [];
    for (const segment of comment.split(",")) {
        if (looksLikeTag(segment)) {
            const colon = segment.indexOf(":");
            tags.push({name: segment.slice(0, colon).trim(), value: segment.slice(colon + 1).trim()});
        } else if (segment.trim() !== "") {
            note.push(segment.trim());
        }
    }
    return {ok: true, tags, note: note.join(", ")};
}

// ---------------------------------------------------------------------------
// Bulk
// ---------------------------------------------------------------------------

/** One bulk change: set tag `key` to `value`, or remove it (`value` null). */
export interface BulkOp {
    readonly key: string;
    readonly value: string | null;
}

/** One account's line in a bulk save. */
export interface BulkLine {
    readonly name: string;
    /** The file it is (or will be) declared in. */
    readonly journalId: string;
    readonly isNew: boolean;
    /** Nothing to write: the account already says this. */
    readonly same: boolean;
    readonly before: readonly AccountTag[];
    readonly after: readonly AccountTag[];
    readonly note: string;
}

/** A bulk change, planned: the lines, and the request that writes them. */
export interface BulkPlan {
    readonly lines: readonly BulkLine[];
    readonly changed: number;
    readonly added: number;
    readonly body: {files: {journalId: string; revision: string; edits: SaveAccountEdit[]}[]};
    /** Why it cannot be saved, or null. */
    readonly problem: string | null;
}

/**
 * Plan `op` on every account in `names`. A declared account's line is
 * replaced in its own file; an undeclared one is declared in `targetFor(name)` (when
 * removing a tag, it has none to remove and is left alone). One request,
 * grouped by file, which the engine writes all or nothing.
 */
export function planBulk(names: readonly string[], op: BulkOp, files: readonly AccountFile[], targetFor: (name: string) => AccountFile | null): BulkPlan {
    return planEdits(
        names.map((name) => ({name, op})),
        files,
        targetFor
    );
}

/** {@link planBulk} with an op per account: "Declare these types" sets a different `type:` on each. */
export function planEdits(
    changes: readonly {readonly name: string; readonly op: BulkOp}[],
    files: readonly AccountFile[],
    targetFor: (name: string) => AccountFile | null
): BulkPlan {
    const declared = declarations(files);
    const lines: BulkLine[] = [];
    const byFile = new Map<string, SaveAccountEdit[]>();
    let problem: string | null = null;
    for (const {name, op} of changes) {
        const entry = declared.get(name) ?? null;
        const before = toForm(name, entry);
        const after = setTag(before, op.key, op.value);
        const same = !isDirty(entry, after) || (entry === null && op.value === null);
        const journalId = entry?.journalId ?? (same ? "" : (targetFor(name)?.journalId ?? ""));
        lines.push({name, journalId, isNew: entry === null, same, before: before.tags, after: after.tags, note: before.note});
        if (same) continue;
        const bad = validateForm(after)[0];
        if (bad !== undefined && problem === null) problem = `${name}: ${bad.message}`;
        if (journalId === "") {
            problem ??= "No journal file is available to write to.";
            continue;
        }
        const edits = byFile.get(journalId) ?? [];
        edits.push(toEdit(entry, after));
        byFile.set(journalId, edits);
    }
    const body = {
        files: [...byFile].map(([journalId, edits]) => ({journalId, revision: files.find((f) => f.journalId === journalId)?.revision ?? "", edits})),
    };
    const changed = lines.filter((line) => !line.same).length;
    const added = lines.filter((line) => !line.same && line.isNew).length;
    return {lines, changed, added, body, problem};
}

// ---------------------------------------------------------------------------
// Filtering and views
// ---------------------------------------------------------------------------

/** The table's views, in `v` order. */
export const VIEWS = ["all", "money", "trackers", "attention"] as const;
export type AccountView = (typeof VIEWS)[number];
export const VIEW_LABELS: Readonly<Record<AccountView, string>> = {all: "All", money: "Money", trackers: "Trackers", attention: "Needs a look"};

/** What the table filters and sorts by, per row. */
export interface RowFacts {
    readonly type: TypeCode | null;
    readonly tracker: string | null;
    readonly attention: number;
    readonly closed: string | null;
}

/**
 * Whether `row` passes the filter box. Plain words match the name; a token
 * `type:X` matches the effective type (or its main type), `track:` any tracker
 * (`track:sum` one kind), `undeclared` and `closed` what they say, and any
 * other `tag:` or `tag:value` the account's own tags.
 */
export function matchesQuery(row: AccountRow, facts: RowFacts, query: string): boolean {
    for (const token of query.trim().toLowerCase().split(/\s+/).filter(Boolean)) {
        if (token === "undeclared") {
            if (row.entry !== null) return false;
            continue;
        }
        if (token === "closed") {
            if (facts.closed === null) return false;
            continue;
        }
        const colon = token.indexOf(":");
        if (colon > 0) {
            const key = token.slice(0, colon);
            const value = token.slice(colon + 1);
            if (key === "type") {
                if (facts.type === null) return false;
                if (value !== "" && facts.type.toLowerCase() !== value && mainOf(facts.type).toLowerCase() !== value) return false;
                continue;
            }
            if (key === "track") {
                if (facts.tracker === null || (value !== "" && facts.tracker !== value)) return false;
                continue;
            }
            const tag = row.entry?.tags.find((t) => t.name.toLowerCase() === key);
            if (tag !== undefined && (value === "" || tag.value.toLowerCase().includes(value))) continue;
            // An account name can hold a colon too: fall back to the name.
            if (!row.name.toLowerCase().includes(token)) return false;
            continue;
        }
        if (!row.name.toLowerCase().includes(token)) return false;
    }
    return true;
}

/** Whether `row` is in `view`. */
export function inView(facts: RowFacts, view: AccountView): boolean {
    if (view === "money") return facts.type !== null;
    if (view === "trackers") return facts.tracker !== null;
    if (view === "attention") return facts.attention > 0;
    return true;
}

/** Whether an account is closed as of `today`: its date has passed. */
export function isClosed(closed: string | null, today: string): boolean {
    return closed !== null && closed < today;
}
