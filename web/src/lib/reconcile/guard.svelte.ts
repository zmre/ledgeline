// The question asked before a change reaches a period that is already
// reconciled.
//
// Every journal write that can move an account's balance goes through `guarded`:
// the engine is asked first (`POST /api/reconcile/check`, which writes nothing),
// and only when the change would reach a statement does anyone see a dialog. A
// change of payee, category or note reaches none, so it never asks. In a journal
// nobody has reconciled (`journal.reconciled`) there is nothing to ask about,
// and an edit costs exactly what it did.
//
// The answers:
//
//   - "it wasn't on that statement": the change is made AND recorded as waiting
//     for the next statement (`absorb`), so the period still matches;
//   - "do March again": the change is saved as it is, and the reconcile page
//     opens on that statement;
//   - "save anyway", offered only when neither of those can be done;
//   - cancel, which saves nothing.
//
// One dialog (`ui/GuardDialog.svelte`, mounted in the root layout) serves every
// caller. A second question waits for the first.

import {ChangeCancelled} from "#lib/api/editFailure.js";
import {
    ConflictError,
    IntoReconciledError,
    NativeApiUnavailableError,
    NotFoundError,
    type LedgelineApi,
    type WireBatchEdit,
    type WireEditOp,
} from "#lib/api/native.js";
import {decodeBatchResult, decodeReviewItem} from "#lib/api/reviewDecode.js";
import type {Transaction} from "#lib/domain/types.js";
import {ENTRY_MOVED, sameButMark} from "#lib/journal/sameEntry.js";
import type {BatchResult, QueueItem} from "#lib/review/types.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import type {Affected, Checked} from "./types";
import {absorbChange, checkChange, type Absorbed, type PeriodQuestion} from "./wire";

/** What is about to happen, for the dialog's wording. */
export type ChangeKind = "add" | "edit" | "delete";

export type GuardAnswer = "setAside" | "reopen" | "save" | "cancel";

export type GuardQuestion =
    | {kind: "period"; change: ChangeKind; affected: Affected[]; canSetAside: boolean; why: string | null}
    /** The mark of an entry that is on a statement: nothing breaks, but it says the bank has seen it. */
    | {kind: "status"}
    /** An import with entries in a reconciled period; `message` is the engine's own. */
    | {kind: "import"; message: string};

let question = $state.raw<GuardQuestion | null>(null);
let answered: ((answer: GuardAnswer) => void) | null = null;
let last: Promise<unknown> = Promise.resolve();
/** The statement to open once the change is saved. */
let reopening = $state.raw<Affected | null>(null);

function ask(next: GuardQuestion): Promise<GuardAnswer> {
    const mine = last.then(
        () =>
            new Promise<GuardAnswer>((resolve) => {
                answered = resolve;
                question = next;
            })
    );
    last = mine;
    return mine;
}

export const guard = {
    get question(): GuardQuestion | null {
        return question;
    },
    answer(answer: GuardAnswer): void {
        const settle = answered;
        question = null;
        answered = null;
        settle?.(answer);
    },
    /** Set once a change is saved whose statement is to be done again; the dialog takes it and opens the page. */
    get reopening(): Affected | null {
        return reopening;
    },
    takeReopening(): Affected | null {
        const target = reopening;
        reopening = null;
        return target;
    },
};

/** The statement "do it again" opens: only an account's newest can be. */
export const reopenable = (affected: readonly Affected[]): Affected | null => affected.find((period) => period.newest && !period.removed) ?? null;

/**
 * Save a change, asking first when it reaches a reconciled period.
 *
 * `save` writes it as it is. `absorbed` reads what setting it aside answered
 * into the same result.
 */
export async function guarded<T>(
    api: LedgelineApi,
    change: ChangeKind,
    asked: PeriodQuestion | null,
    save: () => Promise<T>,
    absorbed: (answer: Absorbed) => T | Promise<T>
): Promise<T> {
    if (asked === null || !journal.reconciled) return save();
    let checked: Checked;
    try {
        checked = await checkChange(api, asked);
    } catch (error) {
        // An engine without the route has nothing reconciled to protect. Any
        // other failure stops here: saving without having asked is how a
        // finished statement breaks unnoticed.
        if (error instanceof NativeApiUnavailableError || error instanceof NotFoundError) return save();
        throw error;
    }
    if (checked.affected.length === 0) return save();
    const answer = await ask({kind: "period", change, affected: checked.affected, canSetAside: checked.canSetAside, why: checked.why});
    if (answer === "cancel") throw new ChangeCancelled();
    if (answer === "setAside") return absorbed(await absorbChange(api, asked));
    const saved = await save();
    if (answer === "reopen") reopening = reopenable(checked.affected);
    return saved;
}

/** The tags a statement is made of. */
const PERIOD_TAGS: ReadonlySet<string> = new Set(["reconciled", "outstanding", "statement", "only-tagged", "date", "assert"]);

/** Whether an op could move money, a day, or what is on a statement. Text, codes and other tags can't. */
function reachesBalance(op: WireEditOp): boolean {
    switch (op.op) {
        case "setDescription":
        case "setTxnComment":
        case "setCode":
        case "setDate2":
        case "setStatus":
            return false;
        case "setTxnTag":
        case "setPostingTag":
        case "addPostingTagValue":
        case "removePostingTagValue":
            return PERIOD_TAGS.has(op.name);
        default:
            return true;
    }
}

/** The entry at `index` now. The caller saw one there, so when there is none the books have changed since. */
async function entryAt(api: LedgelineApi, index: number): Promise<QueueItem> {
    try {
        return decodeReviewItem(await api.reviewItem(index, localToday())).item;
    } catch (error) {
        throw error instanceof NotFoundError ? new ConflictError(ENTRY_MOVED) : error;
    }
}

/** Whether any edit takes away the mark of an entry that is on a statement. */
async function unmarksReconciled(api: LedgelineApi, edits: readonly WireBatchEdit[]): Promise<boolean> {
    for (const edit of edits) {
        if (!edit.ops.some((op) => op.op === "setStatus" && op.status !== "cleared")) continue;
        const item = await entryAt(api, edit.index);
        if (item.reconciled === true && item.txn.status === "cleared") return true;
    }
    return false;
}

/** Ask before taking the mark off a reconciled entry. Answers false when the user backs out. */
export async function confirmStatus(): Promise<boolean> {
    return (await ask({kind: "status"})) === "save";
}

/** `POST /api/transactions/batch`, asking first. */
export async function saveBatch(api: LedgelineApi, edits: WireBatchEdit[]): Promise<BatchResult> {
    const save = async () => decodeBatchResult(await api.batchTransactions({edits}));
    if (!journal.reconciled) return save();
    if ((await unmarksReconciled(api, edits)) && !(await confirmStatus())) throw new ChangeCancelled();
    const moves = edits.some((edit) => edit.ops.some(reachesBalance));
    return guarded(api, "edit", moves ? {change: {edits}} : null, save, (answer) => decodeBatchResult(answer.raw));
}

/**
 * Commit an import, asking first when some of its entries fall in a period that
 * is already reconciled. `commit` is called again with the answer.
 */
export async function importAsking<T>(commit: (answer: {intoReconciled?: true}) => Promise<T>): Promise<T> {
    try {
        return await commit({});
    } catch (error) {
        if (!(error instanceof IntoReconciledError)) throw error;
        if ((await ask({kind: "import", message: error.message})) !== "save") throw new ChangeCancelled("Nothing was imported.");
        return commit({intoReconciled: true});
    }
}

/** An entry a write is for, as the person saw it: with the fingerprint it was read with, or as its row shows it. */
export type SeenEntry = Transaction | {index: number; fingerprint: string | null};

/**
 * The fingerprint a write to `seen` carries, so the engine refuses it if the
 * books change before it lands, however long a question stands open. A row has
 * none, so it is asked for, and refused here when another entry is at that
 * index by now.
 */
export async function fingerprintOf(api: LedgelineApi, seen: SeenEntry): Promise<string> {
    let fingerprint: string | null;
    if ("fingerprint" in seen) fingerprint = seen.fingerprint;
    else {
        const item = await entryAt(api, seen.index);
        if (!sameButMark(seen, item.txn)) throw new ConflictError(ENTRY_MOVED);
        fingerprint = item.fingerprint;
    }
    if (fingerprint === null) throw new Error(`Transaction #${seen.index} cannot be edited.`);
    return fingerprint;
}
