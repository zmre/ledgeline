<!-- The one-time lots notice (plan 55 D1): on the first book that uses lots,
     say once that Ledgeline reads them as hledger 2 does. "Got it" saves
     `lotsNoticeSeen`, for every book. A toast like the layout's other
     notices, its button in tab order. -->
<script lang="ts">
    import {lotsStatus} from "#lib/stores/lots.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";

    const shown = $derived(lotsStatus.value?.usesLots === true && !settings.lotsNoticeSeen);
</script>

{#if shown}
    <div class="toast toast-start z-40">
        <div class="alert max-w-md alert-info" role="status" data-testid="lots-notice">
            <div class="grow text-sm break-words">
                <p class="font-medium">This book uses lots.</p>
                <p>Ledgeline reads them as hledger 2 does. hledger 1.x reads them differently, so its reports on this book won't match.</p>
            </div>
            <button type="button" class="btn shrink-0 btn-sm" onclick={() => (settings.lotsNoticeSeen = true)}>Got it</button>
        </div>
    </div>
{/if}
