<script lang="ts">
    // Settings → General (plan 53 U14): app-wide options. For now the opt-in
    // update check: the startup toggle, Check now and what the check sends.
    // App-wide and never pinnable (U1: a ledger's own file can't turn it on).
    // The tab is hidden where the engine can't check; a `?tab=general` left
    // over from elsewhere says so instead of showing an empty page.
    import UpdateSettings from "#ui/update/UpdateSettings.svelte";
    import {updates} from "#lib/update/store.svelte.js";
</script>

<section class="flex max-w-3xl flex-col gap-3" data-testid="settings-general">
    <h2 class="text-base font-semibold">Updates</h2>
    {#if updates.available}
        <UpdateSettings checker={updates} />
    {:else}
        <p class="text-sm text-muted">This copy of Ledgeline doesn't check for updates. Its version is managed by the way it was installed.</p>
    {/if}
</section>
