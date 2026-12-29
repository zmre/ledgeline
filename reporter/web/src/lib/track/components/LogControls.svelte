<!-- The way to log one tracker, shared by its
     Metrics card and its detail page: a check's "Check off" button, or a
     value field whose `Enter` logs (`Escape` hands the keys back), and the
     tag chips for the next entry. Entries go to today; another day is the
     quick logger's. `active`: this is where `space`/`i` send the focus
     when they ask for the value field. -->
<script lang="ts">
    import {imeComposing} from "#ui/keys/ime.js";
    import {untrack} from "svelte";
    import {cardKey, track} from "../store.svelte.js";
    import {cardChips, doneToday, placeholderFor, toggleChip} from "../format.js";
    import type {Tracker} from "../types.js";

    let {tracker, active, onEscape}: {tracker: Tracker; active: boolean; onEscape?: () => void} = $props();

    let input = $state<HTMLInputElement | null>(null);

    // Per card: the same account tracked in two journals is two cards.
    const key = $derived(cardKey(tracker));
    const chosen = $derived(track.chosen[key] ?? {});
    const busy = $derived(track.busy[key] === true);

    // `space` on a number tracker, or `i`, asks for the value field.
    let seen = untrack(() => track.focusInput);
    $effect(() => {
        const asked = track.focusInput;
        if (asked === seen) return;
        seen = asked;
        if (untrack(() => active)) input?.focus();
    });

    function chip(name: string, value: string): void {
        track.chosen = {...track.chosen, [key]: toggleChip(chosen, name, value)};
    }

    function onInputKey(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (event.key === "Enter") {
            event.preventDefault();
            if (!event.repeat) void track.logTyped(tracker);
        } else if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            input?.blur();
            onEscape?.();
        }
    }
</script>

<div class="mt-3 flex items-center gap-2" data-testid="log-controls">
    {#if tracker.kind === "check"}
        <button
            type="button"
            class="btn btn-sm {doneToday(tracker.card) ? 'btn-success' : 'btn-primary'}"
            data-control
            disabled={busy}
            onclick={() => void track.check(tracker)}
            data-testid="check-off"
        >
            {doneToday(tracker.card) ? "Done today ✓ · log again" : "Check off"}
            <kbd class="kbd kbd-xs">␣</kbd>
        </button>
    {:else}
        <input
            bind:this={input}
            class="input min-w-0 flex-1 input-sm"
            inputmode={tracker.kind === "duration" ? "text" : "decimal"}
            placeholder={placeholderFor(tracker)}
            aria-label="Value for {tracker.account}"
            value={track.typed[key] ?? ""}
            oninput={(event) => (track.typed = {...track.typed, [key]: event.currentTarget.value})}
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
