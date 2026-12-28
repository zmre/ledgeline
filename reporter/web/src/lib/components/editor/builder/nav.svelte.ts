// The guided builder's step navigation and the books it offers,
// shared by the Source tab and the drawer (whose commodity warnings open the
// Commodity step, and whose keys move between steps).
import {fetchBooks} from "#lib/editor/api.js";
import {STEPS, stepBy, type Step} from "#lib/editor/builder.js";
import type {Books} from "#lib/editor/types.js";

class BuilderNav {
    step = $state<Step>("what");
    /** Bumped to ask the active step to take the focus. */
    focusRequest = $state(0);
    books = $state<Books | null>(null);
    booksError = $state<string | null>(null);
    #booksFor: string | null = null;

    /** Show `step` and focus its first control. */
    open(step: Step): void {
        this.step = step;
        this.focusRequest += 1;
    }

    next(): void {
        this.open(stepBy(this.step, 1));
    }

    prev(): void {
        this.open(stepBy(this.step, -1));
    }

    /** A fresh drawer starts at the first step. */
    reset(): void {
        this.step = STEPS[0];
        this.focusRequest = 0;
    }

    /** The books for the report at `path`, once per report. */
    async loadBooks(path: string): Promise<void> {
        if (this.#booksFor === path && this.books !== null) return;
        // Another report's books mustn't be offered while this one's load, nor land after them.
        if (this.#booksFor !== path) this.books = null;
        this.#booksFor = path;
        this.booksError = null;
        try {
            const books = await fetchBooks(path);
            if (this.#booksFor === path) this.books = books;
        } catch (error) {
            if (this.#booksFor !== path) return;
            this.books = null;
            this.booksError = error instanceof Error ? error.message : String(error);
        }
    }
}

export const builderNav = new BuilderNav();
