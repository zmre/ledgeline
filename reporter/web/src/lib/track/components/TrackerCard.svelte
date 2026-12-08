<!-- One Today card (plan 57 §6): the ring toward the period goal, the
     streak, the last seven days, then the way to log: `space` checks off a
     check, a number field and `Enter` log anything else, tag chips pick the
     entry's tags. The card itself takes focus (`1`–`9`, a click). -->
<script lang="ts">
    import {untrack} from "svelte";
    import {track} from "../store.svelte.js";
    import {cardChips, cardSummary, placeholderFor, ringFraction, streakText, toggleChip} from "../format.js";
    import type {Tracker} from "../types.js";
    import Dots from "./Dots.svelte";
    import Ring from "./Ring.svelte";

    let {tracker, index, onOpen}: {tracker: Tracker; index: number; onOpen: () => void} = $props();

    let element = $state<HTMLElement | null>(null);
    let input = $state<HTMLInputElement | null>(null);

    const focused = $derived(track.focused === tracker.account);
    const fraction = $derived(ringFraction(tracker.card, tracker.better));
    const summary = $derived(cardSummary(tracker));
    const streak = $derived(streakText(tracker.card));
    const chosen = $derived(track.chosen[tracker.account] ?? {});
    const busy = $derived(track.busy[tracker.account] === true);

    // The store moves focus (`1`–`9`, a reload); the card follows it, unless
    // focus is already inside it or a dialog is open (it keeps the keys).
    $effect(() => {
        if (focused && element !== null && !element.contains(document.activeElement) && document.querySelector('[aria-modal="true"]') === null) {
            element.focus({preventScroll: false});
        }
    });

    // `Enter` (or `space` on a number tracker) asks for the value field.
    let seen = track.focusInput;
    $effect(() => {
        const asked = track.focusInput;
        if (asked === seen) return;
        seen = asked;
        if (untrack(() => focused)) input?.focus();
    });

    function chip(name: string, value: string): void {
        track.chosen = {...track.chosen, [tracker.account]: toggleChip(chosen, name, value)};
    }

    function onInputKey(event: KeyboardEvent): void {
        if (event.key === "Enter") {
            event.preventDefault();
            void track.logTyped(tracker);
        } else if (event.key === "Escape") {
            event.preventDefault();
            element?.focus();
        }
    }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<article
    bind:this={element}
    tabindex="0"
    class="card border bg-base-100 p-3 outline-none {focused ? 'border-primary ring-2 ring-primary/40' : 'border-base-300'}"
    aria-label="{tracker.account}: {summary}"
    data-testid="tracker-card"
    data-account={tracker.account}
    onfocusin={() => (track.focused = tracker.account)}
>
    <header class="mb-2 flex items-center gap-2">
        {#if index < 9}<kbd class="kbd kbd-xs" aria-hidden="true">{index + 1}</kbd>{/if}
        <h3 class="truncate font-semibold" title={tracker.account}>{tracker.leaf}</h3>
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
    <div class="mt-3 flex items-center gap-2">
        {#if tracker.kind === "check"}
            <button
                type="button"
                class="btn btn-sm {tracker.card?.done ? 'btn-success' : 'btn-primary'}"
                data-control
                disabled={busy}
                onclick={() => void track.check(tracker)}
                data-testid="check-off"
            >
                {tracker.card?.done ? "Done ✓ · log again" : "Check off"}
                <kbd class="kbd kbd-xs">␣</kbd>
            </button>
        {:else}
            <input
                bind:this={input}
                class="input min-w-0 flex-1 input-sm"
                inputmode={tracker.kind === "duration" ? "text" : "decimal"}
                placeholder={placeholderFor(tracker)}
                aria-label="Value for {tracker.account}"
                value={track.typed[tracker.account] ?? ""}
                oninput={(event) => (track.typed = {...track.typed, [tracker.account]: event.currentTarget.value})}
                onkeydown={onInputKey}
                disabled={busy}
                data-testid="tracker-value"
            />
            {#if tracker.unit !== null}<span class="text-sm text-base-content/70">{tracker.unit}</span>{/if}
            <button type="button" class="btn btn-primary btn-sm" data-control disabled={busy} onclick={() => void track.logTyped(tracker)}>Log</button>
        {/if}
    </div>
    {#if tracker.chips.length > 0}
        <div class="mt-2 flex flex-wrap items-center gap-1" aria-label="Tags for the next entry">
            {#each cardChips(tracker.chips) as c (c.name)}
                <span class="text-xs text-base-content/60">{c.name}:</span>
                {#each c.values as value (value)}
                    <button
                        type="button"
                        data-control
                        class="badge badge-sm {chosen[c.name] === value ? 'badge-primary' : 'badge-ghost'}"
                        aria-pressed={chosen[c.name] === value}
                        onclick={() => chip(c.name, value)}
                    >
                        {value}
                    </button>
                {/each}
            {/each}
        </div>
    {/if}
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
