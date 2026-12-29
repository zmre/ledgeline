// The Track area's state: the trackers with their
// cards, the focused card, the filter and sort, chosen tag chips, the undo
// stack, the quick logger's slots, full entry's templates and accounts, and the overlays (quick log, new tracker, the commodity question). Components read it; the actions they provide
// call it. Any change on disk reloads it. Cards always log for today: the
// date lives in the quick logger.

import {keysText} from "#ui/keys/chord.js";
import {tick} from "svelte";
import {app} from "#lib/app.svelte.js";
import {localToday} from "#ui/format/localToday.js";
import {problems, type Problem} from "#lib/problems.svelte.js";
import {declareCommodity, fetchEntryData, fetchSlots, fetchTrackers, logEntry, TrackRequestError, undoEntry, type LogInput} from "./api.js";
import {filterTrackers, lastLogged, nextSort, sortTrackers, type TrackerSort} from "./find.js";
import {chosenTags} from "./format.js";
import type {EntryData, Logged, Slot, Tracker, TrackList} from "./types.js";

/** A card's identity: its journal and account (the same account may be tracked in several journals). */
export const cardKey = (t: {journal: string; account: string}): string => `${t.journal}|${t.account}`;

/** An entry `mod+z` can take out, newest last. */
export interface Undoable {
    token: string;
    label: string;
}

/** "Add `commodity mi`?", asked after an entry or a new tracker in an undeclared unit. */
export interface CommodityQuestion {
    journal: string;
    unit: string;
    near: string;
}

const MAX_UNDO = 20;

function message(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}

export class TrackStore {
    list = $state<TrackList | null>(null);
    error = $state<string | null>(null);
    loading = $state(false);
    /** The focused card's key ({@link cardKey}): one account can be tracked in several journals. */
    focused = $state<string | null>(null);
    /** Bumped to make the focused card take the keyboard focus (a key moved it). */
    cardFocus = $state(0);
    /** The Metrics filter field's text. */
    filter = $state("");
    /** The cards' order. */
    sort = $state<TrackerSort>("recent");
    /**
     * The day each card ({@link cardKey}) was last logged when the order was
     * settled. Logging changes the day, not the order: a card that moved
     * would leave another one under the finger.
     */
    #settled = $state.raw<Readonly<Record<string, string>>>({});
    /** The next list read settles the order. */
    #settleNext = true;
    /** Bumped to make the filter field take the focus. */
    filterFocus = $state(0);
    /** The quick logger's slots (1–5 pinned, 6–0 recent), once loaded. */
    slots = $state<Slot[] | null>(null);
    /** The slot the quick logger opens with (`⌘⌥N` from anywhere), or null. */
    quickSlot = $state<number | null>(null);
    /** The quick logger opens as a full entry (`Q`). */
    quickFull = $state(false);
    /** Full entry's templates and accounts, once loaded; reloaded after a write. */
    /** Replaced whole, never changed: thousands of accounts aren't worth watching one by one. */
    entryData = $state.raw<EntryData | null>(null);
    /** Tag chips chosen per card ({@link cardKey}) → name → value. */
    chosen = $state<Record<string, Record<string, string>>>({});
    /** The value typed per card ({@link cardKey}). */
    typed = $state<Record<string, string>>({});
    undos = $state<Undoable[]>([]);
    private undoing: Promise<void> = Promise.resolve();
    quickOpen = $state(false);
    newOpen = $state(false);
    commodity = $state<CommodityQuestion | null>(null);
    /** Cards waiting on a write, by {@link cardKey}. */
    busy = $state<Record<string, boolean>>({});
    /** The tracker the detail shows (`?tracker=`), set by the page. */
    detail = $state<{journal: string; account: string} | null>(null);
    /** Bumped when a journal changes on disk (the Accounts area re-reads on it). */
    changes = $state(0);
    /** Bumped to make the page focus a card's value field. */
    focusInput = $state(0);
    /** Today, as the client sees it. Tests pin the clock. */
    today: () => string = () => localToday();
    /** The folder (its root) the state above belongs to; `undefined` until one is named. */
    #folder: string | null | undefined = undefined;
    /** Bumped by each load and each folder change: an answer for an older one is dropped. */
    #loadSeq = 0;
    #entrySeq = 0;

    /**
     * Say which folder is open. Another one forgets everything read from the
     * last (its trackers, its error, its undo tokens) and clears its Problems
     * entries; true when that happened. The first folder named only records it.
     */
    useFolder(root: string | null): boolean {
        if (root === this.#folder) return false;
        const first = this.#folder === undefined;
        this.#folder = root;
        if (first) return false;
        this.#loadSeq += 1;
        this.list = null;
        this.#settled = {};
        this.#settleNext = true;
        this.error = null;
        this.loading = false;
        this.focused = null;
        this.filter = "";
        this.slots = null;
        this.quickSlot = null;
        this.#entrySeq += 1;
        this.entryData = null;
        this.chosen = {};
        this.typed = {};
        this.undos = [];
        this.quickOpen = false;
        this.newOpen = false;
        this.commodity = null;
        this.busy = {};
        this.detail = null;
        this.publishProblems();
        return true;
    }

    get trackers(): Tracker[] {
        return this.list?.trackers ?? [];
    }

    get focusedTracker(): Tracker | null {
        return this.trackers.find((t) => cardKey(t) === this.focused) ?? null;
    }

    /** The cards shown: filtered, in the chosen order. */
    get shown(): Tracker[] {
        return this.#ordered(filterTrackers(this.trackers, this.filter));
    }

    #ordered(trackers: readonly Tracker[]): Tracker[] {
        return sortTrackers(trackers, this.sort, (t) => this.#settled[cardKey(t)] ?? lastLogged(t));
    }

    /** Put the cards in order by what is logged now. */
    settleOrder(): void {
        this.#settled = Object.fromEntries(this.trackers.map((t) => [cardKey(t), lastLogged(t)]));
    }

    /** The date a card's entry goes to: always today. */
    get date(): string {
        return this.today();
    }

    /** Read the trackers; `settle` puts the cards in order by what is read. */
    async load(settle = false): Promise<void> {
        if (settle) this.#settleNext = true;
        const seq = ++this.#loadSeq;
        this.loading = true;
        try {
            const list = await fetchTrackers(this.today());
            // A later load, or another folder, owns the state now.
            if (seq !== this.#loadSeq) return;
            this.list = list;
            this.error = null;
            if (this.#settleNext) {
                this.settleOrder();
                this.#settleNext = false;
            }
            this.publishProblems();
            if (this.focused === null || !this.trackers.some((t) => cardKey(t) === this.focused)) {
                const first = this.#ordered(this.trackers)[0];
                this.focused = first === undefined ? null : cardKey(first);
            }
        } catch (error) {
            if (seq !== this.#loadSeq) return;
            this.error = message(error);
            this.publishProblems();
        } finally {
            if (seq === this.#loadSeq) this.loading = false;
        }
    }

    // The trackers' problems drawer entries: the
    // load error and the list's warnings (a bad tag value, an unreadable
    // journal), together, so one publisher owns the "trackers" source. On
    // merge, the shell's `problems.set("trackers", …)` folds into this.
    publishProblems(): void {
        const items: Problem[] = [];
        if (this.error !== null) items.push({id: "load", severity: "error", title: "Metrics couldn't read the trackers", detail: this.error});
        (this.list?.warnings ?? []).forEach((text, i) => items.push({id: `warning-${i}`, severity: "warning", title: text}));
        problems.set("trackers", items);
    }

    /** A change on disk: journals and anything unknown reload the cards. */
    onChange(paths: string[]): void {
        if (paths.length > 0 && !paths.some((p) => /\.(journal|j|hledger|ledger|timedot|timeclock)$/i.test(p))) return;
        this.changes += 1;
        // An open dialog suggests from the old list until the new one is in; the next one reads its own.
        if (this.quickOpen || this.newOpen) void this.loadEntryData();
        else this.entryData = null;
        // Read again once read, or when the last read failed (a journal may have appeared).
        if (this.list !== null || this.error !== null) void this.load();
    }

    /** Focus the card with `key` ({@link cardKey}; a key or the filter moved there). */
    focusCard(key: string | null): void {
        if (key === null) return;
        this.focused = key;
        this.cardFocus += 1;
    }

    /** How many journals the trackers come from: cards name theirs when it is more than one. */
    get journalCount(): number {
        const journals = this.trackers.map((t) => t.journal);
        return journals.filter((j, i) => journals.indexOf(j) === i).length;
    }

    /**
     * Leave the filter for the cards: the focused one if it is shown, else
     * the first. After the cards a cleared filter brings back are drawn, so
     * a remounted card sees the request.
     */
    async focusGrid(): Promise<void> {
        await tick();
        const shown = this.shown;
        const keep = shown.some((t) => cardKey(t) === this.focused);
        const first = shown[0];
        this.focusCard(keep ? this.focused : first === undefined ? null : cardKey(first));
    }

    cycleSort(): void {
        this.sortBy(nextSort(this.sort));
    }

    /** Sort the cards by `sort`, as they stand now. */
    sortBy(sort: TrackerSort): void {
        this.sort = sort;
        this.settleOrder();
    }

    /** Open the quick logger, with slot `slot` picked when given (`⌘⌥N`), or as a full entry (`Q`). */
    openQuick(slot: number | null = null, full = false): void {
        // Quick log needs the trackers to complete names; load them if Metrics hasn't.
        if (this.list === null) void this.load();
        this.quickSlot = slot;
        this.quickFull = full;
        this.quickOpen = true;
    }

    /** Full entry's templates and accounts. The latest read wins. */
    async loadEntryData(): Promise<EntryData | null> {
        const seq = ++this.#entrySeq;
        try {
            const data = await fetchEntryData();
            if (seq === this.#entrySeq) this.entryData = data;
        } catch (error) {
            if (seq !== this.#entrySeq) return this.entryData;
            app.say(`The templates didn't load: ${message(error)}`, "error");
        }
        return this.entryData;
    }

    async loadSlots(): Promise<Slot[]> {
        try {
            this.slots = await fetchSlots();
        } catch (error) {
            app.say(`The favourites didn't load: ${message(error)}`, "error");
        }
        return this.slots ?? [];
    }

    /** Check off the focused (or named) check tracker. */
    async check(tracker: Tracker | null = this.focusedTracker): Promise<void> {
        if (tracker === null) return;
        if (tracker.kind !== "check") {
            this.focusInput += 1;
            return;
        }
        await this.log(tracker, undefined);
    }

    /** Log what is typed on `tracker`'s card. */
    async logTyped(tracker: Tracker | null = this.focusedTracker): Promise<void> {
        if (tracker === null) return;
        const key = cardKey(tracker);
        const value = (this.typed[key] ?? "").trim();
        if (value === "" && tracker.kind !== "check") {
            this.focusInput += 1;
            return;
        }
        const ok = await this.log(tracker, value === "" ? undefined : value);
        if (ok) this.typed = {...this.typed, [key]: ""};
    }

    async log(tracker: Tracker, value: string | undefined): Promise<boolean> {
        const key = cardKey(tracker);
        // One write per card at a time: a second Space or Enter before the
        // first lands would log the entry twice.
        if (this.busy[key] === true) return false;
        const input: LogInput = {
            journal: tracker.journal,
            tracker: tracker.account,
            value,
            date: this.date,
            tags: chosenTags(this.chosen[key] ?? {}),
            today: this.today(),
        };
        this.busy = {...this.busy, [key]: true};
        try {
            const logged = await logEntry(input);
            this.afterLog(tracker.journal, logged, value ?? "done");
            await this.load();
            this.slots = null;
            return true;
        } catch (error) {
            app.say(message(error), "error");
            return false;
        } finally {
            this.busy = {...this.busy, [key]: false};
        }
    }

    /** Remember the undo, say what was written, ask about an undeclared unit. */
    afterLog(journal: string, logged: Logged, what: string): void {
        const label = `${logged.account} ${what} (${logged.date})`;
        if (logged.undo !== null) this.undos = [...this.undos, {token: logged.undo, label}].slice(-MAX_UNDO);
        app.say(`Logged ${label} in ${logged.file}. ${logged.undo !== null ? `Undo: ${keysText("mod+z")}.` : ""}`.trim());
        if (logged.undeclaredCommodity !== null) this.commodity = {journal, unit: logged.undeclaredCommodity, near: logged.account};
    }

    /** Undo the last entry. One at a time, so ⌘Z twice takes out two. */
    undoLast(): Promise<void> {
        this.undoing = this.undoing.then(() => this.undoOne());
        return this.undoing;
    }

    private async undoOne(): Promise<void> {
        const last = this.undos.at(-1);
        if (last === undefined) {
            app.say("Nothing to undo.");
            return;
        }
        const forget = (): void => {
            this.undos = this.undos.filter(({token}) => token !== last.token);
        };
        try {
            await undoEntry(last.token);
            forget();
            app.say(`Undid ${last.label}.`);
            await this.load();
        } catch (error) {
            // Kept to try again, unless the server no longer has it or the
            // file changed since (that one is undone by hand).
            if (error instanceof TrackRequestError && (error.status === 404 || error.conflict)) forget();
            app.say(message(error), "error");
        }
    }

    async answerCommodity(add: boolean): Promise<void> {
        const question = this.commodity;
        this.commodity = null;
        if (question === null || !add) return;
        try {
            const declared = await declareCommodity(question.journal, question.unit, question.near);
            app.say(declared.changed ? `Added ${declared.line} to ${declared.file}.` : `${question.unit} was already declared.`);
            await this.load();
        } catch (error) {
            app.say(message(error), "error");
        }
    }
}

export const track = new TrackStore();
