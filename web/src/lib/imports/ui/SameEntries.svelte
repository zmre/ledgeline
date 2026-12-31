<script lang="ts">
    // "Probably the same": new entries of the file that look like ones the
    // journal has already, each beside the one it looks like. They aren't added;
    // a tick says that one is another transaction after all. A transfer whose
    // other side may be there, and one that does more than the entry it looks
    // like, are ticked to begin with.
    import {untrack} from "svelte";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {alikeWords, answerWords, isTransfer, partOffer, sameOffer, transferOffer} from "../bookSame";
    import {qbJournalStore} from "../qbJournalStore.svelte";
    import SamePair from "./SamePair.svelte";

    let {count, disabled = false}: {count: number; disabled?: boolean} = $props();

    const list = $derived(qbJournalStore.similar);
    const transfers = $derived(Array.isArray(list) ? list.filter(isTransfer).length : 0);
    const parts = $derived(Array.isArray(list) ? list.filter((entry) => !entry.leftOut && !isTransfer(entry)).length : 0);
    const others = $derived(count - transfers - parts);

    function read(): void {
        const url = settings.serverUrl;
        if (url !== null) void qbJournalStore.loadSimilar(url);
    }

    // Read at once, and again for each preview that takes the place of this one,
    // though the list may not have come by then: Import waits until it is seen.
    $effect(() => {
        if (qbJournalStore.preview !== null && list === null) untrack(read);
    });
</script>

<section class="flex flex-col gap-2 rounded-box border border-warning/50 p-3 text-sm" aria-label="Probably the same" data-testid="same">
    <h3 class="font-semibold tracking-tight">Probably the same</h3>
    {#if others > 0}<p data-testid="same-offer">{sameOffer(others)}</p>{/if}
    {#if parts > 0}<p data-testid="same-parts">{partOffer(parts)}</p>{/if}
    {#if transfers > 0}<p data-testid="same-transfers">{transferOffer(transfers)}</p>{/if}
    {#if list === "failed"}
        <p class="text-error-text" role="alert">
            These entries couldn't be read.
            <button type="button" class="btn btn-xs" onclick={read}>Try again</button>
        </p>
    {:else if list === null}
        <p class="text-muted"><span class="loading loading-xs loading-spinner"></span> Reading them</p>
    {:else}
        <ul class="max-h-96 divide-y divide-base-content/10 overflow-auto" data-testid="same-list">
            {#each list as entry, i (i)}
                {@const reviewed = qbJournalStore.isReviewed(entry.id)}
                <li data-testid="same-entry">
                    <label class="flex cursor-pointer items-start gap-3 py-2">
                        <input
                            type="checkbox"
                            class="checkbox checkbox-sm"
                            checked={qbJournalStore.isAddedAnyway(entry)}
                            disabled={disabled || reviewed}
                            aria-label={`Add ${entry.description} of ${entry.date} too`}
                            onchange={(event) => qbJournalStore.setAddedAnyway(entry, event.currentTarget.checked)}
                        />
                        <span class="flex min-w-0 grow flex-col gap-1">
                            <SamePair {entry} muted={!qbJournalStore.isAddedAnyway(entry)} />
                            <span class="text-xs text-muted">
                                {alikeWords(entry.same)}, in {entry.account}{reviewed ? ". You changed it in the review, so it is added." : ""}
                            </span>
                            <span class="text-xs [overflow-wrap:anywhere] text-muted" data-testid="same-answer">
                                {answerWords(entry, qbJournalStore.isAddedAnyway(entry))}
                            </span>
                        </span>
                    </label>
                </li>
            {/each}
        </ul>
    {/if}
</section>
