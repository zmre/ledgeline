<!-- Track: the slot tracker over the app's tracker store,
     which the layout reads on start and after every change on disk. Before
     time tracking is set up, the setup flow instead. `?pick=N` opens the
     account picker for slot N (the app-wide keys found it empty). The app's
     menu bar timer gives Track its Menu bar timer button and `m`. -->
<script lang="ts">
    import {page} from "$app/state";
    import {menuBarTimer} from "#lib/time/track/menuBar.svelte.js";
    import {tracker} from "#lib/time/track/tracker.svelte.js";
    import SetupView from "#lib/time/track/SetupView.svelte";
    import TrackView from "#lib/time/track/TrackView.svelte";
    import RefreshFailed from "#ui/components/RefreshFailed.svelte";

    const pick = $derived.by((): number | null => {
        const raw = page.url.searchParams.get("pick");
        return raw !== null && /^[0-9]$/.test(raw) ? Number(raw) : null;
    });
</script>

<svelte:head>
    <title>Track · Ledgeline Invoicer</title>
</svelte:head>

{#if tracker.state === null}
    {#if tracker.loadError !== null}
        <div class="mx-auto alert max-w-xl alert-warning" role="alert" data-testid="time-track-error">
            <span>Time tracking couldn't be read. {tracker.loadError}</span>
            <button type="button" class="btn btn-sm" onclick={() => void tracker.refresh()}>Try again</button>
        </div>
    {:else}
        <p class="text-sm text-base-content/60">Loading…</p>
    {/if}
{:else if !tracker.state.configured && tracker.state.setup !== undefined}
    <SetupView offer={tracker.state.setup} api={tracker.api} onDone={() => void tracker.refresh()} />
{:else}
    <RefreshFailed error={tracker.refreshError} onRetry={() => void tracker.refresh()} testid="time-track-refresh-failed" />
    {#key pick}
        <TrackView {tracker} {pick} menuBar={menuBarTimer} />
    {/key}
{/if}
