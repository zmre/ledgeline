<!-- The Accounts report's own controls, on Reports and on Projections: which
     accounts to show (the journal filter's tree dropdown, fed the accounts this
     report has rows for) and whether empty accounts are rows too. The caller
     holds both values and applies the selection with `filterAccountReport`, so
     its export narrows with the table.

     On Reports it also offers a commodity: "All commodities", or one, which
     narrows every cell to it (`restrictAccountReport`) and draws the chart.
     The caller opts in by binding `commodity`; left undefined there is no
     picker (Projections). -->
<script lang="ts">
    import AccountTreeSelect from "#lib/filters/AccountTreeSelect.svelte";
    import {toggleSubtreeRoot} from "#lib/filters/treeSelect.js";
    import type {AccountReport} from "#lib/reports/types.js";
    import {commodityName} from "#lib/format/amounts.js";
    import {reportCommodities} from "./accountMetrics";
    import {reportAccounts} from "./accountReportRows";

    let {
        report,
        selected = $bindable(),
        empty = $bindable(),
        commodity = $bindable(),
    }: {
        /** The UNFILTERED report: the dropdown offers every account it has a row for. Null while it is being read. */
        report: AccountReport | null;
        /** Selected subtree roots; empty for every account. */
        selected: ReadonlySet<string>;
        empty: boolean;
        /** The one commodity shown, null for all; undefined offers no picker. */
        commodity?: string | null;
    } = $props();

    const accountNames = $derived(report === null ? [] : reportAccounts(report));
    // A commodity from the URL that this range lacks stays an option, so the
    // select can show what is chosen and be moved off it.
    const commodities = $derived.by(() => {
        const present = report === null ? [] : reportCommodities(report);
        return commodity == null || present.includes(commodity) ? present : [...present, commodity];
    });
</script>

<!-- `relative`: below `md` the Accounts panel hangs from this row. -->
<div class="relative flex flex-wrap items-center gap-x-4 gap-y-2" data-testid="account-report-controls">
    <AccountTreeSelect {accountNames} {selected} onToggle={(name) => (selected = toggleSubtreeRoot(selected, name))} onClear={() => (selected = new Set())} />
    {#if commodity !== undefined}
        <select class="select w-auto max-w-48 select-sm" bind:value={commodity} aria-label="Commodity" data-testid="accounts-commodity">
            <option value={null}>All commodities</option>
            {#each commodities as name (name)}
                <option value={name}>{commodityName(name)}</option>
            {/each}
        </select>
    {/if}
    <label class="label cursor-pointer gap-2 text-sm">
        <input type="checkbox" class="checkbox checkbox-sm" bind:checked={empty} data-testid="accounts-empty" />
        Show empty accounts
    </label>
</div>
