<!-- One report: its header (title, view switcher, export, notices) and the
     MBR page in a frame, where the widget renders the blocks. Provides the
     report-scope actions while it is mounted. -->
<script lang="ts">
    import ActionButton from "./ActionButton.svelte";
    import {app} from "#lib/app.svelte.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {VIEW_LABELS} from "#lib/views.js";
    import {VIEWS} from "#lib/types.js";
    import type {ActionId} from "#lib/keys/actions.js";

    let frame = $state<HTMLIFrameElement | null>(null);
    $effect(() => {
        app.attachFrame(frame);
        return () => app.attachFrame(null);
    });

    const shown = () => app.detail !== null;
    provideActions({
        "next-block": {run: () => app.moveBlock("next"), enabled: shown},
        "prev-block": {run: () => app.moveBlock("prev"), enabled: shown},
        "half-down": {run: () => app.scroll("half-down"), enabled: shown},
        "half-up": {run: () => app.scroll("half-up"), enabled: shown},
        "page-down": {run: () => app.scroll("page-down"), enabled: shown},
        "page-up": {run: () => app.scroll("page-up"), enabled: shown},
        top: {run: () => app.scroll("top"), enabled: shown},
        bottom: {run: () => app.scroll("bottom"), enabled: shown},
        "cycle-view": {run: () => app.cycleView(), enabled: shown},
        "view-document": {run: () => void app.showView("document"), enabled: shown},
        "view-dashboard": {run: () => void app.showView("dashboard"), enabled: shown},
        "view-slides": {run: () => void app.showView("slides"), enabled: shown},
        present: {
            run: () => {
                void app.showView("slides").then(() => frame?.requestFullscreen?.().catch(() => undefined));
            },
            enabled: shown,
        },
        expand: {run: () => app.focusedBlock !== null && void app.openExpand(app.focusedBlock), enabled: () => app.focusedBlock !== null},
        "copy-command": {run: () => void app.copyCommand(), enabled: () => app.commandBlock !== null},
        "export-menu": {run: () => (app.exportMenuOpen = !app.exportMenuOpen), enabled: shown},
        "export-pdf": {run: () => void app.exportPdf(), enabled: () => shown() && app.capabilities.pdf},
        "export-xlsx": {run: () => void app.exportXlsx(), enabled: shown},
    });

    const viewActions: Record<string, ActionId> = {document: "view-document", dashboard: "view-dashboard", slides: "view-slides"};
</script>

<section class="flex min-h-0 flex-1 flex-col" aria-label="Report">
    <header class="flex flex-wrap items-center gap-2 border-b border-base-300 px-3 py-2">
        <h2 class="mr-auto truncate text-base font-semibold" data-testid="report-title">{app.detail?.title ?? app.current?.title ?? app.path}</h2>
        <div class="join" role="group" aria-label="View">
            {#each VIEWS as view (view)}
                <ActionButton action={viewActions[view]} class="btn join-item btn-xs {app.view === view ? 'btn-active' : ''}" pressed={app.view === view}>
                    {VIEW_LABELS[view]}
                </ActionButton>
            {/each}
        </div>
        <!-- MERGE SEAM (editor) -->
        <ActionButton action="new-block" class="btn btn-xs">Add block</ActionButton>
        <ActionButton action="edit-source" class="btn btn-xs">Source</ActionButton>
        <ActionButton action="report.layout" class="btn btn-xs" /><!-- MERGE SEAM (E) -->
        <ActionButton action="duplicate-report" class="btn btn-xs">Duplicate</ActionButton>
        <div class="relative">
            <ActionButton action="export-menu" class="btn btn-xs" pressed={app.exportMenuOpen}>Export</ActionButton>
            {#if app.exportMenuOpen}
                <div
                    class="absolute right-0 z-20 mt-1 flex w-40 flex-col gap-1 rounded-box border border-base-300 bg-base-100 p-1 shadow"
                    role="menu"
                    data-testid="export-menu"
                >
                    {#if app.capabilities.pdf}
                        <ActionButton action="export-pdf" class="btn justify-start btn-ghost btn-xs">PDF…</ActionButton>
                    {/if}
                    <ActionButton action="export-xlsx" class="btn justify-start btn-ghost btn-xs">Excel</ActionButton>
                </div>
            {/if}
        </div>
    </header>
    {#if app.detail !== null && app.detail.outside.length > 0}
        <p class="border-b border-base-300 bg-base-200 px-3 py-1 text-xs" role="note" data-testid="outside-notice">
            Reads {app.detail.outside.length === 1 ? "a file" : `${app.detail.outside.length} files`} from outside the folder: {app.detail.outside.join(", ")}
        </p>
    {/if}
    {#if app.detail !== null}
        {#each [...app.detail.problems, ...app.detail.warnings] as problem (problem)}
            <p class="border-b border-base-300 px-3 py-1 text-xs text-warning">{problem}</p>
        {/each}
    {/if}
    {#if app.detailError !== null}
        <p class="p-4 text-error" role="alert">{app.detailError}</p>
    {/if}
    {#if app.current !== null || app.detail !== null}
        {#key `${app.path}#${app.frameNonce}`}
            <iframe
                bind:this={frame}
                class="min-h-0 w-full flex-1 border-0 bg-base-100"
                title={app.detail?.title ?? "Report"}
                src={app.detail?.url ?? app.current?.url}
                data-testid="report-frame"
            ></iframe>
        {/key}
    {/if}
</section>
