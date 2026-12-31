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
import {LedgelineApi, type QbEntriesBody, type QbJournalCommitBody} from "#lib/api/native.js";
import {decodeQbCommitResult, decodeQbDeclareResult, decodeQbEntries, decodeQbPreview, decodeSortResult} from "#lib/api/nativeDecode.js";
import {aliasListing, aliasStore} from "./aliasStore.svelte";
import {headerFilename, isInFlight} from "./importModel";
import type {QbCommitResult, QbDeclareResult, QbNameMode, QbPreview} from "./importTypes";
import type {Transaction} from "#lib/domain/types.js";
import type {ReplayReport, StagedOverride, StagedRef, StagedSink, StagedTxn} from "./reviewTypes";
import {createStagedEdits} from "./stagedEdits.svelte";
import {defaultAliasTargetFile, keepDeclareBody, keptTypeFor, mappingEdits} from "./qbJournalModel";
import type {StagedRunKind} from "./stagedReview";
import {importAsking} from "#lib/reconcile/guard.svelte.js";
import {createResource} from "#lib/stores/resource.svelte.js";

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

/**
 * The naming mode the person picked, or null for the journal's own default
 * (`QbPreview.defaultMode`). Read by every preview load, so a switch is a
 * re-read of the same stage.
 */
let requestedMode = $state<QbNameMode | null>(null);

export const preview = createResource<string, QbPreview>(async (serverUrl, stageId) =>
    decodeQbPreview(await new LedgelineApi(serverUrl).qbJournalPreview(stageId, requestedMode ?? undefined))
);

/** Keyed on the request body itself: the stage, and which changed rows are to be replaced. */
export const commit = createResource<QbJournalCommitBody, QbCommitResult>(async (serverUrl, body) => {
    const api = new LedgelineApi(serverUrl, {timeoutMs: QB_JOURNAL_COMMIT_TIMEOUT_MS});
    return decodeQbCommitResult(await importAsking((intoReconciled) => api.qbJournalCommit({...body, ...intoReconciled})));
});

/** Which stage `preview` was last asked to load — so `ensurePreview` fetches once per stage, not once per render. */
let previewKey: string | null = null;

/** One typed replacement per unmapped account, keyed by the QuickBooks account name (the alias PATTERN). */
let drafts = $state<Record<string, string>>({});
let mappingSaving = $state(false);
let mappingError = $state<string | null>(null);

/** Keep mode: the type picked for each pending account, by export name. Unpicked rows use the suggestion. */
let typePicks = $state<Record<string, string>>({});
let declaring = $state(false);
let declareError = $state<string | null>(null);
let lastDeclare = $state.raw<QbDeclareResult | null>(null);

/** The Account List upload. */
let listBusy = $state(false);
let listError = $state<string | null>(null);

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

/** Entries are being read for a review, and why the last read failed. */
let reviewLoading = $state(false);
let reviewError = $state<string | null>(null);

/** The export's own version of the conflicts shown whole, by id, for the preview they were read against. */
let exportTxns = $state.raw<{built: QbPreview; txns: ReadonlyMap<string, Transaction>} | null>(null);

/** The most entries one request may ask for. */
const ENTRIES_PAGE = 1000;

/** Every entry of `built` that `wanted` names, read a page at a time. */
async function readEntries(serverUrl: string, built: QbPreview, wanted: Pick<QbEntriesBody, "show" | "ids">): Promise<StagedTxn[]> {
    const api = new LedgelineApi(serverUrl);
    const read: StagedTxn[] = [];
    for (;;) {
        const body: QbEntriesBody = {mode: built.mode, ...wanted, offset: read.length, limit: ENTRIES_PAGE};
        const page = decodeQbEntries(await api.qbJournalEntries(built.stageId, body));
        read.push(...page.entries);
        if (page.entries.length === 0 || read.length >= page.total) return read;
    }
}

/** After the preview was rebuilt for `stageId`: carry the held review edits and row choices over to it. */
async function afterRebuild(serverUrl: string, stageId: string): Promise<void> {
    const fresh = preview.value;
    if (fresh === null || preview.query !== stageId) return;
    // A choice only stands for a row that still conflicts and can still be replaced.
    if (updateIds.size > 0) updateIds = keptChoices(updateIds, fresh);
    // A mapping save rebuilds every transaction it touched, so the held
    // overrides are replayed against the new build (by Trans #).
    const ids = edits.qbOverrides().map((override) => override.id);
    if (ids.length === 0) return;
    let entries: StagedTxn[];
    try {
        entries = fresh.review === null ? [] : await readEntries(serverUrl, fresh, {show: "all", ids});
    } catch {
        // They stay as they were: the engine refuses one that no longer fits, and this runs again.
        return;
    }
    if (preview.value === fresh) lastReplay = edits.replay(entries);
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
    requestedMode = null;
    typePicks = {};
    declaring = false;
    declareError = null;
    lastDeclare = null;
    listBusy = false;
    listError = null;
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
    reviewLoading = false;
    reviewError = null;
    exportTxns = null;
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
        await afterRebuild(serverUrl, stageId);
    },

    /**
     * `refreshPreview` for a re-read nobody asked for: a failure leaves the
     * preview on screen as it was rather than replacing the panel with an
     * error. Its indices may then be stale, which Open in journal checks.
     */
    async refreshPreviewQuietly(serverUrl: string, stageId: string): Promise<void> {
        let fresh: QbPreview;
        try {
            fresh = decodeQbPreview(await new LedgelineApi(serverUrl).qbJournalPreview(stageId, requestedMode ?? undefined));
        } catch {
            return;
        }
        await preview.run(() => Promise.resolve({query: stageId, value: fresh}));
        await afterRebuild(serverUrl, stageId);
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
    get reviewLoading(): boolean {
        return reviewLoading;
    },
    get reviewError(): string | null {
        return reviewError;
    },
    /** The entries a run of `kind` covers, or null when they could not be read or the preview moved on meanwhile. */
    async entriesFor(serverUrl: string, kind: StagedRunKind): Promise<readonly StagedTxn[] | null> {
        const built = preview.value;
        if (built === null || reviewLoading) return null;
        reviewLoading = true;
        reviewError = null;
        try {
            const entries = await readEntries(serverUrl, built, {show: kind === "unknowns" ? "unknown" : "all"});
            return preview.value === built ? entries : null;
        } catch (error) {
            if (preview.value === built) reviewError = failureMessage(error);
            return null;
        } finally {
            reviewLoading = false;
        }
    },
    /** Read the export's own version of `ids`, for `exportTxn`. A failure leaves only the journal's side to show. */
    async loadExportTxns(serverUrl: string, ids: readonly string[]): Promise<void> {
        const built = preview.value;
        if (built === null || ids.length === 0 || exportTxns?.built === built) return;
        const entries = await readEntries(serverUrl, built, {show: "all", ids: [...ids]}).catch(() => null);
        if (entries === null || preview.value !== built) return;
        exportTxns = {built, txns: new Map(entries.flatMap(({ref, txn}) => (ref.kind === "qb" ? [[ref.id, txn] as const] : [])))};
    },
    /** The export's own version of conflict `id`, once `loadExportTxns` has read it. */
    exportTxn(id: string): Transaction | null {
        return exportTxns !== null && exportTxns.built === preview.value ? (exportTxns.txns.get(id) ?? null) : null;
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

    // --- naming mode ------------------------------------------------------------
    /** The mode the preview on screen was built in. */
    get mode(): QbNameMode {
        return preview.value?.mode ?? requestedMode ?? "rename";
    },
    /** Switch between renaming and keeping QuickBooks' names: the same stage, read again in the other mode. */
    async setMode(serverUrl: string, stageId: string, mode: QbNameMode): Promise<void> {
        if (preview.value?.mode === mode) return;
        requestedMode = mode;
        drafts = {};
        typePicks = {};
        mappingError = null;
        declareError = null;
        lastDeclare = null;
        await this.refreshPreview(serverUrl, stageId);
    },

    // --- keep mode: confirming types and declaring -------------------------------
    get typePicks(): Readonly<Record<string, string>> {
        return typePicks;
    },
    /** The type `source` will be declared with: the pick, else the suggestion, else null. */
    typeFor(source: string): string | null {
        const account = preview.value?.keep?.accounts.find((entry) => entry.source === source);
        return account === undefined ? (typePicks[source] ?? null) : keptTypeFor(account, typePicks);
    },
    setType(source: string, letter: string): void {
        typePicks = {...typePicks, [source]: letter};
        declareError = null;
    },
    get declaring(): boolean {
        return declaring;
    },
    get declareError(): string | null {
        return declareError;
    },
    get lastDeclare(): QbDeclareResult | null {
        return lastDeclare;
    },

    /** Declare every pending kept account with its type, then read the preview again: declared accounts drop off. */
    async declareKept(serverUrl: string, stageId: string): Promise<boolean> {
        const plan = preview.value?.keep;
        const body = plan == null ? null : keepDeclareBody(stageId, plan, typePicks);
        if (body === null) {
            declareError = "Pick a type for every account first.";
            return false;
        }
        return this.declare(serverUrl, stageId, body);
    },

    async declare(serverUrl: string, stageId: string, body: Parameters<LedgelineApi["qbJournalDeclare"]>[0]): Promise<boolean> {
        declaring = true;
        declareError = null;
        try {
            lastDeclare = decodeQbDeclareResult(await new LedgelineApi(serverUrl).qbJournalDeclare(body));
        } catch (error) {
            declareError = failureMessage(error);
            return false;
        } finally {
            declaring = false;
        }
        typePicks = {};
        await this.refreshPreview(serverUrl, stageId);
        return true;
    },

    // --- the Account List -----------------------------------------------------
    get listBusy(): boolean {
        return listBusy;
    },
    get listError(): string | null {
        return listError;
    },
    /** Hold `file` (QuickBooks' Account List) with the stage, then read the preview again with its types. */
    async uploadList(serverUrl: string, stageId: string, file: File): Promise<boolean> {
        listBusy = true;
        listError = null;
        try {
            const bytes = await file.arrayBuffer();
            await new LedgelineApi(serverUrl).qbJournalAccountList(stageId, headerFilename(file.name), bytes);
        } catch (error) {
            listError = failureMessage(error);
            return false;
        } finally {
            listBusy = false;
        }
        await this.refreshPreview(serverUrl, stageId);
        return true;
    },
    async removeList(serverUrl: string, stageId: string): Promise<void> {
        listBusy = true;
        listError = null;
        try {
            await new LedgelineApi(serverUrl).qbJournalRemoveAccountList(stageId);
        } catch (error) {
            listError = failureMessage(error);
            return;
        } finally {
            listBusy = false;
        }
        await this.refreshPreview(serverUrl, stageId);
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
        // Read afresh: a save is refused unless it names the file's current revision.
        await aliasStore.reload(serverUrl);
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
        // With an Account List held, the new accounts the aliases point at are
        // declared from it (accounts already declared are left alone). A
        // failure here is reported but the mappings stand.
        if (preview.value?.accountList != null) {
            const sources = edits.flatMap((edit) => (edit.kind === "append" ? [edit.pattern] : []));
            await this.declare(serverUrl, stageId, {stageId, mode: "rename", accounts: sources.map((source) => ({source}))});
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
            // The mode the preview on screen was built in, so the write names accounts the way the preview showed.
            ...(preview.value === null ? {} : {mode: preview.value.mode}),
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
