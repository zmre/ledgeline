<!-- The results pane (plan 49 §6.2): one tab per view the model asked for,
     or per dataset the user chose to Show, newest selected. Lives on the
     full view (`/assistant`); the side panel only links here. Memory only,
     cleared with the chat (A4). -->
<script lang="ts">
    import type {Component} from "svelte";
    import {exportDatasetXlsx} from "../../export/xlsx";
    import type {WireDataset} from "../types";
    import type {ChartViewProps} from "./data";
    import ResultView from "./ResultView.svelte";
    import type {SavedReports} from "./savedReports.svelte";
    import {ANSWER_SESSION, type AssistantResults} from "./store.svelte";

    let {
        results,
        reports,
        chart,
        exportWorkbook = exportDatasetXlsx,
    }: {
        results: AssistantResults;
        reports?: SavedReports;
        /** The app's chart component (see `ResultView`). */
        chart: Component<ChartViewProps, object, "container">;
        /** The app's .xlsx exporter (see `ResultView`); the shared one (`#ui/export/xlsx`) by default. */
        exportWorkbook?: (dataset: WireDataset, file: string) => Promise<void>;
    } = $props();

    const KIND_LABELS: Record<string, string> = {
        table: "table",
        bar: "bar chart",
        stacked_bar: "stacked bars",
        line: "line chart",
        area: "area chart",
        pie: "pie",
        waterfall: "waterfall",
    };

    const current = $derived(results.current);
</script>

<div class="flex h-full min-h-0 flex-col" data-testid="results-pane">
    <div role="tablist" class="tabs-border tabs flex-nowrap overflow-x-auto border-b border-base-content/10 px-2" aria-label="Results">
        {#each results.views as view (view.key)}
            <span class="flex shrink-0 items-center">
                <button
                    type="button"
                    role="tab"
                    class="tab whitespace-nowrap {view.key === current?.key ? 'tab-active' : ''}"
                    aria-selected={view.key === current?.key}
                    title={`${view.title} (${KIND_LABELS[view.spec.kind] ?? view.spec.kind})`}
                    onclick={() => results.select(view.key)}
                    data-testid="result-tab"
                >
                    <span class="max-w-48 truncate">{view.title}</span>
                </button>
                <button type="button" class="btn btn-circle btn-ghost btn-xs" aria-label="Close {view.title}" onclick={() => results.close(view.key)}>✕</button>
            </span>
        {/each}
    </div>
    <div class="min-h-0 grow overflow-auto p-3">
        {#if current !== null}
            {#key current.key}
                {@const shown = current}
                <ResultView
                    {results}
                    view={shown}
                    {chart}
                    {exportWorkbook}
                    onSave={reports === undefined || shown.sessionId === ANSWER_SESSION
                        ? undefined
                        : async (spec, name) => {
                              await reports.save(shown, spec, name);
                          }}
                />
            {/key}
        {/if}
    </div>
</div>
