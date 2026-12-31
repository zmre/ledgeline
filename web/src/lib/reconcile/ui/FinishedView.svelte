<script lang="ts">
    // It's done: what was written, the way back, and the next account that
    // needs it. The undo bar shows as after any other change; the button here
    // stays when the bar has gone.
    import {goto} from "$app/navigation";
    import {lastChange} from "#lib/stores/lastChange.svelte.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {accounts, nextInNeed} from "../accounts.svelte";
    import {reconcileHref} from "../href";
    import type {Finished} from "../types";
    import {accountName, longDay, plural} from "../words";

    let {finished, onDone}: {finished: Finished; onDone: () => void} = $props();

    const today = localToday();
    const next = $derived(nextInNeed(accounts.list, finished.account, finished.commodity));
    let first = $state<HTMLButtonElement | null>(null);
    $effect(() => first?.focus());

    const facts = $derived(
        [
            finished.ticked === 0 ? "Nothing moved" : `${plural(finished.ticked, "entry", "entries")} reconciled`,
            finished.marked === 0 ? null : `${finished.marked.toLocaleString("en-US")} newly marked cleared`,
            finished.outstanding === 0 ? null : `${finished.outstanding.toLocaleString("en-US")} still to reach the bank`,
        ].filter((fact) => fact !== null)
    );
</script>

<div class="flex flex-col items-start gap-4 rounded-box border border-success bg-base-200/40 p-6" data-testid="reconcile-finished">
    <div class="flex items-center gap-3">
        <span class="flex size-10 shrink-0 items-center justify-center rounded-full bg-success text-success-content" aria-hidden="true">
            <svg viewBox="0 0 24 24" class="size-6" fill="none" stroke="currentColor" stroke-width="3">
                <path d="m5 13 4 4L19 7" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
        </span>
        <div role="status">
            <h2 class="text-lg font-semibold">{accountName(finished.account)} is reconciled through {longDay(finished.date, today)}.</h2>
            <p class="text-sm text-base-content/80">{facts.join(" · ")}.</p>
        </div>
    </div>
    <div class="flex flex-wrap items-center gap-2">
        {#if next !== null}
            <!-- eslint-disable svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
            <button
                bind:this={first}
                type="button"
                class="btn btn-primary btn-sm"
                onclick={() => void goto(reconcileHref({account: next.account, commodity: next.commodity, changed: next.changed}))}
                data-testid="reconcile-next"
            >
                Next: {accountName(next.account)}
            </button>
            <!-- eslint-enable svelte/no-navigation-without-resolve -->
            <button type="button" class="btn btn-ghost btn-sm" onclick={onDone}>Done</button>
        {:else}
            <button bind:this={first} type="button" class="btn btn-primary btn-sm" onclick={onDone}>Done</button>
        {/if}
        <button type="button" class="btn btn-ghost btn-sm" onclick={() => void lastChange.undo()} data-testid="reconcile-undo">
            Undo <kbd class="kbd kbd-xs">z</kbd>
        </button>
    </div>
    {#if next === null}<p class="text-sm text-muted">No other account needs it now.</p>{/if}
</div>
