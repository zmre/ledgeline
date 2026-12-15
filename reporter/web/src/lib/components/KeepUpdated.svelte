<!-- "Keep dashboards updated" (Settings → General): Ledgeline's own
     automatic sync, the global `autoSync`, so turning it on here turns it on
     in Ledgeline too. Reporter has no other sync setting: what is synced and
     how is set up in Ledgeline. A folder's `ledgeline.toml` `[ui] autoSync`
     pin wins, and then the toggle only shows it. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {app} from "#lib/app.svelte.js";
    import {syncStore} from "#lib/sync/store.svelte.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";

    onMount(() => {
        void uiPrefs.refreshAutoSync();
        void syncStore.refresh();
    });

    async function change(on: boolean): Promise<void> {
        try {
            await uiPrefs.setAutoSync(on);
            void syncStore.refresh();
        } catch (error) {
            app.say(`The setting wasn't saved: ${error instanceof Error ? error.message : String(error)}`, "error");
        }
    }
</script>

<section class="mt-6 flex flex-col gap-1" aria-label="Sync" data-testid="keep-updated-section">
    <h3 class="font-semibold">Sync</h3>
    <label class="flex items-center gap-2 text-sm {uiPrefs.autoSyncPinned ? 'cursor-not-allowed opacity-70' : 'cursor-pointer'}">
        <input
            type="checkbox"
            class="toggle toggle-sm"
            checked={uiPrefs.autoSync}
            disabled={uiPrefs.autoSyncPinned}
            onchange={(e) => void change(e.currentTarget.checked)}
            data-testid="keep-updated"
        />
        <span>Keep dashboards updated</span>
    </label>
    <p class="text-xs text-base-content/60">
        Runs Ledgeline's sync in the background, so new bank and statement transactions reach your dashboards. It is the same setting as Ledgeline's automatic
        sync. While Ledgeline has these books open on this computer, Ledgeline does the syncing.
    </p>
    {#if uiPrefs.autoSyncPinned}
        <p class="text-xs text-base-content/60" data-testid="keep-updated-pinned">Set for this folder in its <code>ledgeline.toml</code>.</p>
    {/if}
    {#if app.folder?.open === true && !syncStore.status.available}
        <p class="text-xs text-base-content/60" data-testid="keep-updated-none">This folder has no sync set up. Set it up in Ledgeline.</p>
    {/if}
</section>
