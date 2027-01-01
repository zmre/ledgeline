// Editing a payee or a category in the journal's list, in place.
//
// One transaction at a time is open, and which one is kept here rather than in
// its row: the list is virtualized, so the row a key was pressed on may not be
// mounted yet, and a field must survive its row being drawn again.
//
// The description and the category open together and save as ONE write, which
// carries the entry's fingerprint: the journal can change under an open field,
// and an index is only a position in it. A save that no longer finds the entry
// it was opened on writes nothing and says so.
//
// Until the saved entry comes back, its row shows what was typed (`shown`), so
// the old text never flashes back.

import {classify, type EditFailure} from "#lib/api/editFailure.js";
import {cardChange, cardOps, reviewFormOf, type CardChange} from "#lib/api/editMapping.js";
import {LedgelineApi} from "#lib/api/native.js";
import {decodeReviewItem} from "#lib/api/reviewDecode.js";
import type {Transaction} from "#lib/domain/types.js";
import type {QueueItem, ReviewForm} from "#lib/review/types.js";
import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {lastChange} from "#lib/stores/lastChange.svelte.js";
import {settings, type ColumnConfig} from "#lib/stores/settings.svelte.js";
import {offerFollowUps} from "./followUps.svelte";
import {categoryOf} from "./rowModel";
import {ENTRY_MOVED, sameEntry} from "./sameEntry";

export type QuickField = "description" | "category";

/** What a row lets you edit in place. */
export interface QuickFields {
    description: boolean;
    /** The account the category field changes, or null for no category field. */
    account: string | null;
}

export interface QuickTarget extends QuickFields {
    /** The transaction as it was when the fields opened. */
    readonly txn: Transaction;
    /** Its row is drawn under another one (`nested`), which can have the same index: a half of an expanded transfer, an entry of an expanded month. */
    readonly half: boolean;
    /** The field that takes the focus. */
    readonly focus: QuickField;
}

const NOT_EDITABLE = "This transaction is in a file Ledgeline can't write to.";

let target = $state.raw<QuickTarget | null>(null);
let description = $state("");
let account = $state("");
/** The entry being saved, as it was and as it will be. */
let saving = $state.raw<{before: Transaction; after: Transaction} | null>(null);
/** Fields asked for on the entry being saved: they open once it is back. */
let waiting: QuickTarget | null = null;
/** The open entry's fingerprint and similarity key, asked for as its fields open. */
let entry: Promise<QueueItem> | null = null;
/** The write under way, if one is, and whether it lands. */
let writing: Promise<boolean> | null = null;
/** The last write to settle failed, so what was typed is lost. Until the next edit. */
let lost = false;

async function fetchEntry(index: number): Promise<QueueItem> {
    const url = settings.serverUrl;
    if (url === null) throw new Error("No server is configured.");
    return decodeReviewItem(await new LedgelineApi(url).reviewItem(index, localToday())).item;
}

function start(next: QuickTarget): void {
    lost = false;
    target = next;
    description = next.txn.description;
    account = next.account ?? "";
    entry = fetchEntry(next.txn.index);
    // Read when the edit is saved; one that is not saved needs no answer.
    entry.catch(() => {});
}

/** The entry's form with what was typed in it. A category left blank is no change. */
function formOf(from: QuickTarget): ReviewForm {
    const form = reviewFormOf(from.txn);
    const moved = account.trim() === "" ? from.account : account.trim();
    return {
        ...form,
        description: from.description ? description.trim() : form.description,
        postings: form.postings.map((posting) => (posting.account === from.account && moved !== null ? {...posting, account: moved} : posting)),
    };
}

/** `txn` with `change` made to it, to show while it is being written. */
function withChange(txn: Transaction, change: CardChange): Transaction {
    return {
        ...txn,
        description: change.description ?? txn.description,
        postings: txn.postings.map((posting) => ({...posting, account: change.accounts.get(posting.account) ?? posting.account})),
    };
}

const failed = (message: string, kind: EditFailure["kind"] = "conflict"): void => editing.reportFailure({kind, message});

/** Write `form` over the entry `from` was opened on. Answers whether it landed. */
async function write(from: QuickTarget, form: ReviewForm, change: CardChange, opened: Promise<QueueItem> | null): Promise<boolean> {
    let item: QueueItem;
    try {
        item = await (opened ?? fetchEntry(from.txn.index)).catch(() => fetchEntry(from.txn.index));
    } catch (error) {
        editing.reportFailure(classify(error));
        return false;
    }
    if (!sameEntry(from.txn, item.txn)) {
        failed(ENTRY_MOVED);
        return false;
    }
    if (item.fingerprint === null) {
        failed(NOT_EDITABLE, "unavailable");
        return false;
    }
    const ops = cardOps(from.txn, form, {key: item.key, reviewedOn: null, defaultCommodity: journal.dominantCommodity});
    const result = await editing.batch([{index: from.txn.index, fingerprint: item.fingerprint, ops}]);
    if (!result.ok) {
        // A conflict has the page's own banner.
        if (result.failure.kind !== "conflict") editing.reportFailure(result.failure);
        return false;
    }
    const undo = lastChange.notice?.undo?.id;
    const index = result.value.edited[0]?.txn.index;
    if (undo !== undefined && index !== undefined) void offerFollowUps({item, change, index, undo});
    return true;
}

/** What `target`'s fields change, or null for nothing. */
function changeIn(from: QuickTarget): {form: ReviewForm; change: CardChange} | null {
    const form = formOf(from);
    const change = cardChange(from.txn, form);
    return change === null ? null : {form, change};
}

function save(): void {
    const from = target;
    if (from === null) return;
    const made = changeIn(from);
    const opened = entry;
    target = null;
    entry = null;
    if (made === null) return;
    const pending = {before: from.txn, after: withChange(from.txn, made.change)};
    saving = pending;
    const done = write(from, made.form, made.change, opened).then((landed) => {
        if (writing === done) {
            writing = null;
            lost = !landed;
        }
        if (landed || saving !== pending) return landed;
        saving = null;
        waiting = null;
        return landed;
    });
    writing = done;
}

export const quickEdit = {
    /** The transaction whose fields are open, or null. */
    get target(): QuickTarget | null {
        return target;
    },
    get description(): string {
        return description;
    },
    set description(value: string) {
        description = value;
    },
    get account(): string {
        return account;
    },
    set account(value: string) {
        account = value;
    },
    /** The open fields hold something to save. */
    get changed(): boolean {
        return target !== null && changeIn(target) !== null;
    },
    /** The open fields, when they are `txn`'s row's. */
    on(txn: Transaction, half: boolean): QuickTarget | null {
        return target !== null && target.txn.index === txn.index && target.half === half ? target : null;
    },
    /** `txn` as its row should read: what is being saved over it, or itself. */
    shown(txn: Transaction): Transaction {
        return saving !== null && saving.before === txn ? saving.after : txn;
    },
    /** Open `next`'s fields. Any others are saved first. */
    open(next: QuickTarget): void {
        if (!editing.canEdit || next.txn.csv !== undefined) return;
        save();
        if (saving !== null && saving.before === next.txn) waiting = next;
        else start(next);
    },
    /** Close the fields, writing what changed. */
    save,
    /** Close the fields and leave the entry as it was. */
    cancel(): void {
        target = null;
        entry = null;
        waiting = null;
    },
    /** The save under way, if any, has landed: until then the entry may still have its old text. */
    async saved(): Promise<void> {
        await writing;
    },
    /** Run `next` once the last save has landed: at once with none under way. */
    afterSave(next: () => void): void {
        if (writing === null) next();
        else void writing.then(next);
    },
    /**
     * A row now shows `txn`. Fields opened on another transaction at its place
     * close, and fields that waited for this one to be saved open.
     */
    arrived(txn: Transaction, half: boolean): void {
        const open = quickEdit.on(txn, half);
        if (open !== null && !sameEntry(open.txn, txn)) {
            const typed = quickEdit.changed;
            quickEdit.cancel();
            if (typed) failed(ENTRY_MOVED);
        }
        if (waiting !== null && waiting.txn.index === txn.index && waiting.half === half && waiting.txn !== txn) {
            const next = {...waiting, txn};
            waiting = null;
            start(next);
        }
    },
    /** Test-only: module-level runes state is shared across a test file. */
    reset(): void {
        quickEdit.cancel();
        saving = null;
        writing = null;
        lost = false;
    },
};

holdUnsaved({
    what: "the transaction",
    dirty: () => quickEdit.changed || writing !== null,
    save: async () => {
        const before = writing;
        save();
        const landed = await Promise.all([before, writing]);
        return !lost && !landed.includes(false);
    },
    discard: () => quickEdit.cancel(),
});

/**
 * What a row drawn like this lets you edit in place. A transaction showing its
 * postings has no one category, and a collapsed transfer's two accounts are on
 * two different transactions. In the register of one account (`registerOf`) the
 * category is one of the others: that account isn't on the row.
 */
export function quickFields(txn: Transaction, columns: ColumnConfig, oneLine: boolean, registerOf: string | null): QuickFields {
    return {description: columns.description, account: oneLine && columns.accounts ? categoryOf(txn, registerOf) : null};
}
