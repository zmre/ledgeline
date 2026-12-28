// The accounts editor's suggestions (design README, "Suggestion rules"): pure
// functions from what the editor knows about an account to at most three
// cards, each naming the tag and value it writes and why.
//
// Money rules (S) run in both apps; tracker rules (T) in Reporter only. A
// card the user put aside with "Not now" is remembered per ledger by the host
// (`dismissed`, keys `RULE account`), never in the journal.

import type {AccountsApp} from "./api";
import {
    ancestors,
    effectiveType,
    getTag,
    inheritedTag,
    KPI_BY_MAIN,
    leafOf,
    mainOf,
    parentOf,
    TYPE_LABELS,
    toForm,
    trackerKind,
    type AccountForm,
    type AccountRow,
} from "./model";
import type {AccountEntry, MainType, NameHint, TypeCode} from "./types";

/** One suggestion card. */
export interface Suggestion {
    /** `S1`…`S10`, `T1`…`T4`. */
    readonly rule: string;
    /** The tag it writes. */
    readonly tag: string;
    /** The value it writes; "" for a marker tag, or for S2 (which only opens Type). */
    readonly value: string;
    /** The account it writes to, when not the one open (S4 writes to the parent). */
    readonly target: string | null;
    readonly title: string;
    readonly reason: string;
    /** The card's button is the primary action (T1: Save as a tracker). */
    readonly primary: boolean;
    /** T3 offers two values, no default. */
    readonly choices: readonly string[];
}

/** Everything the rules read about one account. */
export interface SuggestionInput {
    readonly row: AccountRow;
    /** The form as edited so far: a value the user already set is not suggested again. */
    readonly form: AccountForm;
    readonly childrenOf: ChildrenIndex;
    readonly declared: ReadonlyMap<string, AccountEntry>;
    readonly app: AccountsApp;
    readonly bankLinked: boolean;
    readonly dismissed: readonly string[];
}

/** The declared accounts directly under one parent that share a main type: what S8 compares an account with. */
interface DeclaredSiblings {
    /** Each one's place in the listing and its tags. */
    readonly accounts: ReadonlyMap<string, {readonly at: number; readonly tags: AccountEntry["tags"]}>;
    /** Per {@link S8_KEYS} key, the accounts that set each value, in listing order. */
    readonly byKey: ReadonlyMap<string, ReadonlyMap<string, readonly string[]>>;
}

/** A listing's rows by parent, built once per listing by {@link childrenIndex}. */
export interface ChildrenIndex {
    /** The rows directly under `parent` (null: the top level). */
    readonly of: (parent: string | null) => readonly AccountRow[];
    /** Of those, the declared ones whose type is `main`; worked out once per parent, since every row under it asks. */
    readonly declaredOf: (parent: string | null, main: MainType) => DeclaredSiblings | null;
}

export function childrenIndex(rows: readonly AccountRow[], declared: ReadonlyMap<string, AccountEntry>): ChildrenIndex {
    const index = groupBy(rows, (row) => parentOf(row.name));
    const of = (parent: string | null): readonly AccountRow[] => index.get(parent) ?? [];
    const siblings = new Map<string | null, ReadonlyMap<MainType, DeclaredSiblings>>();
    return {
        of,
        declaredOf: (parent, main) => {
            const byMain = siblings.get(parent) ?? declaredSiblings(of(parent), declared);
            siblings.set(parent, byMain);
            return byMain.get(main) ?? null;
        },
    };
}

/** `Map.groupBy`, which the oldest WebKit the apps run on lacks. */
function groupBy<T, K>(items: readonly T[], keyOf: (item: T) => K): Map<K, T[]> {
    const groups = new Map<K, T[]>();
    for (const item of items) {
        const key = keyOf(item);
        const group = groups.get(key);
        if (group === undefined) groups.set(key, [item]);
        else group.push(item);
    }
    return groups;
}

/** The value of `key` among `tags`, "" when it isn't set. */
function valueOf(tags: AccountEntry["tags"], key: string): string {
    return tags.find((tag) => tag.name.toLowerCase() === key)?.value.trim() ?? "";
}

function declaredSiblings(rows: readonly AccountRow[], declared: ReadonlyMap<string, AccountEntry>): ReadonlyMap<MainType, DeclaredSiblings> {
    const typed = rows.flatMap(({name, entry, info}) => {
        if (entry === null) return [];
        const type = effectiveType({name, tags: entry.tags, note: ""}, info, declared).code;
        return type === null ? [] : [{name, tags: entry.tags, main: mainOf(type)}];
    });
    const sharing = (group: typeof typed, key: string): ReadonlyMap<string, readonly string[]> => {
        const values = groupBy(group, ({tags}) => valueOf(tags, key));
        values.delete("");
        return new Map([...values].map(([value, accounts]) => [value, accounts.map(({name}) => name)]));
    };
    return new Map(
        [...groupBy(typed, ({main}) => main)].map(([main, group]) => [
            main,
            {
                accounts: new Map(group.map(({name, tags}, at) => [name, {at, tags}])),
                byKey: new Map(S8_KEYS.map(({key}) => [key, sharing(group, key)])),
            },
        ])
    );
}

/** The value of `key` most of `siblings` other than `name` share (on a tie, the one listed first), how many do, and the first of them. */
function mostShared(siblings: DeclaredSiblings, key: string, name: string): {value: string; count: number; first: string} | null {
    const own = siblings.accounts.get(name);
    const ownValue = own === undefined ? "" : valueOf(own.tags, key);
    const at = (other: string): number => siblings.accounts.get(other)?.at ?? 0;
    const others = [...(siblings.byKey.get(key) ?? [])].flatMap(([value, sharing]) => {
        const first = sharing[0] === name ? sharing[1] : sharing[0];
        return first === undefined ? [] : [{value, count: sharing.length - (value === ownValue ? 1 : 0), first}];
    });
    return others.sort((a, b) => b.count - a.count || at(a.first) - at(b.first))[0] ?? null;
}

/** The most cards a sheet shows. */
export const MAX_SUGGESTIONS = 3;

/** The key "Not now" stores. */
export function dismissKey(rule: string, account: string): string {
    return `${rule} ${account}`;
}

// Impact order: missing from a report, then wrong role, then consistency, then cosmetic.
const RANK: Readonly<Record<string, number>> = {S2: 0, S10: 0, S1: 1, S3: 2, S4: 2, S5: 2, S6: 2, T1: 2, S7: 3, S8: 3, T2: 4, T3: 4, S9: 4, T4: 5};

const MAIN_NOUN: Readonly<Record<MainType, [string, string]>> = {
    A: ["asset", "assets"],
    L: ["liability", "liabilities"],
    E: ["equity account", "equity accounts"],
    R: ["revenue account", "revenue accounts"],
    X: ["expense", "expenses"],
};

/** Which statement box a tag puts an account in, for S8's reason. */
const S8_KEYS: readonly {key: string; why: string}[] = [
    {key: "issection", why: "so both land in the same box of the income statement"},
    {key: "bsgroup", why: "so both print on the same balance sheet line"},
    {key: "bsterm", why: "so both sit in the same half of the balance sheet"},
    {key: "cfsection", why: "so both land in the same section of the cash flow statement"},
    {key: "kpi", why: "so both play the same role in Insights"},
];

function has(form: AccountForm, key: string, declared: ReadonlyMap<string, AccountEntry>): boolean {
    const own = getTag(form, key);
    if (own !== null && (own !== "" || key === "clearing")) return true;
    const inherited = inheritedTag(form.name, key, declared);
    return inherited !== null && (inherited.value !== "" || key === "clearing");
}

function effectiveKpi(form: AccountForm, declared: ReadonlyMap<string, AccountEntry>): string | null {
    const own = getTag(form, "kpi");
    if (own !== null && own.trim() !== "") return own.trim().toLowerCase();
    return inheritedTag(form.name, "kpi", declared)?.value.trim().toLowerCase() ?? null;
}

function segments(name: string): string[] {
    return name.toLowerCase().split(":");
}

function nameHas(name: string, words: readonly string[]): boolean {
    return segments(name).some((segment) => words.some((word) => segment.includes(word)));
}

function card(rule: string, tag: string, value: string, title: string, reason: string, extra: Partial<Suggestion> = {}): Suggestion {
    return {rule, tag, value, target: null, title, reason, primary: false, choices: [], ...extra};
}

/** The nearest ancestor whose last segment contains `word`, or null. */
function ancestorNamed(name: string, word: string): string | null {
    return ancestors(name).find((ancestor) => leafOf(ancestor).toLowerCase().includes(word)) ?? null;
}

/** What a hint's word means, for S10's reason. */
const HINT_MEANS: Readonly<Record<TypeCode, string>> = {
    A: "assets",
    L: "liabilities",
    E: "equity",
    R: "revenue",
    X: "expenses",
    C: "a bank or cash account",
    G: "gains",
    V: "conversions",
};

/** `Spanish`; `Spanish or Portuguese`; `a, b or c`. */
export function languagesText(languages: readonly string[]): string {
    if (languages.length <= 1) return languages[0] ?? "";
    return `${languages.slice(0, -1).join(", ")} or ${languages[languages.length - 1]}`;
}

/**
 * The engine's {@link NameHint} for `row`, when it is worth a card: the name
 * points to a type the account doesn't read now, no `type:` on it or above
 * it says otherwise (S3 handles a declared asset that should be cash), and
 * it is neither a tracker nor virtual-only.
 */
function typeHint(row: AccountRow, form: AccountForm, declared: ReadonlyMap<string, AccountEntry>): NameHint | null {
    const hint = row.info?.nameHint ?? null;
    if (hint === null || row.info?.virtualOnly === true || trackerKind(form, row.info, declared) !== null) return null;
    const type = effectiveType(form, row.info, declared);
    if (type.source === "own" || type.source === "inherited" || type.code === hint.type) return null;
    return hint;
}

/** One line "Declare these types" writes: `type:` on an account its name types. */
export interface TypeOffer {
    readonly account: string;
    readonly type: TypeCode;
    readonly word: string;
    readonly languages: readonly string[];
}

/**
 * The editor's one offer for a book whose names are types in another
 * language: the accounts those names type, where an account with postings of
 * its own ({@link typeHint}) reads no type, or a guessed one its name
 * corrects, and nothing declares the named account's type. By name; one
 * "Not now" (S10, per named account) puts each aside.
 */
export function typeOffers(rows: readonly AccountRow[], declared: ReadonlyMap<string, AccountEntry>, dismissed: readonly string[]): TypeOffer[] {
    const put = new Set(dismissed);
    const byName = new Map(rows.map((row) => [row.name, row]));
    const offers = new Map<string, TypeOffer>();
    for (const row of rows) {
        if ((row.info?.postings ?? 0) === 0) continue;
        const hint = typeHint(row, toForm(row.name, row.entry), declared);
        if (hint === null || offers.has(hint.account) || put.has(dismissKey("S10", hint.account))) continue;
        const named = byName.get(hint.account);
        if (named !== undefined && named !== row) {
            const type = effectiveType(toForm(named.name, named.entry), named.info, declared);
            if (type.source === "own" || type.source === "inherited") continue;
        }
        offers.set(hint.account, {account: hint.account, type: hint.type, word: hint.word, languages: hint.languages});
    }
    return [...offers.values()].sort((a, b) => (a.account < b.account ? -1 : a.account > b.account ? 1 : 0));
}

function moneyRules(input: SuggestionInput): Suggestion[] {
    const {row, form, declared} = input;
    const out: Suggestion[] = [];
    const info = row.info;
    const type = effectiveType(form, info, declared);
    const main: MainType | null = type.code === null ? null : mainOf(type.code);
    const root = row.name.split(":")[0] ?? row.name;

    // S10: the name is a type's word in another language, and nothing
    // declares the type. It stands in for S1 and S2 on the same account.
    const hint = typeHint(row, form, declared);
    if (hint !== null) {
        const label = TYPE_LABELS[hint.type];
        const target = hint.account === row.name ? null : hint.account;
        const now =
            type.code === null
                ? "Nothing declares a type, and hledger reads only English names as types, so the balance sheet, P&L and cash flow leave this account out."
                : `Right now reports guess ${TYPE_LABELS[type.code]} from the name “${root}”.${hint.type === "C" ? " The cash flow statement only counts Cash accounts as cash." : ""}`;
        out.push(
            card(
                "S10",
                "type",
                hint.type,
                target === null ? `Set the type to ${label}` : `Set ${target} to ${label}`,
                `“${hint.word}” is the ${languagesText(hint.languages)} word for ${HINT_MEANS[hint.type]}. ${now}`,
                {target}
            )
        );
    }

    // S1: the type is only a guess from the root name.
    if (hint === null && type.source === "name" && type.code !== null) {
        const label = TYPE_LABELS[type.code];
        out.push(
            card(
                "S1",
                "type",
                type.code,
                `Set the type to ${label}`,
                `Right now reports guess ${label} from the name “${root}”. Nothing declares it, so renaming the root, or a non-English chart (“gastos”), would drop this account from the reports without a word.`
            )
        );
    }

    // S2: no type at all, and real money moves through it.
    if (hint === null && type.code === null && info !== null && info.postings > 0 && !info.virtualOnly) {
        out.push(card("S2", "type", "", "Pick a type", "Without a type this account is left out of the balance sheet, P&L and cash flow. Pick what it is."));
    }

    // S3: a bank account declared Asset rather than Cash.
    // Its name may say so in English, or in another language (`Aktiva:Girokonto`),
    // which then names the account to write to.
    const declaredType = type.source === "own" || type.source === "inherited" ? type.code : null;
    const english = input.bankLinked || nameHas(row.name, ["bank", "checking", "chequing", "savings", "cash"]);
    const cashHint = info?.nameHint?.type === "C" ? info.nameHint : null;
    if (declaredType === "A" && (english || cashHint !== null)) {
        const target = !english && cashHint !== null && cashHint.account !== row.name ? cashHint.account : null;
        out.push(
            card(
                "S3",
                "type",
                "C",
                target === null ? "Count it as cash" : `Count ${target} as cash`,
                "The cash flow statement only counts Cash accounts as cash.",
                {target}
            )
        );
    }

    // S4 / S5: a receivable or payable the aging can't see.
    const kpi = effectiveKpi(form, declared);
    const settlement = (role: "receivable" | "payable", rule: string, tagged: boolean, expect: MainType, people: string, report: string): void => {
        if (main !== expect || kpi !== null) return;
        if (leafOf(row.name).toLowerCase().includes(role)) return; // the name already says it
        const parent = ancestorNamed(row.name, role);
        if (parent === null && !tagged) return;
        const target = parent ?? row.name;
        const siblings = parent === null ? 0 : input.childrenOf.of(parent).length;
        const cover = parent !== null && siblings > 1 ? ` Setting it on the parent covers all ${siblings} ${people} accounts.` : "";
        out.push(
            card(
                rule,
                "kpi",
                role,
                parent === null ? `Mark it as a ${role}` : `Mark ${parent} as a ${role}`,
                `Aging and ${people} balances look for kpi: ${role}, or a last segment named “${role}”. This account ends in “${leafOf(row.name)}”, so ${report}.${cover}`,
                {target: target === row.name ? null : target}
            )
        );
    };
    settlement("receivable", "S4", info?.invoiceTagged ?? false, "A", "customer", "its invoices are missing from Who owes you");
    settlement("payable", "S5", info?.billTagged ?? false, "L", "vendor", "its bills are missing from what you owe");

    // S6: deferred or unearned revenue with no role.
    if (main === "L" && kpi === null && nameHas(row.name, ["deferred", "unearned"])) {
        out.push(card("S6", "kpi", "deferred-revenue", "Mark it as deferred revenue", "Turns on the revenue-recognition helpers for this account."));
    }

    // S7: a long-term item with no term.
    if ((main === "A" || main === "L") && !has(form, "bsterm", declared) && nameHas(row.name, ["mortgage", "loan", "property", "vehicle"])) {
        out.push(card("S7", "bsterm", "noncurrent", "Mark it non-current", "Long-term items sit below current ones on the balance sheet."));
    }

    // S8: most declared siblings of the same type share a statement tag it lacks.
    const parent = parentOf(row.name);
    if (main !== null) {
        const siblings = input.childrenOf.declaredOf(parent, main);
        const others = siblings === null ? 0 : siblings.accounts.size - (siblings.accounts.has(row.name) ? 1 : 0);
        for (const {key, why} of S8_KEYS) {
            if (siblings === null || others === 0 || has(form, key, declared)) continue;
            if (key === "kpi" && !KPI_BY_MAIN[main].length) continue;
            const best = mostShared(siblings, key, row.name);
            if (best === null || best.count * 2 < others) continue;
            const {value, count, first} = best;
            const [one, many] = MAIN_NOUN[main];
            const who = others === 1 ? `${first}, your other declared ${one}, uses` : `${count} of your ${others} other declared ${many} here use`;
            out.push(card("S8", key, value, `Match its siblings: ${key}: ${value}`, `${who} ${key}: ${value}. Match it ${why}.`));
            break;
        }
    }

    // S9: a transfers account whose postings pair off.
    if (!has(form, "clearing", declared) && info?.netZero === true && nameHas(row.name, ["transfer", "clearing"])) {
        out.push(card("S9", "clearing", "", "Make it a clearing account", "Find Matches pairs the two halves of your transfers on a clearing account."));
    }
    return out;
}

function trackerRules(input: SuggestionInput): Suggestion[] {
    const {row, form, declared} = input;
    const info = row.info;
    const out: Suggestion[] = [];
    const tracker = trackerKind(form, info, declared);
    if (tracker === null) return out;

    // T1: inferred, not tagged.
    if (tracker.source === "inferred") {
        const one = tracker.kind === "check" ? " one entry of 2 would change the guess to sum." : " a different entry could change the guess.";
        out.push(
            card(
                "T1",
                "track",
                tracker.kind,
                "Save as a tracker",
                `Writes track: ${tracker.kind}, so Track shows it. Today it's only a guess from ${tracker.evidence};${one}`,
                {primary: true}
            )
        );
        return out;
    }
    const kind = tracker.kind;
    // T2: one commodity, no unit.
    if (kind !== "check" && kind !== "duration" && !has(form, "unit", declared) && info !== null && info.commodities.length === 1) {
        const unit = info.commodities[0] ?? "";
        out.push(card("T2", "unit", unit, `Set the unit to ${unit}`, `Every entry so far uses ${unit}.`));
    }
    // T3: which way is better.
    if ((kind === "sum" || kind === "level" || kind === "score") && !has(form, "better", declared)) {
        out.push(card("T3", "better", "", "Say which way is better", "Colours a change green or red in charts and cards.", {choices: ["up", "down"]}));
    }
    // T4: a tag most recent entries carry that the chips leave out.
    if (kind !== "check" && info !== null && info.postings > 0) {
        const chips = (getTag(form, "tags") ?? inheritedTag(form.name, "tags", declared)?.value ?? "").split(/\s+/).filter(Boolean);
        const window = Math.min(50, info.postings);
        const tag = info.recentTags.find((t) => !chips.includes(t.name) && t.count * 4 >= window);
        if (tag !== undefined) {
            out.push(
                card(
                    "T4",
                    "tags",
                    [...chips, tag.name].join(" "),
                    `Also show “${tag.name}” when logging`,
                    `${tag.count} of your recent entries carry a ${tag.name}: tag. Adding it to tags: puts it ${chips.length > 0 ? `beside ${chips.join(" and ")} ` : ""}as a chip in quick log.`
                )
            );
        }
    }
    return out;
}

/** Every suggestion for one account, before dismissals and the cap. */
export function allSuggestions(input: SuggestionInput): Suggestion[] {
    const money = moneyRules(input);
    const tracker = input.app === "reporter" ? trackerRules(input) : [];
    return [...money, ...tracker].sort((a, b) => (RANK[a.rule] ?? 9) - (RANK[b.rule] ?? 9));
}

/** The cards a sheet shows: not dismissed, best first, at most {@link MAX_SUGGESTIONS}. */
export function suggestionsFor(input: SuggestionInput): Suggestion[] {
    const dismissed = new Set(input.dismissed);
    return allSuggestions(input)
        .filter((s) => !dismissed.has(dismissKey(s.rule, input.row.name)))
        .slice(0, MAX_SUGGESTIONS);
}

/**
 * How many things an account's row flags for a look: its suggestions, plus
 * S0 (used in postings, never declared), which only shows here. A parent
 * known only through its children, or a tracker, is not "undeclared" in a
 * way anyone needs to fix.
 */
export function attentionCount(input: SuggestionInput): number {
    const s0 = input.row.entry === null && (input.row.info?.postings ?? 0) > 0 && !(input.row.info?.virtualOnly ?? false) ? 1 : 0;
    return s0 + suggestionsFor(input).length;
}
