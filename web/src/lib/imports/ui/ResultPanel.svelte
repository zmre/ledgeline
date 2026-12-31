<script lang="ts">
    // What was written, and the one thing an import can leave behind: a journal
    // that is no longer in date order.
    //
    // The re-sort is offered rather than done. It moves transactions inside a
    // file the user owns, so it is confirmed against a list of exactly which
    // ones would move and where — and it is Ledgeline's own sort, not
    // `hledger print`, which flattens `include` directives into one file and
    // drops every `account`, `commodity`, `P` and standalone comment on the way
    // through. Our sort moves whole transactions between barriers and leaves
    // everything else byte-for-byte where it was.
    //
    // The sort itself is a PRESSED action with a one-line outcome, so it reports
    // inline rather than replacing this panel with a spinner. The commit it sits
    // inside is the async surface.
    //
    // With the `autoSortJournal` preference on, the engine has already
    // re-sorted, and this only says how many rows it moved.
    //
    // Find Matches is offered here too, scoped to the
    // transactions the commit appended, when any of them has a proposed partner.
    import {resolve} from "$app/paths";
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import {importSince} from "#lib/matching/model.js";
    import ImportMatches from "#lib/matching/ui/ImportMatches.svelte";
    import {filledWords} from "../bookFill";
    import {reorderOffer, writtenLines} from "../importModel";
    import {reveal, revealArm} from "#ui/ui/reveal.js";
    import {arrivalFailedWords} from "../bookArrival";
    import UnusedByRules from "./UnusedByRules.svelte";
    import type {CommitResult} from "../importTypes";

    let {
        view,
        result,
        error,
        filled = false,
        sorting,
        sortMoved,
        sortError,
        onRetry,
        onSort,
    }: {
        view: import("#lib/stores/loadState.js").DataView;
        result: CommitResult | null;
        error: Error | null;
        /** The write was asked to fill in what the entries held already were missing. */
        filled?: boolean;
        sorting: boolean;
        /** How many transactions the confirmed re-sort moved, or null before one ran. */
        sortMoved: number | null;
        sortError: string | null;
        onRetry: () => void;
        onSort: () => void;
    } = $props();

    /** The host flow's reveal arm (`NewTransactionsPanel`); null when mounted alone. */
    const arm = revealArm();
</script>

<AsyncSection {view} value={result} {error} testid="imports-commit-error" label="the import" loadingLabel="Writing the import" {onRetry}>
    {#snippet children(commit)}
        <section class="flex flex-col gap-3 rounded-box border border-success/40 p-3" aria-label="Import result" data-testid="imports-result">
            <h2 class="text-sm font-semibold tracking-tight">Done</h2>
            <ul class="list-inside list-disc text-sm">
                {#each writtenLines(commit) as line (line)}
                    <li>{line}</li>
                {/each}
                {#if filled && filledWords(commit.idMatches?.fill ?? null) !== null}
                    <li data-testid="imports-filled">{filledWords(commit.idMatches?.fill ?? null)}</li>
                {/if}
            </ul>

            <UnusedByRules arrival={commit.arrival} saved />
            {#if commit.arrivalFailed !== null}
                <p class="rounded-box border border-warning/60 p-3 text-sm" role="alert" data-testid="arrival-failed">
                    {arrivalFailedWords(commit.arrivalFailed)}
                </p>
            {/if}

            {#each commit.corrected as period, at (at)}
                <p class="text-sm" data-testid="imports-corrected">{period.message}</p>
            {/each}

            <ImportMatches
                since={importSince(commit.journalWritten, commit.imported, (sortMoved ?? 0) + commit.ordering.sorted > 0)}
                imported={commit.journalWritten === null ? 0 : commit.imported}
            />

            {#if reorderOffer(commit) !== null && sortMoved === null}
                <!-- `flex` before `flex-col`: `.alert` is a grid with
                     `grid-auto-flow:column`, so without it the sentence, the
                     list of moved lines and the button become three thin
                     side-by-side columns. See `routes/alertStacking.test.ts`. -->
                <div class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm alert-warning" role="alert" data-testid="imports-out-of-order">
                    <span>{reorderOffer(commit)}</span>
                    <ul class="max-h-48 overflow-auto font-mono text-xs">
                        {#each commit.ordering.moves as move (`${move.fromLine}-${move.toLine}`)}
                            <li>{move.date} {move.description} — line {move.fromLine} → {move.toLine}</li>
                        {/each}
                    </ul>
                    <button type="button" class="btn btn-sm" disabled={sorting} onclick={onSort} data-testid="imports-sort">
                        {#if sorting}<span class="loading loading-xs loading-spinner"></span>{/if}
                        Re-sort by date
                    </button>
                    <span class="text-xs">
                        To re-sort after every import, turn on <a class="link" href="{resolve('/settings')}?tab=journal" data-testid="imports-auto-sort-link">
                            Settings → Journal → Keep in date order
                        </a>.
                    </span>
                </div>
            {/if}

            {#if commit.ordering.sorted > 0}
                <p class="text-sm text-success" data-testid="imports-auto-sorted">
                    Kept in date order: {commit.ordering.sorted} transaction{commit.ordering.sorted === 1 ? "" : "s"} moved. Directives, includes and comments are
                    untouched.
                </p>
            {/if}

            {#if sortMoved !== null}
                <p class="text-sm text-success" use:reveal={{arm}} data-testid="imports-sorted">
                    Re-sorted: {sortMoved} transaction{sortMoved === 1 ? "" : "s"} moved. Directives, includes and comments are untouched.
                </p>
            {/if}
            {#if sortError !== null}
                <p class="text-sm text-error-text" role="alert" use:reveal={{arm}} data-testid="imports-sort-error">{sortError}</p>
            {/if}
        </section>
    {/snippet}
</AsyncSection>
