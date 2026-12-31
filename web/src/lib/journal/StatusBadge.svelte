<script lang="ts">
    // An entry's state as one small mark: an empty box (nothing said), a tick in
    // a box (cleared), a tick in a green circle (reconciled: on a statement that
    // agreed with the books), and `!` (pending). The four differ in shape, not
    // only in colour. `reconciled` wins over the mark in the file, because it is
    // the stronger statement of the two.
    import type {TxnStatus} from "#lib/domain/types.js";

    let {status, reconciled = false}: {status: TxnStatus; reconciled?: boolean} = $props();

    const state = $derived(reconciled ? "reconciled" : status);
</script>

{#if state === "pending"}
    <span
        class="inline-grid size-4 place-items-center rounded-sm bg-warning align-middle font-mono text-xs leading-none font-bold text-warning-content"
        title="pending"
    >
        !
    </span>
{:else}
    <span class="inline-grid size-4 place-items-center align-middle" title={state} data-status={state}>
        <svg viewBox="0 0 16 16" class="size-4" fill="none" aria-hidden="true">
            {#if state === "reconciled"}
                <circle cx="8" cy="8" r="7" class="fill-success" />
                <path d="m4.8 8.3 2.2 2.2 4.2-4.6" class="stroke-success-content" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
            {:else}
                <rect
                    x="1.75"
                    y="1.75"
                    width="12.5"
                    height="12.5"
                    rx="2.5"
                    class={state === "cleared" ? "stroke-base-content/60" : "stroke-base-content/30"}
                    stroke-width="1.25"
                />
                {#if state === "cleared"}
                    <path d="m4.8 8.3 2.2 2.2 4.2-4.6" class="stroke-base-content/80" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
                {/if}
            {/if}
        </svg>
    </span>
{/if}
