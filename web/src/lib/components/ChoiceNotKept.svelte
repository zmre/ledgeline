<!-- Says that the Commodities choices made here will be forgotten when
     Ledgeline closes, and why: ui-prefs.toml is managed elsewhere, or can't be
     written. Nothing while they are saved. On every page with the control. -->
<script lang="ts">
    import {settings} from "#lib/stores/settings.svelte.js";
</script>

{#if settings.choicesNotKept !== null}
    <p class="text-sm text-muted" role="status" data-testid="commodities-not-kept">
        This Commodities choice lasts until Ledgeline closes: {settings.choicesNotKept}.
    </p>
{/if}
