// Protected books as an app's pages see them: what the unlock page asks, going
// from locked to open and back, and noticing that their folder went away. One
// instance per app, which says where its engine and its pages are.
//
// Two ways back to the books, on purpose:
//
// - From the unlock page, and after Lock Books, a whole new page is loaded:
//   nothing read from the books stays in the window's memory.
// - When their folder went away while they were open, the unlock page covers
//   the page that was up. After unlocking that page is still there, with what
//   was typed in it, and only reads its data again.

import {lockedBooksApi, NO_LOCKED_BOOKS, type Answer, type Holder, type LockedBooksApi, type Outcome, type Status} from "./lockedBooks.js";
import {unsavedNow, type Unsaved} from "./unsaved.js";

export interface LockedBooksOptions {
    /** The engine's origin ("" for this page's), or null while there is none to ask. */
    base: () => string | null;
    /** The app's first page. */
    home: string;
    /** The unlock page's own address. */
    unlockPage: string;
    /** The books are open again under the page that was up: read them again. */
    refresh: () => void;
    /** For tests, and for a file that new books go in: the requests, and what happens instead of loading a page. */
    api?: (base: string) => LockedBooksApi;
    load?: (href: string) => void;
    /** For tests: how often to look. */
    pollMs?: number;
}

/** How often to look whether the folder of the open books is still there, or their file has arrived. */
const POLL_MS = 4000;

/** Lock Books, waiting for an answer. */
export type LockQuestion =
    | {readonly kind: "unsaved"; readonly edits: readonly Unsaved[]}
    | {readonly kind: "busy"; readonly holders: readonly Holder[]}
    | {readonly kind: "failed"; readonly message: string};

export class LockedBooks {
    /** The engine's last answer; null before the first one. */
    status = $state.raw<Status | null>(null);
    /** Something was asked and hasn't been answered. */
    working = $state(false);
    /** Why the page's last request didn't work. */
    problem = $state<string | null>(null);
    /** What a program said about `problem`: for whoever helps the user, not for them. */
    detail = $state<string | null>(null);
    /** A password was given for a file that is still downloading. */
    waiting = $state(false);
    /** Another page is on its way. */
    leaving = $state(false);
    /** Why the books aren't locked yet. */
    question = $state.raw<LockQuestion | null>(null);

    readonly #options: LockedBooksOptions;
    #timer: ReturnType<typeof setTimeout> | undefined;
    #running = false;
    /** See {@link setApart}. */
    #apart = false;
    /** Counts the requests that change something: an older status is out of date. */
    #turn = 0;
    /** Kept only until the file is here, then used once. */
    #password: string | null = null;

    constructor(options: LockedBooksOptions) {
        this.#options = options;
    }

    /** Whether Lock Books does anything. */
    get canLock(): boolean {
        return this.status?.state === "open" && this.status.hasPassword;
    }

    /** Whether the unlock page covers the page that is up. Always, over the unlock page's own address. */
    covers(onUnlockPage: boolean): boolean {
        if (!this.reachable) return false;
        if (onUnlockPage) return true;
        const status = this.status;
        return status !== null && status.state !== "none" && status.state !== "open" && !status.canGoBack;
    }

    /**
     * The page that is up has nothing to do with the books, so nothing opens
     * them by itself: that would take the page away, with what is typed in it.
     * Afterwards it does.
     */
    setApart(apart: boolean): void {
        const isOver = this.#apart && !apart;
        this.#apart = apart;
        if (isOver && this.status !== null && this.status.state !== "none") void this.refresh();
    }

    #api(): LockedBooksApi | null {
        const base = this.#options.base();
        return base === null ? null : (this.#options.api ?? lockedBooksApi)(base);
    }

    /** Whether there is an engine to ask. */
    get reachable(): boolean {
        return this.#options.base() !== null;
    }

    #load(href: string): void {
        this.leaving = true;
        (this.#options.load ?? ((to: string) => window.location.replace(to)))(href);
    }

    /** Ask the engine, and go on asking while the answer can change by itself. Returns the teardown. */
    start(): () => void {
        this.#running = true;
        void this.refresh();
        const look = (): void => {
            if (document.visibilityState === "visible" && this.status !== null && this.status.state !== "none") void this.refresh();
        };
        document.addEventListener("visibilitychange", look);
        window.addEventListener("focus", look);
        return () => {
            this.#running = false;
            clearTimeout(this.#timer);
            document.removeEventListener("visibilitychange", look);
            window.removeEventListener("focus", look);
        };
    }

    async refresh(): Promise<void> {
        const api = this.#api();
        if (api === null || this.working) return this.#lookAgain();
        const turn = this.#turn;
        try {
            const status = await api.status();
            if (turn === this.#turn) this.status = status;
        } catch (error) {
            // An engine that is gone: the app's own notices say so.
            if (this.status === null && turn === this.#turn) this.status = NO_LOCKED_BOOKS;
            console.warn("locked books:", error);
        }
        if (this.#apart) return this.#lookAgain();
        if (this.waiting && this.status?.downloading !== true && turn === this.#turn) {
            const password = this.#password;
            this.#stopWaiting();
            await this.unlock(password);
        }
        // Not over other books that are open behind the question.
        if (this.status?.openElsewhere === true && turn === this.#turn && this.covers(this.#onUnlockPage())) await this.unlock(null);
        this.#lookAgain();
    }

    #lookAgain(): void {
        clearTimeout(this.#timer);
        const status = this.status;
        if (!this.#running || status === null || !(status.state === "open" || status.downloading || this.waiting)) return;
        this.#timer = setTimeout(() => {
            if (document.visibilityState === "hidden") this.#lookAgain();
            else void this.refresh();
        }, this.#options.pollMs ?? POLL_MS);
    }

    #say(problem: string | null, detail: string | null = null): void {
        this.problem = problem;
        this.detail = detail;
    }

    #stopWaiting(): void {
        this.waiting = false;
        this.#password = null;
    }

    /** Send one request, and take its answer in. Null when it failed, which `problem` says. */
    async #ask(request: (api: LockedBooksApi) => Promise<Answer>): Promise<Outcome | null> {
        const api = this.#api();
        if (api === null || this.working) return null;
        this.working = true;
        this.#turn += 1;
        this.#say(null);
        try {
            const {outcome, status} = await request(api);
            this.status = status;
            return outcome;
        } catch (error) {
            this.problem = error instanceof Error ? error.message : String(error);
            return null;
        } finally {
            this.working = false;
            this.#lookAgain();
        }
    }

    /**
     * Unlock with `password`, or without one where none is needed. Says whether
     * the password was wrong, for the field to be selected.
     */
    async unlock(password: string | null): Promise<"wrongPassword" | null> {
        const gone = this.status?.gone === true;
        const outcome = await this.#ask((api) => api.unlock(password));
        if (outcome === null) return null;
        switch (outcome.result) {
            case "ok":
                this.#opened(gone);
                return null;
            case "wrongPassword":
                this.problem = "That password didn't work. Check Caps Lock.";
                return "wrongPassword";
            case "downloading":
                this.waiting = true;
                this.#password = password;
                this.#lookAgain();
                return null;
            case "missing":
                this.problem = "This file isn't there any more. It may have been moved or renamed, or its drive isn't connected.";
                return null;
            case "inUse":
                this.problem = "Another program is still using this file. Wait a moment, then try again.";
                return null;
            case "failed":
                this.#say(outcome.message, outcome.detail);
                return null;
            case "needsPassword":
            case "chooseMain":
            case "empty":
            case "unsupported":
            case "busy":
                // The new status says what the page asks now.
                return null;
        }
    }

    /** Open the journal at `choice` in the list as the main one. */
    async choose(choice: number): Promise<void> {
        const gone = this.status?.gone === true;
        const outcome = await this.#ask((api) => api.choose(choice));
        if (outcome?.result === "ok") this.#opened(gone);
        else if (outcome?.result === "failed") this.#say(outcome.message, outcome.detail);
    }

    #opened(gone: boolean): void {
        if (gone && !this.#onUnlockPage()) this.#options.refresh();
        else this.#load(this.#options.home);
    }

    #onUnlockPage(): boolean {
        return window.location.pathname.replace(/\/$/, "") === this.#options.unlockPage;
    }

    /** The unlock page has nothing to ask: on to the books. */
    leaveUnlockPage(): void {
        this.#load(this.#options.home);
    }

    /** Leave the question for the books that are open behind it. */
    async goBack(): Promise<void> {
        const outcome = await this.#ask((api) => api.cancel());
        if (outcome?.result === "ok") this.#load(this.#options.home);
    }

    openOther(): Promise<void> {
        return this.#tell((api) => api.openOther());
    }

    showFolder(): Promise<void> {
        return this.#tell((api) => api.showFolder());
    }

    async #tell(request: (api: LockedBooksApi) => Promise<void>): Promise<void> {
        const api = this.#api();
        if (api === null) return;
        this.#say(null);
        try {
            await request(api);
        } catch (error) {
            this.problem = error instanceof Error ? error.message : String(error);
        }
    }

    /** Lock Books: ask about anything unsaved, then lock. */
    async lock(): Promise<void> {
        if (!this.canLock || this.working) return;
        const edits = unsavedNow();
        if (edits.length > 0) this.question = {kind: "unsaved", edits};
        else await this.lockAnyway();
    }

    /** Save what is unsaved, then lock. An editor that can't save says why on its own page. */
    async saveAndLock(): Promise<void> {
        const question = this.question;
        if (question?.kind !== "unsaved") return;
        for (const edit of question.edits) {
            if (edit.save === undefined || !(await edit.save().catch(() => false))) {
                this.question = null;
                return;
            }
        }
        await this.lockAnyway();
    }

    /** Lock, and lose what is unsaved: only once they are locked. */
    async lockAnyway(): Promise<void> {
        const outcome = await this.#ask((api) => api.lock());
        if (outcome === null) this.question = {kind: "failed", message: this.problem ?? "The books couldn't be locked."};
        else if (outcome.result === "ok") {
            this.question = null;
            unsavedNow().forEach((edit) => edit.discard?.());
            this.#load(this.#options.unlockPage);
        } else if (outcome.result === "busy") this.question = {kind: "busy", holders: outcome.holders};
        else this.question = {kind: "failed", message: outcome.result === "failed" ? outcome.message : "The books couldn't be locked."};
    }

    /** Leave them unlocked. */
    keepOpen(): void {
        this.question = null;
        this.#say(null);
    }
}
