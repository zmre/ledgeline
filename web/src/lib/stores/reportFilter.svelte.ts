// The filter every report shares: one line of hledger query, kept while you
// move between Reports, Holdings and Budget, and in memory only. A new launch,
// or other books, start unfiltered. A reload keeps it, because the pages that
// use it mirror it in their URL.
//
// Two texts, not one. `text` is the field's, letter by letter. `applied` is
// what the figures on screen are for, and changes only when the engine has said
// the text can be used. So half a word never empties a report or raises an
// error: text that can't be read, or that finds nothing, is believed only once
// it is meant (Enter, leaving the field) or the typing has stopped for a while.
// Until then, and for as long as it can't be read, the last good figures stay.

import {untrack} from "svelte";
import {resolve} from "$app/paths";
import {decodeFilterPreview} from "#lib/api/filterDecode.js";
import {LedgelineApi, type ReportFilterQuery} from "#lib/api/native.js";
import type {JournalTarget} from "#lib/filters/journalTarget.js";
import {filterInSearch, searchWithFilter} from "#lib/filters/reportFilterUrl.js";
import type {FilterPlace, FilterPreview} from "#lib/filters/types.js";
import {journal} from "./journal.svelte";
import {settings} from "./settings.svelte";

/** Where the field can be: a bare word on Holdings also finds stocks. */
type ReportPlace = Exclude<FilterPlace, "journal">;

/** The pages with the filter's field, by route. */
export const FILTERED_PAGES = ["/reports", "/holdings", "/budget"] as const;

/** Whether `pathname` is one of them. */
export const hasFilterField = (pathname: string): boolean => FILTERED_PAGES.some((route) => pathname.startsWith(resolve(route)));

/** How the field's words are read on `pathname`. */
export const filterPlaceOf = (pathname: string): ReportPlace => (pathname.startsWith(resolve("/holdings")) ? "holdings" : "reports");

/** A pause that means a word is finished, as in the journal's search. */
export const SETTLE_MS = 300;
/** How much longer before bad news is news, and not half a word. */
export const PATIENCE_MS = 900;

let text = $state("");
let applied = $state("");
let picked = $state.raw<FilterPreview | null>(null);
let problem = $state<string | null>(null);
/** A filter from the URL is waiting for the engine's word, and no figures should be asked for yet. */
let waiting = $state(false);

/** The page the filter is read for. Not state: `moveTo` says what changes with it. */
let place: ReportPlace = "reports";

let timer: ReturnType<typeof setTimeout> | null = null;
/** Bumped by every question, so an answer to an older one is dropped. */
let asked = 0;

function later(run: () => void, ms: number): void {
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(() => {
        timer = null;
        run();
    }, ms);
}

function use(query: string, preview: FilterPreview | null): void {
    applied = query;
    picked = preview;
    problem = null;
    waiting = false;
}

/** What the engine makes of `query`, or null when it can't be asked: then the reports are, and say so themselves. */
async function previewOf(query: string): Promise<FilterPreview | null> {
    if (settings.serverUrl === null) return null;
    try {
        return decodeFilterPreview(await new LedgelineApi(settings.serverUrl).filterPreview(place, query));
    } catch {
        return null;
    }
}

/** Put the field's text to use. `meant`: at once, whatever the engine says of it. */
async function settle(meant: boolean): Promise<void> {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    const mine = ++asked;
    const query = text.trim();
    if (query === "") return use("", null);
    if (query === applied && problem === null && picked !== null) return;
    const askedOn = place;
    const preview = await previewOf(query);
    if (mine !== asked) return;
    // The page changed while the engine answered, and with it what a word means.
    if (askedOn !== place) return settle(meant);
    const land = (): void => {
        if (preview === null || preview.error === null) use(query, preview);
        else {
            problem = preview.error;
            waiting = false;
        }
    };
    const news = preview === null || (preview.error === null && preview.transactions !== 0);
    if (news || meant) land();
    else later(land, PATIENCE_MS);
}

/** A count on its way. */
let counting: Promise<void> | null = null;

async function countAgain(query: string, askedOn: ReportPlace): Promise<void> {
    const preview = await previewOf(query);
    if (query === applied && askedOn === place && preview !== null && preview.error === null) picked = preview;
}

export const reportFilter = {
    /** The field's text. */
    get text(): string {
        return text;
    },
    /** The filter the figures are for; "" for the whole books. */
    get applied(): string {
        return applied;
    },
    /** How much `applied` picks, once known. */
    get picked(): FilterPreview | null {
        return picked;
    },
    /** Why the field's text can't be used, in a sentence. The figures are then still `applied`'s. */
    get problem(): string | null {
        return problem;
    },
    get waiting(): boolean {
        return waiting;
    },
    /** What a report's request adds: nothing without a filter, so it is the request it always was. */
    get param(): ReportFilterQuery {
        return applied === "" ? {} : {q: applied};
    },
    /**
     * What the journal opened from a figure is held to; undefined for the whole
     * books. The journal reads a bare word as an account, so one that found a
     * stock on Holdings goes there spelled out.
     */
    get within(): string | undefined {
        if (applied === "") return undefined;
        const found = picked?.found ?? null;
        return found === null ? applied : (found.spelledOut ?? undefined);
    },
    /**
     * Settles once `within` can be believed: a word on Holdings can be spelled
     * out only when the engine has said what it found there.
     */
    async read(): Promise<void> {
        while (place === "holdings" && applied !== "" && picked === null && counting !== null) await counting;
    },
    /** Read the filter as `next` does. The text stays as typed; what it picks can be something else there. */
    moveTo(next: ReportPlace): void {
        if (next === place) return;
        place = next;
        if (applied === "") return;
        picked = null;
        void this.recount();
    },
    /** Every keystroke. */
    write(next: string): void {
        text = next;
        asked += 1;
        later(() => void settle(false), SETTLE_MS);
    },
    /** The text is meant. */
    apply(next: string = text): Promise<void> {
        text = next;
        return settle(true);
    },
    clear(): void {
        void this.apply("");
    },
    /** Take the filter of the URL the app was opened with. Call before any page asks for figures. */
    restore(search: string): void {
        const query = filterInSearch(search);
        if (query === "") return;
        text = query;
        waiting = true;
    },
    /** A page's query string, with the filter in it. */
    inSearch(search: string): string {
        return searchWithFilter(search, applied);
    },
    /**
     * `pathname` as every way to it should spell it: with the filter, where the
     * page has the field. The page writes it into its address too, but after a
     * pause, and a reload before then, or a new tab, would start unfiltered.
     */
    linkTo(pathname: string): string {
        const search = hasFilterField(pathname) ? this.inSearch("") : "";
        return search === "" ? pathname : `${pathname}?${search}`;
    },
    /** Count again: the books have changed. */
    async recount(): Promise<void> {
        if (applied === "") return;
        const mine = countAgain(applied, place);
        counting = mine;
        await mine;
        if (counting === mine) counting = null;
    },
};

/** `target`, held to what the figure it opens from counted, or saying which filter it couldn't be held to. */
export function withinReport(target: JournalTarget): JournalTarget {
    const {within, applied: query} = reportFilter;
    return within === undefined && query !== "" ? {...target, notWithin: query} : {...target, within};
}

/**
 * Keep the filter true to the books: ask about a restored one as soon as there
 * is an engine, count again when the journal changes, and drop it when other
 * books are opened (books of another name; the New-ledger wizard drops it for
 * its own). `on` is the page it is read for. Call once, while the root
 * layout initializes.
 */
export function followBooks(on: () => ReportPlace = () => "reports"): void {
    // First: every question below is asked for the page on screen.
    $effect(() => {
        const next = on();
        untrack(() => reportFilter.moveTo(next));
    });
    $effect(() => {
        if (waiting && settings.serverUrl !== null) untrack(() => void settle(true));
    });
    $effect(() => {
        void journal.changes;
        void settings.serverNonce;
        untrack(() => void reportFilter.recount());
    });
    let books: string | null = null;
    $effect(() => {
        if (journal.file === null) return;
        const now = `${settings.serverUrl ?? ""} ${journal.file}`;
        if (books !== null && books !== now) untrack(() => reportFilter.clear());
        books = now;
    });
}
