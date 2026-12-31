<script lang="ts">
    // The dry run: everything that must be seen before anything is written.
    //
    // Seven things in one panel, in the order they matter:
    //
    //  1. A FAILURE renders the rules engine's message VERBATIM in a `<pre>`
    //     and is never paraphrased. Its errors name the rules line and echo the
    //     offending CSV record back (hledger's do too, for a rules file it
    //     reads instead), which is the single most useful thing that can be on
    //     this screen — it names the row that broke and usually the field. Summarising it
    //     ("the import failed") throws that away and leaves the user with no
    //     path forward at all.
    //  2. The `.latest` warning. Imports drop back-dated rows SILENTLY: state
    //     lives beside the data file, keyed to its name, holding the newest date
    //     already imported, and a row older than that simply is not in the
    //     output. Nothing in the engine's own text mentions it.
    //  3. What the journal's aliases do to these account names, and where that
    //     rewrite does not reach. ONE panel for both — `AliasEffectPanel` owns
    //     the whole of it, including the decision to stay quiet, which is what it
    //     does on the ordinary import. It was two alerts here and they were read
    //     as one thing said twice.
    //  4. The balance reconciliation — statement vs computed vs the difference.
    //  5. Rows matched by id — a status sync about to happen, or
    //     a conflict the import will leave untouched. Only rows a rules file
    //     tags with `comment id:%fitid` reach this at all; every other import
    //     has nothing here (`run.idMatches` is null) and shows nothing. This is
    //     the "warn that it changed and how" half of the feature — the engine
    //     already refuses to overwrite a conflicting row, but silently refusing
    //     is not the same as telling anyone it happened.
    //  6. Review before writing: Categorize / Review All
    //     above the write button, with `u`/`r`, and what review has queued
    //     beside it. Optional, and never a gate on the write. Absent when the
    //     host passes no `review` (the panel's own tests, an older engine).
    //  7. The equivalent command line. Everything above is a choice the user has
    //     just made in a wizard, and next month they will make the same one
    //     again; `run.cliCommand` is those choices as a `ledgeline import` line
    //     they can keep. It is rendered VERBATIM and never assembled here — the
    //     engine builds it with the same argv builder `ledgeline import` is
    //     parsed into, so a string this panel composed itself could say
    //     something the CLI does not do.
    //
    // The proposed entries are hledger's stdout — valid, re-parseable journal
    // text, not scraped human-readable output — so they are shown as they are.
    //
    // Every alert below says `flex flex-col`, never `flex-col` alone: daisyUI's
    // `.alert` is `display:grid; grid-auto-flow:column` and lays its children out
    // as narrow side-by-side columns without it. `routes/alertStacking.test.ts`
    // enforces that across every component.
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import {balanceVerdict, canWrite, idMatchesSummary, skippedByRulesNote, skippedWarning, unavailableNotes} from "../importModel";
    import type {AliasEntry, ConfWritten, DryRunResult} from "../importTypes";
    import type {StagedReviewProps} from "../stagedReview";
    import {hasFill} from "../bookFill";
    import AliasEffectPanel from "./AliasEffectPanel.svelte";
    import ConflictList from "./ConflictList.svelte";
    import FillDetails from "./FillDetails.svelte";
    import StagedEditsNote from "./StagedEditsNote.svelte";
    import StagedReviewButtons from "./StagedReviewButtons.svelte";
    import UnusedByRules from "./UnusedByRules.svelte";

    let {
        view,
        result,
        error,
        aliases,
        writing,
        editable,
        confWriting,
        confWritten,
        confError,
        onRetry,
        onWrite,
        onInstallConf,
        review = null,
        filling = false,
        onFilling = () => {},
    }: {
        view: import("#lib/stores/loadState.js").DataView;
        result: DryRunResult | null;
        error: Error | null;
        /** The journal's aliases, so a rename can be shown beside the line that caused it. */
        aliases: readonly AliasEntry[];
        /** The real import is running, so `Write changes` must not be pressable twice. */
        writing: boolean;
        /** A journal is bound to an editor, so the engine will accept a write at all. */
        editable: boolean;
        /** The config-file fix is being written. */
        confWriting: boolean;
        confWritten: ConfWritten | null;
        confError: string | null;
        onRetry: () => void;
        onWrite: () => void;
        onInstallConf: (revision: string) => void;
        /** Review before writing: the counts, the queued edits and the launch. Null hides it. */
        review?: StagedReviewProps | null;
        /** The write fills in what the entries held already are missing. */
        filling?: boolean;
        onFilling?: (filling: boolean) => void;
    } = $props();

    /** The "Copy"/"Copied!" latch for the equivalent command line. */
    let copied = $state(false);

    /**
     * Put the command line on the clipboard, as `ServerSetupModal` does for its
     * launch command — the one existing copy affordance in this app, and copied
     * rather than abstracted because two call sites is not yet a component.
     *
     * The failure is swallowed on purpose: `navigator.clipboard` is undefined in
     * an insecure context, and the `select-all` on the block means the command is
     * still usable with the mouse when it is. A thrown error here would be an
     * error popup over a working screen.
     */
    async function copyCommand(command: string): Promise<void> {
        try {
            await navigator.clipboard.writeText(command);
            copied = true;
            setTimeout(() => (copied = false), 1500);
        } catch {
            // Clipboard unavailable; the command stays selectable.
        }
    }
</script>

<AsyncSection {view} value={result} {error} testid="imports-dry-run-error" label="the dry run" loadingLabel="Running the import as a dry run" {onRetry}>
    {#snippet children(run)}
        <section class="flex flex-col gap-3 rounded-box border border-base-content/10 p-3" aria-label="Dry run" data-testid="imports-dry-run">
            {#if !run.ok}
                <h2 class="text-sm font-semibold tracking-tight text-error-text">The rules file couldn't read this statement.</h2>
                <p class="text-xs text-muted">This is the engine's own message, unedited — it names the rules line or the CSV row it stopped at.</p>
                <!-- VERBATIM. See (1) at the head of this file. -->
                <pre
                    class="max-h-96 overflow-auto rounded-box bg-base-300 p-3 text-xs whitespace-pre-wrap"
                    data-testid="imports-dry-run-stderr">{run.stderr}</pre>
            {:else}
                <h2 class="text-sm font-semibold tracking-tight">Nothing has been written yet</h2>
                <p class="font-mono text-xs" data-testid="imports-dry-run-status">{run.status}</p>

                {#if skippedWarning(run.skipped) !== null}
                    <div class="alert items-start rounded-box py-2 text-sm alert-warning" role="alert" data-testid="imports-skipped">
                        <span>{skippedWarning(run.skipped)}</span>
                    </div>
                {/if}

                {#if skippedByRulesNote(run.skippedByRules) !== null}
                    <div class="alert items-start rounded-box py-2 text-sm alert-info" role="status" data-testid="imports-skipped-by-rules">
                        <span>{skippedByRulesNote(run.skippedByRules)}</span>
                    </div>
                {/if}

                <UnusedByRules arrival={run.arrival} saved={false} />

                {#if run.refused !== null}
                    <div class="alert items-start rounded-box py-2 text-sm alert-warning" role="alert" data-testid="imports-refused">
                        <span class="break-words">This can't be imported as it is. {run.refused}</span>
                    </div>
                {/if}

                {#each run.corrected as period (period.account)}
                    <p class="text-sm" data-testid="imports-corrected">{period.message}</p>
                {/each}

                {#each unavailableNotes(run) as note (note)}
                    <div class="alert items-start rounded-box py-2 text-sm alert-warning" role="alert" data-testid="imports-unavailable">
                        <span class="break-words">{note}</span>
                    </div>
                {/each}

                <!-- ONE panel for both alias facts — what the aliases rewrite
                     here, and where that rewrite does not reach. They were two
                     alerts and were read as one thing said twice;
                     `AliasEffectPanel` explains the merge and owns the whole of
                     it, including staying quiet on the ordinary import. -->
                <AliasEffectPanel effect={run.aliases} {aliases} {editable} {confWriting} {confWritten} {confError} {onInstallConf} />

                {#if run.balance !== null}
                    {@const verdict = balanceVerdict(run.balance)}
                    <!-- `flex` before `flex-col`: `.alert` is a grid with
                         `grid-auto-flow:column`, so without it the headline and
                         the three amounts under it sit in two columns.
                         See `routes/alertStacking.test.ts`. -->
                    <div
                        class="alert flex flex-col items-start gap-1 rounded-box py-2 text-sm {verdict.tone === 'success' ? 'alert-success' : 'alert-error'}"
                        role="status"
                        data-testid="imports-balance-check"
                    >
                        <span class="font-semibold">{verdict.headline}</span>
                        <span>{verdict.detail}</span>
                    </div>
                {/if}

                <!-- (5) Rows matched by id. Two lists in one alert, on the same
                     reasoning `AliasEffectPanel` argues for a merge: they are
                     both "what matching by id found", and splitting them into
                     two alerts reads as two features rather than one. -->
                {#if idMatchesSummary(run.idMatches) !== null}
                    {@const ids = run.idMatches}
                    <!-- `flex` before `flex-col`: see the alertStacking note above. -->
                    <div
                        class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm {ids !== null && ids.conflictingTotal > 0
                            ? 'alert-warning'
                            : 'alert-info'}"
                        role="status"
                        data-testid="imports-id-matches"
                    >
                        <span>{idMatchesSummary(run.idMatches)}</span>
                        {#if ids !== null && ids.statusChanged.length > 0}
                            <ul class="list-inside list-disc font-mono text-xs" data-testid="imports-status-changed">
                                {#each ids.statusChanged as change (change.id)}
                                    <li>{change.id}: {change.from} → {change.to}</li>
                                {/each}
                            </ul>
                        {/if}
                    </div>
                    {#if ids !== null && ids.conflicting.length > 0}
                        <!-- Shown, not resolved: a CSV import never replaces a row the journal holds. -->
                        <ConflictList conflicts={ids.conflicting} total={ids.conflictingTotal} incomingLabel="In the statement" testid="imports-conflicting" />
                    {/if}
                {/if}

                {#if hasFill(run.idMatches?.fill ?? null)}
                    {@const fill = run.idMatches?.fill ?? null}
                    <FillDetails
                        {fill}
                        file="statement"
                        {filling}
                        disabled={writing}
                        added={fill === null ? null : {total: fill.entries, entries: fill.list}}
                        {onFilling}
                    />
                {/if}

                <div>
                    <h3 class="mb-1 text-xs font-semibold tracking-tight">
                        {run.count} transaction{run.count === 1 ? "" : "s"} would be added
                    </h3>
                    <pre class="max-h-96 overflow-auto rounded-box bg-base-300 p-3 text-xs" data-testid="imports-dry-run-entries">{run.entries}</pre>
                </div>

                {#if review !== null && run.txns.length > 0}
                    <!-- (7) Review before writing. Above the write, never in its way. -->
                    <StagedReviewButtons unknowns={review.unknowns} all={review.all} onReview={review.onReview} />
                {/if}

                <div class="flex items-center gap-2">
                    <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        disabled={!canWrite(run) || writing}
                        onclick={onWrite}
                        data-testid="imports-write-changes"
                    >
                        {#if writing}<span class="loading loading-xs loading-spinner"></span>{/if}
                        Write changes
                    </button>
                    {#if run.count === 0}
                        <span class="text-xs text-muted">
                            Every row is already in your journal, {filling
                                ? "so this only fills in what is missing from the entries you have."
                                : "so there is nothing new to import."}
                        </span>
                    {/if}
                </div>
                {#if review !== null}
                    <StagedEditsNote
                        overrideCount={review.overrideCount}
                        journalEditCount={review.journalEditCount}
                        flagged={review.flagged}
                        busy={writing}
                        onDiscard={review.onDiscard}
                    />
                {/if}

                <!-- (8) The same import, as a command. VERBATIM from the engine:
                     see the head of this file for why nothing here builds it. -->
                <div>
                    <h3 class="mb-1 text-xs font-semibold tracking-tight">Do this again from a terminal</h3>
                    <p class="mb-1 text-xs text-muted">
                        Run from the folder holding your journal. The paths are relative to it, so this works next month with a new statement file.
                    </p>
                    <div class="flex items-center gap-2">
                        <code class="grow overflow-x-auto rounded bg-base-300 p-2 text-xs whitespace-nowrap select-all" data-testid="imports-cli-command">
                            {run.cliCommand}
                        </code>
                        <button type="button" class="btn shrink-0 btn-sm" onclick={() => copyCommand(run.cliCommand)} data-testid="imports-copy-cli-command">
                            {copied ? "Copied!" : "Copy"}
                        </button>
                    </div>
                    {#if run.cliNote !== null}
                        <!-- The command reproduces hledger's import; review edits are this screen's own, and the engine says how many. -->
                        <p class="mt-1 text-xs text-warning" data-testid="imports-cli-note">
                            {run.cliNote} — the command line imports without them.
                        </p>
                    {/if}
                </div>
            {/if}
        </section>
    {/snippet}
</AsyncSection>
