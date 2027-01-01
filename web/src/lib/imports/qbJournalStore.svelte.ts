// The whole-book import screen's data layer: QuickBooks, QIF and the other
// apps' exports.
//
// Shaped like `importStore.svelte.ts`: `createResource` for what the screen
// WAITS on (the preview, the commit), a plain dispatcher for what it PRESSES.
// Every decision lives in `bookMapping.ts`, `bookProblems.ts` and
// `qbJournalModel.ts`; this file wires, sequences and holds.
//
// # Nothing is written before Import
//
// What the user says about a name or a broken record is held here and goes
// with each request. The preview is asked for as if every suggestion were an
// answer (`suggested`), so its counts are those of importing now, and the
// commit names every account the screen shows. `commitStage` is the only write.

import {classify, type EditFailure} from "#lib/api/editFailure.js";
import {LedgelineApi, type QbDetailsBody, type QbEntriesBody, type QbJournalCommitBody, type QbMapping, type QbPreviewBody} from "#lib/api/native.js";
import {
    decodeFoundPage,
    decodeQbCommitResult,
    decodeQbEntries,
    decodeQbPreview,
    decodeQbProblemPage,
    decodeSimilarPage,
    decodeSortResult,
    decodeSourceExamples,
} from "#lib/api/nativeDecode.js";
import {
    answeredWith,
    counted,
    keptMapping,
    openChecks,
    mapRows,
    previewMapping,
    withoutAccount,
    writtenMapping,
    type Answer,
    type Answers,
    type MapRow,
} from "./bookMapping";
import {isTransfer} from "./bookSame";
import {problemRows, withListed, type ProblemRow} from "./bookProblems";
import {headerFilename, isInFlight} from "./importModel";
import {canFill} from "./bookFill";
import type {BookFix, FoundPage, QbCommitResult, QbNameMode, QbPreview, QbProblem, SimilarEntry, SourceExample} from "./importTypes";
import type {Transaction} from "#lib/domain/types.js";
import type {ReplayReport, StagedOverride, StagedRef, StagedSink, StagedTxn} from "./reviewTypes";
import {createStagedEdits} from "./stagedEdits.svelte";
import {keptTypeFor} from "./qbJournalModel";
import type {StagedRunKind} from "./stagedReview";
import {importAsking} from "#lib/reconcile/guard.svelte.js";
import {dataView, type DataView} from "#lib/stores/loadState.js";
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

export const preview = createResource<string, QbPreview>((serverUrl, stageId) => readPreview(serverUrl, stageId));

/** Keyed on the request body itself: the stage, and which changed rows are to be replaced. */
export const commit = createResource<QbJournalCommitBody, QbCommitResult>(async (serverUrl, body) => {
    const api = new LedgelineApi(serverUrl, {timeoutMs: QB_JOURNAL_COMMIT_TIMEOUT_MS});
    return decodeQbCommitResult(await importAsking((intoReconciled) => api.qbJournalCommit({...body, ...intoReconciled})));
});

/** Which stage `preview` was last asked to load — so `ensurePreview` fetches once per stage, not once per render. */
let previewKey = $state<string | null>(null);

/** What the user said each name is. */
let answers = $state.raw<Answers>({});
/** The names that have needed a look since the file was opened: they stay in their place once answered. */
let asked = $state.raw<ReadonlySet<string>>(new Set());
/** The ones whose answer was taken back since the preview was read. */
let reopened = $state.raw<ReadonlySet<string>>(new Set());
/** The names the file held when it was last read, or null before then. */
let known: ReadonlySet<string> | null = null;
/** The engine refused the answers as they stand, and why. */
let answerError = $state<string | null>(null);
/** Answers the preview on screen doesn't have yet. */
let checking = $state(false);
let checkTimer: ReturnType<typeof setTimeout> | null = null;
/** The newest check of the answers; an older one's result is dropped. */
let checkRun = 0;
let checked: Promise<void> = Promise.resolve();
/** Lets go of whoever waits for `checked`, when its check is dropped before it began. */
let releaseCheck: () => void = () => {};

/** Corrections to records that can't be read, by the problem's id. */
let fixes = $state.raw<ReadonlyMap<string, BookFix>>(new Map());
/** The ones the user is content to leave out. */
let skipped = $state.raw<ReadonlySet<string>>(new Set());
/** Every such record since the file was opened, in file order. */
let seenProblems = $state.raw<readonly QbProblem[]>([]);

/** Whether an account's reconciled total matches the user's last statement, by account, as they said. */
let statementAnswers = $state.raw<Readonly<Record<string, boolean>>>({});

/** Entries that use a name, by name, from the file as it was last read. */
let examples = $state.raw<Readonly<Record<string, readonly SourceExample[] | "loading" | "failed">>>({});

/** The file is being read again, and what came of the last time. */
let rereading = $state(false);
let rereadError = $state<string | null>(null);
let rereadNote = $state<string | null>(null);

/** Keep mode: the type picked for each pending account, by export name. Unpicked rows use the suggestion. */
let typePicks = $state<Record<string, string>>({});

/** The Account List upload. */
let listBusy = $state(false);
let listError = $state<string | null>(null);

/** `Import` was pressed and waits for the answers to be checked. */
let starting = $state(false);
/** `Import` was pressed, so a commit exists or is running. */
let commitRequested = $state(false);
/** The user's choices as the last write had them: null before one, and once the file was replaced. */
let writtenChoices = $state.raw<readonly unknown[] | null>(null);
/** Each is replaced, never changed, when the user chooses again. */
const choicesNow = (): readonly unknown[] => [requestedMode, answers, typePicks, fixes, skipped, statementAnswers, addPicks, fillPick];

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

/** The first entries as they would be written, for the preview they were read against. */
let sample = $state.raw<{built: QbPreview; entries: readonly StagedTxn[] | "failed"} | null>(null);

/** Whether to fill in what the entries imported before are missing, as the user said; null while they haven't. */
let fillPick = $state<boolean | null>(null);
/** Until they do: whether the file had nothing new when it was first read. Correcting a record later doesn't change it. */
let fillAtFirst = $state<boolean | null>(null);
/** The entries that are missing something, and those with something else there, for the preview they were read against. */
let found = $state.raw<{built: QbPreview; added: FoundPage | "failed" | null; kept: FoundPage | "failed" | null} | null>(null);
/** The same page is never asked for twice at once. */
let foundReading: {built: QbPreview; kept: boolean} | null = null;

/** The new entries that look like ones held already, for the preview they were read against. */
let similar = $state.raw<{built: QbPreview; entries: readonly SimilarEntry[] | "failed"} | null>(null);
/** The preview they are being read for: never twice at once. */
let similarReading: {built: QbPreview; done: Promise<void>} | null = null;
/** The ones the user ticked or cleared, by `pairKeys`: whether they are added. */
let addPicks = $state.raw<ReadonlyMap<string, boolean>>(new Map());
const similarKeys = $derived(similar === null || similar.entries === "failed" ? null : pairKeys(similar.entries));
/** What `addPicks` calls one of `similar`. */
const pickKey = (entry: SimilarEntry): string => similarKeys?.get(entry) ?? "";
/** Import was pressed, and stopped: the list has an entry that wasn't in it then. */
let sameMoved = $state(false);

/** How many entries one page of a list holds. */
const FOUND_PAGE = 100;

/** How many entries What will be written shows. */
const SAMPLE_ENTRIES = 6;

/** How long after an answer the preview is asked again: long enough that a held key asks once. */
const CHECK_DELAY_MS = 120;

/** Forget the check that is waiting to begin, if one is. */
function dropCheck(): void {
    if (checkTimer !== null) clearTimeout(checkTimer);
    checkTimer = null;
    releaseCheck();
}

/** Let `work` answer for the answers so far, in place of a check that is waiting or running: `settled` waits for it. */
async function inPlaceOfCheck(work: () => Promise<void>): Promise<void> {
    checkRun += 1;
    const run = checkRun;
    dropCheck();
    checking = true;
    const done = work().finally(() => {
        if (run === checkRun) checking = false;
    });
    checked = done.catch(() => {});
    await done;
}

/** The parts of a request that say what the user answered. Empty parts are left out. */
function answered(mapping: QbMapping): Pick<QbPreviewBody, "mapping" | "fixes"> {
    const corrections = [...fixes.values()];
    return {...(Object.keys(mapping).length === 0 ? {} : {mapping}), ...(corrections.length === 0 ? {} : {fixes: corrections})};
}

/** Where every name goes, as `built` and the answers have it. */
function mappingFor(built: QbPreview): QbMapping {
    return built.keep === null ? writtenMapping(built.sources, answers) : keptMapping(built.keep, typePicks);
}

/** The preview for the answers so far. */
async function readPreview(serverUrl: string, stageId: string, said: Answers = answers): Promise<QbPreview> {
    const mode = requestedMode === null ? {} : {mode: requestedMode};
    const last = preview.query === stageId ? preview.value : null;
    // Each mode's answers are its own: a kept name is not where a renamed one goes.
    const mapping = (requestedMode ?? last?.mode) !== "keep" ? previewMapping(said, known) : last?.keep == null ? {} : keptMapping(last.keep, typePicks);
    return decodeQbPreview(await new LedgelineApi(serverUrl).qbJournalPreview(stageId, {...mode, ...answered(mapping), suggested: true}));
}

/** Take note of what `fresh` asks about, so it keeps its place on the screen once it is answered. */
function adopt(fresh: QbPreview | null): void {
    if (fresh === null) return;
    reopened = new Set();
    fillAtFirst ??= fresh.idMatches === null ? null : fresh.idMatches.new === leftOutAtFirst(fresh);
    // Keeping the names lists none of them to answer for.
    if (fresh.keep === null) known = new Set(fresh.sources.map((source) => source.name));
    const checks = fresh.sources.filter((source) => source.group === "check" && !asked.has(source.name));
    if (checks.length > 0) asked = new Set([...asked, ...checks.map((source) => source.name)]);
    seenProblems = withListed(seenProblems, fresh.problems);
}

/** The most entries one request may ask for. */
const ENTRIES_PAGE = 1000;

/** Every entry of `built` that `wanted` names, read a page at a time. */
async function readEntries(serverUrl: string, built: QbPreview, wanted: Pick<QbEntriesBody, "show" | "ids">): Promise<StagedTxn[]> {
    const api = new LedgelineApi(serverUrl);
    const read: StagedTxn[] = [];
    for (;;) {
        const body: QbEntriesBody = {mode: built.mode, ...answered(mappingFor(built)), ...wanted, offset: read.length, limit: ENTRIES_PAGE};
        const page = decodeQbEntries(await api.qbJournalEntries(built.stageId, body));
        read.push(...page.entries);
        if (page.entries.length === 0 || read.length >= page.total) return read;
    }
}

/** The problems read past the preview's own first page. */
let morePages = $state.raw<readonly QbProblem[]>([]);

/** Every record the engine says can't be read, as far as they have been listed. The later pages are of the file with no corrections. */
function listedProblems(): readonly QbProblem[] {
    return [...(preview.value?.problems ?? []), ...morePages.filter((problem) => !fixes.has(problem.id))];
}

/** Ask about the answers as check number `run`, unless a later one has taken over. */
async function readAnswers(serverUrl: string, stageId: string, run: number): Promise<void> {
    checkTimer = null;
    try {
        const fresh = await readPreview(serverUrl, stageId);
        if (run !== checkRun || preview.query !== stageId) return;
        await preview.run(() => Promise.resolve({query: stageId, value: fresh}));
        await afterRebuild(serverUrl, stageId);
    } catch (error) {
        if (run === checkRun) answerError = failureMessage(error);
    } finally {
        if (run === checkRun) checking = false;
    }
}

/** What reading the file again changed. */
function rereadWords(before: QbPreview, after: QbPreview): string {
    const now = after.problemCount === 0 ? "Every record can be read." : `${counted(after.problemCount, "record")} still can't be read.`;
    const more = after.transactionCount - before.transactionCount;
    const change =
        more === 0 ? "The same number of transactions as before" : `${counted(Math.abs(more), "transaction")} ${more > 0 ? "more" : "fewer"} than before`;
    return `Read again. ${change}. ${now}`;
}

/** After the preview was rebuilt for `stageId`: carry the held review edits and row choices over to it. */
async function afterRebuild(serverUrl: string, stageId: string): Promise<void> {
    const fresh = preview.value;
    if (fresh === null || preview.query !== stageId) return;
    adopt(fresh);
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
    answers = {};
    asked = new Set();
    reopened = new Set();
    known = null;
    answerError = null;
    checking = false;
    checkRun += 1;
    dropCheck();
    fixes = new Map();
    skipped = new Set();
    seenProblems = [];
    statementAnswers = {};
    examples = {};
    rereading = false;
    rereadError = null;
    rereadNote = null;
    morePages = [];
    listBusy = false;
    listError = null;
    commitRequested = false;
    writtenChoices = null;
    updateIds = new Set();
    sortingJournalId = null;
    sortMoved = {};
    sortErrors = {};
    edits.clear();
    lastReplay = null;
    reviewLoading = false;
    reviewError = null;
    exportTxns = null;
    sample = null;
    fillPick = null;
    fillAtFirst = null;
    found = null;
    similar = null;
    addPicks = new Map();
    sameMoved = false;
}

/** Every new entry of `built` that looks like one held already. */
async function readSimilar(serverUrl: string, built: QbPreview): Promise<readonly SimilarEntry[]> {
    const api = new LedgelineApi(serverUrl);
    const read: SimilarEntry[] = [];
    for (;;) {
        const body = {mode: built.mode, ...answered(mappingFor(built)), offset: read.length, limit: ENTRIES_PAGE};
        const page = decodeSimilarPage(await api.qbJournalSimilar(built.stageId, body));
        read.push(...page.entries);
        if (read.length >= page.total) return read;
        if (page.entries.length === 0) throw new Error("The list ended early.");
    }
}

/** How many new entries aren't added until the user has said anything. */
const leftOutAtFirst = (built: QbPreview): number => built.arrival?.transactions.matched ?? built.similar;

/**
 * What makes each line of the list the same line in a later one. Not the place
 * of the journal's entry, which moves: lines that are alike are told apart by
 * their order.
 */
function pairKeys(entries: readonly SimilarEntry[]): ReadonlyMap<SimilarEntry, string> {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- never leaves this call
    const count = new Map<string, number>();
    return new Map(
        entries.map((entry) => {
            const {id, existing} = entry;
            const key = JSON.stringify([id, existing.date, existing.description, existing.amount]);
            const n = count.get(key) ?? 0;
            count.set(key, n + 1);
            return [entry, `${key}${n}`] as const;
        })
    );
}

/** Whether the user has seen, in `shown`, every entry of the list there is now. */
async function hasSeenSame(serverUrl: string, shown: readonly SimilarEntry[] | "failed" | null): Promise<boolean> {
    if ((preview.value?.similar ?? 0) === 0) return true;
    await qbJournalStore.loadSimilar(serverUrl);
    const now = qbJournalStore.similar;
    if (now === null || now === "failed" || shown === null || shown === "failed") return false;
    const seen = new Set(pairKeys(shown).values());
    return [...pairKeys(now).values()].every((key) => seen.has(key));
}

/** Write what the preview on screen shows, with everything the user decided about it. */
async function writeStage(serverUrl: string, stageId: string): Promise<void> {
    const built = preview.value;
    if (preview.status === "error" || (built !== null && (built.unmappedAccounts.length > 0 || answerError !== null))) return;
    commitRequested = true;
    sortMoved = {};
    sortErrors = {};
    const overrides = edits.qbOverrides();
    const journalEdits = edits.journalEdits;
    const chosen = [...updateIds];
    const same = qbJournalStore.leftOutAsSame.map(({id, existing}) => ({id, index: existing.index}));
    const body: QbJournalCommitBody = {
        stageId,
        // The mode the preview on screen was built in, so the write names accounts the way the preview showed.
        ...(built === null ? {} : {mode: built.mode, ...answered(mappingFor(built))}),
        // Only when some row takes the export's, so a commit that keeps every row is the body it always was.
        ...(chosen.length === 0 ? {} : {updateIds: chosen}),
        // Only when there are some, so a commit without review is the body it always was.
        ...(overrides.length === 0 ? {} : {overrides}),
        ...(journalEdits.length === 0 ? {} : {journalEdits: [...journalEdits]}),
        ...(qbJournalStore.filling ? {fillDetails: true} : {}),
        ...(same.length === 0 ? {} : {same}),
    };
    const choices = choicesNow();
    const {generation} = followed ?? {};
    await commit.load(serverUrl, body);
    // Another file is open by now: what is held is about that one.
    if (previewKey !== null && previewKey !== stageId) return;
    if (commit.error === null && commit.query === body) {
        edits.clear();
        updateIds = new Set();
        writtenChoices = choices;
        // The write moved the journal on: the conflicts (and their indices) are re-read.
        const written = commit.value;
        if (written !== null && (written.imported + written.updated + written.journalEdited + written.same > 0 || canFill(written.filled)))
            await qbJournalStore.refreshPreviewQuietly(serverUrl, stageId);
    } else if (commit.error !== null && classify(commit.error).kind === "conflict" && (overrides.length > 0 || chosen.length > 0 || body.same !== undefined)) {
        // An override, a row choice or the list of entries held already went
        // stale: rebuild the preview and replay against it (a choice for a row
        // that no longer conflicts drops).
        await qbJournalStore.refreshPreview(serverUrl, stageId);
    } else if (followed?.generation !== generation) {
        // The journal moved on while nothing was written.
        await qbJournalStore.refreshPreviewQuietly(serverUrl, stageId);
    }
}

/* eslint-disable svelte/prefer-svelte-reactivity -- `updateIds` is an immutable
   snapshot replaced wholesale (`$state.raw`), never mutated in place. */
export const qbJournalStore = {
    // --- preview ------------------------------------------------------------
    /** The preview of the stage asked for: never the one before it, whose names the answers aren't about. */
    get preview(): QbPreview | null {
        return preview.query === previewKey ? preview.value : null;
    },
    get previewView(): DataView {
        return dataView(preview.status, this.preview !== null);
    },
    get previewError(): Error | null {
        return preview.error;
    },

    /** Load the preview for `stageId`, once per stage — the panel's own mount hook. */
    async ensurePreview(serverUrl: string, stageId: string): Promise<void> {
        if (previewKey === stageId) return;
        previewKey = stageId;
        resetForNewStage();
        await inPlaceOfCheck(async () => {
            await preview.load(serverUrl, stageId);
            if (preview.query === stageId) adopt(preview.value);
        });
    },

    /** Re-fetch the SAME stage's preview unconditionally — after a mapping save, or a Retry. */
    async refreshPreview(serverUrl: string, stageId: string): Promise<void> {
        await inPlaceOfCheck(async () => {
            await preview.load(serverUrl, stageId);
            await afterRebuild(serverUrl, stageId);
        });
    },

    /**
     * `refreshPreview` for a re-read nobody asked for: a failure leaves the
     * preview on screen as it was rather than replacing the panel with an
     * error. Its indices may then be stale, which Open in journal checks.
     */
    async refreshPreviewQuietly(serverUrl: string, stageId: string): Promise<void> {
        for (;;) {
            await this.settled();
            const [run, before] = [checkRun, preview.value];
            let fresh: QbPreview;
            try {
                fresh = await readPreview(serverUrl, stageId);
            } catch {
                return;
            }
            if (previewKey !== null && previewKey !== stageId) return;
            // An answer given meanwhile isn't in it: ask again, with that.
            if (run !== checkRun || preview.value !== before) continue;
            await preview.run(() => Promise.resolve({query: stageId, value: fresh}));
            await afterRebuild(serverUrl, stageId);
            return;
        }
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
        // A write reads the preview again itself. One being read now may be of the journal as it was, so that one is waited for.
        if (isInFlight(commit.status)) return;
        await this.settled();
        if (preview.query !== stageId || preview.value === null) return;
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
    /** The first entries as they would be written, or null until `loadSample` has read them. The last ones stay while they are read again. */
    get sampleEntries(): readonly StagedTxn[] | "failed" | null {
        return sample?.entries ?? null;
    },
    async loadSample(serverUrl: string): Promise<void> {
        const built = preview.value;
        if (built === null || (sample?.built === built && sample.entries !== "failed")) return;
        if (sample?.entries === "failed") sample = null;
        const body: QbEntriesBody = {mode: built.mode, ...answered(mappingFor(built)), show: "added", offset: 0, limit: SAMPLE_ENTRIES};
        const entries = await new LedgelineApi(serverUrl)
            .qbJournalEntries(built.stageId, body)
            .then((page) => decodeQbEntries(page).entries)
            .catch(() => "failed" as const);
        if (preview.value === built) sample = {built, entries};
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
        if ((requestedMode ?? preview.value?.mode) === mode) return;
        requestedMode = mode;
        typePicks = {};
        answerError = null;
        await this.refreshPreview(serverUrl, stageId);
    },

    // --- what each name is ------------------------------------------------------
    /** Every name with where it goes, a parent before what is under it. */
    get rows(): readonly MapRow[] {
        return mapRows(preview.value?.sources ?? [], answers, asked, reopened);
    },
    get answers(): Answers {
        return answers;
    },
    /** Why the engine refused the answers as they stand, or null. */
    get answerError(): string | null {
        return answerError;
    },
    /** The counts on screen are from before the latest answer. */
    get checking(): boolean {
        return checking;
    },
    /** Say what `names` are. A new kind asks the engine for an account again, unless one is given with it. */
    answer(serverUrl: string, stageId: string, names: readonly string[], answer: Answer): void {
        answers = answeredWith(answers, preview.value?.sources ?? [], names, answer);
        this.check(serverUrl, stageId);
    },
    /** Take the answers for `names` back: the suggestion is asked about again. */
    unanswer(serverUrl: string, stageId: string, names: readonly string[]): void {
        const taken = new Set(names);
        answers = Object.fromEntries(Object.entries(answers).filter(([name]) => !taken.has(name)));
        reopened = new Set([...reopened, ...names]);
        this.check(serverUrl, stageId);
    },
    /**
     * Ask the engine about the answers, shortly: a run of answers asks once.
     * The screen has them already. What comes back is the counts, and an
     * account for each name that was only given a kind.
     */
    check(serverUrl: string, stageId: string): void {
        answerError = null;
        checking = true;
        checkRun += 1;
        const run = checkRun;
        dropCheck();
        checked = new Promise((settled) => {
            releaseCheck = settled;
            checkTimer = setTimeout(() => void readAnswers(serverUrl, stageId, run).finally(settled), CHECK_DELAY_MS);
        });
    },
    /** Once the preview has every answer. */
    async settled(): Promise<void> {
        for (let seen = -1; seen !== checkRun;) {
            seen = checkRun;
            await checked;
        }
    },
    examplesFor(name: string): readonly SourceExample[] | "loading" | "failed" | null {
        return examples[name] ?? null;
    },
    /** Read a few entries that use `name`, once for each reading of the file. */
    async loadExamples(serverUrl: string, stageId: string, name: string): Promise<void> {
        const held = examples[name];
        if (held !== undefined && held !== "failed") return;
        examples = {...examples, [name]: "loading"};
        const found = await new LedgelineApi(serverUrl)
            .qbJournalExamples(stageId, name)
            .then(decodeSourceExamples)
            .catch(() => "failed" as const);
        if (previewKey === stageId) examples = {...examples, [name]: found};
    },

    // --- the user's own statement ---------------------------------------------
    /** Whether the reconciled total of `account` matches the last statement, as the user said; null while they haven't. */
    matchesStatement(account: string): boolean | null {
        return statementAnswers[account] ?? null;
    },
    setMatchesStatement(account: string, matches: boolean): void {
        statementAnswers = {...statementAnswers, [account]: matches};
    },

    // --- records that can't be read ---------------------------------------------
    get problems(): readonly ProblemRow[] {
        const listed = listedProblems();
        return problemRows(withListed(seenProblems, listed), listed, fixes, skipped);
    },
    /** How many there are beyond the ones listed. */
    get unlistedProblems(): number {
        const {problemCount} = preview.value ?? {problemCount: 0};
        return Math.max(0, problemCount - this.problems.filter((row) => row.state !== "fixed").length);
    },
    /** What the record should have said. */
    fix(serverUrl: string, stageId: string, fix: BookFix): void {
        // A record with two faults is corrected one at a time.
        fixes = new Map([...fixes, [fix.id, {...fixes.get(fix.id), ...fix}]]);
        this.check(serverUrl, stageId);
    },
    /** Back to what the file says, and to asking. */
    reopenProblem(serverUrl: string, stageId: string, id: string): void {
        if (fixes.has(id)) {
            fixes = new Map([...fixes].filter(([held]) => held !== id));
            this.check(serverUrl, stageId);
        }
        skipped = new Set([...skipped].filter((held) => held !== id));
    },
    /** Content to leave these out. It changes nothing that is written: a record that can't be read never is. */
    skipProblems(ids: readonly string[]): void {
        skipped = new Set([...skipped, ...ids]);
    },
    /** List the next page of them. */
    async moreProblems(serverUrl: string, stageId: string): Promise<void> {
        // The page is of the file as it is, with no corrections: every one seen so far is ahead of it.
        const page = await new LedgelineApi(serverUrl)
            .qbJournalProblems(stageId, seenProblems.length)
            .then(decodeQbProblemPage)
            .catch(() => null);
        if (page === null || previewKey !== stageId) return;
        morePages = [...morePages, ...page.problems];
        seenProblems = withListed(seenProblems, page.problems);
    },

    /** Every record the import leaves out, or null when they can't be read. */
    async everyProblem(serverUrl: string, stageId: string): Promise<readonly QbProblem[] | null> {
        const api = new LedgelineApi(serverUrl);
        const read: QbProblem[] = [];
        try {
            for (;;) {
                const page = decodeQbProblemPage(await api.qbJournalProblems(stageId, read.length));
                read.push(...page.problems);
                if (page.problems.length === 0 || read.length >= page.problemCount) break;
            }
        } catch {
            return null;
        }
        const corrected = new Set(this.problems.flatMap((row) => (row.state === "fixed" ? [row.problem.id] : [])));
        return read.filter((problem) => !corrected.has(problem.id));
    },

    // --- reading the file again -------------------------------------------------
    get rereading(): boolean {
        return rereading;
    },
    get rereadError(): string | null {
        return rereadError;
    },
    get rereadNote(): string | null {
        return rereadNote;
    },
    /**
     * Read `file` in place of the one the stage holds: the same one after it
     * was corrected. Every answer and correction stays. False when the browser
     * won't read it (one that changed after it was picked has to be picked
     * again) or the engine refuses it, and then the stage keeps what it had.
     */
    async reread(serverUrl: string, stageId: string, file: File): Promise<"read" | "changed" | "refused"> {
        rereadError = null;
        rereadNote = null;
        let bytes: ArrayBuffer;
        try {
            bytes = await file.arrayBuffer();
        } catch {
            return "changed";
        }
        rereading = true;
        const before = preview.value;
        let taken = false;
        try {
            await new LedgelineApi(serverUrl).qbJournalReread(stageId, headerFilename(file.name), bytes);
            taken = true;
            writtenChoices = null;
            examples = {};
            morePages = [];
            seenProblems = seenProblems.filter((problem) => fixes.has(problem.id));
            // Answers can name what the file no longer has, which the engine refuses: first ask what it has.
            const names = await readPreview(serverUrl, stageId, {});
            known = new Set(names.sources.map((source) => source.name));
            await this.refreshPreview(serverUrl, stageId);
        } catch (error) {
            rereadError = failureMessage(error);
            // The engine has the new file and the screen shows the old one: nothing is imported until that is read.
            if (taken) this.check(serverUrl, stageId);
            return "refused";
        } finally {
            rereading = false;
        }
        if (before !== null && preview.value !== null) rereadNote = rereadWords(before, preview.value);
        return "read";
    },

    // --- keep mode: confirming types ----------------------------------------------
    get typePicks(): Readonly<Record<string, string>> {
        return typePicks;
    },
    /** The type `source` will be declared with: the pick, else the suggestion, else null. */
    typeFor(source: string): string | null {
        const account = preview.value?.keep?.accounts.find((entry) => entry.source === source);
        return account === undefined ? (typePicks[source] ?? null) : keptTypeFor(account, typePicks);
    },
    setType(serverUrl: string, stageId: string, source: string, letter: string): void {
        typePicks = {...typePicks, [source]: letter};
        this.check(serverUrl, stageId);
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

    // --- filling in what entries imported before are missing --------------------
    /**
     * Whether Import fills it in too. When the file has nothing new it is all
     * that Import could do, so it is on until the user says otherwise.
     */
    get filling(): boolean {
        const built = this.preview;
        return canFill(built?.fill ?? null) && (fillPick ?? fillAtFirst ?? false);
    },
    /** What is recorded of what the file says is reconciled, on the import as it stands. */
    get marks(): Pick<QbPreview, "reconciled" | "reconciledNotes"> {
        const built = this.preview;
        return (this.filling ? built?.fill : built) ?? {reconciled: [], reconciledNotes: []};
    },
    setFilling(fill: boolean): void {
        fillPick = fill;
    },
    /** The entries that gain something, as far as they are read. */
    get foundAdded(): FoundPage | "failed" | null {
        return found?.built === preview.value ? (found?.added ?? null) : null;
    },
    /** The entries with something else where the file has something. */
    get foundKept(): FoundPage | "failed" | null {
        return found?.built === preview.value ? (found?.kept ?? null) : null;
    },
    /** Read the next page of either. */
    async loadFound(serverUrl: string, kept: boolean): Promise<void> {
        const built = preview.value;
        if (built === null || (foundReading?.built === built && foundReading.kept === kept)) return;
        const reading = {built, kept};
        foundReading = reading;
        const held = kept ? this.foundKept : this.foundAdded;
        const before = held === "failed" || held === null ? [] : held.entries;
        const body: QbDetailsBody = {
            mode: built.mode,
            ...answered(mappingFor(built)),
            ...(kept ? {kept} : {}),
            offset: before.length,
            limit: FOUND_PAGE,
        };
        const page = await new LedgelineApi(serverUrl)
            .qbJournalDetails(built.stageId, body)
            .then(decodeFoundPage)
            .then((next) => ({...next, entries: [...before, ...next.entries]}))
            .catch(() => "failed" as const);
        if (foundReading === reading) foundReading = null;
        if (preview.value !== built) return;
        const others = found?.built === built ? found : {built, added: null, kept: null};
        found = {...others, ...(kept ? {kept: page} : {added: page})};
    },

    // --- new entries that are probably held already ------------------------------
    /** The entries and what they look like, once all of them are read. */
    get similar(): readonly SimilarEntry[] | "failed" | null {
        return similar !== null && similar.built === preview.value ? similar.entries : null;
    },
    /** The ones Import leaves out. */
    get leftOutAsSame(): readonly SimilarEntry[] {
        const list = this.similar;
        return list === null || list === "failed" ? [] : list.filter((entry) => !this.isAddedAnyway(entry));
    },
    /** How many new entries aren't added, because the journal has them. */
    get sameCount(): number {
        if (!Array.isArray(this.similar)) return this.preview === null ? 0 : leftOutAtFirst(this.preview);
        return new Set(this.leftOutAsSame.filter(({replaces}) => !replaces).map(({id}) => id)).size;
    },
    /** How many of those are matched to an entry from somewhere else, rather than joined with a transfer's other side. */
    get matchedCount(): number {
        return Array.isArray(this.similar) ? this.leftOutAsSame.filter((entry) => !isTransfer(entry)).length : this.sameCount;
    },
    /** There are some that the user hasn't been shown, so nothing can be imported yet. */
    get sameUnread(): boolean {
        return (this.preview?.similar ?? 0) > 0 && !Array.isArray(this.similar);
    },
    /** Import stopped because the list has changed since it was pressed. */
    get sameMoved(): boolean {
        return sameMoved;
    },
    /** Changed in the review, so the user wants it. */
    isReviewed(id: string): boolean {
        return edits.overrideFor({kind: "qb", id}) !== null;
    },
    /** Whether the user says so, or else what the engine does by itself. */
    isAddedAnyway(entry: SimilarEntry): boolean {
        return this.isReviewed(entry.id) || (addPicks.get(pickKey(entry)) ?? !entry.leftOut);
    },
    /** The user's answers aren't what the engine does by itself. */
    get isSameChanged(): boolean {
        return Array.isArray(this.similar) && this.similar.some((entry) => this.isAddedAnyway(entry) === entry.leftOut);
    },
    /** Whether to add it: it is another transaction. */
    setAddedAnyway(entry: SimilarEntry, add: boolean): void {
        addPicks = new Map([...addPicks, [pickKey(entry), add]]);
    },
    /** Read them for the preview on screen, unless they have been. */
    async loadSimilar(serverUrl: string): Promise<void> {
        const built = preview.value;
        if (built === null || Array.isArray(this.similar)) return;
        if (similarReading?.built === built) return similarReading.done;
        const read = async (): Promise<void> => {
            const entries = await readSimilar(serverUrl, built).catch(() => "failed" as const);
            if (similarReading?.built === built) similarReading = null;
            if (preview.value === built) similar = {built, entries};
        };
        const done = read();
        similarReading = {built, done};
        return done;
    },

    // --- commit ---------------------------------------------------------------
    get commitRequested(): boolean {
        return commitRequested;
    },
    /** The user went back after a write, and chose something else. */
    get changedSinceWrite(): boolean {
        return updateIds.size > 0 || writtenChoices === null || choicesNow().some((choice, at) => choice !== writtenChoices?.[at]);
    },
    get commitResult(): QbCommitResult | null {
        return commit.value;
    },
    get commitView(): DataView {
        return commit.view;
    },
    get commitError(): Error | null {
        return commit.error;
    },
    /** The write is running right now — the one thing the Import button must not be pressed twice during. */
    get committing(): boolean {
        return starting || isInFlight(commit.status);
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

    /** The names still to look at, and the ones with no account, which block the import. */
    get open(): number {
        return openChecks(this.rows).length;
    },
    get missing(): readonly MapRow[] {
        return withoutAccount(this.rows);
    },

    /**
     * Write the import: THE commit call, and the only one. It waits for the
     * latest answers to be checked, and does nothing when a name still has no
     * account. A second press before the first is done is none.
     */
    async commitStage(serverUrl: string, stageId: string): Promise<void> {
        if (this.committing || this.sameUnread) return;
        starting = true;
        sameMoved = false;
        const shown = this.similar;
        try {
            // The last check may only have failed to get through.
            if (answerError !== null) this.check(serverUrl, stageId);
            await this.settled();
            if (!(await hasSeenSame(serverUrl, shown))) {
                sameMoved = true;
                return;
            }
        } finally {
            starting = false;
        }
        // From here to the end of the write, `commit` itself says that it is under way.
        if (previewKey === null || previewKey === stageId) await writeStage(serverUrl, stageId);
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
