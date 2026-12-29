// Editing a scenario: amounts, account types, periods, step split/merge,
// and the encoder that puts one on the wire.
//
// Pure module — no Svelte, no DOM, no clock — so every decision below is tested
// by calling it rather than by building a screen to reach it (`web/README.md`).
// `scenarioStore.svelte.ts` is the thin `$state` wrapper that calls into here,
// and `entries.ts` is the list editor's view of the file's pieces.
//
// # Amounts are signed as the file writes them
//
// A scenario line carries the JOURNAL's sign, from the engine and from the
// editor alike: `(income:salary) $-5188.33` is negative, `(expenses:rent)
// $4200` positive, and a capex rule is `assets:checking $-3000` against
// `assets:fixed:computers $3000`. The list shows that figure and the dialog
// takes it, minus and all (Patrick's 2026-10-29 decision), so what is typed is what the file holds and the engine writes it
// unchanged. Nothing here signs by account type: an account change keeps the
// amount's sign, and two asset postings that move money between them can be
// typed at all, which a type-signed magnitude could not express.
//
// # Account types: the journal's, with the scenario file's on top
//
// The list badges every posting by its account's TYPE (Patrick's 2026-10-29
// feedback: a deferred-revenue rule is income AND a liability, whatever its
// first posting). The engine reads a scenario with the types its own file
// declares winning over the journal's (`scenario_account_types`), so the
// list does too: [`scenarioClasses`].

import {encodeDec, parseAmountInput} from "#lib/api/editMapping.js";
import type {RenderProjectionBody, RunProjectionBody, WireAmountIn, WireCommentIn, WireLayoutItemIn, WireScenarioIn} from "#lib/api/native.js";
import {add, cmp, isZero, type Dec} from "#lib/domain/money.js";
import {blankRuleForm, cloneRuleForm, ruleFormComplete, ruleFormToWire, type AutoRuleForm, type RuleAmount} from "#lib/autoRules/ruleForm.js";
import {isAccountType, type AccountClasses, type AccountType} from "#lib/domain/accountClass.js";
import type {ISODate} from "#lib/domain/types.js";
import {parseList, type CommodityQuery} from "#lib/components/commodityChoice.js";
import {isIsoDate as isIsoDateExact} from "#lib/url/params.js";
import type {
    AccountsRequest,
    AddSection,
    AutoRule,
    Growth,
    ItemKind,
    LayoutItem,
    Scenario,
    ScenarioAmount,
    ScenarioComment,
    ScenarioEvent,
    ScenarioInterval,
    ScenarioLine,
    ScenarioPeriod,
} from "./types";

export type {AddSection};

/**
 * Whether a string is a full ISO date, which is all `type=date` and the engine
 * accept.
 *
 * TRIMS first, which the shared predicate deliberately does not: this is also
 * asked of a journal's period `raw`, and `~ 2027-03-01 ` with a trailing space
 * is the same single-date rule as one without.
 */
export function isIsoDate(value: string): boolean {
    return isIsoDateExact(value.trim());
}

// ---------------------------------------------------------------------------
// Amounts
// ---------------------------------------------------------------------------

/**
 * A typed amount, or null when it is not a number. A leading `-` or the true
 * minus `−` the list draws are both a minus, so a figure copied off a card
 * reads back as itself.
 */
export function parseSignedInput(raw: string): Dec | null {
    return parseAmountInput(raw.replace(/\u2212/g, "-"));
}

/**
 * The line at the signed `quantity`, exactly as typed: the file will hold it
 * as is. The served figure is remembered once (`served`), so a seeded
 * description can tell it no longer describes the row (`noteIsStale`).
 *
 * The display precision is RAISED to fit the new quantity and never lowered.
 * Raising it is required — an amount whose precision was below its own places
 * would be rounded away by the growth walk — and lowering it is not wanted:
 * retyping a seeded `$1,875.00` as `1875` would otherwise quietly move that
 * line's growth onto whole dollars, which is a modelling change made by a
 * cosmetic edit.
 */
export function withQuantity(line: ScenarioLine, quantity: Dec): ScenarioLine {
    return {...line, served: line.served ?? line.amount.quantity, amount: amountWithQuantity(line.amount, quantity)};
}

/**
 * The amount at `quantity`, its precision raised to fit and never lowered (see
 * `withQuantity`). A cost or lot stays on it, and the quantity it was served on
 * is remembered once (`annotatedQuantity`), so the engine keeps a total's unit
 * price: `€20.00 @@ $23.50` retyped as 25 is written `€25.00 @@ $29.38`,
 * not €25 bought for the $23.50 that €20 cost.
 */
export function amountWithQuantity(amount: ScenarioAmount, quantity: Dec): ScenarioAmount {
    const moved = {...amount, quantity, precision: Math.max(amount.precision, quantity.p)};
    return amount.annotation === undefined || amount.annotatedQuantity !== undefined ? moved : {...moved, annotatedQuantity: amount.quantity};
}

// ---------------------------------------------------------------------------
// Account types and balance
// ---------------------------------------------------------------------------

/**
 * The journal's account table with the scenario file's own `type:`
 * declarations on top, as the engine reads a scenario
 * (`scenario_account_types`): a declared account takes its type, and so does
 * every known descendant whose type was not itself declared. A name the table
 * has never seen inherits from the declared ancestor through `accountTypeOf`.
 */
export function scenarioClasses(declared: AccountClasses, scenario: Pick<Scenario, "accountTypes">): AccountClasses {
    const own = Object.entries(scenario.accountTypes ?? {});
    if (own.length === 0) return declared;
    const out = new Map(declared);
    // Shallowest first, so a deeper declaration in the file wins over its ancestor's.
    own.sort(([a], [b]) => a.split(":").length - b.split(":").length);
    for (const [account, type] of own) {
        const prefix = `${account}:`;
        for (const [name, known] of out) {
            if (name.startsWith(prefix) && !known.typeDeclared) out.set(name, {...known, type});
        }
        const known = out.get(account);
        out.set(account, {type, typeDeclared: true, term: known?.term ?? null, termGuessed: known?.termGuessed ?? false});
    }
    return out;
}

/** Whether `amounts` sum to zero in every commodity: the engine's `sums_to_zero`. */
function sumsToZero(amounts: Iterable<{commodity: string; quantity: Dec}>): boolean {
    const sum = new Map<string, Dec>();
    for (const {commodity, quantity} of amounts) {
        const prev = sum.get(commodity);
        sum.set(commodity, prev === undefined ? quantity : add(prev, quantity));
    }
    return [...sum.values()].every(isZero);
}

/**
 * Whether a rule's postings balance on their own, so it needs no
 * counter-account: their amounts sum to zero — the engine's `lines_balance`,
 * which leaves such a rule without a default counter. A rule that states both
 * legs (a transfer, a capital purchase) is one.
 */
export function linesBalance(lines: readonly ScenarioLine[]): boolean {
    return lines.length > 0 && sumsToZero(lines.map((line) => line.amount));
}

/** Whether a one-off's stated amounts balance on their own: the engine's `event_balances`. */
export function eventBalances(event: ScenarioEvent): boolean {
    return event.postings.length > 0 && sumsToZero(event.postings.map((posting) => posting.amount));
}

/** Earliest span first; an unbounded start sorts before every dated one. */
function compareSegments(a: ScenarioLine, b: ScenarioLine): number {
    const left = a.period.from ?? "";
    const right = b.period.from ?? "";
    return left < right ? -1 : left > right ? 1 : 0;
}

// ---------------------------------------------------------------------------
// Periods
// ---------------------------------------------------------------------------

/**
 * `{interval words, from, to}` → the period expression a journal would carry.
 *
 * This is the string the engine re-parses through hledger's own grammar, so it
 * has to be hledger's spelling: `to` is EXCLUSIVE and the interval words come
 * first. `words` is a `simple` interval or an engine-supplied `base`; a period
 * with neither cannot be rebuilt, so callers must not reach here with one.
 */
export function periodRaw(words: string, from: ISODate | null, to: ISODate | null): string {
    let raw = words;
    if (from !== null) raw += ` from ${from}`;
    if (to !== null) raw += ` to ${to}`;
    return raw;
}

/**
 * The interval words a period's bounds are written after, or `null` when its
 * bounds cannot be rewritten (a one-off, or a recurrence the engine does not
 * understand — its `raw` is then the only reading of it).
 */
export function periodWords(period: ScenarioPeriod): string | null {
    return period.simple ?? period.base;
}

/**
 * Why a period's From/To cannot be edited, or `null` when they can. The text is
 * the boxes' tooltip, so a disabled box says why it is disabled.
 */
export function boundsLockedReason(period: ScenarioPeriod): string | null {
    if (periodWords(period) !== null) return null;
    return `The dates of “${period.raw}” can't be edited here: it isn't a recurrence this editor can rebuild. Edit the rule in the file instead.`;
}

/** A period rebuilt with new bounds, `raw` regenerated to match. Unchanged when its bounds cannot be rewritten. */
export function withBounds(period: ScenarioPeriod, from: ISODate | null, to: ISODate | null): ScenarioPeriod {
    const words = periodWords(period);
    if (words === null) return period;
    return {raw: periodRaw(words, from, to), simple: period.simple, base: period.base, from, to};
}

/** A period on a new interval, bounds kept, `raw` regenerated to match. */
export function withInterval(period: ScenarioPeriod, simple: ScenarioInterval): ScenarioPeriod {
    return {raw: periodRaw(simple, period.from, period.to), simple, base: null, from: period.from, to: period.to};
}

/** A bare monthly period — what a brand-new row opens as. */
export function monthlyPeriod(): ScenarioPeriod {
    return {raw: "monthly", simple: "monthly", base: null, from: null, to: null};
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

/**
 * The lowest `<prefix>-<n>` not already taken.
 *
 * Deterministic rather than random so a test can assert the id a split produced,
 * and so two edits in the same tick cannot collide.
 */
export function freshId(prefix: string, taken: ReadonlySet<string>): string {
    for (let n = 1; ; n += 1) {
        const id = `${prefix}-${n}`;
        if (!taken.has(id)) return id;
    }
}

/**
 * Every id, group and layout key in use, which is what a fresh one has to
 * avoid. One namespace for every kind, so a key alone names one entry.
 */
export function takenIds(scenario: Scenario): Set<string> {
    const taken = new Set<string>();
    for (const line of scenario.lines) {
        taken.add(line.id);
        taken.add(line.group);
    }
    for (const event of scenario.events) taken.add(event.id);
    for (const rule of scenario.autoRules) taken.add(rule.key);
    for (const comment of scenario.comments) taken.add(comment.key);
    for (const fixed of scenario.fixed) taken.add(fixed.key);
    for (const item of scenario.layout) taken.add(item.key);
    return taken;
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/** The account type a section's rows are expected to post to. */
const SECTION_TYPE: Record<AddSection, AccountType> = {income: "revenue", expense: "expense", asset: "asset"};

/** hledger's own top-level names, for a journal that has nothing of the type yet. */
const HLEDGER_DEFAULT_TOP: Record<AddSection, string> = {income: "income", expense: "expenses", asset: "assets"};

/**
 * The account prefix a new row in `section` opens on — `income:` / `expenses:` /
 * `assets:`, or whatever this journal calls them.
 *
 * A TYPING convenience, and only that: it puts the caret in the right tree so
 * the combobox has something to complete. Where the row is SHOWN is the hold's
 * job now (`sectionOfLine`) — this used to be what kept a new Income row out of
 * Expenses, and it could not, because the user's next keystroke could delete it.
 * (An ASSET row is the one section where the prefix carries no such weight at
 * all: that row is held there by its `role`, whatever ends up in the box.)
 *
 * Taking the prefix from the journal's own accounts means a user whose revenue
 * tree is `revenues:` is not handed `income:`. Falls back to the hledger
 * defaults when nothing in the journal has the type yet — which is the
 * first-run case, where there is nothing to learn from.
 */
export function sectionPrefix(section: AddSection, accountNames: readonly string[], declared: AccountClasses): string {
    const want: AccountType = SECTION_TYPE[section];
    const counts = new Map<string, number>();
    for (const name of accountNames) {
        // `isAccountType`, so a journal whose bank accounts are declared
        // `type: C` still teaches this the name of its asset root.
        if (!isAccountType(name, declared, want)) continue;
        const top = name.split(":")[0];
        counts.set(top, (counts.get(top) ?? 0) + 1);
    }
    let best = HLEDGER_DEFAULT_TOP[section];
    let bestCount = 0;
    // Sorted first, so a tie resolves the same way on every render rather than
    // by whichever name the journal happened to list first.
    for (const [top, count] of [...counts].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
        if (count > bestCount) {
            best = top;
            bestCount = count;
        }
    }
    return `${best}:`;
}

/**
 * The display precision a row the USER adds opens at.
 *
 * Two, because a hand-typed row is money and money's unit of account is the
 * cent; a SEEDED row takes the engine's precision instead, which is the
 * journal's own. It is a module constant rather than a parameter of the three
 * constructors below because every call site passed exactly this — three
 * parameters threaded through seven calls to say "2" — and `withQuantity` raises
 * it the moment a user types a third decimal anyway.
 */
const NEW_ROW_PRECISION = 2;

/** A blank monthly line for `section`, at zero in `commodity`. */
export function blankLine(id: string, commodity: string): ScenarioLine {
    const precision = NEW_ROW_PRECISION;
    return {
        id,
        group: id,
        // A new row is a FLOW. An asset row is a different thing the table adds
        // deliberately, never something a blank row becomes
        // by having an `assets:` account typed into it.
        role: "flow",
        account: "",
        amount: {commodity, quantity: {m: 0n, p: precision}, precision},
        period: monthlyPeriod(),
        growth: null,
        opening: null,
        note: "",
        // No counter-account yet, so the engine picks the default.
        counter: null,
        gains: null,
        // Authored, not estimated: the user is writing it, so it must not wear
        // the "from history" flag a seeded row wears.
        source: "journal",
        comment: "",
        ruleComment: "",
    };
}

/**
 * A blank monthly ASSET row: a balance that compounds, with no rate and no
 * contribution yet.
 *
 * A separate constructor rather than a flag on `blankLine`, because the default
 * matters. `blankLine` makes a FLOW and must keep making one — an asset row is
 * something the table creates deliberately from the Assets section's own button,
 * never something a blank row becomes by having `assets:` typed into it. The
 * contribution opens at ZERO, which is the `$0` posting the file format writes
 * for a row that only compounds, and `opening` stays null so the Balance column
 * shows the journal's own figure.
 */
export function blankAssetLine(id: string, commodity: string): ScenarioLine {
    return {...blankLine(id, commodity), role: "asset"};
}

/** A blank dated event with one empty posting. */
export function blankEvent(id: string, date: ISODate, commodity: string): ScenarioEvent {
    const precision = NEW_ROW_PRECISION;
    return {
        id,
        date,
        description: "",
        postings: [{account: "", amount: {commodity, quantity: {m: 0n, p: precision}, precision}, comment: ""}],
        counter: null,
        comment: "",
    };
}

/**
 * Split the segment of logical row `id` that spans `on` into two bounded
 * segments meeting at that date.
 *
 * This is "make this a step": payroll holds at its old figure up to `on` and
 * takes a new base from `on` forward, both halves still one row to the editor
 * because they share `id`. The two halves are two `~` rules, so the later one
 * takes a FRESH `group` — the engine's cash and net-worth guards are scoped per
 * rule, and two rules sharing a group would have their derived legs counted
 * against each other.
 *
 * Returns `lines` unchanged when there is nothing to split: no such row, a row
 * whose period has no interval words to rebuild (its `raw` is the only reading of
 * it), or a date already on a segment boundary.
 */
export function splitStep(lines: readonly ScenarioLine[], id: string, on: ISODate, taken: ReadonlySet<string>): ScenarioLine[] {
    if (!isIsoDate(on)) return [...lines];
    const index = lines.findIndex((line) => line.id === id && spans(line.period, on));
    if (index < 0) return [...lines];
    const segment = lines[index];
    if (periodWords(segment.period) === null) return [...lines];

    const before: ScenarioLine = {...segment, period: withBounds(segment.period, segment.period.from, on)};
    const after: ScenarioLine = {
        ...segment,
        group: freshId("group", new Set([...taken, segment.group])),
        period: withBounds(segment.period, on, segment.period.to),
    };
    return [...lines.slice(0, index), before, after, ...lines.slice(index + 1)];
}

/** Whether `on` falls strictly inside a period's span, so splitting there yields two non-empty halves. */
function spans(period: ScenarioPeriod, on: ISODate): boolean {
    return (period.from === null || period.from < on) && (period.to === null || on < period.to);
}

/**
 * Collapse every segment of logical row `id` back into one line spanning their
 * union.
 *
 * The earliest `from` and the latest `to` win, and an absent bound on any
 * segment means the union is unbounded on that side — so merging the two halves
 * a `splitStep` produced gives back exactly the line it split.
 *
 * The FIRST segment's amount, growth and note survive; the later ones are what
 * the step changed and are what the user asked to discard.
 */
export function mergeStep(lines: readonly ScenarioLine[], id: string): ScenarioLine[] {
    const segments = lines.filter((line) => line.id === id).sort(compareSegments);
    if (segments.length < 2) return [...lines];
    const first = segments[0];
    if (periodWords(first.period) === null) return [...lines];

    const from = segments.some((s) => s.period.from === null) ? null : segments[0].period.from;
    const to = segments.some((s) => s.period.to === null) ? null : maxDate(segments.map((s) => s.period.to));
    const merged: ScenarioLine = {...first, period: withBounds(first.period, from, to)};

    const out: ScenarioLine[] = [];
    let placed = false;
    for (const line of lines) {
        if (line.id !== id) {
            out.push(line);
            continue;
        }
        // In the position the row already occupied, so merging does not move it.
        if (!placed) {
            out.push(merged);
            placed = true;
        }
    }
    return out;
}

function maxDate(dates: (ISODate | null)[]): ISODate | null {
    let best: ISODate | null = null;
    for (const date of dates) {
        if (date !== null && (best === null || date > best)) best = date;
    }
    return best;
}

// ---------------------------------------------------------------------------
// Counter-accounts and gains accounts
// ---------------------------------------------------------------------------

/** A typed account, or null for "the engine's default" — blank means none, as on the wire. */
export function accountOrNull(raw: string | null): string | null {
    const trimmed = (raw ?? "").trim();
    return trimmed === "" ? null : trimmed;
}

// ---------------------------------------------------------------------------
// Descriptions (a `~` rule's header text)
// ---------------------------------------------------------------------------

/** The engine's longest rule description (`periodic::MAX_DESCRIPTION_BYTES`). */
export const MAX_NOTE_BYTES = 256;

/**
 * Why `note` cannot be a rule's description, or `null` when it can.
 *
 * A MIRROR of what the file writer refuses (`serialize::rule_header`), so the
 * editor can say so while the user is typing rather than the save failing
 * later. The header is `~ PERIOD  DESCRIPTION` on one line: a line break would
 * end it, and `;` or `#` would start a comment that swallows the rest.
 */
export function noteProblem(note: string): string | null {
    // eslint-disable-next-line no-control-regex -- control characters are exactly what is being refused
    if (/[\u0000-\u001f\u007f]/.test(note)) return "A description can't contain a line break or a control character.";
    if (note.includes(";") || note.includes("#")) return "A description can't contain “;” or “#”: the file would read the rest as a comment.";
    const bytes = new TextEncoder().encode(note.trim()).length;
    if (bytes > MAX_NOTE_BYTES) return `A description can be at most ${MAX_NOTE_BYTES} bytes; this one is ${bytes}.`;
    return null;
}

/** The start of the description the seed writes on an estimated row (`projections::seed_scenario`). */
const SEEDED_NOTE_PREFIX = "unbudgeted — average over ";

/**
 * Whether a line's description is the seed's automatic "average over …" text
 * AND its amount has since been changed, so the text describes a figure the
 * row no longer holds.
 *
 * Flagged, never rewritten: the description is the user's to edit, and a
 * stale note is still a true statement about where the row started.
 */
export function noteIsStale(line: ScenarioLine): boolean {
    if (!line.note.startsWith(SEEDED_NOTE_PREFIX) || line.served === undefined) return false;
    return cmp(line.served, line.amount.quantity) !== 0;
}

// ---------------------------------------------------------------------------
// Growth
// ---------------------------------------------------------------------------

/** Trailing zeros dropped, so a rate of `3.00 %` shows as `3 %`. */
export function trimDec(d: Dec): Dec {
    let m = d.m;
    let p = d.p;
    while (p > 0 && m % 10n === 0n) {
        m /= 10n;
        p -= 1;
    }
    return {m, p};
}

/**
 * A wire rate (a FRACTION: `0.03`) → the percentage the UI shows (`3`).
 *
 * Exact, not `× 100` in floating point: `{m, p}` × 100 is `{m, p − 2}` whenever
 * there are two places to give up, and `{m × 100, p}` otherwise.
 */
export function percentFromRate(rate: Dec): Dec {
    return trimDec(rate.p >= 2 ? {m: rate.m, p: rate.p - 2} : {m: rate.m * 100n, p: rate.p});
}

/** The percentage a user typed (`2.5`) → the fraction the wire carries (`0.025`). */
export function rateFromPercent(percent: Dec): Dec {
    return {m: percent.m, p: percent.p + 2};
}

/** `week` → `wk`, for the table's narrow Growth column. */
export const GROWTH_UNIT_ABBREV: Record<Growth["unit"], string> = {week: "wk", month: "mo", year: "yr"};

// ---------------------------------------------------------------------------
// Whole scenarios
// ---------------------------------------------------------------------------

/** An empty, unnamed scenario — what the tab holds before a seed answers. */
export function emptyScenario(): Scenario {
    return {name: "", created: null, updated: null, lines: [], events: [], cash: null, autoRules: [], layout: [], comments: [], fixed: []};
}

/**
 * A deep, MUTABLE copy.
 *
 * `decodeScenario` freezes what it returns, as every decoder here does, and the
 * editor's `$state` has to be able to write into what it holds. Cloning at the
 * boundary is what keeps both true; `Dec` leaves are rebuilt too, so nothing
 * frozen survives anywhere in the tree the editor owns.
 */
export function cloneScenario(scenario: Scenario): Scenario {
    return {
        name: scenario.name,
        created: scenario.created,
        updated: scenario.updated,
        lines: scenario.lines.map((line) => ({
            ...line,
            amount: cloneAmount(line.amount),
            period: {...line.period},
            growth: line.growth === null ? null : {rate: {...line.growth.rate}, unit: line.growth.unit},
            // The balance override is an amount like any other, and the decoder
            // freezes it: a spread alone would hand the editor a frozen object
            // to write a new quantity into.
            opening: line.opening === null ? null : cloneAmount(line.opening),
            ...(line.served === undefined ? {} : {served: {m: line.served.m, p: line.served.p}}),
        })),
        events: scenario.events.map((event) => ({
            ...event,
            postings: event.postings.map((posting) => ({account: posting.account, amount: cloneAmount(posting.amount), comment: posting.comment})),
        })),
        cash: scenario.cash,
        autoRules: scenario.autoRules.map((rule) => ({...rule, form: rule.form === null ? null : cloneRuleForm(rule.form)})),
        ...(scenario.accountTypes === undefined ? {} : {accountTypes: {...scenario.accountTypes}}),
        ...(scenario.declarations === undefined ? {} : {declarations: scenario.declarations}),
        layout: scenario.layout.map((item) => ({...item})),
        comments: scenario.comments.map((comment) => ({...comment})),
        fixed: scenario.fixed.map((fixed) => ({...fixed})),
    };
}

/**
 * The scenario with a complete layout.
 *
 * The engine always sends one (a seed's is derived),
 * so this only fills in for a scenario built here or by an older engine: the
 * server's own legacy order — rules by first appearance, then one-offs, then
 * `=` rules, then comments and file text — every entry new. A keyless `=` rule
 * is given a key, since a layout names it by one. Returned as is when the
 * layout is already there.
 */
export function withLayout(scenario: Scenario): Scenario {
    if (scenario.layout.length > 0) return scenario;
    const taken = takenIds(scenario);
    const autoRules = scenario.autoRules.map((rule) => {
        if (rule.key !== "") return rule;
        const key = freshId("auto:new", taken);
        taken.add(key);
        return {...rule, key};
    });
    const item = (kind: ItemKind, key: string): LayoutItem => ({kind, key, origin: null, disabled: false, attached: "", raw: ""});
    const groups = [...new Set(scenario.lines.map((line) => line.group))];
    return {
        ...scenario,
        autoRules,
        layout: [
            ...groups.map((group) => item("rule", group)),
            ...scenario.events.map((event) => item("event", event.id)),
            ...autoRules.map((rule) => item("auto", rule.key)),
            ...scenario.comments.map((comment) => item("comment", comment.key)),
            ...scenario.fixed.map((fixed) => item("fixed", fixed.key)),
        ],
    };
}

/**
 * The scenario as the engine runs it: every DISABLED entry and its
 * layout item dropped — a mirror of `Scenario::active` in the engine.
 *
 * What `projectable` starts from, so a run body never carries an entry that
 * is turned off; the engine would drop it anyway.
 */
export function activeScenario(scenario: Scenario): Scenario {
    const off = new Set(scenario.layout.filter((item) => item.disabled).map((item) => layoutId(item.kind, item.key)));
    if (off.size === 0) return scenario;
    const on = (kind: ItemKind, key: string): boolean => !off.has(layoutId(kind, key));
    return {
        ...scenario,
        lines: scenario.lines.filter((line) => on("rule", line.group)),
        events: scenario.events.filter((event) => on("event", event.id)),
        autoRules: scenario.autoRules.filter((rule) => on("auto", rule.key)),
        layout: scenario.layout.filter((item) => !item.disabled),
    };
}

/** One identity per (kind, key): a rule's group and a one-off's id may coincide. */
function layoutId(kind: ItemKind, key: string): string {
    return `${kind}\u0000${key}`;
}

function cloneAmount(amount: ScenarioAmount): ScenarioAmount {
    const bare = {commodity: amount.commodity, quantity: {m: amount.quantity.m, p: amount.quantity.p}, precision: amount.precision};
    if (amount.annotation === undefined) return bare;
    const on = amount.annotatedQuantity;
    return {...bare, annotation: amount.annotation, ...(on === undefined ? {} : {annotatedQuantity: {m: on.m, p: on.p}})};
}

/** An opening balance on the way out: a balance, so never a cost or lot (the engine refuses one). */
function balanceToWire(amount: ScenarioAmount): WireAmountIn {
    return {commodity: amount.commodity, quantity: encodeDec(amount.quantity), precision: amount.precision};
}

/**
 * An amount on the way out, its cost and lot (`annotation`) sent back exactly
 * as served, with the quantity they were served on once that has been edited:
 * the run and the preview then price it as the file does.
 */
function amountToWire(amount: ScenarioAmount): WireAmountIn {
    const bare = balanceToWire(amount);
    if (amount.annotation === undefined) return bare;
    const on = amount.annotatedQuantity;
    return {...bare, annotation: amount.annotation, ...(on === undefined ? {} : {annotatedQuantity: encodeDec(on)})};
}

/**
 * The scenario, as `POST /api/projections/run` takes it.
 *
 * `period` goes back as the whole object it arrived as: `PeriodIn` is the one
 * inbound type without `deny_unknown_fields`, precisely so a client need not
 * strip the derived fields first, and `raw` is the only one the server reads.
 */
export function scenarioToWire(full: Scenario): WireScenarioIn {
    const scenario = withLayout(full);
    const layout = scenario.layout;
    return {
        name: scenario.name,
        created: scenario.created,
        updated: scenario.updated,
        lines: scenario.lines.map((line) => ({
            id: line.id,
            group: line.group,
            // Sent explicitly, always. The engine defaults an absent `role` to
            // `flow` for the sake of older bodies, and relying on that default
            // would make an asset row project as an outflow the size of its
            // contribution.
            role: line.role,
            account: line.account,
            amount: amountToWire(line.amount),
            // Signed as the file writes it, edited or not: the engine takes
            // it as is. (The wire's optional `entry`, a magnitude the engine
            // signs by account type, is never sent.)
            period: {raw: line.period.raw},
            growth: line.growth === null ? null : {rate: encodeDec(line.growth.rate), unit: line.growth.unit},
            opening: line.opening === null ? null : balanceToWire(line.opening),
            note: line.note,
            // Blank is "none" on the wire too, but trimmed here so a
            // half-cleared box is never sent as an account named " ".
            counter: accountOrNull(line.counter),
            gains: accountOrNull(line.gains),
            source: line.source,
            // Sent back as served, so a save keeps a block's
            // comments even when it rewrites the block.
            comment: line.comment,
            ruleComment: line.ruleComment,
        })),
        events: scenario.events.map((event) => ({
            id: event.id,
            date: event.date,
            description: event.description,
            postings: event.postings.map((posting) => ({
                account: posting.account,
                amount: amountToWire(posting.amount),
                comment: posting.comment,
            })),
            counter: accountOrNull(event.counter),
            comment: event.comment,
        })),
        cash: accountOrNull(scenario.cash),
        // An untouched rule's text goes back exactly as the engine sent it, so
        // the file keeps its bytes; an edited one goes as its form.
        autoRules: scenario.autoRules.map((rule) =>
            sendsForm(rule) ? {block: rule.block, key: rule.key, form: ruleFormToWire(rule.form)} : {block: rule.block, key: rule.key, raw: rule.raw}
        ),
        // The types every form above was served under, so the engine renders
        // an edited percentage with the sign the user saw.
        accountTypes: {...scenario.accountTypes},
        // The file's own directives, so its amounts and rules read as they do there.
        declarations: scenario.declarations ?? "",
        // The file's pieces in the list's order: the order IS the
        // file's, every disabled flag and attached comment travels on its item,
        // and file text goes back by key alone (the engine writes the file's
        // own bytes). A scenario with no layout is given the derived one.
        layout: layout.map(layoutItemToWire),
        comments: scenario.comments.map(commentToWire),
        fixed: scenario.fixed.map((fixed) => ({key: fixed.key})),
    };
}

/**
 * A layout item as it goes back: an EDITED attached comment as its display
 * text (`attachedText`, which the engine writes `; ` + line), an unchanged one
 * exactly as served, and `raw` left behind — what a save writes is never the
 * client's to say.
 */
export function layoutItemToWire(item: LayoutItem): WireLayoutItemIn {
    const attached = item.attachedText === undefined ? {attached: item.attached} : {attachedText: item.attachedText};
    return {kind: item.kind, key: item.key, origin: item.origin, disabled: item.disabled, ...attached};
}

/**
 * A comment piece as it goes back: unchanged as its served `raw`, so it keeps
 * its bytes; edited (or new) as its display text and style, with the `raw` it
 * was served as `previous`, whose dividers and framing an edited section keeps.
 * A new section has no `previous`, so the engine
 * writes Patrick's house style: 22 semicolons, then `;; Title`.
 */
export function commentToWire(comment: ScenarioComment): WireCommentIn {
    if (comment.edited !== true) return {key: comment.key, raw: comment.raw};
    return comment.raw === ""
        ? {key: comment.key, style: comment.style, text: comment.text}
        : {key: comment.key, style: comment.style, text: comment.text, previous: comment.raw};
}

/** Whether `rule` travels as its form: edited (or added) here, and expressible as one. */
function sendsForm(rule: AutoRule): rule is AutoRule & {form: AutoRuleForm} {
    return rule.form !== null && (rule.edited === true || rule.raw === "");
}

/**
 * A new, empty rule, balanced against `counter` (the scenario's cash account
 * by default, as every other counter-account here is).
 */
export function blankAutoRule(counter: string | null): AutoRule {
    return {raw: "", query: "", unsupported: null, form: blankRuleForm(counter), block: null, key: "", edited: true};
}

/**
 * A typical amount posted to `account` or under it by the scenario — the first
 * flow line's, else the first event posting's — for a rule's preview. `null`
 * when the scenario posts nothing there.
 */
export function ruleSample(scenario: Scenario, account: string): RuleAmount | null {
    const match = account.trim().toLowerCase();
    if (match === "") return null;
    // Whatever the case, as the rule itself matches.
    const under = (name: string): boolean => `${name.toLowerCase()}:`.startsWith(`${match}:`);
    const line = scenario.lines.find((candidate) => candidate.role === "flow" && under(candidate.account) && !isZero(candidate.amount.quantity));
    if (line !== undefined) return line.amount;
    for (const event of scenario.events) {
        const posting = event.postings.find((candidate) => under(candidate.account) && !isZero(candidate.amount.quantity));
        if (posting !== undefined) return posting.amount;
    }
    return null;
}

/**
 * A scenario with the rows the engine would refuse dropped.
 *
 * A half-typed row — no account yet — is a `400` for the whole request, which
 * would blank all three charts while the user is still reaching for the combobox.
 * Dropping it instead projects everything that IS complete, which is the live
 * editing the body-carried scenario exists for.
 */
export function projectable(full: Scenario): Scenario {
    // A disabled entry never runs; the engine would drop it, and
    // a body without a layout could not tell it to.
    const scenario = activeScenario(withLayout(full));
    const autoRules = scenario.autoRules.filter((rule) => !sendsForm(rule) || ruleFormComplete(rule.form));
    const lines = scenario.lines.filter((line) => line.account.trim() !== "");
    const events = scenario.events
        .filter((event) => isIsoDate(event.date))
        .map((event) => ({...event, postings: event.postings.filter((posting) => posting.account.trim() !== "")}))
        .filter((event) => event.postings.length > 0);
    // A layout must name every entry the body holds and nothing else, so an
    // entry dropped above takes its item with it.
    const kept = new Set<string>([
        ...lines.map((line) => layoutId("rule", line.group)),
        ...events.map((event) => layoutId("event", event.id)),
        ...autoRules.map((rule) => layoutId("auto", rule.key)),
        ...scenario.comments.map((comment) => layoutId("comment", comment.key)),
        ...scenario.fixed.map((fixed) => layoutId("fixed", fixed.key)),
    ]);
    return {...scenario, autoRules, lines, events, layout: scenario.layout.filter((item) => kept.has(layoutId(item.kind, item.key)))};
}

/**
 * The `POST /api/projections/render` body for the entry `key` names:
 * the whole scenario as a save sends it — so a step change's `line:` tag
 * is decided over every line, as the save decides it — plus that entry's ONE
 * layout item, and every comment piece as it would be saved.
 *
 * `item` overrides the scenario's own item for `key` (an edited draft's);
 * with neither, the entry renders enabled and with no attached comment.
 */
export function renderBody(scenario: Scenario, key: string, item?: WireLayoutItemIn): RenderProjectionBody {
    const found = scenario.layout.find((candidate) => candidate.key === key);
    const own = item ?? (found === undefined ? undefined : layoutItemToWire(found));
    return {
        scenario: {...scenarioToWire(scenario), layout: own === undefined ? [] : [own]},
        key,
    };
}

/**
 * The whole request body for a run.
 *
 * No `asOf`: the engine defaults it to ITS today, which is the machine the
 * journal is on and the same clock every other report on this page is read
 * against. Sending the browser's date instead would make a projection differ
 * from a balance sheet by a timezone. The start date the tab shows is
 * `Projection.start`, which the engine derives and returns.
 */
export function runBody(
    scenario: Scenario,
    window: {
        interval: string;
        count: number;
        lookback: number;
        depth: number;
        accounts?: AccountsRequest | null;
        journal?: boolean;
        compare?: boolean;
        commodities?: CommodityQuery | null;
    }
): RunProjectionBody {
    return {
        scenario: scenarioToWire(projectable(scenario)),
        interval: window.interval,
        count: window.count,
        lookback: window.lookback,
        depth: window.depth,
        // Sent only when asked for, so a run for the other tabs is the body it always was.
        ...(window.accounts != null ? {accounts: {empty: window.accounts.empty}} : {}),
        ...(window.journal === true ? {journal: true} : {}),
        ...(window.compare === true ? {compare: true} : {}),
        ...runCommodities(window.commodities),
    };
}

/**
 * The income statement's Commodities fields of a run body: only what differs
 * from as recorded (the engine's default), so a run as recorded is the body
 * it always was.
 */
function runCommodities(query: CommodityQuery | null | undefined): Pick<RunProjectionBody, "valueIn" | "atCost" | "only" | "except"> {
    if (query == null) return {};
    return {
        ...(query.valueIn !== null ? {valueIn: query.valueIn} : {}),
        ...(query.atCost ? {atCost: true} : {}),
        ...(query.only !== null ? {only: parseList(query.only)} : {}),
        ...(query.except !== null ? {except: parseList(query.except)} : {}),
    };
}

// ---------------------------------------------------------------------------
// The name, and the file it becomes
// ---------------------------------------------------------------------------

/** The filename prefix the engine groups a projection file's listing under. */
const PROJECTION_PREFIX = "projection-";

/**
 * `projection-<slug>.journal`, or null when `name` has nothing to slug.
 *
 * A MIRROR of `projections::slug_filename` in the engine, and it has to agree
 * with it exactly: the dialog shows the resulting path before it writes, and a
 * path that turned out to be a different one would make that preview a lie.
 * The rules are the engine's:
 *
 * - lowercased, runs of non-alphanumerics collapsed to one `-`, ends trimmed;
 * - **ASCII alphanumerics only.** Not `\p{Alnum}`: a slug is a filename on
 *   somebody else's filesystem too, and a Unicode class would let the same name
 *   normalize differently on two machines. The DISPLAY name keeps every
 *   character — only the filename is narrowed.
 * - null when nothing survives, rather than `projection-.journal`, which is a
 *   name nobody chose.
 */
export function slugFilename(name: string): string | null {
    let slug = "";
    for (const c of name) {
        if (/[0-9A-Za-z]/.test(c)) slug += c.toLowerCase();
        else if (!slug.endsWith("-")) slug += "-";
    }
    slug = slug
        .replace(/^-+|-+$/g, "")
        .slice(0, 200)
        .replace(/-+$/, "");
    return slug === "" ? null : `${PROJECTION_PREFIX}${slug}.journal`;
}

/**
 * The id a Save As would write to: `<directory>/<filename>`, or the filename
 * alone at the root.
 *
 * Shown to the user BEFORE the write, which is the whole point — "the dialog
 * shows the resulting path before saving". Null when the name does not slug.
 */
export function projectionId(directory: string, name: string): string | null {
    const filename = slugFilename(name);
    if (filename === null) return null;
    const dir = directory.replace(/^\/+|\/+$/g, "");
    return dir === "" ? filename : `${dir}/${filename}`;
}
