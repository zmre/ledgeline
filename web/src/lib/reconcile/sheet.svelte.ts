// One account's statement being matched: what it says, what is ticked, and what
// is still off.
//
// A tick is local and instant; the sum is worked out here and nothing waits for
// the engine. A moment later the ticks are kept on this device (the engine's
// draft), so leaving, reloading, or another program writing to the journal
// loses none of them. Only `adjust` and `finish` write to the books, and the
// engine works everything out again before it does.
//
// Every read of the session is numbered: an answer that a newer one has
// overtaken is dropped, and whoever waits for it gets the newer one's outcome.
//
// While the statement is being entered, the ticks are carried from where they
// were left (`base`) to each day looked at, so a day passed through on the way
// costs none, and Escape puts everything back.

import {classify, type EditFailure} from "#lib/api/editFailure.js";
import {LedgelineApi, NotFoundError, NativeApiUnavailableError} from "#lib/api/native.js";
import {isZero, type Dec} from "#lib/domain/money.js";
import type {ISODate} from "#lib/domain/types.js";
import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {accounts} from "./accounts.svelte.js";
import {carry, differenceOf, exactly, tickable, withTicks, type Expected} from "./tally";
import type {Explained, Finished, LostTick, Session, Ticking} from "./types";
import {adjust as writeAdjustment, discardDraft, explain as askWhy, fetchSession, finish as writeStatement, saveDraft, ticking as wireTicking} from "./wire";
import {asSentence, longDay, plural} from "./words";

/** How long after the last tick they are kept, in milliseconds. */
export const SAVE_AFTER_MS = 800;
/** How long after the last tick an open explanation is worked out again. */
const EXPLAIN_AFTER_MS = 200;
/** A request that outlives its page can carry 64 KB; this leaves room for its headers. */
const UNLOAD_BYTES = 60_000;

export interface SheetTarget {
    account: string;
    commodity: string;
    date: ISODate;
    /** Nobody asked for `date` by name: a statement half done on another day comes first. */
    guessed?: boolean;
    /** `date` is a finished statement, to be done again. */
    reopen: boolean;
}

/** `statement`: asking what it says. `tick`: checking entries off it. */
export type Stage = "statement" | "tick";

export type Kept = "kept" | "keeping" | "failed";

let session = $state.raw<Session | null>(null);
let stage = $state<Stage>("statement");
let statement = $state.raw<Dec | null>(null);
let ticked = $state.raw<ReadonlySet<string>>(new Set());
let lost = $state.raw<readonly LostTick[]>([]);
let reopen = $state<ISODate | null>(null);
let loading = $state(false);
let error = $state<string | null>(null);
/** Something that happened to the work in progress and is worth a line. */
let notice = $state<string | null>(null);
let kept = $state<Kept>("kept");
/** Why the ticks can't be kept on this device. */
let keptWhy = $state<string | null>(null);

let helpOpen = $state(false);
let explained = $state.raw<Explained | null>(null);
let explaining = $state(false);
let explainError = $state<string | null>(null);
/** The one ready-made set of ticks that comes to the statement; it depends on the statement, not on the ticks. */
let exact = $state.raw<Explained["exact"]>(null);

let finishing = $state(false);
let finished = $state.raw<Finished | null>(null);

/** The ticks as they were left when the statement began to be entered. `mine`: somebody ticked them, or kept them. */
interface Base {
    session: Session;
    ticked: ReadonlySet<string>;
    mine: boolean;
}
let base: Base | null = null;
/** The day last asked for while the statement is being entered. */
let wanted: ISODate | null = null;
/** What of `base` isn't ticked on the day shown: changed since, and how many are dated after it. */
let aside: {gone: readonly LostTick[]; beyond: number} = {gone: [], beyond: 0};

let expected: Expected | null = null;
/** How a read ended. `dropped`: the page it was for is gone. */
type Read = "taken" | "failed" | "dropped";
let newest: Promise<Read> = Promise.resolve("dropped");
let refusal: EditFailure["kind"] | null = null;
let reading = 0;
let asking = 0;
/** Which opening of the sheet this is: what one began must not land in the next. */
let visit = 0;
let saveTimer: ReturnType<typeof setTimeout> | null = null;
let explainTimer: ReturnType<typeof setTimeout> | null = null;
let saving: Promise<void> = Promise.resolve();
/** Changes to the ticks are numbered: the last one, the last one sent to be kept, and the last one of a sheet since closed. */
let edits = 0;
let sent = 0;
let closed = 0;

const difference = $derived(session === null ? null : differenceOf(session, statement, ticked));

const api = (): LedgelineApi | null => (settings.serverUrl === null ? null : new LedgelineApi(settings.serverUrl));

/** The lost ticks with `more`, each once, and without those whose entry is back in `now`. */
function stillLost(more: readonly LostTick[], now: Session): LostTick[] {
    const there = new Set(now.rows.filter(tickable).map((row) => row.id));
    return [...new Map([...lost, ...more].map((tick) => [tick.id, tick])).values()].filter((tick) => !there.has(tick.id));
}

/**
 * What is on the page, as the engine takes it. While the statement is being
 * entered, what counts is what it was: a day looked at belongs to no ticks yet.
 */
function current(): Ticking | null {
    const at = stage === "statement" && base !== null ? base : session === null ? null : {session, ticked};
    if (at === null || statement === null) return null;
    const {account, commodity, date, inclusive} = at.session;
    return {account, commodity, date, inclusive, reopen, statement, ticked: [...at.ticked], lost: lost.map((tick) => tick.id)};
}

const onSheet = (): Ticking | null => {
    const all = current();
    return all === null ? null : {...all, ticked: [...ticked], lost: undefined};
};

// --- Keeping the ticks -----------------------------------------------------

function clearTimers(): void {
    if (saveTimer !== null) clearTimeout(saveTimer);
    if (explainTimer !== null) clearTimeout(explainTimer);
    saveTimer = explainTimer = null;
}

async function keep(draft: Ticking, upTo: number): Promise<void> {
    const client = api();
    if (client === null) return;
    try {
        await saveDraft(client, draft);
        // One more made meanwhile is still to be kept.
        if (upTo !== edits || upTo <= closed) return;
        kept = "kept";
        keptWhy = null;
    } catch (cause) {
        if (upTo <= closed) return;
        // A journal that changed under the ticks is read again on its own; the
        // ticks are still here, and the next save has them.
        if (sent === upTo) sent = upTo - 1;
        kept = "failed";
        keptWhy = classify(cause).message;
    }
}

/** Send the ticks now, after any save already on its way: the newest is the last to arrive. */
function flush(): Promise<void> {
    if (saveTimer !== null) clearTimeout(saveTimer);
    saveTimer = null;
    const draft = sent === edits ? null : current();
    if (draft === null) return saving;
    sent = edits;
    const upTo = edits;
    saving = saving.then(() => keep(draft, upTo));
    return saving;
}

function changed(): void {
    // Read-only books have nowhere to keep them, and a statement being finished has no more use for them.
    if (accounts.data?.canFinish !== false && !finishing) {
        edits += 1;
        kept = "keeping";
        if (saveTimer !== null) clearTimeout(saveTimer);
        saveTimer = setTimeout(() => void flush(), SAVE_AFTER_MS);
    }
    if (!helpOpen) return;
    if (explainTimer !== null) clearTimeout(explainTimer);
    explainTimer = setTimeout(() => void explain(), EXPLAIN_AFTER_MS);
}

// --- Reading ---------------------------------------------------------------

function forget(): void {
    clearTimers();
    visit += 1;
    sent = closed = edits;
    base = null;
    wanted = refusal = null;
    aside = {gone: [], beyond: 0};
    session = null;
    stage = "statement";
    statement = null;
    ticked = new Set();
    lost = [];
    reopen = null;
    error = notice = keptWhy = explainError = null;
    kept = "kept";
    helpOpen = explaining = finishing = false;
    explained = exact = null;
    finished = null;
    expected = null;
}

/** Take a freshly read session as it is: the draft kept for it, or where it starts. */
function adopt(next: Session, over: ISODate | null): void {
    const draft = next.draft;
    const resumes = draft !== null && draft.date === next.date && draft.reopen === over;
    const there = new Set(next.rows.filter(tickable).map((row) => row.id));
    session = next;
    reopen = over;
    ticked = new Set(resumes ? draft.ticked.filter((id) => there.has(id)) : next.rows.filter((row) => row.ticked && tickable(row)).map((row) => row.id));
    lost = [];
    if (resumes) lost = stillLost(draft.lost, next);
    statement = resumes ? draft.statement : next.statement;
    stage = statement === null ? "statement" : "tick";
    base = {session, ticked, mine: resumes};
}

/** Take another day, or the same one read again, while the statement is being entered. */
function lookedAt(next: Session): void {
    if (session === null) return;
    // From a suggestion ("use March 30") ticking goes on until the day is there.
    const from = stage === "tick" || base === null ? {session, ticked, mine: true} : base;
    const carried = carry(from.session, next, from.ticked);
    const beyond = from.session.rows.filter((row) => from.ticked.has(row.id) && row.date > next.date).length;
    aside = from.mine ? {gone: carried.lost.filter((tick) => tick.date <= next.date), beyond} : {gone: [], beyond: 0};
    session = next;
    ticked = carried.ticked;
}

/** Nobody waits for the read under way any more. */
function drop(): void {
    reading += 1;
    newest = Promise.resolve("dropped");
    loading = false;
}

function read(ask: Parameters<typeof fetchSession>[1], take: (next: Session) => void): Promise<Read> {
    const client = api();
    if (client === null) return Promise.resolve("dropped");
    reading += 1;
    const mine = reading;
    loading = true;
    newest = (async (): Promise<Read> => {
        try {
            const next = await fetchSession(client, ask);
            if (mine !== reading) return newest;
            error = refusal = null;
            take(next);
            return "taken";
        } catch (cause) {
            if (mine !== reading) return newest;
            const failure = classify(cause);
            refusal = failure.kind;
            error = cause instanceof NativeApiUnavailableError && !(cause instanceof NotFoundError) ? "This engine can't reconcile yet." : failure.message;
            return "failed";
        } finally {
            if (mine === reading) loading = false;
        }
    })();
    return newest;
}

/** Whether the engine said that what was asked for can't be done, and not that it couldn't answer. */
const refused = (): boolean => refusal === "validation" || refusal === "conflict" || refusal === "notFound";

const discard = (of: {account: string; commodity: string}, over: ISODate | null): Promise<void> => {
    const client = api();
    // Nothing was kept, or it can't be thrown away: starting afresh is the same either way.
    return client === null ? Promise.resolve() : discardDraft(client, of.account, of.commodity, over).catch(() => {});
};

/** The day and the ticks shown are the statement's: on to ticking. */
function settled(): void {
    base = null;
    wanted = null;
    aside = {gone: [], beyond: 0};
    stage = "tick";
}

/** Work out why it is off, and whether something ready-made comes to it exactly. */
async function explain(): Promise<void> {
    const client = api();
    const asked = onSheet();
    if (client === null || asked === null) return;
    asking += 1;
    const mine = asking;
    explaining = true;
    try {
        const answer = await askWhy(client, asked);
        if (mine !== asking) return;
        explained = answer;
        exact = answer.exact;
        explainError = null;
    } catch (cause) {
        if (mine === asking) explainError = classify(cause).message;
    } finally {
        if (mine === asking) explaining = false;
    }
}

function setTicks(next: ReadonlySet<string>): void {
    // What is being written is what was ticked when Finish was pressed.
    if (finishing || finished !== null) return;
    ticked = next;
    changed();
}

export const sheet = {
    get session(): Session | null {
        return session;
    },
    get stage(): Stage {
        return stage;
    },
    /** As the statement prints it: on a card, what is owed is positive. */
    get statement(): Dec | null {
        return statement;
    },
    get ticked(): ReadonlySet<string> {
        return ticked;
    },
    /** Entries that were ticked and have since been changed or deleted. */
    get lost(): readonly LostTick[] {
        return lost;
    },
    get reopen(): ISODate | null {
        return reopen;
    },
    get loading(): boolean {
        return loading;
    },
    get error(): string | null {
        return error;
    },
    get notice(): string | null {
        return notice;
    },
    dismissNotice(): void {
        notice = null;
    },
    get kept(): Kept {
        return kept;
    },
    get keptWhy(): string | null {
        return keptWhy;
    },
    /** The statement less what is ticked, in the journal's sign. */
    get difference(): Dec | null {
        return difference;
    },
    get matches(): boolean {
        return stage === "tick" && difference !== null && isZero(difference);
    },
    get helpOpen(): boolean {
        return helpOpen;
    },
    get explained(): Explained | null {
        return explained;
    },
    get explaining(): boolean {
        return explaining;
    },
    get explainError(): string | null {
        return explainError;
    },
    get exact(): Explained["exact"] {
        return exact;
    },
    get finishing(): boolean {
        return finishing;
    },
    get finished(): Finished | null {
        return finished;
    },

    /** Open an account's statement. What was half done of it is picked up where it was left, on the day it was for. */
    async open(target: SheetTarget): Promise<void> {
        const saved = flush();
        drop();
        const mine = reading;
        forget();
        loading = true;
        await saved;
        if (mine !== reading) return;
        const {account, commodity, date} = target;
        const over = target.reopen ? date : null;
        const here = visit;
        let first: Session | null = null;
        await read({account, commodity, date, reopen: over}, (next) => {
            const draft = next.draft;
            const same = draft !== null && draft.reopen === over;
            if (draft !== null && (same ? draft.date !== next.date : target.guessed === true)) first = next;
            else adopt(next, over);
        });
        const start = first as Session | null;
        const half = start?.draft ?? null;
        if (start !== null && half !== null) {
            const got = await read({account, commodity, date: half.date, reopen: half.reopen}, (next) => adopt(next, half.reopen));
            if (got === "failed" && refused()) {
                // It was reconciled past that day some other way, so there is nothing to go on with.
                notice = `The statement you had half done, ending ${longDay(half.date, localToday())}, can't be picked up again, so its ticks were dropped. ${asSentence(error ?? "")}`;
                error = null;
                adopt({...start, draft: null}, over);
                void discard(target, half.reopen);
            }
        }
        if (here === visit && stage === "tick") void explain();
    },
    /** Another day, while the statement is being entered: what an account could start from depends on it. */
    async look(date: ISODate): Promise<void> {
        if (session === null || (date === session.date && !loading)) return;
        const {account, commodity, inclusive} = session;
        const here = visit;
        wanted = date;
        let got: Read;
        do {
            got = await read({account, commodity, date, inclusive, reopen}, lookedAt);
            // Overtaken by a read of the day before it: ask again.
        } while (got === "taken" && here === visit && wanted === date && session?.date !== date);
        if (got === "failed" && here === visit && wanted === date) wanted = null;
    },
    /** The statement is entered: on to its entries. `ticks` to start from instead of the ones there are. */
    async begin(date: ISODate, balance: Dec, ticks?: readonly string[]): Promise<void> {
        if (session === null || finishing) return;
        const here = visit;
        if (date !== session.date) {
            void flush();
            await sheet.look(date);
        }
        if (here !== visit || session === null || session.date !== date) return;
        statement = balance;
        if (ticks !== undefined) ticked = exactly(ticks);
        else {
            const {gone, beyond} = aside;
            lost = stillLost(gone, session);
            if (beyond > 0)
                notice = `${plural(beyond, "entry", "entries")} you had ticked ${beyond === 1 ? "is" : "are"} dated after ${longDay(date, localToday())}, so ${beyond === 1 ? "it isn't" : "they aren't"} ticked any more.`;
        }
        settled();
        exact = null;
        changed();
        await explain();
    },
    /** Back to what the statement says. The ticks stay. */
    restate(): void {
        if (session === null || finishing || stage === "statement") return;
        // As they are, for the day they were made for.
        void flush();
        base = {session, ticked, mine: true};
        helpOpen = false;
        stage = "statement";
    },
    /** The statement was right after all: its day and its ticks are what they were. */
    async keepStatement(): Promise<void> {
        if (statement === null || session === null || base === null) return;
        const from = base;
        const here = visit;
        wanted = null;
        if (session !== from.session || loading) {
            drop();
            if (journal.generation === from.session.generation) {
                session = from.session;
                ticked = from.ticked;
            } else {
                const {account, commodity, date, inclusive} = from.session;
                const got = await read({account, commodity, date, inclusive, reopen}, (next) => {
                    const carried = carry(from.session, next, from.ticked);
                    session = next;
                    ticked = carried.ticked;
                    lost = stillLost(carried.lost, next);
                });
                if (got !== "taken" || here !== visit) return;
            }
        }
        error = null;
        settled();
    },
    /** This page is about to change an entry: what the next `refresh` should make of it. */
    expect(change: Expected | null): void {
        expected = change;
    },
    /** The books changed: read them again and keep every tick whose entry is still there. */
    async refresh(): Promise<Read> {
        const before = session;
        if (before === null || finishing || finished !== null) return "dropped";
        // Only this page's own write is what was expected, not another program's.
        const change = editing.wrote && expected !== null ? expected : {};
        if (editing.wrote) expected = null;
        const {account, commodity, inclusive} = before;
        const got = await read({account, commodity, date: wanted ?? before.date, inclusive, reopen}, (next) => {
            if (stage === "statement") {
                lookedAt(next);
                return;
            }
            // Against what is ticked NOW: ticking goes on while this is read.
            const carried = carry(before, next, ticked, change);
            session = next;
            ticked = carried.ticked;
            lost = stillLost(carried.lost, next);
            if (next.revision !== before.revision) {
                // What it could be was worked out from entries as they were.
                asking += 1;
                explaining = false;
                explained = null;
            }
            changed();
        });
        if (got === "taken" && stage === "tick" && !helpOpen) void explain();
        return got;
    },
    toggle(id: string): void {
        setTicks(withTicks(ticked, [id], !ticked.has(id)));
    },
    set(ids: Iterable<string>, on: boolean): void {
        setTicks(withTicks(ticked, ids, on));
    },
    /** Tick exactly these. */
    replace(ids: Iterable<string>): void {
        setTicks(exactly(ids));
    },
    forgetLost(): void {
        lost = [];
        changed();
    },
    openHelp(): void {
        helpOpen = true;
        void explain();
    },
    closeHelp(): void {
        helpOpen = false;
    },
    /**
     * Write the difference off, against `against`, and tick the entry that does
     * it. Answers why it wasn't written, or null.
     */
    async adjust(against: string): Promise<string | null> {
        const asked = onSheet();
        if (asked === null || session === null) return null;
        if (editing.busy) return "Another change is still being saved. Try again in a moment.";
        const {revision} = session;
        const here = visit;
        expected = {tickNew: true};
        const result = await editing.write((client) => writeAdjustment(client, asked, revision, against));
        if (result.ok || here !== visit) return null;
        expected = null;
        if (result.failure.kind !== "conflict") return asSentence(result.failure.message);
        // Said here, not in the journal's banner.
        editing.clearConflict();
        await sheet.refresh();
        return "Your books changed meanwhile, so nothing was written. Check the difference and try again.";
    },
    /**
     * Write it. Anything that changed since the ticks were made stops it before
     * a byte is written: the entries are read again, the ticks stay, and the
     * page says so.
     */
    async finish(): Promise<void> {
        const asked = onSheet();
        if (asked === null || session === null || finishing || !sheet.matches) return;
        const revision = session.revision;
        // Its own draft goes with it, and must not be written after.
        if (saveTimer !== null) clearTimeout(saveTimer);
        saveTimer = null;
        sent = edits;
        finishing = true;
        notice = null;
        const here = visit;
        await saving;
        const result = await editing.write((client) => writeStatement(client, asked, revision, settings.reconcileMarksCleared));
        // The page has gone on to another account: the change bar says what was done.
        if (here !== visit) return;
        finishing = false;
        if (result.ok) {
            finished = result.value;
            helpOpen = false;
            kept = "kept";
            return;
        }
        if (result.failure.kind === "conflict") {
            // This page says it better than the journal's banner.
            editing.clearConflict();
            const got = await sheet.refresh();
            if (got === "dropped") return;
            if (got === "failed") {
                notice = "Your books changed while you were ticking, so nothing was written, and they couldn't be read again. Your ticks are still here.";
                changed();
                return;
            }
            notice = sheet.matches
                ? "Your books changed while you were ticking, so nothing was written. Your ticks are still here and everything still matches: press Finish again."
                : "Your books changed while you were ticking, so nothing was written. Your ticks are still here. Check the difference, then finish.";
            return;
        }
        notice = result.failure.message;
        changed();
    },
    /** The statement just finished was taken back: carry on where it was. */
    async resume(): Promise<void> {
        if (finished === null) return;
        finished = null;
        await sheet.refresh();
    },
    /** Throw away what is half done. */
    async startOver(): Promise<void> {
        const before = session;
        if (before === null) return;
        clearTimers();
        sent = edits;
        await saving;
        const over = reopen;
        await discard(before, over);
        forget();
        await read({account: before.account, commodity: before.commodity, date: before.date, reopen: over}, (next) => adopt({...next, draft: null}, over));
    },
    /** Leaving the page: what is not kept yet is kept now. */
    async leave(): Promise<void> {
        const saved = flush();
        drop();
        asking += 1;
        forget();
        await saved;
    },
    /** The page is out of sight, and may not come back: keep the ticks without waiting for the next one. */
    keepNow(): void {
        void flush();
    },
    /**
     * The page is going away. What isn't known to be kept goes with a request
     * that outlives it; more than one of those can carry has only the ordinary
     * one that `keepNow` made. Nothing here says it is done, so a page that
     * comes back keeps them itself.
     */
    keepOnUnload(): void {
        const draft = kept === "kept" ? null : current();
        if (draft === null) return;
        const body = wireTicking(draft);
        if (JSON.stringify(body).length > UNLOAD_BYTES) void flush();
        else api()?.reconcileDraftOnUnload(body);
    },
    /** Test-only: module-level runes state is shared across a test file. */
    reset(): void {
        drop();
        asking += 1;
        saving = Promise.resolve();
        forget();
    },
};

holdUnsaved({
    what: "the entries you’ve ticked",
    dirty: () => kept !== "kept",
    save: async () => {
        await flush();
        return kept === "kept";
    },
    discard: forget,
});
