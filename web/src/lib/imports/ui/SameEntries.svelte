<script lang="ts">
    // "Probably the same": new entries of the file that look like ones the
    // journal has already, each beside the one it looks like. They aren't added;
    // a tick says that one is another transaction after all.
    import {untrack} from "svelte";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {counted} from "../bookMapping";
    import {alikeWords, sameOffer} from "../bookSame";
    import {qbJournalStore} from "../qbJournalStore.svelte";

    let {count, disabled = false}: {count: number; disabled?: boolean} = $props();

    const list = $derived(qbJournalStore.similar);

    function more(): void {
        const url = settings.serverUrl;
        if (url !== null) void qbJournalStore.loadSimilar(url);
    }

    // Read at once, and again when the preview under it changes: what is left out has to be seen.
    $effect(() => {
        if (list === null) untrack(more);
    });
</script>

{#snippet side(label: string, entry: {readonly date: string; readonly description: string; readonly amount: string}, muted: boolean)}
    <span class={["flex min-w-0 grow basis-64 items-baseline gap-2", muted && "text-muted"]}>
        <span class="w-14 shrink-0 text-xs text-muted">{label}</span>
        <span class="shrink-0 tabular-nums">{entry.date}</span>
        <span class="min-w-0 grow [overflow-wrap:anywhere]">{entry.description}</span>
        <span class="shrink-0 tabular-nums">{entry.amount}</span>
    </span>
{/snippet}

<section class="flex flex-col gap-2 rounded-box border border-warning/50 p-3 text-sm" aria-label="Probably the same" data-testid="same">
    <h3 class="font-semibold tracking-tight">Probably the same</h3>
    <p data-testid="same-offer">{sameOffer(count)}</p>
    {#if list === "failed"}
        <p class="text-error-text" role="alert">
            These entries couldn't be read.
            <button type="button" class="btn btn-xs" onclick={more}>Try again</button>
        </p>
    {:else if list === null}
        <p class="text-muted"><span class="loading loading-xs loading-spinner"></span> Reading them</p>
    {:else}
        <ul class="max-h-96 divide-y divide-base-content/10 overflow-auto" data-testid="same-list">
            {#each list.entries as entry, i (i)}
                <li data-testid="same-entry">
                    <label class="flex cursor-pointer items-start gap-3 py-2">
                        <input
                            type="checkbox"
                            class="checkbox checkbox-sm"
                            checked={qbJournalStore.isAddedAnyway(entry.id)}
                            {disabled}
                            aria-label={`Add ${entry.description} of ${entry.date} too`}
                            onchange={(event) => qbJournalStore.setAddedAnyway(entry.id, event.currentTarget.checked)}
                        />
                        <span class="flex min-w-0 grow flex-col gap-1">
                            <span class="flex flex-wrap gap-x-6 gap-y-1">
                                {@render side("In the file", entry, !qbJournalStore.isAddedAnyway(entry.id))}
                                {@render side("Yours", entry.existing, false)}
                            </span>
                            <span class="text-xs text-muted">{alikeWords(entry.same)}, in {entry.account}</span>
                        </span>
                    </label>
                </li>
            {/each}
        </ul>
        {#if list.total > list.entries.length}
            <button type="button" class="btn self-start btn-ghost btn-xs" onclick={more} data-testid="same-more">
                Show more, {counted(list.total - list.entries.length, "is", "are")} left
            </button>
        {/if}
    {/if}
</section>
