<!-- Metrics (today's Track): every tracker's card,
     filtered and sorted by the options bar. Its keys (the registry's track
     scope): `1`–`9` focus a card in reading order (rows top to bottom, each
     left to right, as measured on screen), `hjkl` move to the nearest card
     that way, `space` checks off (or asks for the value), `i` the value
     field, `o`/`Enter` the detail, `f` the filter, `s` the sort, `mod+z`
     undo, `N` a new tracker. Cards always log for today. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import RefreshFailed from "#ui/components/RefreshFailed.svelte";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {neighbour, readingOrder, type Direction} from "../spatial.js";
    import {cardKey, track} from "../store.svelte.js";
    import TrackerCard from "./TrackerCard.svelte";

    let {openDetail}: {openDetail: (journal: string, account: string) => void} = $props();

    let grid = $state<HTMLElement | null>(null);
    /** The shown cards' keys in reading order, as last measured. */
    let order = $state<string[]>([]);
    /** Bumped when the grid's size changes (a new width re-flows the cards). */
    let layout = $state(0);

    // Opened, or back from a tracker's detail.
    onMount(() => track.settleOrder());

    /** The cards as drawn, with their keys. */
    function cards(): {key: string; rect: DOMRect}[] {
        if (grid === null) return [];
        return [...grid.querySelectorAll<HTMLElement>('[data-testid="tracker-card"]')].map((el) => ({
            key: el.dataset.key ?? "",
            rect: el.getBoundingClientRect(),
        }));
    }

    // Re-measure the reading order once the cards are drawn, and whenever
    // the list or the grid's width changes.
    $effect(() => {
        void [track.shown, layout, grid];
        untrack(() => {
            const drawn = cards();
            order = readingOrder(drawn.map((c) => c.rect)).map((i) => drawn[i].key);
        });
    });

    $effect(() => {
        if (grid === null) return;
        const observer = new ResizeObserver(() => (layout += 1));
        observer.observe(grid);
        return () => observer.disconnect();
    });

    const hasCards = (): boolean => track.shown.length > 0;
    const focusedShown = () => track.shown.find((t) => cardKey(t) === track.focused) ?? null;

    function move(direction: Direction): void {
        const drawn = cards();
        const from = drawn.findIndex((c) => c.key === track.focused);
        if (from < 0) {
            track.focusCard(order[0] ?? null);
            return;
        }
        const to = neighbour(
            drawn.map((c) => c.rect),
            from,
            direction
        );
        if (to !== null) track.focusCard(drawn[to].key);
    }

    provideActions({
        "track-card": {run: (keys) => track.focusCard(order[Number(keys ?? "1") - 1] ?? null), enabled: hasCards},
        "track-left": {run: () => move("left"), enabled: hasCards},
        "track-down": {run: () => move("down"), enabled: hasCards},
        "track-up": {run: () => move("up"), enabled: hasCards},
        "track-right": {run: () => move("right"), enabled: hasCards},
        "track-filter": {run: () => (track.filterFocus += 1)},
        "track-sort": {run: () => track.cycleSort()},
        "track-check": {
            run: (keys) => {
                if (keys === " " && activateFocused()) return;
                void track.check(focusedShown());
            },
            enabled: () => focusedShown() !== null,
        },
        "track-input": {run: () => (track.focusInput += 1), enabled: () => focusedShown() !== null && focusedShown()?.kind !== "check"},
        "track-undo": {run: () => void track.undoLast(), enabled: () => track.undos.length > 0},
        "track-detail": {
            run: (keys) => {
                if (keys === "Enter" && activateFocused()) return;
                const t = focusedShown();
                if (t !== null) openDetail(t.journal, t.account);
            },
            enabled: () => focusedShown() !== null,
        },
        "track-new": {run: () => (track.newOpen = true)},
    });

    const numberOf = (key: string): number | null => {
        const at = order.indexOf(key);
        return at < 0 ? null : at + 1;
    };
</script>

<section class="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-4 pb-24" aria-label="Metrics" data-testid="track-today">
    {#if track.error !== null && track.list !== null}
        <RefreshFailed error={new Error(track.error)} onRetry={() => void track.load()} />
    {/if}
    {#if track.error !== null && track.list === null}
        <!-- The reason is in the Problems drawer. -->
        <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
            <p class="text-base-content/70" role="alert" data-testid="track-error">
                The trackers couldn't be read. Problems (<kbd class="kbd kbd-xs">g p</kbd>) says why.
            </p>
            <button type="button" class="btn btn-sm" data-control onclick={() => void track.load()}>Try again</button>
        </div>
    {:else if track.list === null}
        <p class="text-base-content/60">Loading…</p>
    {:else if track.trackers.length === 0}
        <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center" data-testid="track-empty">
            <p class="max-w-md text-base-content/70">
                No trackers yet. A tracker is an account with a <code>track:</code> tag, or one whose entries are all <code>(virtual)</code>.
            </p>
            <ActionButton action="track-new" class="btn btn-primary btn-sm" />
        </div>
    {:else if track.shown.length === 0}
        <p class="text-base-content/70" data-testid="track-no-match">
            No tracker matches “{track.filter}”. <kbd class="kbd kbd-xs">Esc</kbd> clears the filter.
        </p>
    {:else}
        <div bind:this={grid} class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3" data-testid="track-grid">
            {#each track.shown as tracker (cardKey(tracker))}
                <TrackerCard {tracker} number={numberOf(cardKey(tracker))} onOpen={() => openDetail(tracker.journal, tracker.account)} />
            {/each}
        </div>
        <p class="text-xs text-base-content/60">
            <kbd class="kbd kbd-xs">h</kbd><kbd class="kbd kbd-xs">j</kbd><kbd class="kbd kbd-xs">k</kbd><kbd class="kbd kbd-xs">l</kbd> move between cards,
            <kbd class="kbd kbd-xs">o</kbd> opens a tracker's detail, <kbd class="kbd kbd-xs">q</kbd> or the + button logs anything, any day.
        </p>
    {/if}
</section>
