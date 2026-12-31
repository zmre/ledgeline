// What a view shows of a book's commodities: which ones it includes, and what
// it shows them in. The Commodities control edits one of these; the reports
// send it to the engine, which filters and converts. Plain TypeScript (no
// runes, no DOM), so the URL codec, the ui-prefs cleaner and the query builder
// can share it, and so Holdings and Home can take the same control later.
//
// The include list is kept the way the user made it: `only` after they picked
// "only" on a row, `except` otherwise. That is what decides what happens to a
// commodity that turns up later. An "everything but points" view shows it; an
// "only $" view keeps it out.

import {CommodityChoiceError} from "#lib/api/native.js";
import {commodityName} from "#lib/format/amounts.js";
import type {ReportCommodities} from "#lib/reports/types.js";
import type {LoadStatus} from "#lib/stores/loadState.js";

/** A view's commodity choice, exactly as it is remembered and written to the URL. */
export type CommodityChoice =
    | {readonly showIn: string | null; readonly atCost: boolean; readonly only: readonly string[]}
    | {readonly showIn: string | null; readonly atCost: boolean; readonly except: readonly string[]};

/** Everything, as written: hledger's own default, and the default of every view that doesn't open in the main money. */
export const AS_RECORDED: CommodityChoice = Object.freeze({showIn: null, atCost: false, except: Object.freeze([])});

/**
 * What a view shows while the user has chosen nothing (`choice` null): the
 * books' main money, which only the engine knows, so its answer says which it
 * was (`mainMoney`). Null there is as recorded: books with no money, or a
 * report nothing on converts. A choice of the user's is itself.
 */
export function shownChoice(choice: CommodityChoice | null, mainMoney: string | null | undefined): CommodityChoice {
    return choice ?? {...AS_RECORDED, showIn: mainMoney ?? null};
}

/** The fewest commodities a report holds before the control is offered. A single-unit book never sees it. */
export const MIN_COMMODITIES_FOR_CONTROL = 2;

/** Whether `offer` holds enough commodities for the control to show at all. */
export function offersChoice(offer: ReportCommodities | null | undefined): offer is ReportCommodities {
    return offer !== null && offer !== undefined && offer.present.length >= MIN_COMMODITIES_FOR_CONTROL;
}

/**
 * Whether the control shows for `offer` and `choice`: when the report holds
 * enough commodities, and also whenever the user's choice is not As recorded,
 * so a narrowed report can always be widened again. Nothing chosen (null)
 * never brings it up on its own. A view with its own rule for
 * when the control is worth offering passes it as `offered`.
 */
export function showsChoice(offer: ReportCommodities | null | undefined, choice: CommodityChoice | null, offered?: boolean): offer is ReportCommodities {
    return offer !== null && offer !== undefined && ((offered ?? offersChoice(offer)) || (choice !== null && !isAsRecorded(choice)));
}

/** An offer of nothing: the control still lists the choice's own names, and "As recorded" is always there. */
const NOTHING_OFFERED: ReportCommodities = Object.freeze({present: [], showIn: [], hasCosts: false});

/** What a view's Commodities control works from: its offer, and why the engine refused the choice, if it did. */
export interface ChoiceOffer {
    readonly offer: ReportCommodities | null;
    /** The engine's sentence while its newest answer refuses the choice (a Show in nothing converts into); null otherwise. */
    readonly refusal: string | null;
}

/**
 * The Commodities control's offer for a view whose last good answer offered
 * `held` (null before one), and whose newest load ended in `status`/`error`.
 *
 * The control renders from an offer, and a refused choice leaves no answer
 * to read one off: a remembered Show in the engine can't convert into (€
 * prices starting after January's P&L) took the control away, Retry asked
 * the same thing again, and only other dates or a hand-edited ui-prefs.toml
 * got the report back. So while the engine refuses the choice, the control
 * keeps the last good offer, or an empty one, and says why. The choice itself
 * is never changed here: the user picks another.
 */
export function choiceOffer(held: ReportCommodities | null | undefined, status: LoadStatus, error: Error | null): ChoiceOffer {
    const refused = error instanceof CommodityChoiceError;
    return {
        offer: held ?? (refused ? NOTHING_OFFERED : null),
        refusal: refused && status === "error" ? error.message : null,
    };
}

/** Whether `choice` is the "only" kind. */
export function isOnly(choice: CommodityChoice): choice is Extract<CommodityChoice, {only: readonly string[]}> {
    return "only" in choice;
}

/** The commodities of `present` that `choice` keeps, in `present`'s order. */
export function includedOf(choice: CommodityChoice, present: readonly string[]): string[] {
    return isOnly(choice) ? present.filter((c) => choice.only.includes(c)) : present.filter((c) => !choice.except.includes(c));
}

/** How many of `present` `choice` leaves out. */
export function hiddenCount(choice: CommodityChoice, present: readonly string[]): number {
    return present.length - includedOf(choice, present).length;
}

/** Whether `choice` is plain "As recorded": nothing converted, nothing at cost, nothing left out. */
export function isAsRecorded(choice: CommodityChoice): boolean {
    return choice.showIn === null && !choice.atCost && !isOnly(choice) && choice.except.length === 0;
}

/** What `showIn: null` means in most views: every amount as written. */
export const AS_RECORDED_LABEL = "As recorded";

/**
 * What `showIn: null` means in Net worth, which never lists stock symbols:
 * each commodity in the commodity of its own latest price (hledger `-V`).
 */
export const MARKET_VALUE_LABEL = "Market value";

/**
 * The button's label, which is the state: "As recorded", "In ₹",
 * "In ₹ · at cost · 1 hidden", "At cost", "As recorded · AAPL only".
 * `unconverted` names the `showIn: null` choice ("Market value" in Net worth).
 *
 * A view narrowed to one commodity by "only" names it, since "7 hidden" says
 * less than "AAPL only"; any other narrowing counts what it hides.
 */
export function choiceLabel(choice: CommodityChoice, present: readonly string[], unconverted: string = AS_RECORDED_LABEL): string {
    const parts: string[] = [];
    if (choice.showIn !== null) {
        parts.push(`In ${commodityName(choice.showIn)}`);
        if (choice.atCost) parts.push("at cost");
    } else parts.push(choice.atCost ? "At cost" : unconverted);
    const kept = includedOf(choice, present);
    const hidden = present.length - kept.length;
    if (isOnly(choice) && kept.length === 1 && hidden > 0) parts.push(`${commodityName(kept[0]!)} only`);
    else if (hidden > 0) parts.push(`${hidden} hidden`);
    return parts.join(" · ");
}

/**
 * The choice in words, for a workbook's notes: "in ₹, at cost, without
 * POINTS, TOK", "AAPL only". Names every commodity left out, where the
 * button only counts them. `""` when As recorded.
 */
export function choiceNote(choice: CommodityChoice): string {
    const names = (list: readonly string[]): string => list.map(commodityName).join(", ");
    const parts = [
        choice.showIn === null ? null : `in ${commodityName(choice.showIn)}`,
        choice.atCost ? "at cost" : null,
        isOnly(choice) ? `${names(choice.only)} only` : choice.except.length > 0 ? `without ${names(choice.except)}` : null,
    ];
    return parts.filter((part) => part !== null).join(", ");
}

/** `choice` shown in `showIn` (null: as recorded). */
export function withShowIn(choice: CommodityChoice, showIn: string | null): CommodityChoice {
    return {...choice, showIn};
}

/** `choice` with "At cost" on or off. */
export function withAtCost(choice: CommodityChoice, atCost: boolean): CommodityChoice {
    return {...choice, atCost};
}

/** `choice` narrowed to `commodity` alone: the row's "only" action. */
export function onlyThis(choice: CommodityChoice, commodity: string): CommodityChoice {
    return {showIn: choice.showIn, atCost: choice.atCost, only: [commodity]};
}

/** `choice` with every commodity included again. */
export function includeAll(choice: CommodityChoice): CommodityChoice {
    return {showIn: choice.showIn, atCost: choice.atCost, except: []};
}

/** Whether `choice` includes `commodity`, whether or not the report holds it. */
function includes(choice: CommodityChoice, commodity: string): boolean {
    return isOnly(choice) ? choice.only.includes(commodity) : !choice.except.includes(commodity);
}

/**
 * Tick or untick `commodity` on the Include list, `present` being what the
 * report itself holds (the offer's list, not the rows the control adds for
 * names the choice keeps).
 *
 * An "only" choice stays one: a ticked row joins `only`, an unticked one
 * leaves it. Otherwise the row joins or leaves `except`. The last included
 * commodity can't be unticked, since a report of nothing answers nothing
 * (`canUntick`); asking anyway returns `choice` unchanged. An "only" list
 * left naming nothing narrows nothing, so it becomes "All".
 */
export function toggleIncluded(choice: CommodityChoice, commodity: string, present: readonly string[]): CommodityChoice {
    const on = includes(choice, commodity);
    if (on && !canUntick(choice, commodity, present)) return choice;
    if (isOnly(choice)) {
        const only = on ? choice.only.filter((c) => c !== commodity) : [...choice.only, commodity];
        return only.length === 0 ? includeAll(choice) : {showIn: choice.showIn, atCost: choice.atCost, only};
    }
    const except = on ? [...choice.except, commodity] : choice.except.filter((c) => c !== commodity);
    return {showIn: choice.showIn, atCost: choice.atCost, except};
}

/**
 * Whether `commodity` may be unticked: it is included, and something the
 * report holds (`present`) would still be. A name the report lacks (a
 * remembered or linked choice, an older range) can always go, and never
 * counts as what is left: "only $ and GONE" keeps $ ticked, since unticking
 * it would ask for a report of nothing.
 */
export function canUntick(choice: CommodityChoice, commodity: string, present: readonly string[]): boolean {
    if (!includes(choice, commodity)) return false;
    return !present.includes(commodity) || includedOf(choice, present).some((c) => c !== commodity);
}

/** Whether two choices mean the same view (lists compared as sets). Nothing chosen (null) is only itself: As recorded is a choice. */
export function sameChoice(a: CommodityChoice | null, b: CommodityChoice | null): boolean {
    if (a === null || b === null) return a === b;
    if (a.showIn !== b.showIn || a.atCost !== b.atCost || isOnly(a) !== isOnly(b)) return false;
    return listKey(isOnly(a) ? a.only : a.except) === listKey(isOnly(b) ? b.only : b.except);
}

/**
 * What a view shows once its remembered choice moves from `before` to
 * `after`: the new choice when it really changed (the book changed under the
 * page, or another window chose), else `shown` as it is. A reconnect reads
 * the same choice again under a new object, and must not take a link's
 * choice off the view it opened, as a link's `depth` stays on the Reports.
 */
export function followRemembered<C extends CommodityChoice | null>(shown: C, before: C, after: C): C {
    return sameChoice(before, after) ? shown : after;
}

/** A list as one stable string: deduplicated, sorted, comma-joined. The URL and the query both spell lists this way. */
export function listKey(list: readonly string[]): string {
    return [...new Set(list)].sort().join(",");
}

/** A comma list back into its commodities. `""` is the one bare-number commodity, not nothing. */
export function parseList(text: string): string[] {
    return [...new Set(text.split(","))];
}

/** The longest commodity name kept from a file or a URL, in bytes (the engine's bound). */
const MAX_COMMODITY_BYTES = 64;
/** The most commodities one list keeps. */
const MAX_LIST = 64;

/** A commodity name as kept: a string, short, no control characters. `""` (bare numbers) is one. */
function cleanCommodity(value: unknown): string | null {
    if (typeof value !== "string") return null;
    // eslint-disable-next-line no-control-regex -- the engine refuses control characters
    if (new TextEncoder().encode(value).length > MAX_COMMODITY_BYTES || /[\u0000-\u001f\u007f]/.test(value)) return null;
    return value;
}

function cleanList(value: unknown): string[] {
    if (!Array.isArray(value)) return [];
    const kept: string[] = [];
    for (const item of value) {
        const commodity = cleanCommodity(item);
        if (commodity !== null && !kept.includes(commodity)) kept.push(commodity);
    }
    return kept.slice(0, MAX_LIST);
}

/**
 * Whatever `raw` holds (a stale localStorage blob, a hand edit), read as a
 * choice: anything unusable falls back to "As recorded"'s part. An `only`
 * list wins over `except`, the way the engine reads the file; an empty
 * `only` would include nothing, so it is read as no narrowing at all.
 */
export function cleanCommodityChoice(raw: unknown): CommodityChoice {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return AS_RECORDED;
    const record = raw as Record<string, unknown>;
    // `""` is Show in bare numbers, a commodity like any other; only a
    // missing (or unusable) one converts nothing.
    const showIn = cleanCommodity(record.showIn);
    const atCost = record.atCost === true;
    const only = cleanList(record.only);
    if (only.length > 0) return {showIn, atCost, only};
    return {showIn, atCost, except: cleanList(record.except)};
}

/**
 * What the engine is asked for, flat, so two queries compare key by key.
 * `value=none` says "as recorded" out loud when nothing is converted, and
 * `value=main` asks for the books' main money, whichever it is; `valueIn`
 * alone implies market value. `only`/`except` are `listKey`
 * spellings, null when unused.
 */
export interface CommodityQuery {
    readonly value: "none" | "main" | null;
    readonly valueIn: string | null;
    readonly atCost: boolean;
    readonly only: string | null;
    readonly except: string | null;
}

/**
 * What a view that always has a choice asks for. Never the main money, which
 * only the reports that open in it take: every other route refuses it.
 */
export interface ChosenQuery extends CommodityQuery {
    readonly value: "none" | null;
}

/** The engine query for `choice`; for nothing chosen (null), the main money. */
export function commodityQuery(choice: CommodityChoice): ChosenQuery;
export function commodityQuery(choice: CommodityChoice | null): CommodityQuery;
export function commodityQuery(choice: CommodityChoice | null): CommodityQuery {
    if (choice === null) return {value: "main", valueIn: null, atCost: false, only: null, except: null};
    return {
        value: choice.showIn === null ? "none" : null,
        valueIn: choice.showIn,
        atCost: choice.atCost,
        only: isOnly(choice) && choice.only.length > 0 ? listKey(choice.only) : null,
        except: !isOnly(choice) && choice.except.length > 0 ? listKey(choice.except) : null,
    };
}

/** A choice as ui-prefs.toml, the wire and localStorage hold it. */
export type StoredChoice = CommodityChoice & {readonly asRecorded?: true};

/**
 * `choice` for the settings file. On a view that opens in the main money, As
 * recorded says so: without the mark it reads as nothing chosen, which is what
 * it was in files from before (every view's choice was written whenever one
 * changed, so nearly every "as recorded" there was nobody's).
 */
export function storedChoice(choice: CommodityChoice): StoredChoice {
    return isAsRecorded(choice) ? {...choice, asRecorded: true} : choice;
}

/** The user's choice in `stored`, or null when it holds none: As recorded without the mark (`storedChoice`). */
export function chosenIn(stored: CommodityChoice, asRecorded: unknown): CommodityChoice | null {
    return isAsRecorded(stored) && asRecorded !== true ? null : stored;
}
