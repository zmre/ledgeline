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
    import RememberLastReport from "#lib/components/RememberLastReport.svelte";
    import {goto} from "$app/navigation";
    import {tabHref} from "#lib/nav.js";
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
    // A folder that remembers its last report reopens it, once, when the app
    // starts on it with no report (or tab) named in the URL.
    $effect(() => {
        const open = app.folder?.open === true;
        const bare = !page.url.searchParams.has("report") && !page.url.searchParams.has("tab");
        if (!open || !bare) return;
        untrack(() => {
            void app.lastReportToRestore().then((path) => {
                // eslint-disable-next-line svelte/no-navigation-without-resolve -- tabHref resolve()s the path; only the query is added
                if (path !== null && !page.url.searchParams.has("report")) void goto(tabHref("reports", {report: path}), {replaceState: true});
            });
        });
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
        <!-- MERGE SEAM (samples): try Reporter on invented books (plan 57 §12). -->
        <ActionButton action="open-sample" class="btn btn-ghost btn-sm" />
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
                <ActionButton action="browse" class="btn" showKeys>Browse</ActionButton>
                <ActionButton action="chooser" class="btn" showKeys />
                <!-- MERGE SEAM (B): plan 58 B's New report beside Find. -->
                <ActionButton action="new-report" class="btn btn-primary" showKeys>New report</ActionButton>
            </div>
            <RememberLastReport class="mt-4 text-base-content/70" />
        </div>
    {:else}
        <ReportView />
    {/if}
{/if}
