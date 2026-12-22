<!-- The forecast journal: the scenario's generated transactions and nothing
     else, date-ascending — `hledger print --forecast tag:generated`.
     Read-only.

     Laid out as `print` lays a transaction out, because that is the shape that
     shows what a rule actually does: a header line (date, description, and
     which part of the scenario produced it), then one line per posting with
     its account and amount. The journal tab's own TransactionTable is not
     reused: it is bound to the windowed journal store and to editing, and a
     generated transaction is in neither. Its amount cell and account label
     are.

     Paginated rather than virtualised: each transaction is as tall as its
     posting count, which fixed-pitch windowing cannot represent, and a page
     of 100 keeps a 24-month, many-rule forecast cheap to render. The
     engine caps the list (MAX_JOURNAL_ENTRIES) and says when it did.

     The search box filters on each entry's `haystack`, which the engine builds
     with the main journal's own search text (description, code, comment,
     accounts, posting comments, amounts as displayed), and matches it the way
     the main journal's plain-text search does: one case-insensitive
     substring (an hledger query there is text here). Every
     entry is already here, so filtering is instant and never re-runs the
     projection.

     With `onOrigin`, each transaction's origin badge is a button that takes
     the reader to the scenario entry that generated it: the shortest path
     from "where did this figure come from" to the rule to fix. -->
<script lang="ts">
    import AccountLabel from "#lib/components/AccountLabel.svelte";
    import AmountCell from "#lib/journal/AmountCell.svelte";
    import {generatedBy, matchingEntries, originLabel} from "../export";
    import type {ForecastJournal} from "../types";

    // `query` is bindable so the reports' Export button downloads exactly what
    // this list shows.
    // `heading`: what these transactions are, when it needs saying —
    // while comparing they are the projection made on the first actual day.
    let {
        journal,
        query = $bindable(""),
        heading = null,
        onOrigin,
    }: {
        journal: ForecastJournal;
        query?: string;
        heading?: string | null;
        /** Go to the scenario entry a transaction came from, by its key (a rule's group, an event's id, an asset row's group). */
        onOrigin?: (key: string) => void;
    } = $props();

    const PAGE_SIZE = 100;
    let page = $state(0);
    const needle = $derived(query.trim().toLowerCase());
    const matching = $derived(matchingEntries(journal.entries, query));
    const pages = $derived(Math.max(1, Math.ceil(matching.length / PAGE_SIZE)));
    // A shorter forecast (fewer periods, a deleted rule) can leave the page past the end.
    const at = $derived(Math.min(page, pages - 1));
    const shown = $derived(matching.slice(at * PAGE_SIZE, (at + 1) * PAGE_SIZE));
    const first = $derived(matching.length === 0 ? 0 : at * PAGE_SIZE + 1);
    const last = $derived(Math.min((at + 1) * PAGE_SIZE, matching.length));

    /** A new search starts on its first page. */
    function search(value: string): void {
        query = value;
        page = 0;
    }
</script>

{#snippet pager()}
    {#if pages > 1}
        <div class="join">
            <button type="button" class="btn join-item btn-xs" disabled={at === 0} onclick={() => (page = at - 1)} aria-label="Previous page">‹</button>
            <span class="btn pointer-events-none join-item font-normal btn-xs">Page {at + 1} of {pages}</span>
            <button type="button" class="btn join-item btn-xs" disabled={at >= pages - 1} onclick={() => (page = at + 1)} aria-label="Next page">›</button>
        </div>
    {/if}
{/snippet}

<div class="flex flex-col gap-2" data-testid="forecast-journal">
    {#if heading !== null}
        <h3 class="text-sm font-semibold" data-testid="forecast-journal-heading">{heading}</h3>
    {/if}
    {#if journal.entries.length > 0}
        <input
            type="search"
            class="input w-full max-w-md input-sm"
            placeholder="Search descriptions, accounts, amounts…"
            aria-label="Search the generated transactions"
            data-testid="forecast-journal-search"
            value={query}
            oninput={(e) => search(e.currentTarget.value)}
        />
    {/if}
    <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted">
        <p data-testid="forecast-journal-count">
            {#if journal.entries.length === 0}
                The scenario generates no transactions over these periods.
            {:else if needle === ""}
                Generated transactions {first}–{last} of {journal.total}{journal.truncated ? ` (the first ${journal.entries.length} are listed)` : ""}.
            {:else if matching.length === 0}
                No generated transaction matches “{query.trim()}”{journal.truncated ? ` among the first ${journal.entries.length} listed` : ""}.
            {:else}
                Matching {first}–{last} of {matching.length}{journal.truncated
                    ? `, searching the first ${journal.entries.length} of ${journal.total} listed`
                    : ""}.
            {/if}
        </p>
        {@render pager()}
    </div>

    {#if shown.length > 0}
        <!-- Below sm the date column goes (it is empty on every posting row, a
             quarter of a phone's width) and the date leads the description. -->
        <div class="ll-sticky-col overflow-x-auto rounded-box border border-base-content/10">
            <table class="table table-sm [&_tbody_tr]:border-0">
                <thead>
                    <tr class="text-[0.65rem] text-muted">
                        <th class="hidden w-28 font-normal sm:table-cell">Date</th>
                        <th class="font-normal"><span class="sm:hidden">Date · </span>Description · account</th>
                        <th class="w-36 text-right font-normal">Amount</th>
                    </tr>
                </thead>
                {#each shown as entry (entry.txn.index)}
                    <tbody class="border-t-2 border-base-content/10" data-testid="forecast-entry" data-origin={entry.origin.kind} data-key={entry.origin.key}>
                        <tr class="[&>td]:pt-3 [&>td]:pb-1">
                            <td class="hidden align-baseline font-mono text-xs whitespace-nowrap tabular-nums sm:table-cell">{entry.txn.date}</td>
                            <td class="font-medium" colspan="2">
                                <span class="mr-2 font-mono text-xs font-normal whitespace-nowrap tabular-nums sm:hidden">{entry.txn.date}</span>
                                <span>{entry.txn.description}</span>
                                {#if onOrigin === undefined}
                                    <span class="ml-2 badge badge-ghost font-mono badge-xs" title="From the scenario's {entry.origin.kind} {entry.origin.key}">
                                        {originLabel(entry)}
                                    </span>
                                {:else}
                                    {@const key = entry.origin.key}
                                    <button
                                        type="button"
                                        class="ml-2 badge cursor-pointer badge-ghost font-mono badge-xs font-normal hover:badge-primary"
                                        title="Show the scenario entry this came from"
                                        aria-label="{originLabel(entry)}: show the scenario entry that made {entry.txn.description} on {entry.txn.date}"
                                        data-testid="forecast-origin"
                                        onclick={() => onOrigin(key)}
                                    >
                                        {originLabel(entry)} <span aria-hidden="true">↓</span>
                                    </button>
                                {/if}
                            </td>
                        </tr>
                        {#each entry.txn.postings as posting, p (p)}
                            {@const rule = generatedBy(posting.tags)}
                            <tr
                                class="[&>td]:py-0.5 {rule === null ? 'text-base-content/80' : 'text-muted italic'}"
                                data-generated={rule === null ? undefined : "auto"}
                            >
                                <td class="hidden sm:table-cell"></td>
                                <td class="pl-6" title={posting.account}>
                                    <AccountLabel name={posting.account} maxWidth={480} />
                                    {#if rule !== null}
                                        <span class="ml-1 badge badge-ghost badge-xs not-italic" title="Added by the automatic posting rule {rule}">auto</span>
                                    {/if}
                                </td>
                                <td><AmountCell amounts={posting.amounts} /></td>
                            </tr>
                        {/each}
                    </tbody>
                {/each}
            </table>
        </div>
        <div class="flex justify-end">{@render pager()}</div>
    {/if}
</div>
