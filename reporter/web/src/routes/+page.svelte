<script lang="ts">
    import {untrack} from "svelte";
    import {page} from "$app/state";
    import {app} from "#lib/app.svelte.js";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import ReportView from "#lib/components/ReportView.svelte";
    // MERGE SEAM (editor): first-run starters.
    import Starters from "#lib/components/editor/Starters.svelte";

    // The report shown is the URL's `?report=` (so Back works). Only the URL
    // is tracked: `select` reads and writes the app's own state (path,
    // detail, recents), which would otherwise re-run this effect forever.
    $effect(() => {
        const report = page.url.searchParams.get("report");
        untrack(() => void app.select(report));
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
{:else if app.path === null && app.reports.length === 0}
    <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6"><Starters /></div>
{:else if app.path === null}
    <!-- MERGE SEAM (B): plan 58 B's empty state: Find a report, or a new one. -->
    <div class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center" data-testid="no-report">
        <p class="text-base-content/70">Find a report, or start a new one.</p>
        <div class="flex gap-2">
            <ActionButton action="chooser" class="btn" />
            <ActionButton action="new-report" class="btn btn-primary">New report</ActionButton>
        </div>
    </div>
{:else}
    <ReportView />
{/if}
