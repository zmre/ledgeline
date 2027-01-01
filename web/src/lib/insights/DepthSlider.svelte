<!-- Account-depth slider, 1..max: daisyUI range with tick labels, or one line
     (`inline`) with the depth written out, for the panel's header. -->
<script lang="ts">
    let {depth = $bindable(), max, inline = false}: {depth: number; max: number; inline?: boolean} = $props();

    const top = $derived(Math.max(1, max));
    const ticks = $derived(Array.from({length: top}, (_, i) => i + 1));
</script>

{#if inline}
    <label class="flex items-center gap-2 text-xs whitespace-nowrap">
        <span class="text-muted">Account depth</span>
        <input type="range" min="1" max={top} step="1" bind:value={depth} class="range w-20 range-primary range-xs" aria-label="Account depth" />
        <span class="tabular-nums" aria-hidden="true">{Math.min(depth, top)}<span class="text-muted">&nbsp;of {top}</span></span>
    </label>
{:else}
    <label class="block w-full max-w-xs">
        <span class="label-text mb-1 block text-xs text-muted">Account depth</span>
        <input type="range" min="1" max={top} step="1" bind:value={depth} class="range w-full range-primary range-xs" aria-label="Account depth" />
        <div class="mt-1 flex justify-between px-0.5 font-mono text-[0.65rem] text-base-content/60" aria-hidden="true">
            {#each ticks as t (t)}
                <span class={t === depth ? "font-bold text-base-content" : ""}>{t}</span>
            {/each}
        </div>
    </label>
{/if}
