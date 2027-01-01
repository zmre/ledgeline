// Editing store: the write-path capability probe + the action dispatch that
// every add/edit/delete goes through. Actions call the native client, then —
// on success — refetch the journal (`journal.refresh()`) so the view reflects
// the change. Errors are classified into an `EditFailure` the callers surface:
// the popup shows validation messages inline; the journal page shows a global
// conflict banner (409 ⇒ the file changed on disk) and a transient toast for
// inline-edit failures.

import {LedgelineApi, type AddTransactionBody, type ReplaceTransactionBody, type UndoableChange, type WireBatchEdit} from "#lib/api/native.js";
import {confirmStatus, fingerprintOf, guarded, saveBatch, type SeenEntry} from "#lib/reconcile/guard.svelte.js";
import type {BatchResult} from "#lib/review/types.js";
import {ChangeCancelled, classify, type EditFailure, type EditResult} from "#lib/api/editFailure.js";
import {statusPatch} from "#lib/api/editMapping.js";
import type {TxnStatus} from "#lib/domain/types.js";
import {journal} from "./journal.svelte";
import {lastChange} from "./lastChange.svelte";
import {settings} from "./settings.svelte";

// The taxonomy itself lives in `api/editFailure.ts` so the rules editor can
// share it without dragging the journal feed in behind it; re-exported here
// because this store is where every caller already looks for it.
export type {EditFailure, EditFailureKind, EditResult} from "#lib/api/editFailure.js";

const OK: EditResult = {ok: true};

/** An edit's outcome with what the engine answered. */
export type WriteResult<T> = {ok: true; value: T} | {ok: false; failure: EditFailure};

let canEdit = $state(false);
/** Non-null when the last probe could not REACH the server, so `canEdit` is stale rather than known. */
let probeError = $state<string | null>(null);
let busy = $state(false);
let wrote = false;
/** True after a 409: the file changed on disk — the page shows a refresh banner. */
let conflict = $state(false);
/** Transient failure from an INLINE edit (no modal to host the message) → a toast. */
let notice = $state<EditFailure | null>(null);
/** The entries whose mark is being changed. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity -- bookkeeping, nothing draws it
const marking = new Set<number>();

function client(onUndoable?: (change: UndoableChange) => void): LedgelineApi | null {
    const url = settings.serverUrl;
    return url === null ? null : new LedgelineApi(url, {onUndoable});
}

/**
 * Run one mutation, then refetch the journal on success. A 409 flips the global
 * `conflict` flag AND refetches (the server has already re-synced to disk), so
 * the user sees current data plus the "changed on disk" notice. `unavailable`
 * (501/non-native) turns editing off. Returns a typed result for the caller.
 */
async function run(action: (api: LedgelineApi) => Promise<unknown>): Promise<EditResult> {
    const result = await runFor(action);
    return result.ok ? OK : result;
}

/** `run`, keeping what the write answered (the new transaction's index, a batch's result). */
async function runFor<T>(action: (api: LedgelineApi) => Promise<T>): Promise<WriteResult<T>> {
    const made: UndoableChange[] = [];
    const api = client((change) => made.push(change));
    if (api === null) return {ok: false, failure: {kind: "unavailable", message: "No server is configured."}};
    busy = true;
    try {
        const value = await action(api);
        wrote = true;
        // `force`: a refresh already in flight issued its GETs BEFORE this
        // write, so joining it would confirm the edit against pre-write data
        // and then bank that as the current fingerprint — which suppresses the
        // swap for the correct data when it does arrive (FE-5e).
        await journal.refresh({force: true});
        conflict = false;
        // Announced once the page shows it, so the bar and the row agree.
        for (const change of made) lastChange.made(change);
        return {ok: true, value};
    } catch (error) {
        const failure = classify(error);
        if (failure.kind === "conflict") {
            conflict = true;
            await journal.refresh({force: true});
        } else if (failure.kind === "unavailable") {
            canEdit = false;
        }
        return {ok: false, failure};
    } finally {
        busy = wrote = false;
    }
}

export const editing = {
    /** True once the native engine's write route is confirmed present; gates every edit affordance. */
    get canEdit(): boolean {
        return canEdit;
    },
    /** A mutation (or its follow-up refetch) is in flight. */
    get busy(): boolean {
        return busy;
    },
    /**
     * The books are being read again because of what this page wrote. Not so
     * after a refused write, nor while one is still on its way: what is read
     * then is somebody else's change.
     */
    get wrote(): boolean {
        return wrote;
    },
    /** The journal changed on disk under an edit; the page shows a refresh banner until cleared. */
    get conflict(): boolean {
        return conflict;
    },
    clearConflict(): void {
        conflict = false;
    },
    /** The latest inline-edit failure, for a transient toast. */
    get notice(): EditFailure | null {
        return notice;
    },
    clearNotice(): void {
        notice = null;
    },
    /**
     * Publish an inline-edit failure as a toast (the popup surfaces its own
     * errors instead). A change the user backed out of is not one.
     */
    reportFailure(failure: EditFailure): void {
        if (failure.kind !== "cancelled") notice = failure;
    },

    /** Why the last probe couldn't be answered, or null when it was. Non-null means `canEdit` is a GUESS. */
    get probeError(): string | null {
        return probeError;
    },

    /**
     * Probe write availability for the configured server (called when the URL is
     * set, and again after a refresh that follows a failed probe).
     *
     * A probe that comes back is authoritative: 404 means read-only, anything
     * else means the write routes are there. A probe that never comes back says
     * nothing at all, and treating the two alike is what let one dropped packet
     * remove every edit affordance — the Add button, the inline editors, the
     * popup — for the rest of the session, with no message and nothing to click
     * (FE-5g). So an unreachable probe keeps whatever was last known and records
     * why, leaving the retry to the caller.
     */
    async probe(): Promise<void> {
        const api = client();
        if (api === null) {
            canEdit = false;
            probeError = null;
            return;
        }
        try {
            canEdit = await api.probeEditing();
            probeError = null;
        } catch (error) {
            probeError = error instanceof Error ? error.message : String(error);
        }
    },

    /** ADD a whole transaction (the card's add mode). Answers the new transaction's index. */
    add(body: AddTransactionBody): Promise<WriteResult<number>> {
        return runFor((api) =>
            guarded(
                api,
                "add",
                {change: {add: body}},
                async () => (await api.addTransaction(body)).index,
                (answer) => answer.index ?? 0
            )
        );
    },
    /**
     * Apply `edits` as ONE write (the card's single mode): the
     * edited transactions as they now read. A 409 sets `conflict`, as every
     * other edit here does.
     */
    batch(edits: WireBatchEdit[]): Promise<WriteResult<BatchResult>> {
        return runFor((api) => saveBatch(api, edits));
    },
    /**
     * Any other journal write through the same path — the transfer-matching
     * routes: the journal is re-read on success, and a 409 raises
     * the page's conflict banner, exactly as for every edit above.
     */
    write<T>(action: (api: LedgelineApi) => Promise<T>): Promise<WriteResult<T>> {
        return runFor(action);
    },
    /** REPLACE a whole transaction. */
    replace(seen: SeenEntry, body: ReplaceTransactionBody): Promise<EditResult> {
        return run(async (api) => {
            const {index} = seen;
            const fingerprint = await fingerprintOf(api, seen);
            return guarded<unknown>(
                api,
                "edit",
                {change: {replace: {index, fingerprint, transaction: body}}},
                () => api.replaceTransaction(index, fingerprint, body),
                () => null
            );
        });
    },
    /**
     * Change the mark of a transaction (the row's status button and `s`).
     * `reconciled`: it is on a statement, so taking its mark away asks first.
     */
    async setStatus(seen: SeenEntry, from: TxnStatus, to: TxnStatus, reconciled: boolean): Promise<EditResult> {
        const {index} = seen;
        // A second press before the first has landed: its row still shows the
        // old mark, so it asks for the same new one.
        if (marking.has(index)) return OK;
        marking.add(index);
        try {
            return await run(async (api) => {
                const fingerprint = await fingerprintOf(api, seen);
                if (reconciled && from === "cleared" && !(await confirmStatus())) throw new ChangeCancelled();
                return api.patchTransaction(index, fingerprint, statusPatch(to));
            });
        } finally {
            marking.delete(index);
        }
    },
    /** DELETE a transaction (the table's `x`, the card's delete). */
    remove(seen: SeenEntry): Promise<EditResult> {
        return run(async (api) => {
            const {index} = seen;
            const fingerprint = await fingerprintOf(api, seen);
            return guarded<unknown>(
                api,
                "delete",
                {change: {delete: {index, fingerprint}}},
                () => api.deleteTransaction(index, fingerprint),
                () => null
            );
        });
    },
};
