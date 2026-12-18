<!-- The Accounts report's own controls, on Reports and on Projections: which
     accounts to show (the journal filter's tree dropdown, fed the accounts this
     report has rows for) and whether empty accounts are rows too. The caller
     holds both values and applies the selection with `filterAccountReport`, so
     its export narrows with the table.

     On Reports it also offers a commodity: "All commodities", or one, which
     narrows every cell to it (`restrictAccountReport`) and draws the chart.
     The caller opts in by binding `commodity`; left undefined there is no
     picker (Projections).

     With a commodity chosen and `showAs` bound, a second select offers what
     the journal's prices can show that commodity as (the engine lists them
     per commodity): AAPL as $, EUR as $. Choosing one is the caller's to
     fetch; moving to a commodity the choice cannot show clears it. -->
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
        showAs = $bindable(),
    }: {
        /** The UNFILTERED report: the dropdown offers every account it has a row for. Null while it is being read. */
        report: AccountReport | null;
        /** Selected subtree roots; empty for every account. */
        selected: ReadonlySet<string>;
        empty: boolean;
        /** The one commodity shown, null for all; undefined offers no picker. */
        commodity?: string | null;
        /** What `commodity` is shown as, null for itself; undefined offers no picker. */
        showAs?: string | null;
    } = $props();

    const accountNames = $derived(report === null ? [] : reportAccounts(report));
    // A commodity from the URL that this range lacks stays an option, so the
    // select can show what is chosen and be moved off it.
    // The engine's list when it sent one: a report already shown as another
    // commodity holds only that one, while the list is the unconverted report's.
    const commodities = $derived.by(() => {
        const listed = report?.commodities.map((entry) => entry.commodity) ?? [];
        const present = listed.length > 0 ? listed : report === null ? [] : reportCommodities(report);
        return commodity == null || present.includes(commodity) ? present : [...present, commodity];
    });

    function targetsOf(name: string | null | undefined): string[] {
        return report?.commodities.find((entry) => entry.commodity === name)?.valueTargets ?? [];
    }

    // As with `commodities`, a choice from the URL this report cannot offer stays listed.
    const targets = $derived.by(() => {
        const reachable = targetsOf(commodity);
        return showAs == null || reachable.includes(showAs) ? reachable : [...reachable, showAs];
    });

    /** Pick a commodity, keeping "Show as" only when the new one can be shown that way. */
    function pickCommodity(next: string | null): void {
        commodity = next;
        if (showAs != null && (next === null || !targetsOf(next).includes(showAs))) showAs = null;
    }
</script>

<!-- `relative`: below `md` the Accounts panel hangs from this row. -->
<div class="relative flex flex-wrap items-center gap-x-4 gap-y-2" data-testid="account-report-controls">
    <AccountTreeSelect {accountNames} {selected} onToggle={(name) => (selected = toggleSubtreeRoot(selected, name))} onClear={() => (selected = new Set())} />
    {#if commodity !== undefined}
        <select
            class="select w-auto max-w-48 select-sm"
            bind:value={() => commodity ?? null, pickCommodity}
            aria-label="Commodity"
            data-testid="accounts-commodity"
        >
            <option value={null}>All commodities</option>
            {#each commodities as name (name)}
                <option value={name}>{commodityName(name)}</option>
            {/each}
        </select>
        {#if showAs !== undefined && commodity != null && targets.length > 0}
            <label class="flex items-center gap-2 text-sm">
                Show as
                <select class="select w-auto max-w-48 select-sm" bind:value={showAs} data-testid="accounts-show-as">
                    <option value={null}>{commodityName(commodity)}</option>
                    {#each targets as name (name)}
                        <option value={name}>{commodityName(name)}</option>
                    {/each}
                </select>
            </label>
        {/if}
    {/if}
    <label class="label cursor-pointer gap-2 text-sm">
        <input type="checkbox" class="checkbox checkbox-sm" bind:checked={empty} data-testid="accounts-empty" />
        Show empty accounts
    </label>
</div>
