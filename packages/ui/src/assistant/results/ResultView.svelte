<!-- One results tab (plan 49 §6.2–6.3): the dataset as the view asked (a
     table or a chart), Export .xlsx through the reports' own exporter (every
     row, fetched first if only some are loaded), Download PNG/SVG for a
     chart, and the provenance footer: how the result was made, and the
     hledger command to rerun it with one click to copy.

     A table can also be charted by hand, no model involved: Table/Chart
     toggles, then the kind, the X column and the value columns. That builds
     the same spec `show_chart` sends and goes through the same `chartData`,
     so what it refuses (mixed commodities, a text column) reads the same.

     Save as report (§6.3, when `onSave` is given) names the view and keeps
     its recipe, shown the way it is showing now (the user's own chart
     included), so it can be run again on later books without the model. -->
<script lang="ts">
    import ExportButton from "#ui/components/ExportButton.svelte";
    import {tick, type Component} from "svelte";
    import {CHART_KINDS, type ChartKind, type ViewSpec, type WireDataset} from "../types";
    import {
        CHART_KIND_LABELS,
        chartData,
        chartSpec,
        defaultChartChoice,
        fileStem,
        withChartKind,
        withChartValue,
        withChartX,
        type ChartChoice,
        type ChartViewProps,
    } from "./data";
    import DatasetTable from "./DatasetTable.svelte";
    import {chartSvg, downloadBlob, serializeSvg, svgToPng} from "./image";
    import type {AssistantResults, ResultView} from "./store.svelte";

    let {
        results,
        view,
        chart: Chart,
        exportWorkbook,
        onSave,
    }: {
        results: AssistantResults;
        view: ResultView;
        /** The app's chart component (Ledgeline's `DatasetChart`). */
        chart: Component<ChartViewProps, object, "container">;
        /** Write every row of `dataset` as an .xlsx file named `file`; no Export button without it. */
        exportWorkbook?: (dataset: WireDataset, file: string) => Promise<void>;
        /** Keep this view as a saved report; rejects with a sentence to show. */
        onSave?: (spec: ViewSpec, name: string) => Promise<void>;
    } = $props();

    $effect(() => void results.load(view));

    const loaded = $derived(results.stateOf(view));
    const data = $derived(loaded?.status === "ready" ? loaded.data : null);
    /** The user's own chart of a table view: kept while toggling back to the table. */
    let choice = $state<ChartChoice | null>(null);
    let charting = $state(false);
    let kindSelect = $state<HTMLSelectElement | null>(null);
    const chartable = $derived(view.spec.kind === "table" && data !== null && data.columns.length > 0);
    const spec = $derived(charting && choice !== null ? chartSpec(choice) : view.spec);
    const chart = $derived(data === null || spec.kind === "table" ? null : chartData(data.columns, data.rows, spec));
    const isChart = $derived(spec.kind !== "table");
    const stem = $derived(fileStem(view.title));

    let container = $state<HTMLElement | null>(null);
    let copied = $state(false);
    let imageError = $state<string | null>(null);

    async function exportXlsx(): Promise<void> {
        if (exportWorkbook === undefined) return;
        await exportWorkbook(await results.all(view), `${stem}.xlsx`);
    }

    async function download(format: "svg" | "png"): Promise<void> {
        imageError = null;
        const svg = chartSvg(container);
        if (svg === null) {
            imageError = "The chart isn't drawn yet.";
            return;
        }
        try {
            const text = serializeSvg(svg);
            if (format === "svg") {
                await downloadBlob(`${stem}.svg`, new Blob([text], {type: "image/svg+xml"}));
            } else {
                const box = svg.getBoundingClientRect();
                const background = getComputedStyle(document.body).backgroundColor || "#ffffff";
                await downloadBlob(`${stem}.png`, await svgToPng(text, box.width || 800, box.height || 400, background));
            }
        } catch (error) {
            imageError = error instanceof Error ? error.message : String(error);
        }
    }

    async function showChart(): Promise<void> {
        if (data === null) return;
        choice ??= defaultChartChoice(data.columns);
        charting = choice !== null;
        // Straight on to the first choice, for the keyboard.
        await tick();
        kindSelect?.focus();
    }

    function change(next: (current: ChartChoice) => ChartChoice): void {
        if (choice !== null) choice = next(choice);
    }

    /** The Save as report form: the name being typed, `null` when closed. */
    let saveName = $state<string | null>(null);
    let saving = $state(false);
    let saveError = $state<string | null>(null);
    let savedAs = $state<string | null>(null);
    let saveInput = $state<HTMLInputElement | null>(null);

    async function openSave(): Promise<void> {
        saveName = view.title;
        saveError = null;
        savedAs = null;
        await tick();
        saveInput?.focus();
        saveInput?.select();
    }

    async function save(): Promise<void> {
        if (onSave === undefined || saveName === null || saving) return;
        const name = saveName.trim();
        if (name === "") {
            saveError = "Give the report a name.";
            return;
        }
        saving = true;
        saveError = null;
        try {
            await onSave(spec, name);
            savedAs = name;
            saveName = null;
        } catch (error) {
            saveError = error instanceof Error ? error.message : String(error);
        } finally {
            saving = false;
        }
    }

    async function copyCommand(command: string): Promise<void> {
        await navigator.clipboard.writeText(command);
        copied = true;
        setTimeout(() => (copied = false), 1500);
    }
</script>

<section class="flex min-h-0 flex-col gap-3" data-testid="result-view" aria-label={view.title}>
    <header class="flex flex-wrap items-center gap-2">
        <h3 class="font-semibold">{view.title}</h3>
        {#if data !== null}
            <span class="text-xs text-muted">{data.total.toLocaleString()} {data.total === 1 ? "row" : "rows"}</span>
        {/if}
        <span class="ml-auto flex flex-wrap gap-1">
            {#if chartable}
                <span class="join" role="group" aria-label="Show as">
                    <button
                        type="button"
                        class="btn join-item btn-sm {charting ? '' : 'btn-active'}"
                        aria-pressed={!charting}
                        onclick={() => (charting = false)}
                        data-testid="result-show-table"
                    >
                        Table
                    </button>
                    <button
                        type="button"
                        class="btn join-item btn-sm {charting ? 'btn-active' : ''}"
                        aria-pressed={charting}
                        onclick={() => void showChart()}
                        data-testid="result-show-chart"
                    >
                        Chart
                    </button>
                </span>
            {/if}
            {#if data !== null && onSave !== undefined}
                <button type="button" class="btn btn-sm" onclick={() => void openSave()} disabled={saveName !== null} data-testid="result-save">
                    Save as report
                </button>
            {/if}
            {#if data !== null}
                {#if exportWorkbook !== undefined}
                    <ExportButton run={exportXlsx} label="Export this result as xlsx" />
                {/if}
                {#if isChart && chart?.ok === true}
                    <button type="button" class="btn btn-sm" onclick={() => void download("png")} data-testid="result-png">Download PNG</button>
                    <button type="button" class="btn btn-sm" onclick={() => void download("svg")} data-testid="result-svg">Download SVG</button>
                {/if}
            {/if}
        </span>
    </header>

    {#if saveName !== null}
        <form
            class="flex flex-wrap items-center gap-2"
            onsubmit={(event) => {
                event.preventDefault();
                void save();
            }}
            data-testid="result-save-form"
        >
            <label class="flex grow items-center gap-2 text-sm">
                <span class="text-muted">Report name</span>
                <input
                    class="input grow input-sm"
                    bind:this={saveInput}
                    bind:value={saveName}
                    maxlength="120"
                    onkeydown={(event) => {
                        if (event.key === "Escape") {
                            event.stopPropagation();
                            saveName = null;
                        }
                    }}
                    data-testid="result-save-name"
                />
            </label>
            <button type="submit" class="btn btn-primary btn-sm" disabled={saving} data-testid="result-save-confirm">Save</button>
            <button type="button" class="btn btn-ghost btn-sm" onclick={() => (saveName = null)}>Cancel</button>
            <p class="w-full text-xs text-muted">Keeps how this is made, not its numbers: running it later uses the books as they are then.</p>
        </form>
    {/if}
    {#if saveError !== null}
        <p class="text-sm text-error-text" role="alert" data-testid="result-save-error">{saveError}</p>
    {:else if savedAs !== null}
        <p class="text-xs text-muted" role="status" data-testid="result-saved">Saved as “{savedAs}” in Saved reports.</p>
    {/if}

    {#if loaded === null || loaded.status === "loading"}
        <div class="flex justify-center py-10" aria-label="Loading the result"><span class="loading loading-spinner"></span></div>
    {:else if loaded.status === "gone" || loaded.status === "error"}
        <p
            class="text-sm {loaded.status === 'error' ? 'text-error-text' : 'text-muted'}"
            role={loaded.status === "error" ? "alert" : undefined}
            data-testid="result-unavailable"
        >
            {loaded.message}
        </p>
        {#if loaded.status === "error"}
            <div><button type="button" class="btn btn-ghost btn-xs" onclick={() => void results.load(view, true)}>Retry</button></div>
        {/if}
    {:else if data !== null}
        {#if charting && choice !== null}
            <div class="flex flex-wrap items-end gap-x-4 gap-y-2" data-testid="result-chart-controls">
                <label class="flex flex-col gap-1">
                    <span class="text-xs text-muted">Chart</span>
                    <select
                        class="select w-auto select-sm"
                        bind:this={kindSelect}
                        value={choice.kind}
                        onchange={(event) => change((c) => withChartKind(c, event.currentTarget.value as ChartKind))}
                        data-testid="result-chart-kind"
                    >
                        {#each CHART_KINDS as kind (kind)}<option value={kind}>{CHART_KIND_LABELS[kind]}</option>{/each}
                    </select>
                </label>
                <label class="flex flex-col gap-1">
                    <span class="text-xs text-muted">X axis</span>
                    <select
                        class="select w-auto select-sm"
                        value={choice.x}
                        onchange={(event) => change((c) => withChartX(c, event.currentTarget.value))}
                        data-testid="result-chart-x"
                    >
                        {#each data.columns as column (column.name)}<option value={column.name}>{column.name}</option>{/each}
                    </select>
                </label>
                <fieldset class="flex flex-col gap-1">
                    <legend class="mb-1 text-xs text-muted">Values</legend>
                    <div class="flex flex-wrap gap-x-3 gap-y-1">
                        {#each data.columns as column (column.name)}
                            {#if column.name !== choice.x}
                                <label class="flex items-center gap-1 text-sm">
                                    <input
                                        type="checkbox"
                                        class="checkbox checkbox-sm"
                                        checked={choice.y.includes(column.name)}
                                        onchange={(event) => change((c) => withChartValue(c, data.columns, column.name, event.currentTarget.checked))}
                                        data-testid="result-chart-value"
                                    />
                                    {column.name}
                                </label>
                            {/if}
                        {/each}
                    </div>
                </fieldset>
            </div>
        {/if}
        {#if spec.kind === "table"}
            <DatasetTable {data} loadingMore={loaded.loadingMore} onLoadMore={() => void results.loadMore(view).catch(() => {})} />
        {:else if chart !== null && !chart.ok}
            <p class="text-sm text-muted" data-testid="result-chart-refused">{chart.message}</p>
        {:else if chart !== null && chart.ok}
            {#if data.rows.length < data.total}
                <p class="text-xs text-muted">Charting the first {data.rows.length.toLocaleString()} of {data.total.toLocaleString()} rows.</p>
            {/if}
            <Chart kind={chart.kind} rows={chart.rows} series={chart.series} bind:container />
        {/if}
        {#if imageError !== null}
            <p class="text-sm text-error-text" role="alert">{imageError}</p>
        {/if}
        {#if data.truncated}
            <p class="text-xs text-muted">The assistant cut this result short when it made it.</p>
        {/if}

        <footer class="flex flex-wrap items-center gap-2 border-t border-base-content/10 pt-2 text-xs text-muted" data-testid="result-provenance">
            <span class="grow break-words">From {data.provenance.join(" → ")}.</span>
            {#if data.command !== null}
                {@const command = data.command}
                <code class="max-w-full truncate" title={command}>{command}</code>
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => void copyCommand(command)} data-testid="result-copy-command">
                    {copied ? "Copied" : "Copy command"}
                </button>
            {/if}
        </footer>
    {/if}
</section>
