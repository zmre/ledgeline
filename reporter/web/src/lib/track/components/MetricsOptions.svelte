<!-- Metrics' options (plan 58 C, U3): the filter field, the sort order, New
     tracker and Undo, as one self-contained component for the Metrics tab's
     options bar (section A's MetricsBar slot). Its only input is
     `openDetail`; everything else is the track store. The filter has the focus when Metrics opens (and on `f`): typing
     filters the cards, `Enter` opens the first match's detail, `Escape`
     (or `↓`) clears it and hands the keys to the cards. -->
<script lang="ts">
    import {imeComposing} from "#lib/keys/ime.js";
    import {onMount, untrack} from "svelte";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {SORT_LABELS, SORTS, type TrackerSort} from "../find.js";
    import {track} from "../store.svelte.js";

    let {openDetail}: {openDetail: (journal: string, account: string) => void} = $props();

    let field = $state<HTMLInputElement | null>(null);

    const count = $derived(track.shown.length);

    onMount(() => {
        field?.focus();
    });

    // `f` asks for the field again.
    let seen = untrack(() => track.filterFocus);
    $effect(() => {
        const asked = track.filterFocus;
        if (asked === seen) return;
        seen = asked;
        field?.focus();
        field?.select();
    });

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (event.key === "Enter") {
            event.preventDefault();
            const first = track.shown[0];
            if (first !== undefined) openDetail(first.journal, first.account);
        } else if (event.key === "Escape") {
            // Ours: the page's Escape (Back) must not see it.
            event.preventDefault();
            event.stopPropagation();
            track.filter = "";
            field?.blur();
            void track.focusGrid();
        } else if (event.key === "ArrowDown") {
            event.preventDefault();
            field?.blur();
            void track.focusGrid();
        }
    }
</script>

<div class="flex flex-wrap items-center gap-2" role="toolbar" aria-label="Metrics options" data-testid="metrics-options-bar">
    <label class="input w-full max-w-xs input-sm">
        <span class="text-base-content/60">Filter</span>
        <input
            bind:this={field}
            class="grow"
            type="search"
            placeholder="run, check, mi…"
            autocomplete="off"
            spellcheck="false"
            aria-label="Filter trackers"
            aria-describedby="metrics-filter-count"
            bind:value={track.filter}
            {onkeydown}
            data-testid="metrics-filter"
        />
    </label>
    <span id="metrics-filter-count" class="text-xs text-base-content/60 tabular-nums" aria-live="polite">
        {#if track.filter.trim() !== ""}{count} of {track.trackers.length}{/if}
    </span>
    <label class="ml-auto flex items-center gap-1 text-sm">
        <span class="text-base-content/70">Sort</span>
        <select
            class="select w-auto select-sm"
            aria-label="Sort trackers (s)"
            title="Sort (s)"
            value={track.sort}
            onchange={(event) => (track.sort = event.currentTarget.value as TrackerSort)}
            data-testid="metrics-sort"
        >
            {#each SORTS as sort (sort)}<option value={sort}>{SORT_LABELS[sort]}</option>{/each}
        </select>
    </label>
    <ActionButton action="track-undo" class="btn btn-ghost btn-sm">Undo</ActionButton>
    <ActionButton action="track-new" class="btn btn-sm" />
</div>
