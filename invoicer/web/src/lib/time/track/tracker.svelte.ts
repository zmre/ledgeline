// The tracker's shared state: one store
// that Track, the sidebar lamp and the app-wide time keys all read, so a
// press anywhere lights the same lamp.
//
// - `refresh` reads `GET /api/time/state`; the layout calls it on start,
//   after every change event (the watcher follows the time files) and when
//   the window comes back into view (the long-running guard's "on wake").
// - A toggle or stop is optimistic (the < 50 ms budget): the state changes at
//   once, the write follows, and its answer's state is adopted. Writes go out
//   one at a time, in order. A refused write puts the state back (when no
//   later press has moved it on) with a message; a 409 the books moved under
//   it (`external-change`, `conflict`) re-reads the state instead.
// - The live elapsed time counts from when the state arrived, on the
//   browser's monotonic-ish clock, so a server clock skew never shows. A
//   running timer shows whole minutes only, so the clock ticks once a
//   minute, as each of the timer's own minutes is reached (re-aligned on
//   every state change, so a timer just started turns over on time too).
//   A write's prediction reads the clock itself, never a stale tick.
// - What a running timer's figure counts (the lamp, the timer button, the
//   panel's running line, the window title) is Settings' choice
//   (`runningShows`, which the layout keeps in step with the saved prefs):
//   the running account's time today, all of today's, or this stretch. Its
//   banked part is whole minutes, so it turns over with `elapsed`, on the
//   same ticks. Until it can be known it reads `…` (`UNKNOWN_FIGURE`), never
//   a wrong figure: before the saved prefs say what to count, and for an
//   account no slot holds between a press and the server's answer.
// - A tick that finds the local date moved on since the state was read
//   (a timer running past midnight) reads it again: yesterday's banked time
//   no longer counts today.
import {EditorApiError} from "#lib/editorApi.js";
import {errorText} from "#lib/labels.js";
import {httpTrackApi, type DayLine, type SlotTarget, type TrackApi, type TrackWrite} from "#lib/time/api/track.js";
import type {Guard, Slot, TrackState} from "#lib/time/types.js";
import {dayOf, DEFAULT_RUNNING_SHOWS, elapsedText, optimisticStop, optimisticToggle, runningSeconds, type RunningShows} from "./format.js";

/** A running figure not known yet (`Tracker.runningText`). */
export const UNKNOWN_FIGURE = "…";

/** The slots' pins as five places (`""` empty). */
export const PIN_COUNT = 5;

/** The words for a failure: the server's sentence, never a code or a field key. */
export function failureText(error: unknown): string {
    return errorText(error);
}

/** Codes that mean "the books moved under you": read again rather than revert. */
const MOVED = new Set(["external-change", "conflict"]);

const MINUTE_MS = 60_000;

export class Tracker {
    /** The last state read (or predicted); null until the first read. */
    state = $state<TrackState | null>(null);
    /** Why the state couldn't be read; null when it could. */
    loadError = $state<string | null>(null);
    /** A re-read that failed while the older state stays on screen. */
    refreshError = $state<Error | null>(null);
    /** Why the last write didn't go through, in words; cleared by the next. */
    message = $state<string | null>(null);
    /** The clock, in ms, ticking as each minute of a running timer is reached. */
    now = $state(0);
    /** What a running timer's figure counts (Settings, `time.running-shows`); null while not known (the saved prefs not read yet). */
    runningShows = $state<RunningShows | null>(DEFAULT_RUNNING_SHOWS);

    readonly #api: TrackApi;
    readonly #clock: () => number;
    /** When `state.running.elapsed` was true (ms on `#clock`). */
    #at = 0;
    /** The local date when the state was read, on `#clock`. */
    #day = "";
    #writes: Promise<void> = Promise.resolve();
    #pending = 0;
    /** Bumped on every local change, so a stale answer can tell. */
    #version = 0;
    /** The guard was answered "Keep all" for this start. */
    #keptSince = $state<string | null>(null);
    #reading = 0;
    /** Whether the clock is started (`startClock`), and its next tick. */
    #clockOn = false;
    #nextTick: ReturnType<typeof setTimeout> | undefined;

    constructor(api: TrackApi = httpTrackApi, clock: () => number = () => Date.now()) {
        this.#api = api;
        this.#clock = clock;
        this.now = clock();
    }

    get api(): TrackApi {
        return this.#api;
    }

    /** Whether the time files exist. Null until known. */
    get configured(): boolean | null {
        return this.state === null ? null : this.state.configured;
    }

    /**
     * The running timer's time as shown, live: its whole minutes, in seconds.
     * Every live figure (the timer, a running slot, today's totals) adds
     * this, so they all turn over together, as the timer reaches each minute.
     */
    get elapsed(): number {
        return Math.floor(this.#elapsedAt(this.now) / 60) * 60;
    }

    /**
     * A running timer's figure, live, in seconds (whole minutes), as
     * `runningShows` counts it (`runningSeconds` in ./format.ts): with
     * `account`, the running account's banked time today (the server's
     * `banked_today`, slot or not), plus `elapsed`. 0 while nothing runs;
     * null while it can't be known: `runningShows` not known yet, or (with
     * `account`) a prediction for an account no slot holds.
     */
    get runningFigure(): number | null {
        const state = this.state;
        const running = state?.running ?? null;
        if (state === null || running === null) return 0;
        const shows = this.runningShows;
        const account = running.banked_today;
        if (shows === null || (shows === "account" && account === null)) return null;
        // `account` counts only with `account`, so a null there is never read.
        return runningSeconds(shows, this.elapsed, {account: account?.seconds ?? 0, day: state.banked_today.seconds});
    }

    /** `runningFigure` as people read it: `0m`, `12m`, `1h 22m`, or `…` while not known. */
    get runningText(): string {
        const figure = this.runningFigure;
        return figure === null ? UNKNOWN_FIGURE : elapsedText(figure);
    }

    /** Today's total with the running timer, live. */
    get todaySeconds(): number {
        const state = this.state;
        if (state === null) return 0;
        return state.banked_today.seconds + this.elapsed;
    }

    /** The long-running guard, unless "Keep all" answered it for this start. */
    get guard(): Guard | null {
        const state = this.state;
        if (state === null || state.guard === null || state.running === null) return null;
        return this.#keptSince === state.running.since ? null : state.guard;
    }

    /** A slot by key. */
    slot(key: number): Slot | undefined {
        return this.state?.slots.find((s) => s.key === key);
    }

    /** Advance the clock (the tick, and tests). Past local midnight since the state was read, read it again. */
    tick(): void {
        this.now = this.#clock();
        const day = dayOf(this.now);
        if (this.state !== null && day !== this.#day) {
            // Once per new day: a read that fails or waits for a write tries again on the next tick.
            this.#day = day;
            void this.refresh().then(() => {
                if (this.refreshError !== null || this.loadError !== null) this.#day = "";
            });
        }
    }

    /** Tick as each minute of a running timer is reached, while mounted; returns the teardown. */
    startClock(): () => void {
        this.#clockOn = true;
        this.#schedule();
        return () => {
            this.#clockOn = false;
            clearTimeout(this.#nextTick);
            this.#nextTick = undefined;
        };
    }

    /** Read the state. A failure keeps what is shown (and says why when nothing is). */
    async refresh(): Promise<void> {
        // A write still under way will hand back a newer state itself.
        if (this.#pending > 0) return;
        const mine = ++this.#reading;
        const version = this.#version;
        try {
            const state = await this.#api.state();
            if (mine !== this.#reading || version !== this.#version || this.#pending > 0) return;
            this.#adopt(state);
            this.loadError = null;
            this.refreshError = null;
        } catch (error) {
            if (mine !== this.#reading) return;
            if (this.state === null) this.loadError = failureText(error);
            else this.refreshError = new Error(failureText(error));
        }
    }

    /** Toggle slot `key`: stop it if it runs, else switch to it. */
    toggle(key: number): Promise<boolean> {
        return this.#optimistic(
            (state) => optimisticToggle(state, {slot: key}, this.#elapsedNow(), this.#clock()),
            () => this.#api.toggle({slot: key}),
            "The timer couldn't be switched"
        );
    }

    /** Toggle an account by name (Other…, the lamp's resume of a slotless account). */
    toggleAccount(account: string, label?: string): Promise<boolean> {
        return this.#optimistic(
            (state) => optimisticToggle(state, {account, label}, this.#elapsedNow(), this.#clock()),
            () => this.#api.toggle({account}),
            "The timer couldn't be switched"
        );
    }

    /** Stop (or with `discard`, throw away) the running timer; `at` stops it then instead (*Stop at…*). */
    stop(options: {at?: string; discard?: boolean} = {}): Promise<boolean> {
        if (this.state?.running == null) return Promise.resolve(false);
        const predict = options.at === undefined ? (state: TrackState) => optimisticStop(state, this.#elapsedNow(), options.discard ?? false) : () => null;
        return this.#optimistic(predict, () => this.#api.stop(options), "The timer couldn't be stopped");
    }

    /** Keep a long-running timer as it is (the guard's *Keep all*). */
    keepRunning(): void {
        this.#keptSince = this.state?.running?.since ?? null;
    }

    /** Move `target`'s total by `minutes` (on the running one, its start). */
    adjust(target: SlotTarget, minutes: number): Promise<boolean> {
        return this.#optimistic(
            () => null,
            () => this.#api.adjust(target, minutes),
            "The time couldn't be changed"
        );
    }

    /** Snap the running start back to the end of the previous entry. */
    snap(): Promise<boolean> {
        if (this.state?.running == null) return Promise.resolve(false);
        return this.#optimistic(
            () => null,
            () => this.#api.snap(),
            "The start couldn't be moved"
        );
    }

    /** Save today's note on `target`. Throws the server's refusal (the note field shows a `note-tag`'s suggestion). */
    async saveNote(target: SlotTarget, note: string): Promise<void> {
        await this.#serial(() => this.#api.note(target, note));
        this.message = null;
        await this.refresh();
    }

    /** Pin `account` to place `index` (0–4), or clear it with `""`. */
    async savePin(index: number, account: string): Promise<void> {
        const pinned = Array.from({length: PIN_COUNT}, (_, i) => this.state?.pinned[i] ?? "");
        pinned[index] = account;
        // Trailing empty places are left off, as the file keeps them.
        while (pinned.length > 0 && pinned[pinned.length - 1] === "") pinned.pop();
        await this.#serial(() => this.#api.savePrefs({pinned}));
        await this.refresh();
    }

    /** Save who is tracking; `""` for no one. */
    async savePerson(person: string): Promise<void> {
        const value = person.trim();
        await this.#serial(() => this.#api.savePrefs({person: value === "" ? null : value}));
        await this.refresh();
    }

    /** Today's lines, for the day card. */
    dayLines(): Promise<DayLine[]> {
        const state = this.state;
        if (state === null) return Promise.resolve([]);
        return this.#api.dayLines(state.today, state.person);
    }

    #adopt(state: TrackState): void {
        this.state = state;
        this.#at = this.#clock();
        this.now = this.#at;
        this.#day = dayOf(this.#at);
        this.#schedule();
    }

    /** The running timer's seconds at `nowMs` on `#clock`. */
    #elapsedAt(nowMs: number): number {
        const running = this.state?.running ?? null;
        if (running === null) return 0;
        return running.elapsed.seconds + Math.max(0, nowMs - this.#at) / 1000;
    }

    /** The running timer's seconds right now, between ticks too (what a write banks). */
    #elapsedNow(): number {
        return this.#elapsedAt(this.#clock());
    }

    /**
     * The next tick: when the running timer reaches its next whole minute.
     * A tick that comes a little early finds the minute not yet turned and
     * waits the rest. Nothing while nothing runs, or the clock is stopped.
     */
    #schedule(): void {
        clearTimeout(this.#nextTick);
        this.#nextTick = undefined;
        if (!this.#clockOn || this.state?.running == null) return;
        const into = Math.floor(this.#elapsedNow() * 1000) % MINUTE_MS;
        this.#nextTick = setTimeout(() => {
            this.tick();
            this.#schedule();
        }, MINUTE_MS - into);
    }

    /** Run `request` after every write before it. */
    #serial<T>(request: () => Promise<T>): Promise<T> {
        this.#pending += 1;
        const run = this.#writes.then(request);
        this.#writes = run.then(
            () => undefined,
            () => undefined
        );
        return run.finally(() => {
            this.#pending -= 1;
        });
    }

    async #optimistic(predict: (state: TrackState) => TrackState | null, request: () => Promise<TrackWrite>, failure: string): Promise<boolean> {
        const before = this.state;
        const beforeAt = this.#at;
        if (before !== null) {
            const predicted = predict(before);
            if (predicted !== null) {
                this.#version += 1;
                this.#adopt(predicted);
            }
        }
        const version = this.#version;
        this.message = null;
        try {
            const answer = await this.#serial(request);
            // A later press has its own answer coming: that one is adopted.
            if (this.#pending === 0 && answer.state !== undefined) {
                this.#version += 1;
                this.#adopt(answer.state);
            } else if (this.#pending === 0) {
                await this.refresh();
            }
            return true;
        } catch (error) {
            this.message = `${failure}. ${failureText(error)}`;
            const moved = error instanceof EditorApiError && MOVED.has(error.code);
            if (!moved && version === this.#version && before !== null) {
                this.state = before;
                this.#at = beforeAt;
                this.tick();
                this.#schedule();
            }
            if (this.#pending === 0) await this.refresh();
            return false;
        }
    }
}

/** The app's tracker: the layout reads it on start and after every change. */
export const tracker = new Tracker();
