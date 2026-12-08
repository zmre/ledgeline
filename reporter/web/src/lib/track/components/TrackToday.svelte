<!-- Metrics (today's Track; plan 57 §6, plan 58 C): every tracker's card,
     filtered and sorted by the options bar. Its keys (the registry's track
     scope): `1`–`9` focus a card in reading order (rows top to bottom, each
     left to right, as measured on screen), `hjkl` move to the nearest card
     that way, `space` checks off (or asks for the value), `i` the value
     field, `o`/`Enter` the detail, `f` the filter, `s` the sort, `mod+z`
     undo, `N` a new tracker. Cards always log for today. -->
<script lang="ts">
    import {untrack} from "svelte";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {neighbour, readingOrder, type Direction} from "../spatial.js";
    import {track} from "../store.svelte.js";
    import TrackerCard from "./TrackerCard.svelte";

    let {openDetail}: {openDetail: (journal: string, account: string) => void} = $props();

    let grid = $state<HTMLElement | null>(null);
    /** The shown cards' accounts in reading order, as last measured. */
    let order = $state<string[]>([]);
    /** Bumped when the grid's size changes (a new width re-flows the cards). */
    let layout = $state(0);

    /** The cards as drawn, with their accounts. */
    function cards(): {account: string; rect: DOMRect}[] {
        if (grid === null) return [];
        return [...grid.querySelectorAll<HTMLElement>('[data-testid="tracker-card"]')].map((el) => ({
            account: el.dataset.account ?? "",
            rect: el.getBoundingClientRect(),
        }));
    }

    // Re-measure the reading order once the cards are drawn, and whenever
    // the list or the grid's width changes.
    $effect(() => {
        void [track.shown, layout, grid];
        untrack(() => {
            const drawn = cards();
            order = readingOrder(drawn.map((c) => c.rect)).map((i) => drawn[i].account);
        });
    });

    $effect(() => {
        if (grid === null) return;
        const observer = new ResizeObserver(() => (layout += 1));
        observer.observe(grid);
        return () => observer.disconnect();
    });

    /** A button, link or select has the key: let it have `space` and `Enter`. */
    const onControl = (): boolean => {
        const active = document.activeElement;
        return active instanceof HTMLButtonElement || active instanceof HTMLAnchorElement || active instanceof HTMLSelectElement;
    };
    const hasCards = (): boolean => track.shown.length > 0;
    const focusedShown = () => track.shown.find((t) => t.account === track.focused) ?? null;

    function move(direction: Direction): void {
        const drawn = cards();
        const from = drawn.findIndex((c) => c.account === track.focused);
        if (from < 0) {
            track.focusAccount(order[0] ?? null);
            return;
        }
        const to = neighbour(
            drawn.map((c) => c.rect),
            from,
            direction
        );
        if (to !== null) track.focusAccount(drawn[to].account);
    }

    provideActions({
        "track-card": {run: (keys) => track.focusAccount(order[Number(keys ?? "1") - 1] ?? null), enabled: hasCards},
        "track-left": {run: () => move("left"), enabled: hasCards},
        "track-down": {run: () => move("down"), enabled: hasCards},
        "track-up": {run: () => move("up"), enabled: hasCards},
        "track-right": {run: () => move("right"), enabled: hasCards},
        "track-filter": {run: () => (track.filterFocus += 1)},
        "track-sort": {run: () => track.cycleSort()},
        "track-check": {run: () => void track.check(focusedShown()), enabled: () => focusedShown() !== null && !onControl()},
        "track-input": {run: () => (track.focusInput += 1), enabled: () => focusedShown() !== null && focusedShown()?.kind !== "check"},
        "track-undo": {run: () => void track.undoLast(), enabled: () => track.undos.length > 0},
        "track-detail": {
            run: () => {
                const t = focusedShown();
                if (t !== null) openDetail(t.journal, t.account);
            },
            enabled: () => focusedShown() !== null && !onControl(),
        },
        "track-new": {run: () => (track.newOpen = true)},
    });

    const numberOf = (account: string): number | null => {
        const at = order.indexOf(account);
        return at < 0 ? null : at + 1;
    };
</script>

<section class="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-4 pb-24" aria-label="Metrics" data-testid="track-today">
    {#if track.error !== null}
        <!-- MERGE SEAM (A): the reason is in the Problems drawer (plan 58 U14). -->
        <p class="text-base-content/70" role="alert" data-testid="track-error">
            The trackers couldn't be read. Problems (<kbd class="kbd kbd-xs">g p</kbd>) says why.
        </p>
    {:else if track.list === null}
        <p class="text-base-content/60">Loading…</p>
    {:else if track.trackers.length === 0}
        <div class="flex flex-col items-start gap-2" data-testid="track-empty">
            <p class="text-base-content/70">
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
            {#each track.shown as tracker (`${tracker.journal}|${tracker.account}`)}
                <TrackerCard {tracker} number={numberOf(tracker.account)} onOpen={() => openDetail(tracker.journal, tracker.account)} />
            {/each}
        </div>
        <p class="text-xs text-base-content/60">
            <kbd class="kbd kbd-xs">h</kbd><kbd class="kbd kbd-xs">j</kbd><kbd class="kbd kbd-xs">k</kbd><kbd class="kbd kbd-xs">l</kbd> move between cards,
            <kbd class="kbd kbd-xs">o</kbd> opens a tracker's detail, <kbd class="kbd kbd-xs">q</kbd> or the + button logs anything, any day.
        </p>
    {/if}
</section>
