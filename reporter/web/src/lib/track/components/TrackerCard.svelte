<!-- One Metrics card (plan 57 §6, plan 58 C): the ring toward the period
     goal, the streak, the last seven days, then the way to log
     (LogControls: `space` checks off a check, a value field logs anything
     else, tag chips pick the entry's tags). The card itself takes focus
     (`1`–`9` in reading order, `hjkl`, a click); `number` is its place in
     reading order, shown for 1–9. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {cardKey, track} from "../store.svelte.js";
    import {cardSummary, ringFraction, streakText} from "../format.js";
    import type {Tracker} from "../types.js";
    import Dots from "./Dots.svelte";
    import LogControls from "./LogControls.svelte";
    import Ring from "./Ring.svelte";

    let {tracker, number, onOpen}: {tracker: Tracker; number: number | null; onOpen: () => void} = $props();

    let element = $state<HTMLElement | null>(null);

    const key = $derived(cardKey(tracker));
    const focused = $derived(track.focused === key);
    const fraction = $derived(ringFraction(tracker.card, tracker.better));
    const summary = $derived(cardSummary(tracker));
    const streak = $derived(streakText(tracker.card));

    // A key moved the focus here (`1`–`9`, `hjkl`, Escape from the filter):
    // take the keyboard focus, unless it is already inside or a dialog is
    // open (it keeps the keys). Loading never steals the filter's focus.
    let seen = untrack(() => track.cardFocus);
    $effect(() => {
        const asked = track.cardFocus;
        if (asked === seen) return;
        seen = asked;
        untrack(() => {
            if (focused && element !== null && !element.contains(document.activeElement) && document.querySelector('[aria-modal="true"]') === null) {
                element.focus({preventScroll: false});
            }
        });
    });
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<article
    bind:this={element}
    tabindex="0"
    class="card border bg-base-100 p-3 outline-none {focused ? 'border-primary ring-2 ring-primary/40' : 'border-base-300'}"
    aria-label="{tracker.account}: {summary}"
    data-testid="tracker-card"
    data-account={tracker.account}
    data-key={key}
    data-number={number ?? ""}
    onfocusin={() => (track.focused = key)}
>
    <header class="mb-2 flex items-center gap-2">
        {#if number !== null && number <= 9}<kbd class="kbd kbd-xs" aria-hidden="true" data-testid="card-number">{number}</kbd>{/if}
        <h3 class="min-w-0 truncate font-semibold" title={tracker.account}>{tracker.leaf}</h3>
        {#if track.journalCount > 1}
            <!-- The same account can be tracked in several journals: say which this is. -->
            <span class="min-w-0 truncate text-xs text-base-content/60" title={tracker.journal} data-testid="tracker-journal">{tracker.journal}</span>
        {/if}
        <span class="badge badge-ghost badge-sm">{tracker.kind}</span>
        {#if tracker.source !== "declared"}<span class="badge badge-outline badge-sm" title={tracker.sourceNote ?? ""}>{tracker.source}</span>{/if}
        {#if tracker.goalWarning !== null}<span class="badge badge-sm badge-warning" title={tracker.goalWarning}>goals stack</span>{/if}
        <button type="button" class="btn ml-auto btn-ghost btn-xs" data-control title="Detail (o)" onclick={onOpen}>Detail</button>
    </header>
    <div class="flex items-center gap-3">
        <Ring {fraction} done={tracker.card?.done ?? false} label={summary} />
        <div class="min-w-0 flex-1">
            <p class="text-sm tabular-nums" data-testid="tracker-summary">{summary}</p>
            {#if streak !== null}<p class="text-xs text-base-content/70" data-testid="tracker-streak">Streak {streak}</p>{/if}
            {#if tracker.target !== null}<p class="text-xs text-base-content/70">Target {tracker.target.value}{tracker.unit ? ` ${tracker.unit}` : ""}</p>{/if}
            {#if tracker.card !== null}<div class="mt-1"><Dots days={tracker.card.days} unit={tracker.unit} /></div>{/if}
        </div>
    </div>
    <LogControls {tracker} active={focused} onEscape={() => element?.focus()} />
    {#if tracker.missingCommodity !== null}
        <p class="mt-2 text-xs text-warning">
            No <code>commodity {tracker.missingCommodity}</code> directive.
            <button
                type="button"
                class="link"
                data-control
                onclick={() => (track.commodity = {journal: tracker.journal, unit: tracker.missingCommodity ?? "", near: tracker.account})}
            >
                Add it…
            </button>
        </p>
    {/if}
</article>
