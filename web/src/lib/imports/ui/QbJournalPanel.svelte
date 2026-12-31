<script lang="ts">
    // The whole-book import screen (every source since plan
    // 39 — QuickBooks Journal, QIF …): a staged export's parsed groups, the
    // accounts nothing maps yet, and a commit that writes straight into the
    // journal — no CSV, no rules file, no dry run.
    //
    // Mounted INSTEAD OF `StagedPanel`/`DryRunPanel`/`ResultPanel` the moment
    // `NewTransactionsPanel` sees a whole-book `staged.format` (`quickbooks-
    // journal`, `qif` …) — see `qbJournalModel.isBookImportStage`, the ONE
    // branch that decision is allowed to make (the contract: no new
    // client-side detection, no confidence UI, no confirmation step; the
    // engine already decided, server-side, at `POST /api/import/stage`).
    //
    // Every judgement here — whether the commit button may be pressed, what
    // the date-format notice says, which files need a re-sort offer — is a
    // tested function in `qbJournalModel.ts`; this file reads the store and
    // places values on the screen.
    //
    // Review: once every account is mapped, Review Unknowns and
    // Review All open the overlay over the built transactions, exactly as the
    // CSV dry run does. Its saves are held as overrides keyed by Trans # and
    // ride on the Import. There is no "Remember as a rule" here: an alias maps a
    // whole QuickBooks account, so there is no payee rule to write.
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import ImportMatches from "#lib/matching/ui/ImportMatches.svelte";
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
        keepHasWork,
        filesNeedingSort,
        QB_JOURNAL_FORMAT,
        qbIdMatchesSummary,
        qbReorderOffer,
    } from "../qbJournalModel";
    import {qbJournalStore} from "../qbJournalStore.svelte";
    import {entryRunCounts, stagedRunItems, type StagedRunKind} from "../stagedReview";
    import ConflictList from "./ConflictList.svelte";
    import QbAccountListInput from "./QbAccountListInput.svelte";
    import QbKeepAccounts from "./QbKeepAccounts.svelte";
    import QbNameModeSwitch from "./QbNameModeSwitch.svelte";
    import QbProblems from "./QbProblems.svelte";
    import QbUnmappedAccounts from "./QbUnmappedAccounts.svelte";
    import type {QbNameMode} from "../importTypes";
    import StagedEditsNote from "./StagedEditsNote.svelte";
    import StagedReviewButtons from "./StagedReviewButtons.svelte";
    import {reveal, revealArm} from "#ui/ui/reveal.js";

    let {
        stageId,
        format = QB_JOURNAL_FORMAT,
        accountNames,
    }: {
        stageId: string;
        /** The stage's `format`: which source this is, before the preview has said so too. */
        format?: string;
        accountNames: string[];
    } = $props();

    const title = $derived(bookExportTitle(format));
    const sourceLabel = $derived(bookSourceLabel(format));

    // Keyed on `stageId` (a prop) and `settings.serverUrl` (a store), neither
    // of which this effect writes — so it cannot become the self-feeding loop
    // `AliasPanel.svelte`'s own history warns about. `ensurePreview` itself is
    // idempotent per stage, so a re-render that changes neither dependency
    // re-runs this harmlessly.
    $effect(() => {
        const url = settings.serverUrl;
        if (url !== null) void qbJournalStore.ensurePreview(url, stageId);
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

    function onDraft(account: string, value: string): void {
        qbJournalStore.setDraft(account, value);
    }

    async function saveMappings(): Promise<void> {
        const url = settings.serverUrl;
        const preview = qbJournalStore.preview;
        if (url === null || preview === null) return;
        arm?.arm();
        await qbJournalStore.saveMappings(url, stageId, preview.unmappedAccounts);
    }

    function setMode(mode: QbNameMode): void {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        void qbJournalStore.setMode(url, stageId, mode);
    }

    function declareKept(): void {
        const url = settings.serverUrl;
        if (url === null) return;
        arm?.arm();
        void qbJournalStore.declareKept(url, stageId);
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

<!-- What the file says is reconciled, and what the import does about it. -->
{#snippet reconciled(lines: readonly string[])}
    {#each lines as line (line)}
        <p class="text-sm" data-testid="qb-reconciled">{line}</p>
    {/each}
{/snippet}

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
            <div class="flex flex-col gap-3" data-testid="qb-journal-panel">
                <section class="flex flex-col gap-2 rounded-box border border-base-content/10 p-3" aria-label={title}>
                    <h2 class="text-sm font-semibold tracking-tight">{title}</h2>
                    {#if format === QB_JOURNAL_FORMAT}
                        <p class="text-xs text-muted" data-testid="qb-export-help">
                            From QuickBooks Online: <strong>Reports → Journal</strong> → choose a time frame → optionally <strong>Customize</strong> to add
                            <strong>Vendor</strong>, <strong>Customer</strong> and <strong>Class</strong> → <strong>Export to Excel</strong>. Re-downloading the
                            same or overlapping time frame — including "All Dates" — is safe: transactions already imported are recognized by their QuickBooks
                            id and never duplicated.
                        </p>
                    {:else if format === "qif"}
                        <p class="text-xs text-muted" data-testid="qb-export-help">
                            Export QIF with every account selected (Banktivity: <strong>File → Export → QIF</strong>; Quicken:
                            <strong>File → Export → QIF file</strong>). Accounts, categories, splits, transfers and classes come through; a transfer written in
                            both accounts is kept once. Importing the same file again is safe: each transaction gets an id from its date, account, amount and
                            payee, so ones already imported are skipped.
                        </p>
                    {:else}
                        <p class="text-xs text-muted" data-testid="qb-export-help">
                            Importing the same export again is safe: transactions already imported are recognized by their id and never duplicated.
                        </p>
                    {/if}
                    <p class="text-sm text-muted" data-testid="qb-summary">
                        {preview.transactionCount} transaction{preview.transactionCount === 1 ? "" : "s"} from {preview.postingCount} posting{preview.postingCount ===
                        1
                            ? ""
                            : "s"}.
                    </p>
                    {#if dateFormatNotice(preview.dateFormat) !== null}
                        <p class="text-sm text-warning" role="status" data-testid="qb-date-notice">{dateFormatNotice(preview.dateFormat)}</p>
                    {/if}
                    <QbProblems problems={preview.problems} count={preview.problemCount} />
                    {@render reconciled(preview.reconciled)}
                    {#if preview.canKeep}
                        <QbNameModeSwitch
                            mode={preview.mode}
                            defaultMode={preview.defaultMode}
                            disabled={qbJournalStore.committing || qbJournalStore.declaring || qbJournalStore.mappingSaving}
                            onMode={setMode}
                        />
                        <QbAccountListInput
                            fit={preview.accountList}
                            busy={qbJournalStore.listBusy}
                            error={qbJournalStore.listError}
                            onFile={addList}
                            onRemove={removeList}
                        />
                    {/if}
                    {#if preview.sample.length > 0}
                        <span class="rounded bg-base-200 p-2 font-mono text-xs whitespace-pre-wrap" data-testid="qb-sample">
                            {preview.sample
                                .map((txn) => [`${txn.date} ${txn.description}`, ...txn.postings.map((posting) => `    ${posting}`)].join("\n"))
                                .join("\n\n")}
                        </span>
                    {/if}
                </section>

                {#if preview.keep !== null}
                    {#if keepHasWork(preview.keep) || preview.keep.sanitized.length > 0}
                        <QbKeepAccounts
                            plan={preview.keep}
                            picks={qbJournalStore.typePicks}
                            onType={(source, letter) => qbJournalStore.setType(source, letter)}
                            declaring={qbJournalStore.declaring}
                            error={qbJournalStore.declareError}
                            onDeclare={declareKept}
                        />
                    {/if}
                {:else if preview.unmappedAccounts.length > 0}
                    <QbUnmappedAccounts
                        listTypes={preview.listTypes}
                        accounts={preview.unmappedAccounts}
                        sourceLabel={preview.sourceLabel}
                        {accountNames}
                        draftFor={(account) => qbJournalStore.draftFor(account)}
                        {onDraft}
                        saving={qbJournalStore.mappingSaving}
                        error={qbJournalStore.mappingError ?? qbJournalStore.declareError}
                        onSave={saveMappings}
                    />
                {/if}

                {#if qbJournalStore.lastDeclare !== null}
                    {@const declared = qbJournalStore.lastDeclare}
                    {#if declared.declared.length + declared.tagged.length + declared.skipped.length > 0}
                        <div class="text-sm" role="status" data-testid="qb-declared">
                            {#if declared.declared.length > 0}
                                <p>Declared {declared.declared.length} account{declared.declared.length === 1 ? "" : "s"} in {declared.files.join(", ")}.</p>
                            {/if}
                            {#if declared.tagged.length > 0}
                                <p>Added the Account List's tags to {declared.tagged.length} declared account{declared.tagged.length === 1 ? "" : "s"}.</p>
                            {/if}
                            {#each declared.skipped as skip (skip.account)}
                                <p class="text-xs text-muted"><span class="font-mono">{skip.account}</span>: {skip.reason}</p>
                            {/each}
                        </div>
                    {/if}
                {/if}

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

                <div class="flex flex-wrap items-center gap-3" data-testid="qb-actions">
                    <button
                        type="button"
                        class="btn btn-primary"
                        disabled={!canCommitQbJournal(preview) || qbJournalStore.committing}
                        onclick={commit}
                        data-testid="qb-commit"
                    >
                        {#if qbJournalStore.committing}<span class="loading loading-xs loading-spinner"></span>{/if}
                        Import
                    </button>
                    {#if !canCommitQbJournal(preview)}
                        <span class="text-sm text-warning" role="status">{commitBlockedHint(preview.mode)}</span>
                    {/if}
                </div>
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
                {#if preview.idMatches !== null && preview.idMatches.conflicting.some((conflict) => conflict.updatable)}
                    <p class="text-xs text-muted" data-testid="qb-update-help">
                        Choosing the export's version for a row replaces it with what changed in {bookChangedIn(format)}, keeping its cleared status and notes.
                        Keep yours for any row you re-categorized by hand.
                    </p>
                {/if}

                {#if qbJournalStore.commitRequested}
                    <div use:reveal={{arm, key: qbJournalStore.commitView}} data-testid="qb-result-reveal">
                        <AsyncSection
                            view={qbJournalStore.commitView}
                            value={qbJournalStore.commitResult}
                            error={qbJournalStore.commitError}
                            testid="qb-commit-error"
                            label={`the ${sourceLabel} import`}
                            loadingLabel="Writing the import"
                            onRetry={commit}
                        >
                            {#snippet children(result)}
                                <section
                                    class="flex flex-col gap-3 rounded-box border border-success/40 p-3"
                                    aria-label="Import result"
                                    data-testid="qb-result"
                                >
                                    <h2 class="text-sm font-semibold tracking-tight">Done</h2>
                                    <p class="text-sm" data-testid="qb-imported">
                                        Imported {result.imported} transaction{result.imported === 1 ? "" : "s"}.
                                    </p>
                                    <QbProblems problems={result.problems} count={result.problemCount} imported />
                                    {@render reconciled(result.reconciled)}
                                    <!-- Find Matches: a whole-book import inserts by date,
                                         so it offers the whole journal's pairs, not only the new ones. -->
                                    <ImportMatches since={null} imported={result.imported} />
                                    {#if result.updated > 0}
                                        <p class="text-sm" data-testid="qb-updated">
                                            Updated {result.updated} changed transaction{result.updated === 1 ? "" : "s"} from the export{result.updatedIds
                                                .length > 0
                                                ? `: ${result.updatedIds.join(", ")}`
                                                : ""}.
                                        </p>
                                    {/if}
                                    {#if qbIdMatchesSummary(result.idMatches, result.updated) !== null}
                                        <p class="text-sm text-warning">{qbIdMatchesSummary(result.idMatches, result.updated)}</p>
                                    {/if}

                                    {#if result.ordering.sorted > 0}
                                        <p class="text-sm text-success" data-testid="qb-auto-sorted">
                                            Kept in date order: {result.ordering.sorted} transaction{result.ordering.sorted === 1 ? "" : "s"} moved.
                                        </p>
                                    {/if}

                                    {#each filesNeedingSort(result.ordering) as file (file.journalId)}
                                        {#if qbJournalStore.sortMovedFor(file.journalId) === null}
                                            <div
                                                class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm alert-warning"
                                                role="alert"
                                                data-testid="qb-out-of-order"
                                            >
                                                <span>{qbReorderOffer(file)}</span>
                                                <ul class="max-h-48 overflow-auto font-mono text-xs">
                                                    {#each file.moves as move (`${move.fromLine}-${move.toLine}`)}
                                                        <li>{move.date} {move.description} — line {move.fromLine} → {move.toLine}</li>
                                                    {/each}
                                                </ul>
                                                <button
                                                    type="button"
                                                    class="btn btn-sm"
                                                    disabled={qbJournalStore.sortingJournalId === file.journalId}
                                                    onclick={() => resort(file.journalId)}
                                                    data-testid="qb-sort"
                                                >
                                                    {#if qbJournalStore.sortingJournalId === file.journalId}<span class="loading loading-xs loading-spinner"
                                                        ></span>{/if}
                                                    Re-sort {file.journalId} by date
                                                </button>
                                            </div>
                                        {/if}
                                        {#if qbJournalStore.sortMovedFor(file.journalId) !== null}
                                            <p class="text-sm text-success" use:reveal={{arm}} data-testid="qb-sorted">
                                                {file.journalId} re-sorted: {qbJournalStore.sortMovedFor(file.journalId)} transaction{qbJournalStore.sortMovedFor(
                                                    file.journalId
                                                ) === 1
                                                    ? ""
                                                    : "s"} moved.
                                            </p>
                                        {/if}
                                        {#if qbJournalStore.sortErrorFor(file.journalId) !== null}
                                            <p class="text-sm text-error-text" role="alert" use:reveal={{arm}} data-testid="qb-sort-error">
                                                {qbJournalStore.sortErrorFor(file.journalId)}
                                            </p>
                                        {/if}
                                    {/each}
                                </section>
                            {/snippet}
                        </AsyncSection>
                    </div>
                {/if}
            </div>
        {/snippet}
    </AsyncSection>
</div>
