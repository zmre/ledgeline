// The change just made to the journal, and taking it back.
//
// The engine keeps the last changes and answers each write with the one it
// made (`undo`); the editing store hands it here, and the Journal's bar
// (journal/ChangeBar.svelte) says what happened with an Undo beside it. `z`
// reaches further back than the bar: with none showing, or after one undo, it
// takes back the change before.
//
// The bar can also carry OFFERS that follow from an edit ("Always do this for
// Blue Bottle"). They belong to the change they were made for: the next change
// clears them.

import {classify} from "#lib/api/editFailure.js";
import {LedgelineApi, type UndoableChange} from "#lib/api/native.js";
import {journal} from "./journal.svelte";
import {settings} from "./settings.svelte";

/** One thing to do next, offered in the bar. */
export interface Offer {
    /** The key that takes it, shown on its button. */
    keys: string;
    label: string;
    run: () => void;
    /** The user closed the bar with this offer in it: don't make it again. */
    dismissed: () => void;
}

export interface ChangeNotice {
    /** Tells one notice from the next, so the bar's clock starts again. */
    nonce: number;
    text: string;
    tone: "done" | "problem";
    /** What Undo takes back now. */
    undo: UndoableChange | null;
    /** The notice is itself about an undo, so its button goes one further back. */
    undone: boolean;
    offers: Offer[];
}

/** An entry an undo brought back or restored, for the table to show. */
export interface RestoredEntry {
    txnIndex: number;
    nonce: number;
}

let notice = $state.raw<ChangeNotice | null>(null);
let restored = $state.raw<RestoredEntry | null>(null);
let nonce = 0;
/** Undos wait for one another, so `z` pressed twice takes back two changes. */
let queue: Promise<void> = Promise.resolve();

function show(next: Omit<ChangeNotice, "nonce" | "offers">, offers: Offer[] = []): void {
    nonce += 1;
    notice = {...next, nonce, offers};
}

async function undoOne(): Promise<void> {
    const url = settings.serverUrl;
    if (url === null) return;
    const api = new LedgelineApi(url);
    try {
        const target = notice?.undo ?? (await api.undoableChanges()).at(0);
        if (target === undefined) {
            show({text: "Nothing to undo", tone: "done", undo: null, undone: false});
            return;
        }
        const undone = await api.undoChange(target.id);
        await journal.refresh({force: true});
        show({text: `Undone: ${undone.what}`, tone: "done", undo: undone.next ?? null, undone: true});
        if (undone.index !== undefined) restored = {txnIndex: undone.index, nonce};
    } catch (error) {
        const failure = classify(error);
        show({text: `Not undone: ${failure.message}`, tone: "problem", undo: null, undone: false});
        // Something else wrote to the file: show what it says now.
        if (failure.kind === "conflict") await journal.refresh({force: true});
    }
}

export const lastChange = {
    /** What the bar shows, or null when it is not showing. */
    get notice(): ChangeNotice | null {
        return notice;
    },
    /** The last entry an undo restored, until the table has shown it. */
    get restored(): RestoredEntry | null {
        return restored;
    },
    clearRestored(): void {
        restored = null;
    },
    /** A write landed: say so. */
    made(change: UndoableChange): void {
        show({text: change.what, tone: "done", undo: change, undone: false});
    },
    /** Something was saved that is not a journal change, so there is nothing to undo; `offers` still stand. */
    say(text: string, offers: Offer[] = []): void {
        show({text, tone: "done", undo: null, undone: false}, offers);
    },
    /** Add an offer to the notice for change `id`; dropped when the bar has moved on. */
    offer(id: number, offer: Offer): void {
        if (notice === null || notice.undone || notice.undo?.id !== id) return;
        nonce += 1;
        notice = {...notice, nonce, offers: [...notice.offers.filter((other) => other.keys !== offer.keys), offer]};
    },
    /** Take back the change the bar shows, or the last one made. */
    undo(): Promise<void> {
        queue = queue.then(undoOne);
        return queue;
    },
    /** Time's up. The change can still be undone with `z`. */
    clear(): void {
        notice = null;
    },
    /** The user closed the bar: its offers are not made again. */
    dismiss(): void {
        for (const offer of notice?.offers ?? []) offer.dismissed();
        notice = null;
    },
    /** Test-only: module-level runes state is shared across a test file. */
    reset(): void {
        notice = null;
        restored = null;
    },
};
