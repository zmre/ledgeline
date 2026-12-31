<script lang="ts">
    // After the import: did everything arrive, what was left out, and each
    // account's balance beside the app it came from. In that order, because
    // that is what someone who has just moved years of records wants to know.
    import {resolve} from "$app/paths";
    import {downloadBlob} from "#ui/export/download.js";
    import {reveal, revealArm} from "#ui/ui/reveal.js";
    import ImportMatches from "#lib/matching/ui/ImportMatches.svelte";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {balanceWords, counted, reconciledResult} from "../bookMapping";
    import {arrivalFailedWords} from "../bookArrival";
    import {filledWords, leftWords} from "../bookFill";
    import {problemsAsText} from "../bookProblems";
    import {isTransfer, joinedResult, sameResult} from "../bookSame";
    import type {QbCommitResult} from "../importTypes";
    import {filesNeedingSort, qbIdMatchesSummary, qbReorderOffer} from "../qbJournalModel";
    import {qbJournalStore} from "../qbJournalStore.svelte";
    import ArrivalCount from "./ArrivalCount.svelte";
    import SamePair from "./SamePair.svelte";

    let {
        result,
        stageId,
        filename,
        compareWith,
        onBack,
        onSort,
    }: {
        result: QbCommitResult;
        stageId: string;
        filename: string | null;
        /** Whose balances ours are compared with: `Quicken or your other app`. */
        compareWith: string;
        onBack: () => void;
        onSort: (journalId: string) => void;
    } = $props();

    const arm = revealArm();
    let copied = $state(false);
    const filled = $derived(filledWords(result.filled));
    const headline = $derived.by(() => {
        if (result.imported > 0 || result.updated > 0) return `Imported ${counted(result.imported, "transaction")}`;
        return filled === null ? "There was nothing new to import" : "Missing details filled in";
    });
    const leftOutAsSame = $derived(result.leftOut.filter((entry) => !isTransfer(entry)));
    const joined = $derived(result.leftOut.length - leftOutAsSame.length);
    const same = $derived(sameResult(result.same - joined));
    const merged = $derived(result.balances.some((balance) => balance.names.length > 1));
    const cashOnly = $derived(result.balances.some((balance) => balance.cashOnly));

    function takeFocus(node: HTMLElement): void {
        node.focus({preventScroll: true});
        node.scrollIntoView?.({block: "nearest"});
    }

    /** Every record left out, not only the ones the result lists. */
    async function leftOut(): Promise<string> {
        const url = settings.serverUrl;
        const all = url === null ? null : await qbJournalStore.everyProblem(url, stageId);
        return problemsAsText(all ?? result.problems);
    }

    async function copy(): Promise<void> {
        try {
            await navigator.clipboard.writeText(await leftOut());
            copied = true;
            setTimeout(() => (copied = false), 1500);
        } catch {
            // No clipboard here: Save does the same, and the list is on the page.
        }
    }

    async function save(): Promise<void> {
        downloadBlob(`${(filename ?? "import").replace(/\.[^.]*$/, "")} left out.txt`, "text/plain", await leftOut());
    }
</script>

<section class="@container flex flex-col gap-4" aria-label="Import result" data-testid="qb-result">
    <div class="flex flex-wrap items-center justify-between gap-3">
        <h2 class="text-xl font-semibold tracking-tight outline-none" tabindex="-1" use:takeFocus data-testid="qb-imported">
            {headline}
        </h2>
        <div class="flex flex-wrap gap-2">
            <button type="button" class="btn btn-ghost btn-sm" onclick={onBack} data-testid="book-back">Back to the names</button>
            <a class="btn btn-sm" href={resolve("/")}>See the journal</a>
        </div>
    </div>

    {#if filled !== null}
        <div class="flex flex-col gap-1 rounded-box border border-success/50 p-3 text-sm" data-testid="qb-filled">
            <p>{filled}</p>
            {#each result.filled === null ? [] : leftWords(result.filled) as words (words)}<p class="text-muted">{words}</p>{/each}
        </div>
    {/if}
    {#if joined > 0}<p class="text-sm" data-testid="qb-joined">{joinedResult(joined)}</p>{/if}
    {#if same !== null}
        <section class="flex flex-col gap-2 rounded-box border border-base-content/10 p-3 text-sm" aria-label="Matched to yours" data-testid="qb-same">
            <p>{same}</p>
            {#if leftOutAsSame.length > 0}
                <details open={leftOutAsSame.length <= 10}>
                    <summary class="cursor-pointer">Show what was left out</summary>
                    <ul class="mt-2 max-h-96 divide-y divide-base-content/10 overflow-auto" data-testid="same-left-out">
                        {#each leftOutAsSame as entry (entry.id)}
                            <li class="flex flex-col gap-1 py-2">
                                <SamePair {entry} muted />
                                <span class="font-mono text-xs [overflow-wrap:anywhere] text-muted">id:{entry.id}</span>
                            </li>
                        {/each}
                    </ul>
                </details>
                <p class="text-muted">
                    To add one after all, delete the <code>id:</code> tag shown under it from your own entry, import the file again, and tick it in the list.
                </p>
            {/if}
        </section>
    {/if}
    {#if result.arrival !== null}
        <ArrivalCount arrival={result.arrival} saved />
    {:else if result.arrivalFailed !== null}
        <p class="rounded-box border border-warning/60 p-3 text-sm" role="alert" data-testid="arrival-failed">
            {arrivalFailedWords(result.arrivalFailed)}
        </p>
    {/if}

    {#if result.problemCount > 0}
        <section class="flex flex-col gap-2 rounded-box border border-warning/50 p-3 text-sm" aria-label="Records left out" data-testid="qb-problems">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <h3 class="font-semibold tracking-tight">
                    {counted(result.problemCount, "record")} left out, because {result.problemCount === 1 ? "it" : "they"} can't be read
                </h3>
                <span class="flex gap-2">
                    <button type="button" class="btn btn-xs" onclick={copy}>{copied ? "Copied" : "Copy them"}</button>
                    <button type="button" class="btn btn-xs" onclick={save} data-testid="book-save-left-out">Save them</button>
                </span>
            </div>
            <ul class="flex max-h-96 flex-col gap-2 overflow-auto">
                {#each result.problems as problem (problem.id)}
                    <li data-testid="qb-problem">
                        <span>Line {problem.line}{problem.account === null ? "" : `, ${problem.account}`}: {problem.reason}</span>
                        <pre class="rounded bg-base-200 p-2 text-xs whitespace-pre-wrap">{problem.text}</pre>
                    </li>
                {/each}
            </ul>
            {#if result.problemCount > result.problems.length}
                <p class="text-muted">And {result.problemCount - result.problems.length} more. Save them to see every one.</p>
            {/if}
            <p class="text-muted">To bring them in later, correct them in the file and import it again. What is already here is skipped.</p>
        </section>
    {/if}

    {#if result.balances.length > 0}
        <section
            class="flex flex-col gap-2 rounded-box border border-base-content/10 p-3"
            aria-label={`Compare with ${compareWith}`}
            data-testid="book-balances"
        >
            <h3 class="font-semibold tracking-tight">Compare with {compareWith}</h3>
            <p class="text-sm text-muted">
                What each account holds now. It should be what you see there. If one differs, look first for entries you had here already, and for records left
                out.
            </p>
            <div class="overflow-x-auto">
                <table class="table w-auto table-sm">
                    <thead>
                        <tr><th>There</th><th class="text-right">Balance here</th><th>Here</th></tr>
                    </thead>
                    <tbody>
                        {#each result.balances as balance (balance.account)}
                            <tr data-testid="book-balance">
                                <th class="font-medium" scope="row">{balance.names.join(" + ")}</th>
                                <td class="text-right whitespace-nowrap tabular-nums">
                                    {balanceWords(balance, qbJournalStore.rows)}{balance.cashOnly ? "*" : ""}
                                </td>
                                <td class="font-mono text-xs [overflow-wrap:anywhere] text-muted">{balance.account}</td>
                            </tr>
                        {/each}
                    </tbody>
                </table>
            </div>
            {#if merged}<p class="text-xs text-muted">Where two names became one account, compare with their sum.</p>{/if}
            {#if cashOnly}<p class="text-xs text-muted">* The cash in it. Its shares are apart from that.</p>{/if}
        </section>
    {/if}

    {#if result.reconciled.length > 0}
        <section class="flex flex-col gap-1 rounded-box border border-base-content/10 p-3 text-sm" aria-label="Reconciled entries">
            <h3 class="font-semibold tracking-tight">Reconciled entries keep their mark</h3>
            {#each result.reconciled as entry (entry.account)}<p data-testid="qb-reconciled">{reconciledResult(entry.message)}</p>{/each}
        </section>
    {/if}
    {#each result.reconciledNotes as note (note)}<p class="text-sm" data-testid="qb-reconciled-note">{note}</p>{/each}

    <!-- A whole-book import inserts by date, so it offers the whole journal's pairs, not only the new ones. -->
    <ImportMatches since={null} imported={result.imported} />
    {#if result.updated > 0}
        <p class="text-sm" data-testid="qb-updated">
            Updated {counted(result.updated, "changed transaction")} from the export{result.updatedIds.length > 0 ? `: ${result.updatedIds.join(", ")}` : ""}.
        </p>
    {/if}
    {#if qbIdMatchesSummary(result.idMatches, result.updated) !== null}
        <p class="text-sm text-warning">{qbIdMatchesSummary(result.idMatches, result.updated)}</p>
    {/if}

    {#if result.ordering.sorted > 0}
        <p class="text-sm text-muted" data-testid="qb-auto-sorted">Kept in date order: {counted(result.ordering.sorted, "transaction")} moved.</p>
    {/if}
    {#each filesNeedingSort(result.ordering) as file (file.journalId)}
        {@const moved = qbJournalStore.sortMovedFor(file.journalId)}
        {#if moved === null}
            <div class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm alert-warning" role="alert" data-testid="qb-out-of-order">
                <span>{qbReorderOffer(file)}</span>
                <ul class="max-h-48 overflow-auto font-mono text-xs">
                    {#each file.moves as move (`${move.fromLine}-${move.toLine}`)}
                        <li>{move.date} {move.description}, line {move.fromLine} → {move.toLine}</li>
                    {/each}
                </ul>
                <button
                    type="button"
                    class="btn btn-sm"
                    disabled={qbJournalStore.sortingJournalId === file.journalId}
                    onclick={() => onSort(file.journalId)}
                    data-testid="qb-sort"
                >
                    {#if qbJournalStore.sortingJournalId === file.journalId}<span class="loading loading-xs loading-spinner"></span>{/if}
                    Re-sort {file.journalId} by date
                </button>
            </div>
        {:else}
            <p class="text-sm text-success" use:reveal={{arm}} data-testid="qb-sorted">{file.journalId} re-sorted: {counted(moved, "transaction")} moved.</p>
        {/if}
        {#if qbJournalStore.sortErrorFor(file.journalId) !== null}
            <p class="text-sm text-error-text" role="alert" use:reveal={{arm}} data-testid="qb-sort-error">{qbJournalStore.sortErrorFor(file.journalId)}</p>
        {/if}
    {/each}
</section>
