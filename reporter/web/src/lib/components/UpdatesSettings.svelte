<!-- Settings → General's "Updates": the check for a newer release, shared
     with Ledgeline and the Invoicer through the global ui-prefs.toml. Hidden
     where this copy never checks (Nix, the iOS app). -->
<script lang="ts">
    import UpdateSettings from "#ui/update/UpdateSettings.svelte";
    import {updates} from "#lib/update.svelte.js";
</script>

{#if updates.available}
    <section class="mt-6 flex max-w-3xl flex-col gap-1" aria-label="Updates" data-testid="updates-settings-section">
        <h3 class="font-semibold">Updates</h3>
        <p class="text-xs text-base-content/60">Shared with Ledgeline and the Invoicer: one answer covers all three apps.</p>
        <UpdateSettings checker={updates} />
    </section>
{/if}
