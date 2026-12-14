// The QuickBooks Online Journal import panel's data layer.
//
// Shaped like `importStore.svelte.ts`: `createResource` for what the screen
// WAITS on (the preview, the commit), a plain dispatcher for what it PRESSES
// (a mapping save, a re-sort). Every decision lives in `qbJournalModel.ts`;
// this file wires, sequences and holds.
//
// # Reuses the EXISTING alias-editing store, on purpose
//
// The plan is explicit: unmapped accounts are resolved through the alias
// wire the Account Aliases tab already uses (`PUT /api/aliases/{*journalId}`,
// via `aliasStore.save`), not a second way to write an alias line. So this
// file imports `aliasStore`/`aliasListing` from `aliasStore.svelte.ts` rather
// than duplicating a listing fetch or a save call — a save here and a save
// made from the Account Aliases tab are the exact same request, sharing the
// exact same conflict/revision handling.

import {classify, type EditFailure} from "#lib/api/editFailure.js";
import {LedgelineApi, type QbJournalCommitBody} from "#lib/api/native.js";
import {decodeQbCommitResult, decodeQbPreview, decodeSortResult} from "#lib/api/nativeDecode.js";
import {aliasListing, aliasStore} from "./aliasStore.svelte";
import {isInFlight} from "./importModel";
import type {QbCommitResult, QbPreview} from "./importTypes";
import type {ReplayReport, StagedOverride, StagedRef, StagedSink, StagedTxn} from "./reviewTypes";
import {createStagedEdits} from "./stagedEdits.svelte";
import {defaultAliasTargetFile, mappingEdits} from "./qbJournalModel";
import {createResource} from "#lib/stores/resource.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";

/**
 * How long a QuickBooks Journal COMMIT may run before the client gives up on
 * it, instead of `client.ts`'s shared `REQUEST_TIMEOUT_MS` (30s) every other
 * route uses.
 *
 * That 30s figure exists to catch a connection that has gone truly dead — see
 * its own docs — not as a performance budget, and a bulk write of several
 * thousand transactions in one request is a different shape of operation
 * than anything else in this app makes: a real 10,500-transaction import (the
 * one that motivated the bulk-insert rewrite) still takes single-digit
 * seconds end to end against a release build, but a slower machine, a
 * several-times-larger export, or a debug build (measurably an order of
 * magnitude slower for this CPU-bound path — confirmed directly against this
 * commit route) can all plausibly need more than 30s for a request that is
 * genuinely still working, not stuck. Ten minutes is generous headroom for
 * all of those without being unbounded — this route still fails closed
 * against an actually-dead connection, just on a timescale that matches what
 * it is actually being asked to do.
 */
export const QB_JOURNAL_COMMIT_TIMEOUT_MS = 10 * 60 * 1000;

export const preview = createResource<string, QbPreview>(async (serverUrl, stageId) =>
    decodeQbPreview(await new LedgelineApi(serverUrl).qbJournalPreview(stageId))
);

/** Keyed on the request body itself: the stage, and which changed rows are to be replaced. */
export const commit = createResource<QbJournalCommitBody, QbCommitResult>(async (serverUrl, body) =>
    decodeQbCommitResult(await new LedgelineApi(serverUrl, {timeoutMs: QB_JOURNAL_COMMIT_TIMEOUT_MS}).qbJournalCommit(body))
);

/** Which stage `preview` was last asked to load — so `ensurePreview` fetches once per stage, not once per render. */
let previewKey: string | null = null;

/** One typed replacement per unmapped account, keyed by the QuickBooks account name (the alias PATTERN). */
let drafts = $state<Record<string, string>>({});
let mappingSaving = $state(false);
let mappingError = $state<string | null>(null);

/** `Import` was pressed, so a commit exists or is running. */
let commitRequested = $state(false);

/**
 * The conflicting ids to replace with the export's version: the per-row
 * "Use the export's" choice. Empty by default, and emptied for every new
 * stage: the usual reason a row differs is that its accounts were categorized
 * by hand after the import, so "Keep mine" is the default answer.
 */
let updateIds = $state.raw<ReadonlySet<string>>(new Set());

/** The stage and journal generation the preview was last checked against; a newer generation re-reads it. */
let followed: {stageId: string; generation: string} | null = null;

/** The re-sort offer is per touched FILE (a multi-year import can touch more than one), unlike the CSV path's single target. */
let sortingJournalId = $state<string | null>(null);
let sortMoved = $state<Record<string, number>>({});
let sortErrors = $state<Record<string, string>>({});

/**
 * The review overlay's edits: overrides to the built
 * transactions, keyed by Trans #, and queued edits to similar journal
 * transactions. Both ride on the commit; the preview takes none, so it always
 * shows what the export alone would write.
 */
const edits = createStagedEdits();
let lastReplay = $state.raw<ReplayReport | null>(null);

/** After the preview was rebuilt for `stageId`: carry the held review edits and row choices over to it. */
function afterRebuild(stageId: string): void {
    const fresh = preview.value;
    if (fresh === null || preview.query !== stageId) return;
    // A mapping save rebuilds every transaction it touched, so the held
    // overrides are replayed against the new build (by Trans #).
    if (edits.overrideCount > 0) lastReplay = edits.replay(fresh.txns);
    // A choice only stands for a row that still conflicts and can still be replaced.
    if (updateIds.size > 0) updateIds = keptChoices(updateIds, fresh);
}

/** The choices that still name a replaceable conflict in `fresh`. */
function keptChoices(chosen: ReadonlySet<string>, fresh: QbPreview): ReadonlySet<string> {
    const live = new Set((fresh.idMatches?.conflicting ?? []).filter((conflict) => conflict.updatable).map((conflict) => conflict.id));
    return new Set([...chosen].filter((id) => live.has(id)));
}

function failureMessage(error: unknown): string {
    const failure: EditFailure = classify(error);
    return failure.message;
}

/** Forget everything downstream of the previous stage — a new stage invalidates all of it. */
function resetForNewStage(): void {
    drafts = {};
    mappingSaving = false;
    mappingError = null;
    commitRequested = false;
    updateIds = new Set();
    sortingJournalId = null;
    sortMoved = {};
    sortErrors = {};
    edits.clear();
    lastReplay = null;
}

/* eslint-disable svelte/prefer-svelte-reactivity -- `updateIds` is an immutable
   snapshot replaced wholesale (`$state.raw`), never mutated in place. */
export const qbJournalStore = {
    // --- preview ------------------------------------------------------------
    get preview(): QbPreview | null {
        return preview.value;
    },
    get previewView(): import("#lib/stores/loadState.js").DataView {
        return preview.view;
    },
    get previewError(): Error | null {
        return preview.error;
    },

    /** Load the preview for `stageId`, once per stage — the panel's own mount hook. */
    async ensurePreview(serverUrl: string, stageId: string): Promise<void> {
        if (previewKey === stageId) return;
        previewKey = stageId;
        resetForNewStage();
        await preview.load(serverUrl, stageId);
    },

    /** Re-fetch the SAME stage's preview unconditionally — after a mapping save, or a Retry. */
    async refreshPreview(serverUrl: string, stageId: string): Promise<void> {
        await preview.load(serverUrl, stageId);
        afterRebuild(stageId);
    },

    /**
     * `refreshPreview` for a re-read nobody asked for: a failure leaves the
     * preview on screen as it was rather than replacing the panel with an
     * error. Its indices may then be stale, which Open in journal checks.
     */
    async refreshPreviewQuietly(serverUrl: string, stageId: string): Promise<void> {
        let fresh: QbPreview;
        try {
            fresh = decodeQbPreview(await new LedgelineApi(serverUrl).qbJournalPreview(stageId));
        } catch {
            return;
        }
        await preview.run(() => Promise.resolve({query: stageId, value: fresh}));
        afterRebuild(stageId);
    },

    /**
     * Re-read the preview when the journal has moved on since it was built
     * (an edit anywhere, an outside change, this panel's own commit). Its
     * conflicts name journal transactions by index, and an index is only good
     * for the generation it was computed against.
     */
    async followJournal(serverUrl: string, stageId: string, generation: string | null): Promise<void> {
        if (generation === null) return;
        const before = followed;
        followed = {stageId, generation};
        // The first sighting for a stage is the generation its preview was just built against.
        if (before === null || before.stageId !== stageId || before.generation === generation) return;
        if (preview.query !== stageId || preview.value === null || isInFlight(preview.status) || isInFlight(commit.status)) return;
        await this.refreshPreviewQuietly(serverUrl, stageId);
    },

    // --- review edits -------------------------------------------
    /** The built transactions of the current preview, as review cards. Empty while any account is unmapped. */
    get stagedTxns(): readonly StagedTxn[] {
        return preview.value?.txns ?? [];
    },
    get overrides(): readonly StagedOverride[] {
        return edits.overrides;
    },
    get overrideCount(): number {
        return edits.overrideCount;
    },
    get journalEditCount(): number {
        return edits.journalEditCount;
    },
    get flaggedOverrides(): readonly StagedOverride[] {
        return edits.flagged;
    },
    get lastReplay(): ReplayReport | null {
        return lastReplay;
    },
    /** The review store's staged sink: saves become overrides and queued journal edits, not writes. */
    reviewSink: {stage: (save) => edits.stage(save)} satisfies StagedSink as StagedSink,
    /** Let go of held overrides (the panel's "Discard" on flagged edits). The preview takes none, so nothing re-runs. */
    discardOverrides(refs: readonly StagedRef[]): void {
        for (const ref of refs) edits.discard(ref);
    },

    // --- resolving unmapped accounts -----------------------------------------
    /** What the user typed for `account`, else the engine's suggestion, else blank. Clearing a field to blank sticks. */
    draftFor(account: string): string {
        return drafts[account] ?? preview.value?.suggestedAccounts[account] ?? "";
    },
    setDraft(account: string, value: string): void {
        drafts = {...drafts, [account]: value};
        mappingError = null;
    },
    get mappingSaving(): boolean {
        return mappingSaving;
    },
    get mappingError(): string | null {
        return mappingError;
    },

    /**
     * Submit every valid, non-blank typed mapping as one batch of `append`
     * edits through the existing alias wire, then re-fetch the preview so the
     * accounts that resolved drop off `unmappedAccounts` — the same proof
     * the engine's own test uses (`preview_reports_id_matches_once_every_
     * account_is_mapped`).
     *
     * The target file is the first WRITABLE one `GET /api/aliases` lists
     * (`defaultAliasTargetFile`) — the same file the Account Aliases tab
     * itself defaults its selection to.
     */
    async saveMappings(serverUrl: string, stageId: string, unmapped: readonly string[]): Promise<boolean> {
        mappingError = null;
        const edits = mappingEdits(unmapped, Object.fromEntries(unmapped.map((account) => [account, this.draftFor(account)])));
        if (edits.length === 0) {
            mappingError = "Type an account for at least one row before mapping.";
            return false;
        }
        await aliasStore.ensureListing(serverUrl, settings.serverNonce);
        const listing = aliasListing.value;
        const target = listing === null ? null : defaultAliasTargetFile(listing.files);
        if (target === null) {
            mappingError = "There is no journal file here Ledgeline can add an alias to.";
            return false;
        }
        mappingSaving = true;
        const result = await aliasStore.save(target.journalId, {revision: target.revision, edits});
        mappingSaving = false;
        if (!result.ok) {
            mappingError = result.failure.message;
            return false;
        }
        // The rows that resolved are gone from the next preview; anything
        // still unmapped (blank, or refused by `mappingProblems`) is offered
        // again with its suggestion, or an empty field, rather than a stale,
        // possibly-invalid draft.
        drafts = {};
        await this.refreshPreview(serverUrl, stageId);
        return true;
    },

    // --- commit ---------------------------------------------------------------
    get commitRequested(): boolean {
        return commitRequested;
    },
    get commitResult(): QbCommitResult | null {
        return commit.value;
    },
    get commitView(): import("#lib/stores/loadState.js").DataView {
        return commit.view;
    },
    get commitError(): Error | null {
        return commit.error;
    },
    /** The write is running right now — the one thing the Import button must not be pressed twice during. */
    get committing(): boolean {
        return isInFlight(commit.status);
    },

    /** Whether conflict `id` is set to take the export's version. */
    isUpdating(id: string): boolean {
        return updateIds.has(id);
    },
    get updateCount(): number {
        return updateIds.size;
    },
    /** One row's choice: `true` is "Use the export's", `false` is "Keep mine". */
    setUpdate(id: string, use: boolean): void {
        if (updateIds.has(id) === use) return;
        const next = new Set(updateIds);
        if (use) next.add(id);
        else next.delete(id);
        updateIds = next;
    },
    /** Every replaceable conflict in the current preview at once. */
    setUpdateAll(use: boolean): void {
        const conflicts = preview.value?.idMatches?.conflicting ?? [];
        updateIds = use ? new Set(conflicts.filter((conflict) => conflict.updatable).map((conflict) => conflict.id)) : new Set();
    },

    async commitStage(serverUrl: string, stageId: string): Promise<void> {
        commitRequested = true;
        sortMoved = {};
        sortErrors = {};
        const overrides = edits.qbOverrides();
        const journalEdits = edits.journalEdits;
        const chosen = [...updateIds];
        const body: QbJournalCommitBody = {
            stageId,
            // Only when some row takes the export's, so a commit that keeps every row is the body it always was.
            ...(chosen.length === 0 ? {} : {updateIds: chosen}),
            // Only when there are some, so a commit without review is the body it always was.
            ...(overrides.length === 0 ? {} : {overrides}),
            ...(journalEdits.length === 0 ? {} : {journalEdits: [...journalEdits]}),
        };
        await commit.load(serverUrl, body);
        if (commit.error === null && commit.query === body) {
            edits.clear();
            updateIds = new Set();
            // The write moved the journal on: the conflicts (and their indices) are re-read.
            const written = commit.value;
            if (written !== null && written.imported + written.updated + written.journalEdited > 0) await this.refreshPreviewQuietly(serverUrl, stageId);
        } else if (commit.error !== null && classify(commit.error).kind === "conflict" && (overrides.length > 0 || chosen.length > 0)) {
            // An override or a row choice went stale: rebuild the preview and
            // replay against it (a choice for a row that no longer conflicts drops).
            await this.refreshPreview(serverUrl, stageId);
        }
    },

    // --- the post-commit re-sort, per touched file ------------------------------
    get sortingJournalId(): string | null {
        return sortingJournalId;
    },
    sortMovedFor(journalId: string): number | null {
        return sortMoved[journalId] ?? null;
    },
    sortErrorFor(journalId: string): string | null {
        return sortErrors[journalId] ?? null;
    },

    /** Apply the confirmed re-sort for one out-of-order file — the same `POST /api/import/sort` route the CSV commit flow already offers. */
    async resortFile(serverUrl: string, journalId: string): Promise<void> {
        sortingJournalId = journalId;
        try {
            const sorted = decodeSortResult(await new LedgelineApi(serverUrl).importSort(journalId));
            sortMoved = {...sortMoved, [journalId]: sorted.moved};
            if (journalId in sortErrors) {
                const rest = {...sortErrors};
                delete rest[journalId];
                sortErrors = rest;
            }
        } catch (error) {
            sortErrors = {...sortErrors, [journalId]: failureMessage(error)};
        } finally {
            sortingJournalId = null;
        }
    },
};
