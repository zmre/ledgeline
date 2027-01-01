<script lang="ts">
    // "Fill in missing details": entries imported before gain the notes, check
    // numbers, tags and reconciled marks their file has and they don't. An
    // offer, with everything it changes listed before anything is written.
    //
    // For a whole-book export and for a bank statement alike. The statement's
    // preview brings its list with it; an export's is read when it is opened.
    import {counted} from "../bookMapping";
    import {accountWords, canFill, detailWords, fillOffer, hasFill, leftWords} from "../bookFill";
    import type {BookFill, FillCounts, FoundAccount, FoundDetail, FoundEntry} from "../importTypes";

    /** Entries read so far, of how many. */
    interface Listing {
        readonly total: number;
        readonly entries: readonly FoundEntry[];
        readonly accounts?: readonly FoundAccount[];
    }

    let {
        fill,
        file = "file",
        filling,
        disabled = false,
        added,
        kept = null,
        onFilling,
        onList,
    }: {
        fill: (FillCounts & Partial<Pick<BookFill, "accounts" | "marked">>) | null;
        /** What the details come from: `file` or `statement`. */
        file?: string;
        /** The user wants them filled in. */
        filling: boolean;
        disabled?: boolean;
        /** The entries that gain something, as far as they are read. */
        added: Listing | "failed" | null;
        /** The ones that don't, because something else is there. Null when they aren't listed here. */
        kept?: Listing | "failed" | null;
        onFilling: (filling: boolean) => void;
        /** Read the list, or the next page of it. */
        onList?: (kept: boolean) => void;
    } = $props();

    let showAdded = $state(false);
    let showKept = $state(false);

    // Read when it is opened, and again when the preview under it changes.
    $effect(() => {
        if (showAdded && added === null) onList?.(false);
    });
    $effect(() => {
        if (showKept && kept === null) onList?.(true);
    });
</script>

{#snippet details(items: readonly FoundDetail[])}
    <ul>
        {#each items as detail, i (i)}<li class="[overflow-wrap:anywhere] whitespace-pre-wrap">{detailWords(detail)}</li>{/each}
    </ul>
{/snippet}

{#snippet list(listing: Listing | "failed" | null, side: "added" | "kept")}
    {#if listing === "failed"}
        <p class="mt-2 text-error-text" role="alert">
            These entries couldn't be read.
            <button type="button" class="btn btn-xs" onclick={() => onList?.(side === "kept")}>Try again</button>
        </p>
    {:else if listing === null}
        <p class="mt-2 text-muted"><span class="loading loading-xs loading-spinner"></span> Reading them</p>
    {:else}
        <ul class="mt-2 max-h-96 divide-y divide-base-content/10 overflow-auto" data-testid={`fill-${side}`}>
            {#each side === "added" ? (listing.accounts ?? []) : [] as account (account.account)}
                <li class="flex flex-wrap gap-x-4 py-1.5" data-testid="fill-account">
                    <span class="min-w-0 grow basis-56 [overflow-wrap:anywhere]">{account.account}</span>
                    <ul class="min-w-0 grow-[2] basis-72">
                        {#each accountWords(account) as words (words)}<li class="[overflow-wrap:anywhere]">{words}</li>{/each}
                    </ul>
                </li>
            {/each}
            {#each listing.entries as entry, i (i)}
                <li class="flex flex-wrap gap-x-4 py-1.5" data-testid="fill-entry">
                    <span class="min-w-0 grow basis-56 [overflow-wrap:anywhere]">
                        <span class="text-muted tabular-nums">{entry.date}</span>
                        {entry.description}
                    </span>
                    <div class="min-w-0 grow-[2] basis-72">{@render details(entry[side])}</div>
                </li>
            {/each}
        </ul>
        {#if listing.total > listing.entries.length}
            {@const left = listing.total - listing.entries.length}
            {#if onList === undefined}
                <p class="mt-1 text-muted">And {counted(left, "more", "more")}.</p>
            {:else}
                <button type="button" class="btn mt-1 btn-ghost btn-xs" onclick={() => onList(side === "kept")} data-testid={`fill-more-${side}`}>
                    Show more, {counted(left, "is", "are")} left
                </button>
            {/if}
        {/if}
    {/if}
{/snippet}

{#if hasFill(fill)}
    <section class="flex flex-col gap-2 rounded-box border border-base-content/10 p-3 text-sm" aria-label="Fill in missing details" data-testid="fill">
        {#if canFill(fill)}
            <label class="flex cursor-pointer items-baseline gap-2 text-sm font-semibold tracking-tight">
                <input
                    type="checkbox"
                    class="checkbox translate-y-0.5 checkbox-sm"
                    checked={filling}
                    {disabled}
                    onchange={(event) => onFilling(event.currentTarget.checked)}
                    data-testid="fill-details"
                />
                Fill in missing details
            </label>
            <p data-testid="fill-offer">
                {fillOffer(fill, file)} This adds them. Only empty places are filled: payees, categories, amounts and anything you wrote stay as they are.
            </p>
            <details bind:open={showAdded}>
                <summary class="cursor-pointer" data-testid="fill-show">Show what would be added</summary>
                {#if (fill.marked ?? 0) > 0}
                    <p class="mt-2">{counted(fill.marked ?? 0, "line")} would also be marked reconciled, as the file says.</p>
                {/if}
                {@render list(added, "added")}
            </details>
        {/if}
        {#each leftWords(fill) as words, i (i)}
            {#if i === 0 && fill.kept > 0 && onList !== undefined}
                <details bind:open={showKept}>
                    <summary class="cursor-pointer text-muted" data-testid="fill-left">{words}</summary>
                    {@render list(kept, "kept")}
                </details>
            {:else}
                <p class="text-muted" data-testid="fill-left">{words}</p>
            {/if}
        {/each}
    </section>
{/if}
