// The Track area's state (plan 57 §6): the trackers with their cards, the
// focused card, the date chip, chosen tag chips, the undo stack, and the
// overlays (quick log, new tracker, the commodity question). Components read
// it; the actions they provide call it. Any change on disk reloads it.

import {app} from "#lib/app.svelte.js";
import {problems} from "#lib/problems.svelte.js";
import {localToday} from "#lib/dates.js";
import {declareCommodity, fetchTrackers, logEntry, undoEntry, type LogInput} from "./api.js";
import {chosenTags, shiftDate} from "./format.js";
import type {Logged, Tracker, TrackList} from "./types.js";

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
    /** The focused card's account. */
    focused = $state<string | null>(null);
    /** The date chip: entries go to today, or yesterday. */
    day = $state<"today" | "yesterday">("today");
    /** Tag chips chosen per tracker: account → name → value. */
    chosen = $state<Record<string, Record<string, string>>>({});
    /** The value typed per card. */
    typed = $state<Record<string, string>>({});
    undos = $state<Undoable[]>([]);
    quickOpen = $state(false);
    newOpen = $state(false);
    commodity = $state<CommodityQuestion | null>(null);
    /** Cards waiting on a write, by account. */
    busy = $state<Record<string, boolean>>({});
    /** The tracker the detail shows (`?tracker=`), set by the page. */
    detail = $state<{journal: string; account: string} | null>(null);
    /** Bumped when a journal changes on disk (the Accounts area re-reads on it). */
    changes = $state(0);
    /** Bumped to make the page focus a card's value field. */
    focusInput = $state(0);
    /** Today, as the client sees it. Tests pin the clock. */
    today: () => string = () => localToday();

    get trackers(): Tracker[] {
        return this.list?.trackers ?? [];
    }

    get focusedTracker(): Tracker | null {
        return this.trackers.find((t) => t.account === this.focused) ?? null;
    }

    /** The date an entry goes to now. */
    get date(): string {
        const today = this.today();
        return this.day === "today" ? today : shiftDate(today, -1);
    }

    async load(): Promise<void> {
        this.loading = true;
        try {
            this.list = await fetchTrackers(this.today());
            this.error = null;
            // MERGE SEAM (A): Track's warnings go to the Problems drawer (plan 58 U14), not over the cards.
            problems.set(
                "trackers",
                this.list.warnings.map((text, i) => ({
                    id: `warning-${i}`,
                    severity: "warning",
                    title: text.split("\n", 1)[0],
                    detail: text.includes("\n") ? text : undefined,
                }))
            );
            if (this.focused === null || !this.trackers.some((t) => t.account === this.focused)) this.focused = this.trackers[0]?.account ?? null;
        } catch (error) {
            this.error = message(error);
            // MERGE SEAM (A)
            problems.set("trackers", [{id: "load", severity: "error", title: "The trackers couldn't be read", detail: this.error}]);
        } finally {
            this.loading = false;
        }
    }

    /** A change on disk: journals and anything unknown reload the cards. */
    onChange(paths: string[]): void {
        if (paths.length > 0 && !paths.some((p) => /\.(journal|j|hledger|ledger|timedot|timeclock)$/i.test(p))) return;
        this.changes += 1;
        if (this.list !== null) void this.load();
    }

    focusCard(index: number): void {
        const tracker = this.trackers[index];
        if (tracker !== undefined) this.focused = tracker.account;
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
        const value = (this.typed[tracker.account] ?? "").trim();
        if (value === "" && tracker.kind !== "check") {
            this.focusInput += 1;
            return;
        }
        const ok = await this.log(tracker, value === "" ? undefined : value);
        if (ok) this.typed = {...this.typed, [tracker.account]: ""};
    }

    async log(tracker: Tracker, value: string | undefined): Promise<boolean> {
        const input: LogInput = {
            journal: tracker.journal,
            tracker: tracker.account,
            value,
            date: this.date,
            tags: chosenTags(this.chosen[tracker.account] ?? {}),
            today: this.today(),
        };
        this.busy = {...this.busy, [tracker.account]: true};
        try {
            const logged = await logEntry(input);
            this.afterLog(tracker.journal, logged, value ?? "done");
            await this.load();
            return true;
        } catch (error) {
            app.say(message(error), "error");
            return false;
        } finally {
            this.busy = {...this.busy, [tracker.account]: false};
        }
    }

    /** Remember the undo, say what was written, ask about an undeclared unit. */
    afterLog(journal: string, logged: Logged, what: string): void {
        const label = `${logged.account} ${what} (${logged.date})`;
        if (logged.undo !== null) this.undos = [...this.undos, {token: logged.undo, label}].slice(-MAX_UNDO);
        app.say(`Logged ${label} in ${logged.file}. ${logged.undo !== null ? "Undo: ⌘Z." : ""}`.trim());
        if (logged.undeclaredCommodity !== null) this.commodity = {journal, unit: logged.undeclaredCommodity, near: logged.account};
    }

    async undoLast(): Promise<void> {
        const last = this.undos.at(-1);
        if (last === undefined) {
            app.say("Nothing to undo.");
            return;
        }
        this.undos = this.undos.slice(0, -1);
        try {
            await undoEntry(last.token);
            app.say(`Undid ${last.label}.`);
            await this.load();
        } catch (error) {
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
