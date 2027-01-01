// A made-up protected file for the component tests: it takes one password, and
// answers as the shell crate's routes do.

import {NO_LOCKED_BOOKS, type Answer, type Holder, type LockedBooksApi, type Status} from "./lockedBooks.js";

export const PASSWORD = "four unrelated words";

export class FakeUnlocker implements LockedBooksApi {
    status_: Status;
    /** What keeps the books from being locked. */
    holders: Holder[] = [];
    /** The journals to choose from when more than one could be the main one. */
    journals: string[] = [];
    /** Another program is using the file. */
    inUse = false;
    /** Why it can't be unlocked, whatever the password. */
    failure: {message: string; detail: string | null} | null = null;
    /** Every request, without what was in it. */
    readonly asked: string[] = [];
    passwords: (string | null)[] = [];

    constructor(status: Partial<Status> = {}) {
        this.status_ = {...NO_LOCKED_BOOKS, state: "locked", name: "Our Books", hasPassword: true, ...status};
    }

    /** Change what the file says next. */
    now(status: Partial<Status>): void {
        this.status_ = {...this.status_, ...status};
    }

    #answer(outcome: Answer["outcome"], status: Partial<Status> = {}): Promise<Answer> {
        this.now(status);
        return Promise.resolve({outcome, status: this.status_});
    }

    status(): Promise<Status> {
        this.asked.push("status");
        return Promise.resolve(this.status_);
    }

    unlock(password: string | null): Promise<Answer> {
        this.asked.push("unlock");
        this.passwords.push(password);
        if (this.status_.downloading) return this.#answer({result: "downloading"});
        if (this.inUse) return this.#answer({result: "inUse"});
        if (this.status_.openElsewhere) return this.#answer({result: "ok"}, {state: "open", openElsewhere: false});
        if (this.failure !== null) return this.#answer({result: "failed", ...this.failure});
        if (this.status_.hasPassword && password === null) return this.#answer({result: "needsPassword"}, {state: "locked"});
        if (this.status_.hasPassword && password !== PASSWORD) return this.#answer({result: "wrongPassword"});
        if (this.journals.length > 0) return this.#answer({result: "chooseMain"}, {state: "chooseMain", candidates: this.journals});
        return this.#answer({result: "ok"}, {state: "open", gone: false, justLocked: false});
    }

    choose(choice: number): Promise<Answer> {
        this.asked.push(`choose ${choice}`);
        return this.#answer({result: "ok"}, {state: "open", candidates: []});
    }

    lock(): Promise<Answer> {
        this.asked.push("lock");
        if (this.holders.length > 0) return this.#answer({result: "busy", holders: this.holders});
        return this.#answer({result: "ok"}, {state: "locked", justLocked: true});
    }

    cancel(): Promise<Answer> {
        this.asked.push("cancel");
        return this.#answer({result: "ok"}, {state: "none"});
    }

    openOther(): Promise<void> {
        this.asked.push("other");
        return Promise.resolve();
    }

    showFolder(): Promise<void> {
        this.asked.push("show");
        return Promise.resolve();
    }
}
