<script lang="ts">
    // Stands in for an app's chart component (`ResultView`'s `chart`) in the
    // assistant's results tests: the same test id and kind attribute as
    // Ledgeline's `DatasetChart`, one series per path, and the bindable
    // container the image downloads read.
    import type {ChartViewProps} from "#ui/assistant/results/data.js";

    let {kind, rows, series, container = $bindable(null)}: ChartViewProps = $props();
</script>

<div data-testid="dataset-chart" data-kind={kind} bind:this={container}>
    <svg width="200" height="100" role="img" aria-label="{kind} chart of {rows.length} rows">
        {#each series as s (s.key)}<path data-series={s.key} d="M0 0" />{/each}
    </svg>
</div>
