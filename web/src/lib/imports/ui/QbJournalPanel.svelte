<script lang="ts">
    // The whole-book import screen: QuickBooks, QIF and every other app's
    // export of all its accounts at once. No CSV, no rules file, no dry run:
    // the names in the file are matched to accounts, and one Import writes.
    //
    // Mounted INSTEAD OF `StagedPanel`/`DryRunPanel`/`ResultPanel` when the
    // engine says the staged file is such an export (`isBookImportStage`).
    //
    // From top to bottom: what the file holds, whether all of it will arrive,
    // where everything goes (`BookMap`, or `QbKeepAccounts` when QuickBooks'
    // own names are kept), the first entries as they will be written, and the
    // Import bar. Nothing is written before that is pressed. Afterwards
    // `BookResult` takes the page's place. The decisions are tested functions
    // in `bookMapping.ts`, `bookProblems.ts`, `bookArrival.ts` and
    // `qbJournalModel.ts`.
    //
    // Categorize and Review All open the overlay over the built
    // transactions, as the CSV dry run does. Its saves are held, and ride on
    // the Import. There is no "Remember as a rule" here: a name maps a whole
    // account, so there is no payee rule to write.
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import {ChangeCancelled} from "#lib/api/editFailure.js";
    import {reviewLaunch} from "#lib/review/ui/launch.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {untrack} from "svelte";
    import type {ConflictChoices} from "../conflictModel";
    import {
        bookChangedIn,
        bookExportTitle,
        bookSourceLabel,
        canCommitQbJournal,
        commitBlockedHint,
        dateFormatNotice,
        guessedAccounts,
        guessedNote,
        keepHasWork,
        QB_JOURNAL_FORMAT,
        qbIdMatchesSummary,
    } from "../qbJournalModel";
    import {qbJournalStore} from "../qbJournalStore.svelte";
    import {entryRunCounts, stagedRunItems, type StagedRunKind} from "../stagedReview";
    import {hint} from "#ui/keys/hint.svelte.js";
    import ArrivalCount from "./ArrivalCount.svelte";
    import BookMap from "./BookMap.svelte";
    import BookResult from "./BookResult.svelte";
    import BookSample from "./BookSample.svelte";
    import FillDetails from "./FillDetails.svelte";
    import SameEntries from "./SameEntries.svelte";
    import RereadButton from "./RereadButton.svelte";
    import ConflictList from "./ConflictList.svelte";
    import QbAccountListInput from "./QbAccountListInput.svelte";
    import QbKeepAccounts from "./QbKeepAccounts.svelte";
    import QbNameModeSwitch from "./QbNameModeSwitch.svelte";
    import {appWords, bookSummary, compareWords, counted, heldAlready, importNote} from "../bookMapping";
    import {canFill, importLabel} from "../bookFill";
    import {withMatched} from "../bookArrival";
    import {notImportedWords} from "../bookProblems";
    import type {QbCommitResult, QbNameMode} from "../importTypes";
    import StagedEditsNote from "./StagedEditsNote.svelte";
    import StagedReviewButtons from "./StagedReviewButtons.svelte";
    import {reveal, revealArm} from "#ui/ui/reveal.js";

    let {
        stageId,
        format = QB_JOURNAL_FORMAT,
        filename = null,
        accountNames,
    }: {
        stageId: string;
        /** The stage's `format`: which source this is, before the preview has said so too. */
        format?: string;
        /** The file's own name. */
        filename?: string | null;
        accountNames: string[];
    } = $props();

    const title = $derived(bookExportTitle(format));
    const sourceLabel = $derived(bookSourceLabel(format));
    const app = $derived(appWords(format, sourceLabel));

    /** The result the user went back from, to see the names again. */
    let dismissed = $state.raw<QbCommitResult | null>(null);
    const result = $derived(qbJournalStore.commitRequested && qbJournalStore.commitError === null ? qbJournalStore.commitResult : null);
    const showResult = $derived(result !== null && !qbJournalStore.committing && result !== dismissed);

    // Once for each stage and engine. Untracked: `ensurePreview` reads and writes
    // which stage is on screen, and an effect that did both would feed itself.
    $effect(() => {
        const url = settings.serverUrl;
        const stage = stageId;
        if (url !== null) untrack(() => void qbJournalStore.ensurePreview(url, stage));
    });

    // The conflicts name journal transactions by index, good only for the
    // generation they were computed against: when the journal moves on (an
    // edit anywhere, an outside change), the preview is read again.
    $effect(() => {
        const generation = journal.generation;
        const url = settings.serverUrl;
        if (url !== null) untrack(() => void qbJournalStore.followJournal(url, stageId, generation));
    });

    /** The per-row Keep mine / Use the export's, held by the store and sent with Import. */
    const choices: ConflictChoices = {
        isUpdating: (id) => qbJournalStore.isUpdating(id),
        set: (id, use) => qbJournalStore.setUpdate(id, use),
        setAll: (use) => qbJournalStore.setUpdateAll(use),
        get disabled() {
            return qbJournalStore.committing;
        },
    };

    /** Read the export's own version of the conflicts, for Show whole transactions. */
    function readExportTxns(ids: readonly string[]): void {
        const url = settings.serverUrl;
        if (url !== null) void qbJournalStore.loadExportTxns(url, ids);
    }

    function rereadPreview(): void {
        const url = settings.serverUrl;
        if (url !== null) void qbJournalStore.refreshPreviewQuietly(url, stageId);
    }

    /**
     * The host's reveal arm (`NewTransactionsPanel`), armed by every press here
     * too: coming back to a QuickBooks stage that was already on screen brings a
     * fresh, disarmed arm, and the Import after it must still be shown.
     */
    const arm = revealArm();

    function retryPreview(): void {
        arm?.arm();
        const url = settings.serverUrl;
        if (url !== null) void qbJournalStore.refreshPreview(url, stageId);
    }

    function setMode(mode: QbNameMode): void {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        void qbJournalStore.setMode(url, stageId, mode);
    }

    function addList(file: File): void {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        void qbJournalStore.uploadList(url, stageId, file);
    }

    function removeList(): void {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        void qbJournalStore.removeList(url, stageId);
    }

    /** Import was pressed: the one place this screen writes from. */
    async function commit(): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        await qbJournalStore.commitStage(url, stageId);
    }

    async function review(kind: StagedRunKind): Promise<void> {
        arm?.arm();
        const url = settings.serverUrl;
        const entries = url === null ? null : await qbJournalStore.entriesFor(url, kind);
        if (entries === null) return;
        reviewLaunch.openStaged({
            kind,
            items: stagedRunItems(kind, entries, qbJournalStore.overrides),
            sink: qbJournalStore.reviewSink,
            rules: null,
            writeLabel: "Import",
        });
    }

    function resort(journalId: string): void {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        void qbJournalStore.resortFile(url, journalId);
    }
</script>

<!-- The preview is what the drop made appear: shown once it replaces its spinner. -->
<div use:reveal={{arm, key: qbJournalStore.previewView}}>
    <AsyncSection
        view={qbJournalStore.previewView}
        value={qbJournalStore.preview}
        error={qbJournalStore.previewError}
        testid="qb-preview-error"
        label={`this ${title}`}
        loadingLabel={`Reading the ${title}`}
        onRetry={retryPreview}
    >
        {#snippet children(preview)}
            {#if showResult && result !== null}
                <div use:reveal={{arm}} data-testid="qb-result-reveal">
                    <BookResult
                        {result}
                        {stageId}
                        {filename}
                        compareWith={compareWords(format, sourceLabel)}
                        onBack={() => (dismissed = result)}
                        onSort={resort}
                    />
                </div>
            {:else}
                {@const notice = dateFormatNotice(preview.dateFormat)}
                {@const problems = qbJournalStore.problems.filter((row) => row.state === "open").length + qbJournalStore.unlistedProblems}
                {@const guesses = preview.keep === null ? null : guessedNote(guessedAccounts(preview.keep.accounts, qbJournalStore.typePicks).length)}
                {@const adding = (preview.idMatches?.new ?? preview.transactionCount) - qbJournalStore.sameCount}
                {@const button = importLabel(adding, qbJournalStore.filling)}
                {@const blocked = preview.keep === null ? qbJournalStore.missing.length > 0 : !canCommitQbJournal(preview)}
                <div class="@container flex flex-col gap-4" data-testid="qb-journal-panel">
                    <section class="flex flex-col gap-3 rounded-box border border-base-content/10 p-3" aria-label={title}>
                        <div class="flex flex-wrap items-start justify-between gap-3">
                            <div class="flex min-w-0 grow basis-80 flex-col gap-1">
                                <h2 class="text-base font-semibold tracking-tight [overflow-wrap:anywhere]">{filename ?? title}</h2>
                                <p class="text-sm" data-testid="qb-summary">
                                    {bookSummary(preview.transactionCount, preview.sources)}
                                    {heldAlready(preview.idMatches, qbJournalStore.sameCount)}
                                </p>
                                <p class="text-xs text-muted" data-testid="qb-export-help">
                                    {#if format === QB_JOURNAL_FORMAT}
                                        From QuickBooks Online: <strong>Reports → Journal</strong>, choose a time frame, optionally <strong>Customize</strong>
                                        to add <strong>Vendor</strong>, <strong>Customer</strong> and <strong>Class</strong>, then
                                        <strong>Export to Excel</strong>.
                                    {:else if format === "qif"}
                                        A QIF file holds the accounts that were picked when it was exported, so export with every account selected.
                                    {/if}
                                    Importing the same file twice is safe: what is already in your journal is skipped.
                                </p>
                            </div>
                            <RereadButton {stageId} {filename} disabled={qbJournalStore.committing} />
                        </div>
                        {#if notice !== null}<p class="text-sm font-medium" role="status" data-testid="qb-date-notice">{notice}</p>{/if}
                        {#if preview.canKeep}
                            <QbNameModeSwitch mode={preview.mode} defaultMode={preview.defaultMode} disabled={qbJournalStore.committing} onMode={setMode} />
                            <QbAccountListInput
                                fit={preview.accountList}
                                busy={qbJournalStore.listBusy}
                                error={qbJournalStore.listError}
                                onFile={addList}
                                onRemove={removeList}
                            />
                        {/if}
                    </section>

                    {#if preview.refused !== null}
                        <div class="alert items-start rounded-box py-2 text-sm alert-warning" role="alert" data-testid="imports-refused">
                            <span class="break-words">This can't be imported as it is. {preview.refused}</span>
                        </div>
                    {/if}
                    {#if preview.arrival !== null}<ArrivalCount
                            arrival={withMatched(preview.arrival, qbJournalStore.matchedCount, qbJournalStore.isSameChanged)}
                            saved={false}
                            fillable={canFill(preview.fill)}
                        />{/if}
                    {#key stageId}
                        <FillDetails
                            fill={preview.fill}
                            filling={qbJournalStore.filling}
                            disabled={qbJournalStore.committing}
                            added={qbJournalStore.foundAdded}
                            kept={qbJournalStore.foundKept}
                            onFilling={(filling) => qbJournalStore.setFilling(filling)}
                            onList={(kept) => settings.serverUrl !== null && void qbJournalStore.loadFound(settings.serverUrl, kept)}
                        />
                    {/key}
                    {#if preview.similar > 0}<SameEntries count={preview.similar} disabled={qbJournalStore.committing} />{/if}
                    {#each qbJournalStore.marks.reconciledNotes as note (note)}<p class="text-sm" data-testid="qb-reconciled-note">{note}</p>{/each}

                    {#if preview.keep !== null && (keepHasWork(preview.keep) || preview.keep.sanitized.length > 0)}
                        <QbKeepAccounts
                            plan={preview.keep}
                            picks={qbJournalStore.typePicks}
                            onType={(source, letter) => settings.serverUrl !== null && qbJournalStore.setType(settings.serverUrl, stageId, source, letter)}
                            disabled={qbJournalStore.committing}
                        />
                    {/if}
                    {#key stageId}
                        <BookMap {stageId} {accountNames} {app} listTypes={preview.listTypes} disabled={qbJournalStore.committing} onImport={commit} />
                        <BookSample {accountNames} startOpen={notice !== null} />
                    {/key}

                    {#if qbIdMatchesSummary(preview.idMatches) !== null}
                        <p class="text-sm text-warning" data-testid="qb-id-matches-summary">{qbIdMatchesSummary(preview.idMatches)}</p>
                    {/if}
                    {#if preview.idMatches !== null && preview.idMatches.conflicting.length > 0}
                        <ConflictList
                            conflicts={preview.idMatches.conflicting}
                            total={preview.idMatches.conflictingTotal}
                            incomingLabel={`In the ${sourceLabel} export`}
                            incomingTxn={(id) => qbJournalStore.exportTxn(id)}
                            onShowWhole={readExportTxns}
                            {choices}
                            onStale={rereadPreview}
                            testid="qb-conflicts"
                        />
                    {/if}
                    {#if preview.idMatches !== null && preview.idMatches.conflicting.some((conflict) => conflict.updatable)}
                        <p class="text-xs text-muted" data-testid="qb-update-help">
                            Choosing the export's version for a row replaces it with what changed in {bookChangedIn(format)}, keeping its cleared status and
                            notes. Keep yours for any row you re-categorized by hand.
                        </p>
                    {/if}

                    {#if preview.review !== null && preview.review.all > 0}
                        {@const counts = entryRunCounts(preview.review, qbJournalStore.overrides)}
                        <StagedReviewButtons
                            unknowns={counts.unknowns}
                            all={counts.all}
                            busy={qbJournalStore.reviewLoading}
                            writeLabel="Import"
                            onReview={review}
                        />
                        {#if qbJournalStore.reviewError !== null}
                            <p class="text-sm text-error-text" role="alert" data-testid="qb-review-error">{qbJournalStore.reviewError}</p>
                        {/if}
                    {/if}
                    <StagedEditsNote
                        overrideCount={qbJournalStore.overrideCount}
                        journalEditCount={qbJournalStore.journalEditCount}
                        flagged={qbJournalStore.flaggedOverrides}
                        busy={qbJournalStore.committing}
                        onDiscard={(refs) => {
                            arm?.arm();
                            qbJournalStore.discardOverrides(refs);
                        }}
                    />

                    <!-- Stays at the foot of the window: the page can be long, and what is left to do is said here. -->
                    <div
                        class="sticky bottom-0 z-10 -mx-1 flex flex-col gap-1 border-t border-base-content/15 bg-base-100 px-1 pt-3 pb-[calc(0.75rem+var(--ll-bottom-inset,0px))]"
                        data-testid="qb-actions"
                    >
                        {#if qbJournalStore.commitError !== null}
                            <p class="text-sm text-error-text" role="alert" data-testid="qb-commit-error">
                                {qbJournalStore.commitError instanceof ChangeCancelled
                                    ? "Nothing was imported. Your answers are still here."
                                    : notImportedWords(qbJournalStore.commitError.message)}
                            </p>
                        {:else if qbJournalStore.sameMoved}
                            <p class="text-sm text-error-text" role="alert" data-testid="qb-same-moved">
                                Nothing was imported. The list under "Probably the same" has changed since you pressed {button}. Look at it again first.
                            </p>
                        {:else if qbJournalStore.answerError !== null}
                            <p class="text-sm text-error-text" role="alert" data-testid="qb-answer-error">{qbJournalStore.answerError}</p>
                        {/if}
                        <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
                            <button
                                type="button"
                                class="btn btn-primary"
                                disabled={blocked || qbJournalStore.sameUnread || qbJournalStore.committing || qbJournalStore.rereading}
                                title={hint(button, "⌘/Ctrl Enter")}
                                onclick={commit}
                                data-testid="qb-commit"
                            >
                                {#if qbJournalStore.committing}<span class="loading loading-xs loading-spinner" aria-hidden="true"></span>{/if}
                                {button}
                            </button>
                            <span class={["min-w-0 text-sm", blocked ? "font-medium" : "text-muted"]} role="status" data-testid="qb-import-note">
                                {#if qbJournalStore.committing && button === "Fill in"}
                                    Filling in what was missing, then checking that everything arrived.
                                {:else if qbJournalStore.committing}
                                    Writing {counted(adding, "transaction")}, then checking that everything arrived.
                                {:else if blocked && preview.keep !== null}
                                    {commitBlockedHint(preview.mode)}
                                {:else if qbJournalStore.similar === "failed"}
                                    First read the entries that are probably the same as yours: press Try again above.
                                {:else if qbJournalStore.sameUnread}
                                    Reading the entries that are probably the same as yours.
                                {:else if guesses !== null}
                                    {guesses}
                                {:else}
                                    {importNote({open: qbJournalStore.open, problems, missing: qbJournalStore.missing.length, button})}
                                {/if}
                            </span>
                        </div>
                    </div>
                </div>
            {/if}
        {/snippet}
    </AsyncSection>
</div>
