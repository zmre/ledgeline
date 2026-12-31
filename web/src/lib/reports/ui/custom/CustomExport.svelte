<!-- The Custom tab's export: the block's table, and beside the button whether
     to put its chart in the workbook too. Off until asked for, and remembered
     with the block these books show. A block Excel has no chart for (a table,
     a calendar) has nothing to ask. -->
<script lang="ts">
    import {downloadBlob} from "#ui/export/download.js";
    import ExportButton from "#ui/components/ExportButton.svelte";
    import {classify} from "#lib/api/editFailure.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {decodeChosen, type ShownReport} from "./customReport";

    let {serverUrl, shown}: {serverUrl: string; shown: ShownReport} = $props();

    /** What was picked here for the block on screen, before the engine says it back. */
    let picked = $state.raw<{for: ShownReport; include: boolean} | null>(null);
    /** Why that lasts only until Ledgeline closes. */
    let notKept = $state<string | null>(null);

    const offered = $derived(shown.block?.inExcel === true);
    const include = $derived(offered && (picked?.for === shown ? picked.include : shown.includeChart));

    async function pick(event: Event & {currentTarget: HTMLInputElement}): Promise<void> {
        const {checked} = event.currentTarget;
        picked = {for: shown, include: checked};
        try {
            notKept = decodeChosen(await new LedgelineApi(serverUrl).includeCustomReportChart(checked));
        } catch (cause) {
            notKept = classify(cause).message;
        }
    }

    async function run(): Promise<void> {
        const {name, mime, bytes} = await new LedgelineApi(serverUrl).customReportWorkbook(include);
        downloadBlob(name, mime, bytes);
    }
</script>

<div class="flex flex-wrap items-center justify-end gap-x-3 gap-y-1">
    {#if offered}
        <label class="flex cursor-pointer items-center gap-2 text-sm">
            <input type="checkbox" class="checkbox checkbox-xs" checked={include} onchange={(event) => void pick(event)} data-testid="custom-include-chart" />
            Include the chart
        </label>
    {/if}
    <ExportButton {run} />
    {#if notKept !== null}
        <p class="w-full text-right text-sm text-muted" role="status" data-testid="custom-chart-not-kept">
            Remembered until Ledgeline closes: {notKept}
        </p>
    {/if}
</div>
