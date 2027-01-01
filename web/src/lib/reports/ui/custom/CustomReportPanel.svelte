<!-- Reports > Custom: one block of a report made in Ledgeline Reporter, drawn
     by the engine with Reporter's own code. The report itself is edited only
     in Reporter; this tab shows a block of it, says where it is from, and
     opens it there. -->
<script lang="ts">
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import {classify} from "#lib/api/editFailure.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {customReport} from "#lib/stores/customReport.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {drawsTitle} from "./customReport";
    import {measuredWidth} from "./measuredWidth.svelte";
    import ReportBlockView from "./ReportBlockView.svelte";
    import ReportChooser from "./ReportChooser.svelte";
    import ReporterLink from "./ReporterLink.svelte";
    import ReportProblem from "./ReportProblem.svelte";

    let {serverUrl}: {serverUrl: string | null} = $props();

    let box = $state<HTMLElement>();
    let choosing = $state(false);
    let opening = $state(false);
    let openFailure = $state<string | null>(null);
    /** Why the choice made here lasts only until Ledgeline closes. */
    let notKept = $state<string | null>(null);

    const width = measuredWidth(() => box);

    // Drawn again for a new width, after a reconnect, and when the books change.
    const key = $derived({url: serverUrl, width: width.px, nonce: settings.serverNonce, changes: journal.changes});
    $effect(() => {
        const {url, width: px} = key;
        if (url !== null && px > 0) void customReport.load(url, {width: px});
    });

    function refresh(): void {
        if (serverUrl !== null && width.px > 0) void customReport.load(serverUrl, {width: width.px});
    }

    function chosen(kept: string | null): void {
        choosing = false;
        notKept = kept;
        openFailure = null;
        refresh();
    }

    async function openReporter(): Promise<void> {
        if (serverUrl === null || opening) return;
        opening = true;
        openFailure = null;
        try {
            await new LedgelineApi(serverUrl).openInReporter();
        } catch (cause) {
            openFailure = classify(cause).message;
        } finally {
            opening = false;
        }
    }
</script>

<div bind:this={box} class="flex flex-col gap-3" data-testid="custom-report">
    <AsyncSection
        view={customReport.view}
        value={customReport.value}
        error={customReport.error}
        testid="custom-report-error"
        label="your report"
        loadingLabel="Loading your report"
        onRetry={refresh}
    >
        {#snippet children(answer)}
            {#if answer.shown === null}
                <div
                    class="flex flex-col items-center gap-4 rounded-box border border-dashed border-base-content/10 px-6 py-16 text-center text-sm"
                    data-testid="custom-empty"
                >
                    <p class="max-w-prose">Show one of your own reports here. Reports are made in Ledgeline Reporter.</p>
                    <div class="flex flex-wrap items-center justify-center gap-3">
                        <button type="button" class="btn btn-primary btn-sm" onclick={() => (choosing = true)} data-testid="custom-choose-report">
                            Choose a report…
                        </button>
                        <ReporterLink>Get Reporter</ReporterLink>
                    </div>
                </div>
            {:else}
                {@const shown = answer.shown}
                <div class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
                    <div class="min-w-0">
                        <h2
                            class={shown.block !== null && shown.problem === null && drawsTitle(shown.block) ? "sr-only" : "text-lg font-semibold"}
                            data-testid="custom-title"
                        >
                            {shown.title}
                        </h2>
                        <p class="text-sm wrap-anywhere text-muted" data-testid="custom-from" title={shown.file}>
                            From <em>{shown.report}</em>{#if shown.journals !== null}, which reads {shown.journals.join(", ")}{/if}
                            · made in Ledgeline Reporter ·
                            {#if answer.canOpen}
                                <button type="button" class="link" disabled={opening} onclick={() => void openReporter()} data-testid="custom-open">
                                    {opening ? "Opening…" : "Open in Reporter"}
                                </button>
                            {:else}
                                <ReporterLink>Get Reporter</ReporterLink>
                            {/if}
                        </p>
                    </div>
                    <div class="flex gap-2">
                        <button type="button" class="btn btn-sm" disabled={customReport.refreshing} onclick={refresh} data-testid="custom-refresh">
                            {#if customReport.refreshing}<span class="loading loading-xs loading-spinner"></span>{/if}
                            Refresh
                        </button>
                        <button type="button" class="btn btn-sm" onclick={() => (choosing = true)} data-testid="custom-change">Change…</button>
                    </div>
                </div>

                {#if openFailure !== null}
                    <p class="text-sm" role="alert" data-testid="custom-open-failed">
                        <span class="text-error-text">{openFailure}</span> · <ReporterLink>Get Reporter</ReporterLink>
                    </p>
                {/if}
                {#if notKept !== null}
                    <p class="text-sm text-muted" role="status" data-testid="custom-not-kept">Shown here until Ledgeline closes: {notKept}</p>
                {/if}
                {#if reportFilter.applied !== ""}
                    <p class="text-sm text-muted" data-testid="custom-unfiltered">
                        Filters don't apply to your own reports: this shows everything it covers, not just <code>{reportFilter.applied}</code>.
                    </p>
                {/if}

                {#if shown.problem !== null}
                    <ReportProblem problem={shown.problem}>
                        {#if shown.problem.kind === "missing" || shown.problem.kind === "changed"}
                            <button type="button" class="btn btn-sm" onclick={() => (choosing = true)}>Choose again…</button>
                        {/if}
                    </ReportProblem>
                {:else if shown.block !== null}
                    <ReportBlockView block={shown.block} />
                    {#each [...shown.block.notes, ...shown.block.warnings, ...(shown.notice === null ? [] : [shown.notice])] as note, i (i)}
                        <p class="text-sm text-muted" data-testid="custom-note">{note}</p>
                    {/each}
                {/if}
            {/if}
        {/snippet}
    </AsyncSection>
</div>

{#if choosing && serverUrl !== null}
    <ReportChooser
        {serverUrl}
        shown={customReport.value?.shown ?? null}
        canBrowse={customReport.value?.canBrowse ?? false}
        onChosen={chosen}
        onClose={() => (choosing = false)}
    />
{/if}
