<!-- Per-report controls, driven by the active tab's ControlsConfig.
     Mutates fields of the bound params object; date edits are ignored until
     the input holds a full valid ISO date (type=date emits "" while clearing).

     The Balance sheet, P&L, Cash flow, Net worth and Accounts also get the
     Commodities control, fed the shown report's `commodities` block;
     `onCommodities` hears each choice, for the page to remember. Net worth's
     unconverted choice is "Market value", since it always values. While the
     engine refuses the tab's choice, `commoditiesRefusal` says why and the
     control stays (see `choiceOffer`). -->
<script lang="ts">
    import FoldedControls from "#ui/components/FoldedControls.svelte";
    import CommoditiesControl from "#lib/components/CommoditiesControl.svelte";
    import {showsChoice, type CommodityChoice} from "#lib/components/commodityChoice.js";
    import DepthSlider from "#lib/insights/DepthSlider.svelte";
    import type {ReportCommodities} from "#lib/reports/types.js";
    import {
        bsMultiPeriod,
        controlsSummary,
        hasCommodityChoice,
        intervalLabel,
        isDepthFromSlider,
        isDepthShown,
        MAX_COUNT,
        rangeKeys,
        TAB_CONTROLS,
        unconvertedLabel,
        type CommodityTab,
        type ReportParams,
        type ReportTab,
    } from "./params";

    let {
        params = $bindable(),
        maxDepth,
        commodities = null,
        commoditiesRefusal = null,
        mainMoney = null,
        onCommodities,
        onDepth,
    }: {
        params: ReportParams;
        maxDepth: number;
        /** The shown report's `commodities` block, when it is the active tab's. */
        commodities?: ReportCommodities | null;
        /** Why the engine refused the tab's Commodities choice, while it does. */
        commoditiesRefusal?: string | null;
        /** What the shown report is in, when the tab's choice was left to the engine (`mainMoney`). */
        mainMoney?: string | null;
        /** Hears each Commodities choice, after `params` holds it. */
        onCommodities?: (tab: CommodityTab, choice: CommodityChoice) => void;
        /** Hears the user move the depth slider, and nothing else that changes the depth. */
        onDepth?: (tab: ReportTab) => void;
    } = $props();

    // Unfolded below `sm` when the Commodities key opens its panel.
    let unfolded = $state(false);

    function chooseCommodities(tab: CommodityTab, choice: CommodityChoice): void {
        params.commodities = {...params.commodities, [tab]: choice};
        onCommodities?.(tab, choice);
    }

    function chooseDepth(value: number): void {
        // The P&L's slider edits its own depth, the max meaning unlimited.
        if (params.tab === "is") params.isDepth = isDepthFromSlider(value, maxDepth);
        else params.depth = value;
        onDepth?.(params.tab);
    }

    const config = $derived(TAB_CONTROLS[params.tab]);
    // The P&L and cash flow each edit their own range (see `rangeKeys`).
    const range = $derived(rangeKeys(params.tab));

    type DateKey = "asOf" | "bsFrom" | "from" | "to" | "cfFrom" | "cfTo" | "end";
    const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
    function setDate(key: DateKey, value: string): void {
        if (ISO_DATE.test(value)) params[key] = value;
    }
    function setCount(value: string): void {
        const n = Number(value);
        if (Number.isInteger(n)) params.count = Math.min(MAX_COUNT, Math.max(1, n));
    }
</script>

{#snippet dateField(label: string, key: DateKey, max?: string)}
    <label class="form-control">
        <span class="label-text mb-1 block text-xs text-muted">{label}</span>
        <input type="date" class="input w-40 input-sm" value={params[key]} {max} onchange={(e) => setDate(key, e.currentTarget.value)} aria-label={label} />
    </label>
{/snippet}

<!-- Below `sm` the bar folds behind a line saying what it is set to. -->
<FoldedControls
    id="report-controls"
    summary={controlsSummary(params, commodities)}
    testid="report-controls"
    bind:open={unfolded}
    class="relative flex-wrap items-end gap-x-4 gap-y-2 rounded-box bg-base-200 px-3 py-2"
>
    <!-- The balance sheet's multi-period mode: From, then As of, the last
         column's end. Single date (Total) shows As of alone, as it always did. -->
    {#if config.asOfFrom && bsMultiPeriod(params)}
        {@render dateField("From", "bsFrom", params.asOf)}
    {/if}
    {#if config.asOf}
        {@render dateField("As of", "asOf")}
    {/if}
    {#if config.range}
        {@render dateField("From", range.from)}
        {@render dateField("To", range.to)}
    {/if}
    {#if config.end}
        {@render dateField("End", "end")}
    {/if}
    {#if config.intervals.length > 0}
        <!-- Options per tab: Total only where a column can be summed (P&L, cash
             flow) — net worth's snapshot columns cannot — or, on the balance
             sheet, where one column is the sheet itself ("Single date"). -->
        <label class="form-control">
            <span class="label-text mb-1 block text-xs text-muted">Interval</span>
            <select class="select w-32 select-sm" bind:value={params.interval} aria-label="Interval">
                {#each config.intervals as interval (interval)}
                    <option value={interval}>{intervalLabel(params.tab, interval)}</option>
                {/each}
            </select>
        </label>
    {/if}
    {#if config.count}
        <label class="form-control">
            <span class="label-text mb-1 block text-xs text-muted">Periods</span>
            <input
                type="number"
                class="input w-20 input-sm"
                min="1"
                max={MAX_COUNT}
                value={params.count}
                onchange={(e) => setCount(e.currentTarget.value)}
                aria-label="Number of periods"
            />
        </label>
    {/if}
    {#if config.depth}
        <!-- Keyed on maxDepth: the slider can mount while accounts are still loading (max=1),
             and the browser clamps the input's value to that max without updating the bound
             state; remounting once the real max arrives re-applies the bound depth. -->
        {#key maxDepth}
            <DepthSlider bind:depth={() => (params.tab === "is" ? isDepthShown(params, maxDepth) : params.depth), chooseDepth} max={maxDepth} />
        {/key}
    {/if}
    {#if config.budget}
        <!-- The P&L's italic Budget column, from the journal's `~` goals over From–To. -->
        <label class="label cursor-pointer gap-2 pb-1.5 text-sm">
            <input type="checkbox" class="checkbox checkbox-sm" bind:checked={params.isBudget} data-testid="is-budget-toggle" />
            Budget
        </label>
    {/if}
    {#if hasCommodityChoice(params.tab) && showsChoice(commodities, params.commodities[params.tab])}
        {@const tab = params.tab}
        <!-- One control for every tab that has one, so the key and the panel
             are the same wherever they are; each tab keeps its own choice. -->
        <div class="form-control min-w-0">
            <span class="label-text mb-1 block text-xs text-muted" aria-hidden="true">Commodities</span>
            <CommoditiesControl
                offer={commodities}
                choice={params.commodities[tab]}
                {mainMoney}
                onChoose={(choice) => chooseCommodities(tab, choice)}
                openKey="c"
                onReveal={() => (unfolded = true)}
                unconverted={unconvertedLabel(tab)}
                refusal={commoditiesRefusal}
            />
        </div>
    {/if}
</FoldedControls>
