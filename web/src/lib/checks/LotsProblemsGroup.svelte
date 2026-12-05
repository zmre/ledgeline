<!-- The Problems drawer's "hledger version" group (plan 55 D10): one warning
     when the book uses lots and the hledger Ledgeline runs is 1.x, which
     tracks no lots, so its own reports read the book differently. It comes
     from `/api/lots/status`, not `/api/diagnostics`: the configured hledger is
     the app's, not the journal's. Ledgeline keeps working either way. -->
<script lang="ts">
    import {hledger1Warning} from "#lib/holdings/lots.js";
    import {lotsStatus} from "#lib/stores/lots.svelte.js";

    const warning = $derived(hledger1Warning(lotsStatus.value));
</script>

{#if warning !== null}
    <section data-testid="lots-problems-group">
        <h3 class="flex items-center gap-2 pb-1 text-sm font-medium">
            <span class="badge badge-sm badge-warning">1</span>
            hledger 1.x and lots
        </h3>
        <p class="rounded-lg bg-base-100/40 p-2 text-xs [overflow-wrap:anywhere]">{warning}</p>
    </section>
{/if}
