<!-- The root route: the top bar's two tabs (plan 58 U1, `?tab=`). Metrics
     is the Track area; Reports shows the report the URL names (`?report=`, so
     Back works) under its options bar. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {page} from "$app/state";
    import {app} from "#lib/app.svelte.js";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import ReportView from "#lib/components/ReportView.svelte";
    import ReportsBar from "#lib/components/ReportsBar.svelte";
    import {tabOf} from "#lib/shell.js";
    import {shell} from "#lib/shell.svelte.js";
    import MetricsTab from "#lib/track/MetricsTab.svelte";
    // MERGE SEAM (editor): first-run starters.
    import Starters from "#lib/components/editor/Starters.svelte";

    // The report shown is the URL's `?report=` (so Back works). Only the URL
    // is tracked: `select` reads and writes the app's own state (path,
    // detail, recents), which would otherwise re-run this effect forever.
    const tab = $derived(tabOf(page.url.searchParams, app.folder?.open === true ? app.reports.length : null));
    $effect(() => {
        const report = tab === "reports" ? page.url.searchParams.get("report") : null;
        untrack(() => void app.select(report));
    });
    // Settings goes back here.
    $effect(() => {
        const search = page.url.search;
        untrack(() => (shell.returnTo = search));
    });
</script>

{#if app.folderError !== null}
    <div class="p-6" role="alert">
        <p class="text-error">{app.folderError}</p>
    </div>
{:else if app.folder === null}
    <p class="p-6 text-base-content/60">Loading…</p>
{:else if !app.folder.open}
    <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center" data-testid="no-folder">
        <h2 class="text-lg font-semibold">No folder is open</h2>
        <p class="max-w-md text-base-content/70">Open a folder with your journals and reports (markdown files with <code>type: report</code>), or a journal.</p>
        {#if app.capabilities.dialogs}
            <ActionButton action="open-folder" class="btn btn-primary" />
        {:else}
            <p class="text-sm text-base-content/60">Start <code>ledgeline-reporter --server FOLDER</code> with a folder to open it here.</p>
        {/if}
    </div>
{:else if tab === "metrics"}
    <MetricsTab />
{:else}
    <ReportsBar />
    {#if app.path === null && app.reports.length === 0}
        <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6"><Starters /></div>
    {:else if app.path === null}
        <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center" data-testid="no-report">
            <p class="text-base-content/70">Browse the folder's reports, find one by name, or start a new one.</p>
            <div class="flex gap-2">
                <ActionButton action="browse" class="btn">Browse</ActionButton>
                <ActionButton action="chooser" class="btn" />
                <!-- MERGE SEAM (B): plan 58 B's New report beside Find. -->
                <ActionButton action="new-report" class="btn btn-primary">New report</ActionButton>
            </div>
        </div>
    {:else}
        <ReportView />
    {/if}
{/if}
