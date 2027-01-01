// The journal VIEW store: the filtered journal, fetched a window
// at a time from the engine instead of downloaded whole.
//
// One view at a time, keyed on (server, generation, filter, pin):
//
//   - SUMMARY — `/api/journal/summary`: the filtered count, the footer's visible
//     net, the big numbers and the chart selectors.
//   - ROWS — `/api/journal/rows`, in BLOCKS of 200 in display order, fetched as
//     the table scrolls (`ensure`), with the neighbouring block prefetched. A
//     row not loaded yet reads as null and the table draws a skeleton for it.
//   - LAYOUT — `/api/journal/layout`: every row's posting lines
//     and auto-rule flag, run-length encoded, so the table can size rows it
//     has not loaded. Fetched only while a caller wants it (`setWantLayout`:
//     auto or detail rows); held like the summary.
//
// A FILTER change is a different list: everything is dropped. So is a PIN
// change — pinning, unpinning or switching the pinned commodity —
// because every held row's `running` cell describes the old pin, and so is a
// change of the recognition MODE (grouped, hidden, shown). A
// GENERATION change (an edit, a file change) is the same list, re-read: the
// held blocks stay on screen, marked stale, until their fresh copies arrive —
// so an inline edit does not flash the table to skeletons. Expanding or
// collapsing a recognition month is the same kind of re-read: each block is
// stamped with the generation AND the expanded months it was read with.
//
// The store never holds more than MAX_BLOCKS blocks; the ones furthest from
// where the table last looked are evicted first. Scrolling a 200k-row journal
// end to end therefore costs a few thousand rows of memory, not 200k.

/* eslint-disable svelte/prefer-svelte-reactivity -- the block Map is an
   immutable snapshot replaced wholesale (`$state.raw`), so a SvelteMap would
   add per-key signals nothing reads; `pending` is plain bookkeeping that no
   template or effect observes. */
import {EngineRefusalError, LedgelineApi, type JournalQueryFilter, type RecognitionRowsQuery, type RunningPinQuery} from "#lib/api/native.js";
import {decodeJournalLayout, decodeJournalSummary, decodeRowPosition, decodeRowsPage} from "#lib/api/journalViewDecode.js";
import type {Transaction} from "#lib/domain/types.js";
import type {JournalLayout, JournalRow, JournalSummary, RowPosition} from "#lib/journalView/types.js";
import {localToday} from "./filters.svelte";
import {journal} from "./journal.svelte";
import {settings} from "./settings.svelte";

/** Rows per block: one request's worth, and the granularity of the cache. */
export const BLOCK_SIZE = 200;
/** Most blocks held at once (10,000 rows). */
const MAX_BLOCKS = 50;
/** Rows per request when paging the whole view (the export). The engine caps a request at 1,000. */
const PAGE_SIZE = 1000;

/** The question the held view answers. */
export interface ViewQuery {
    serverUrl: string;
    generation: string;
    filter: JournalQueryFilter;
    /** The pinned running balance every row carries, or null. */
    pin: RunningPinQuery | null;
    /** The recognition mode and expanded months, or null (the helpers are off: send nothing). */
    recognition: RecognitionRowsQuery | null;
}

interface Block {
    /** `stampOf`: the generation and the expanded months the block was read with. */
    stamp: string;
    generation: string;
    rows: readonly JournalRow[];
}

/**
 * Filters are compared by value: `accounts` is a Set, so its sorted members
 * stand in for it. The pin is part of the key, and so is the recognition mode
 * (a different list); the expanded months are not (see `stampOf`).
 */
export function filterKey(filter: JournalQueryFilter, pin: RunningPinQuery | null = null, recognition: RecognitionRowsQuery | null = null): string {
    return JSON.stringify([
        filter.from,
        filter.to,
        [...filter.accounts].sort(),
        filter.query,
        filter.within ?? null,
        pin === null ? null : [pin.account, pin.commodity],
        // Null (the helpers off, or not known yet) reads as the engine's
        // default, `group`, so learning the gate does not re-read the list.
        recognition?.mode ?? "group",
    ]);
}

/** What a held block must match to be current: the generation and the expanded months. */
function stampOf(target: ViewQuery): string {
    return `${target.generation}|${[...(target.recognition?.expand ?? [])].sort().join(",")}`;
}

let query = $state.raw<ViewQuery | null>(null);
let key: string | null = null;
let summary = $state.raw<{key: string; value: JournalSummary} | null>(null);
/** The layout for a view key; its own `generation` says which snapshot it describes. */
let layout = $state.raw<{key: string; value: JournalLayout} | null>(null);
/** Whether the layout is fetched at all (only in auto or detail rows). */
let wantLayout = $state(false);
/** The filtered count, from whichever answered first for this filter: the summary or a block. */
let total = $state<number | null>(null);
/** The account the rows are a register of (`RowsPage.registerOf`), which comes with them. */
let registerOf = $state<string | null>(null);
let blocks = $state.raw<ReadonlyMap<number, Block>>(new Map());
/**
 * The last failure of a ROWS request, cleared by the next block that loads.
 * Kept apart from the summary's: a block arriving says nothing about whether
 * the footer's numbers loaded, and a summary arriving says nothing about the
 * rows — with one error for both, each success wiped the other's failure, and
 * a table whose first block failed sat on "Loading transactions" for good.
 */
let rowsError = $state<string | null>(null);
/** Whether `rowsError` is the engine refusing the request (a search it can't read, say): asking again gets the same answer. */
let rowsRefused = $state(false);
/** The last failure of the summary request, cleared by the next one that loads. */
let summaryError = $state<string | null>(null);
/** The last failure of the layout request, its own for the same reason: a layout arriving says nothing about the figures. */
let layoutError = $state<string | null>(null);

/** Bumped on every filter change; a response from an older epoch is dropped. */
let epoch = 0;
let summaryToken = 0;
let layoutToken = 0;
/** `${epoch}:${generation}:${block}` for every block request in flight. */
const pending = new Set<string>();
/** The block the table last asked around — eviction keeps the ones nearest it. */
let focusBlock = 0;

function api(serverUrl: string): LedgelineApi {
    return new LedgelineApi(serverUrl);
}

function messageOf(cause: unknown): string {
    return cause instanceof Error ? cause.message : String(cause);
}

/** The review badges' window: as of the browser's today, with the user's limit and lookback. */
function reviewWindow(): {today: string; limit: number; maxDays: number} {
    return {today: localToday(), limit: settings.reviewRecentLimit, maxDays: settings.reviewMaxDays};
}

async function loadSummary(target: ViewQuery, targetKey: string): Promise<void> {
    const token = ++summaryToken;
    try {
        const value = decodeJournalSummary(await api(target.serverUrl).journalSummary(target.filter, reviewWindow(), target.recognition));
        if (token !== summaryToken || targetKey !== key) return;
        summary = {key: targetKey, value};
        total = value.total;
        summaryError = null;
    } catch (cause) {
        if (token === summaryToken) summaryError = messageOf(cause);
    }
}

async function loadLayout(target: ViewQuery, targetKey: string): Promise<void> {
    const token = ++layoutToken;
    try {
        const value = decodeJournalLayout(await api(target.serverUrl).journalLayout(target.filter, target.pin, target.recognition));
        if (token !== layoutToken || targetKey !== key || !wantLayout) return;
        layout = {key: targetKey, value};
        layoutError = null;
    } catch (cause) {
        if (token === layoutToken) layoutError = messageOf(cause);
    }
}

/** Keep the MAX_BLOCKS blocks nearest the focus, dropping the rest. */
function evict(map: Map<number, Block>): void {
    if (map.size <= MAX_BLOCKS) return;
    const byDistance = [...map.keys()].sort((a, b) => Math.abs(b - focusBlock) - Math.abs(a - focusBlock));
    for (const block of byDistance.slice(0, map.size - MAX_BLOCKS)) map.delete(block);
}

async function loadBlock(target: ViewQuery, block: number): Promise<void> {
    const stamp = stampOf(target);
    const ticket = `${epoch}:${stamp}:${block}`;
    if (pending.has(ticket)) return;
    pending.add(ticket);
    const startedEpoch = epoch;
    try {
        const page = decodeRowsPage(
            await api(target.serverUrl).journalRows(
                target.filter,
                {offset: block * BLOCK_SIZE, limit: BLOCK_SIZE, today: localToday()},
                target.pin,
                target.recognition
            )
        );
        if (startedEpoch !== epoch) return;
        const next = new Map(blocks);
        // Stamped with what was ASKED (the engine's generation may be newer:
        // then the refresh below re-keys the view and the block reads stale).
        next.set(block, {stamp: page.generation === target.generation ? stamp : `${page.generation}|?`, generation: page.generation, rows: page.rows});
        evict(next);
        blocks = next;
        total = page.total;
        registerOf = page.registerOf;
        rowsError = null;
        rowsRefused = false;
        // The engine moved on (an edit elsewhere, a file change) before the
        // metadata poll noticed: catch the metadata up, which re-keys the view.
        if (page.generation !== target.generation) void journal.refresh();
    } catch (cause) {
        if (startedEpoch === epoch) {
            rowsError = messageOf(cause);
            rowsRefused = cause instanceof EngineRefusalError;
        }
    } finally {
        pending.delete(ticket);
    }
}

/** How many times an export starts again because the journal changed under it, before it gives up. */
const EXPORT_ATTEMPTS = 3;

/** Every row of `target`, oldest first, or null when the journal changed between two pages: an edit moves the rows after it. */
async function readAllRows(target: ViewQuery): Promise<JournalRow[] | null> {
    const out: JournalRow[] = [];
    let generation: string | null = null;
    for (let offset = 0; ; offset += PAGE_SIZE) {
        const page = decodeRowsPage(
            await api(target.serverUrl).journalRows(target.filter, {offset, limit: PAGE_SIZE, order: "asc", today: localToday(), collapse: false}, target.pin)
        );
        generation ??= page.generation;
        if (page.generation !== generation) return null;
        out.push(...page.rows);
        if (page.rows.length < PAGE_SIZE || out.length >= page.total) return out;
    }
}

export const journalView = {
    /** The (server, generation, filter) the view is showing, or null before the first `sync`. */
    get query(): ViewQuery | null {
        return query;
    },
    /** The summary for the CURRENT filter (possibly from the previous generation while a fresh one loads), or null. */
    get summary(): JournalSummary | null {
        return summary !== null && summary.key === key ? summary.value : null;
    },
    /**
     * The layout for the CURRENT filter, pin and recognition mode, or null —
     * while it loads, and always while `wantLayout` is off. Like the summary it
     * may be the previous generation's (or the previous expanded months')
     * while a fresh one loads: compare `layout.generation` with
     * `query.generation` to tell.
     */
    get layout(): JournalLayout | null {
        return wantLayout && layout !== null && layout.key === key ? layout.value : null;
    },
    /** Whether the layout is being fetched (`setWantLayout`). */
    get wantLayout(): boolean {
        return wantLayout;
    },
    /**
     * Fetch the layout with every view change (true: auto or detail rows), or
     * stop and drop it (false: compact rows need none). Turning it on fetches
     * the current view's straight away.
     */
    setWantLayout(want: boolean): void {
        if (want === wantLayout) return;
        wantLayout = want;
        layoutToken += 1;
        layout = null;
        if (want && query !== null && key !== null) void loadLayout(query, key);
    },
    /** How many rows the filter keeps, or null until the engine has said. */
    get total(): number | null {
        return total;
    },
    /** The one account the rows are a register of, or null: the list leaves it out of each row's accounts. */
    get registerOf(): string | null {
        return registerOf;
    },
    /** The last request failure (the rows' first), cleared by the next success of the same kind. */
    get error(): string | null {
        return rowsError ?? summaryError ?? layoutError;
    },
    /** The last failure to load rows, or null. While it stands, the rows it was for are not coming. */
    get rowsError(): string | null {
        return rowsError;
    },
    /** Whether the rows failure is the engine refusing the request (a 400), which asking again won't change: a search it can't read. */
    get rowsRefused(): boolean {
        return rowsRefused;
    },
    /** The last failure to load the summary, or null. The held summary, if any, is then an older one. */
    get summaryError(): string | null {
        return summaryError;
    },
    /**
     * Ask again after a failure: the summary, the layout when wanted, and the
     * blocks around where the table last looked (the first block when the
     * engine has not said how many rows there are).
     */
    retry(): void {
        const target = query;
        if (target === null || key === null) return;
        rowsError = null;
        rowsRefused = false;
        summaryError = null;
        layoutError = null;
        void loadSummary(target, key);
        if (wantLayout) void loadLayout(target, key);
        const limit = total === null ? 1 : Math.ceil(total / BLOCK_SIZE);
        const first = total === null ? 0 : Math.max(0, focusBlock - 1);
        const last = total === null ? 0 : Math.min(focusBlock + 1, limit - 1);
        for (let block = first; block <= last; block += 1) {
            if (blocks.get(block)?.stamp !== stampOf(target)) void loadBlock(target, block);
        }
    },
    /** The row at `position` in display order, or null while its block loads. */
    rowAt(position: number): JournalRow | null {
        const block = blocks.get(Math.floor(position / BLOCK_SIZE));
        return block?.rows[position % BLOCK_SIZE] ?? null;
    },

    /**
     * Point the view at (server, generation, filter, pin). Cheap to call on
     * every reactive tick: nothing happens unless one of them moved.
     */
    sync(
        serverUrl: string,
        generation: string,
        filter: JournalQueryFilter,
        pin: RunningPinQuery | null = null,
        recognition: RecognitionRowsQuery | null = null
    ): void {
        const nextKey = filterKey(filter, pin, recognition);
        const sameList = query !== null && query.serverUrl === serverUrl && key === nextKey;
        const target: ViewQuery = {serverUrl, generation, filter, pin, recognition};
        if (sameList && query !== null && stampOf(query) === stampOf(target)) return;
        if (!sameList) {
            // A different list: nothing held describes it.
            epoch += 1;
            key = nextKey;
            blocks = new Map();
            total = null;
            registerOf = null;
            focusBlock = 0;
            layout = null;
            // The failure was the old list's; this one is being asked for now.
            rowsError = null;
            rowsRefused = false;
            summaryError = null;
            layoutError = null;
        }
        query = target;
        void loadSummary(target, nextKey);
        if (wantLayout) void loadLayout(target, nextKey);
        // The first block alongside the summary: it is what the table shows
        // first, and it answers `total` too. A generation change re-reads the
        // blocks the table asks for next, around where it is looking.
        if (!sameList) void loadBlock(target, 0);
    },

    /**
     * Make rows [start, end) available: fetch every block they touch that is
     * missing or stale, plus one block either side so a scroll lands on rows
     * that are already there.
     */
    ensure(start: number, end: number): void {
        const target = query;
        if (target === null || end <= start) return;
        const first = Math.floor(start / BLOCK_SIZE);
        const last = Math.floor((end - 1) / BLOCK_SIZE);
        focusBlock = Math.floor((first + last) / 2);
        const limit = total === null ? last + 1 : Math.ceil(total / BLOCK_SIZE);
        for (let block = Math.max(0, first - 1); block <= Math.min(last + 1, limit - 1); block += 1) {
            if (blocks.get(block)?.stamp !== stampOf(target)) void loadBlock(target, block);
        }
    },

    /**
     * Re-read the summary for the current view — the review settings changed,
     * and with them the badges' counts (they are not part of the view's key).
     */
    refreshSummary(): void {
        if (query !== null && key !== null) void loadSummary(query, key);
    },

    /** Where the transaction with tindex `index` sits in the current view (null position: filtered out). */
    async locate(index: number): Promise<RowPosition | null> {
        const target = query;
        if (target === null) return null;
        return decodeRowPosition(await api(target.serverUrl).journalPosition(target.filter, index, target.recognition));
    },

    /**
     * Every row of the current view, oldest first — the journal export. Paged
     * at the engine's per-request cap rather than through the block cache, so
     * exporting does not evict what the table is showing. Uncollapsed: an
     * export writes transactions, so both halves of a linked transfer pair
     * come back as rows of their own.
     */
    async allRows(): Promise<Transaction[]> {
        return (await this.allViewRows()).map((row) => row.txn);
    },

    /** `allRows` with each row's flags and, while a pin is set, its running-balance cell (the export's Change/Balance). */
    async allViewRows(): Promise<JournalRow[]> {
        const target = query;
        if (target === null) return [];
        for (let attempt = 0; attempt < EXPORT_ATTEMPTS; attempt += 1) {
            const rows = await readAllRows(target);
            if (rows !== null) return rows;
        }
        throw new Error("The journal kept changing while its rows were being read. Try again in a moment.");
    },
};

/** Test seam: forget everything (vitest runs every test against one module instance). */
export function resetJournalView(): void {
    epoch += 1;
    summaryToken += 1;
    layoutToken += 1;
    query = null;
    key = null;
    summary = null;
    layout = null;
    wantLayout = false;
    total = null;
    registerOf = null;
    blocks = new Map();
    rowsError = null;
    rowsRefused = false;
    summaryError = null;
    layoutError = null;
    focusBlock = 0;
    pending.clear();
}
