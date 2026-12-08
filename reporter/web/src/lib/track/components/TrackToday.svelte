<!-- Today (plan 57 §6): every tracker's card, the date chip, undo and New
     tracker. Its keys (§7.1 "Track") are the registry's track scope: `1`–`9`
     focus a card, `space` checks off, `Enter` logs the typed value, `t`/`y`
     set the date, `mod+z` undoes, `o` opens the detail, `N` a new tracker. -->
<script lang="ts">
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {track} from "../store.svelte.js";
    import TrackerCard from "./TrackerCard.svelte";

    let {openDetail}: {openDetail: (journal: string, account: string) => void} = $props();

    /** A button, link or field has the key: let it have `space` and `Enter`. */
    const onControl = (): boolean => {
        const active = document.activeElement;
        return active instanceof HTMLButtonElement || active instanceof HTMLAnchorElement || active instanceof HTMLSelectElement;
    };
    const hasCards = (): boolean => track.trackers.length > 0;

    provideActions({
        "track-card": {run: (keys) => track.focusCard(Number(keys ?? "1") - 1), enabled: hasCards},
        "track-check": {run: () => void track.check(), enabled: () => hasCards() && !onControl()},
        "track-log": {run: () => void track.logTyped(), enabled: () => hasCards() && !onControl()},
        "track-today": {run: () => (track.day = "today")},
        "track-yesterday": {run: () => (track.day = "yesterday")},
        "track-undo": {run: () => void track.undoLast(), enabled: () => track.undos.length > 0},
        "track-detail": {
            run: () => {
                const t = track.focusedTracker;
                if (t !== null) openDetail(t.journal, t.account);
            },
            enabled: () => track.focusedTracker !== null,
        },
        "track-new": {run: () => (track.newOpen = true)},
    });
</script>

<section class="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-4" aria-label="Today" data-testid="track-today">
    <div class="flex flex-wrap items-center gap-2">
        <h2 class="mr-auto text-lg font-semibold">Today</h2>
        <div class="join" role="group" aria-label="Log entries for">
            <ActionButton action="track-today" class="btn join-item btn-sm {track.day === 'today' ? 'btn-active' : ''}" pressed={track.day === "today"}>
                Today
            </ActionButton>
            <ActionButton
                action="track-yesterday"
                class="btn join-item btn-sm {track.day === 'yesterday' ? 'btn-active' : ''}"
                pressed={track.day === "yesterday"}
            >
                Yesterday
            </ActionButton>
        </div>
        <span class="text-sm text-base-content/70 tabular-nums" data-testid="track-date">{track.date}</span>
        <ActionButton action="track-undo" class="btn btn-ghost btn-sm">Undo</ActionButton>
        <ActionButton action="quick-log" class="btn btn-ghost btn-sm" />
        <ActionButton action="track-new" class="btn btn-sm" />
    </div>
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
    {:else}
        <!-- MERGE SEAM (A): warnings are in the Problems drawer (plan 58 U14). -->
        <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
            {#each track.trackers as tracker, index (`${tracker.journal}|${tracker.account}`)}
                <TrackerCard {tracker} {index} onOpen={() => openDetail(tracker.journal, tracker.account)} />
            {/each}
        </div>
        <p class="text-xs text-base-content/60">
            <kbd class="kbd kbd-xs">o</kbd> opens a tracker's detail: trends, streaks, goals and Save as report.
        </p>
    {/if}
</section>
