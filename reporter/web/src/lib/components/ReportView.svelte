<!-- One report: its notices and the MBR page in a frame, where the widget
     renders the blocks. Provides the report-scope actions while it is
     mounted; its buttons are in the Reports bar (plan 58 U3), its problems
     in the Problems drawer (U14). -->
<script lang="ts">
    import ActionButton from "./ActionButton.svelte";
    import {app} from "#lib/app.svelte.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {chooseJournalsAction, hasNoJournal} from "#lib/reportProblems.js";
    import {shell} from "#lib/shell.svelte.js";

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
        "export-menu": {
            run: () => {
                app.blocksMenuOpen = false;
                app.exportMenuOpen = !app.exportMenuOpen;
            },
            enabled: shown,
        },
        "blocks-menu": {
            run: () => {
                app.exportMenuOpen = false;
                app.blocksMenuOpen = !app.blocksMenuOpen;
            },
            enabled: shown,
        },
        "export-pdf": {run: () => void app.exportPdf(), enabled: () => shown() && app.capabilities.pdf},
        "export-xlsx": {run: () => void app.exportXlsx(), enabled: shown},
        // MERGE SEAM (A): plan 58 U8. Back to the report's own view, or the document.
        "leave-slides": {
            run: () => {
                const own = app.detail?.defaultView ?? "document";
                void app.showView(own === "slides" ? "document" : own);
            },
            enabled: () => shown() && app.view === "slides",
        },
        // MERGE SEAM (app fixes): the widget plays the deck (`slide-advance:`).
        "slides-play": {run: () => app.slides("toggle"), enabled: () => shown() && app.view === "slides"},
    });

    // The slides view plays at once, from slide 1 (MBR starts a deck whose URL has a `#/` slide hash).
    const src = $derived.by(() => {
        const url = app.detail?.url ?? app.current?.url;
        return url === undefined ? undefined : app.view === "slides" ? `${url}#/0` : url;
    });

    const chooseJournals = chooseJournalsAction();
</script>

<section class="flex min-h-0 flex-1 flex-col" aria-label="Report">
    {#if app.detail !== null && app.detail.outside.length > 0}
        <p class="border-b border-base-300 bg-base-200 px-3 py-1 text-xs" role="note" data-testid="outside-notice">
            Reads {app.detail.outside.length === 1 ? "a file" : `${app.detail.outside.length} files`} from outside the folder: {app.detail.outside.join(", ")}
        </p>
    {/if}
    <!-- D8: one line, not a wall listing every journal; the rest is in Problems. -->
    {#if hasNoJournal(app.detail)}
        <p class="flex flex-wrap items-center gap-2 border-b border-base-300 bg-base-200 px-3 py-1 text-sm" role="note" data-testid="no-journal">
            <span>This report has no journal —</span>
            <ActionButton action={chooseJournals} class="btn btn-link px-0 btn-xs">Choose…</ActionButton>
            <button type="button" class="btn btn-ghost btn-xs" data-control onclick={() => (shell.problemsOpen = true)}>Details</button>
        </p>
    {/if}
    {#if app.detailError !== null}
        <p class="p-4 text-error" role="alert">{app.detailError}</p>
    {/if}
    {#if app.current !== null || app.detail !== null}
        {#key `${app.path}#${app.frameNonce}`}
            <iframe bind:this={frame} class="min-h-0 w-full flex-1 border-0 bg-base-100" title={app.detail?.title ?? "Report"} {src} data-testid="report-frame"
            ></iframe>
        {/key}
    {/if}
</section>
