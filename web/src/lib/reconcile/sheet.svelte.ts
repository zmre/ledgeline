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
// overtaken is dropped.

import {classify} from "#lib/api/editFailure.js";
import {LedgelineApi, NotFoundError, NativeApiUnavailableError} from "#lib/api/native.js";
import {isZero, type Dec} from "#lib/domain/money.js";
import type {ISODate} from "#lib/domain/types.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {accounts} from "./accounts.svelte.js";
import {carry, differenceOf, exactly, tickable, withTicks, type Expected} from "./tally";
import type {Explained, Finished, LostTick, Session, Ticking} from "./types";
import {adjust as writeAdjustment, discardDraft, explain as askWhy, fetchSession, finish as writeStatement, saveDraft, ticking as wireTicking} from "./wire";
import {asSentence} from "./words";

/** How long after the last tick they are kept, in milliseconds. */
export const SAVE_AFTER_MS = 800;
/** How long after the last tick an open explanation is worked out again. */
const EXPLAIN_AFTER_MS = 200;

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

let expected: Expected | null = null;
let reading = 0;
let asking = 0;
let saveTimer: ReturnType<typeof setTimeout> | null = null;
let explainTimer: ReturnType<typeof setTimeout> | null = null;
let saving: Promise<void> = Promise.resolve();

const difference = $derived(session === null ? null : differenceOf(session, statement, ticked));

const api = (): LedgelineApi | null => (settings.serverUrl === null ? null : new LedgelineApi(settings.serverUrl));

/** What is on the page, as the engine takes it. Lost ticks go along, so that they stay named until the user has seen them. */
function current(): Ticking | null {
    if (session === null || statement === null) return null;
    const {account, commodity, date, inclusive} = session;
    return {account, commodity, date, inclusive, reopen, statement, ticked: [...ticked, ...lost.map((tick) => tick.id)]};
}

const onSheet = (): Ticking | null => {
    const all = current();
    return all === null ? null : {...all, ticked: [...ticked]};
};

// --- Keeping the ticks -----------------------------------------------------

function clearTimers(): void {
    if (saveTimer !== null) clearTimeout(saveTimer);
    if (explainTimer !== null) clearTimeout(explainTimer);
    saveTimer = explainTimer = null;
}

async function keep(draft: Ticking): Promise<void> {
    const client = api();
    if (client === null) return;
    try {
        await saveDraft(client, draft);
        kept = "kept";
        keptWhy = null;
    } catch (cause) {
        // A journal that changed under the ticks is read again on its own; the
        // ticks are still here, and the next save has them.
        const failure = classify(cause);
        kept = "failed";
        keptWhy = failure.message;
    }
}

/** Send the ticks now, after any save already on its way: the newest is the last to arrive. */
function flush(): Promise<void> {
    if (saveTimer === null) return saving;
    clearTimeout(saveTimer);
    saveTimer = null;
    const draft = current();
    if (draft !== null) saving = saving.then(() => keep(draft));
    return saving;
}

function changed(): void {
    // Read-only books have nowhere to keep them.
    if (accounts.data?.canFinish !== false) {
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
    lost = resumes ? draft.lost : [];
    statement = resumes ? draft.statement : next.statement;
    stage = statement === null ? "statement" : "tick";
}

async function read(ask: Parameters<typeof fetchSession>[1], take: (next: Session) => void): Promise<boolean> {
    const client = api();
    if (client === null) return false;
    reading += 1;
    const mine = reading;
    loading = true;
    try {
        const next = await fetchSession(client, ask);
        if (mine !== reading) return false;
        error = null;
        take(next);
        return true;
    } catch (cause) {
        if (mine !== reading) return false;
        error = cause instanceof NativeApiUnavailableError && !(cause instanceof NotFoundError) ? "This engine can't reconcile yet." : classify(cause).message;
        return false;
    } finally {
        if (mine === reading) loading = false;
    }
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

    /** Open an account's statement. What was half done for that day is picked up where it was left. */
    async open(target: SheetTarget): Promise<void> {
        const saved = flush();
        forget();
        loading = true;
        await saved;
        const {account, commodity, date} = target;
        const over = target.reopen ? date : null;
        let other: Session["draft"] = null;
        const ok = await read({account, commodity, date, reopen: over}, (next) => {
            const draft = next.draft;
            if (target.guessed === true && draft !== null && (draft.date !== next.date || draft.reopen !== over)) other = draft;
            else adopt(next, over);
        });
        const half = other as Session["draft"];
        if (half !== null) await read({account, commodity, date: half.date, reopen: half.reopen}, (next) => adopt(next, half.reopen));
        if (ok && stage === "tick") void explain();
    },
    /** Another day, while the statement is being entered: what an account could start from depends on it. */
    async look(date: ISODate): Promise<void> {
        const before = session;
        if (before === null || date === before.date) return;
        await read({...before, date, reopen}, (next) => {
            // A tick made for one day is as good for the next one.
            const {ticked: carried} = carry(before, next, ticked);
            session = next;
            ticked = carried;
        });
    },
    /** The statement is entered: on to its entries. `ticks` to start from instead of the ones there are. */
    async begin(date: ISODate, balance: Dec, ticks?: readonly string[]): Promise<void> {
        if (session === null) return;
        if (date !== session.date) await sheet.look(date);
        if (session === null || session.date !== date) return;
        statement = balance;
        if (ticks !== undefined) ticked = exactly(ticks);
        stage = "tick";
        exact = null;
        changed();
        await explain();
    },
    /** Back to what the statement says. The ticks stay. */
    restate(): void {
        helpOpen = false;
        stage = "statement";
    },
    /** The statement was right after all. */
    keepStatement(): void {
        if (statement !== null) stage = "tick";
    },
    /** This page is about to change an entry: what the next `refresh` should make of it. */
    expect(change: Expected | null): void {
        expected = change;
    },
    /** The books changed: read them again and keep every tick whose entry is still there. */
    async refresh(): Promise<void> {
        const before = session;
        if (before === null || finishing || finished !== null) return;
        // Only this page's own write is what was expected, not another program's.
        const change = editing.busy && expected !== null ? expected : {};
        if (editing.busy) expected = null;
        const {account, commodity, date, inclusive} = before;
        await read({account, commodity, date, inclusive, reopen}, (next) => {
            // Against what is ticked NOW: ticking goes on while this is read.
            const carried = carry(before, next, ticked, change);
            session = next;
            ticked = carried.ticked;
            if (carried.lost.length > 0) lost = [...lost, ...carried.lost];
            if (next.revision !== before.revision) {
                // What it could be was worked out from entries as they were.
                asking += 1;
                explaining = false;
                explained = null;
            }
            if (stage === "tick") changed();
        });
        if (stage === "tick" && !helpOpen) void explain();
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
        expected = {tickNew: true};
        const result = await editing.write((client) => writeAdjustment(client, asked, revision, against));
        if (result.ok) return null;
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
        finishing = true;
        notice = null;
        await saving;
        const result = await editing.write((client) => writeStatement(client, asked, revision, settings.reconcileMarksCleared));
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
            await sheet.refresh();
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
        const client = api();
        const before = session;
        if (client === null || before === null) return;
        clearTimers();
        await saving;
        try {
            await discardDraft(client, before.account, before.commodity);
        } catch {
            // Nothing was kept, or it can't be: starting again is the same either way.
        }
        const over = reopen;
        forget();
        await read({account: before.account, commodity: before.commodity, date: before.date, reopen: over}, (next) => adopt({...next, draft: null}, over));
    },
    /** Leaving the page: what is not kept yet is kept now. */
    async leave(): Promise<void> {
        const saved = flush();
        reading += 1;
        asking += 1;
        loading = false;
        forget();
        await saved;
    },
    /** The window is going away: the same, with a request that outlives it. */
    keepOnUnload(): void {
        if (saveTimer === null) return;
        clearTimeout(saveTimer);
        saveTimer = null;
        const draft = current();
        if (draft !== null) api()?.reconcileDraftOnUnload(wireTicking(draft));
    },
    /** Test-only: module-level runes state is shared across a test file. */
    reset(): void {
        reading += 1;
        asking += 1;
        saving = Promise.resolve();
        forget();
    },
};
