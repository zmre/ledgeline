<!-- A dataset as a table (plan 49 §6.2): every column sortable (exact for
     amounts, `data.ts sortRows`), figures right-aligned in tabular digits,
     amounts in the journal's own formatting as the engine sent them. A big
     dataset arrives 500 rows at a time; sorting orders what is loaded, and the
     footer says so while more remain. -->
<script lang="ts">
    import type {WireDataset} from "../types";
    import {cellText, isNumericColumn, sortRows, type SortDirection} from "./data";

    let {data, loadingMore = false, onLoadMore}: {data: WireDataset; loadingMore?: boolean; onLoadMore?: () => void} = $props();

    let sortBy = $state<number | null>(null);
    let direction = $state<SortDirection>("asc");

    const rows = $derived(sortBy === null ? data.rows : sortRows(data.rows, sortBy, data.columns[sortBy]?.kind ?? "text", direction));
    const remaining = $derived(Math.max(0, data.total - data.rows.length));

    function sort(index: number): void {
        if (sortBy === index) {
            if (direction === "asc") direction = "desc";
            else sortBy = null;
        } else {
            sortBy = index;
            direction = isNumericColumn(data.columns[index].kind) ? "desc" : "asc";
        }
    }

    const ariaSort = (index: number): "ascending" | "descending" | "none" => (sortBy !== index ? "none" : direction === "asc" ? "ascending" : "descending");
</script>

<div class="flex flex-col gap-2" data-testid="dataset-table">
    <div class="overflow-x-auto">
        <table class="table-pin-rows table table-xs">
            <thead>
                <tr>
                    {#each data.columns as column, c (c)}
                        <th class={isNumericColumn(column.kind) ? "text-right" : ""} aria-sort={ariaSort(c)}>
                            <button type="button" class="inline-flex items-center gap-1 font-semibold" onclick={() => sort(c)} data-testid="dataset-sort">
                                {column.name}
                                <span class="w-3 text-muted" aria-hidden="true">{sortBy === c ? (direction === "asc" ? "▲" : "▼") : ""}</span>
                            </button>
                        </th>
                    {/each}
                </tr>
            </thead>
            <tbody>
                {#each rows as row, r (r)}
                    <tr>
                        {#each row as cell, c (c)}
                            <td class={isNumericColumn(data.columns[c]?.kind ?? "text") ? "text-right whitespace-nowrap tabular-nums" : ""}>
                                {cellText(cell)}
                            </td>
                        {/each}
                    </tr>
                {/each}
            </tbody>
        </table>
    </div>
    {#if rows.length === 0}
        <p class="text-sm text-muted">No rows.</p>
    {/if}
    {#if remaining > 0}
        <p class="flex flex-wrap items-center gap-2 text-xs text-muted" data-testid="dataset-more">
            Showing {data.rows.length.toLocaleString()} of {data.total.toLocaleString()} rows{sortBy === null ? "" : ", sorting those"}.
            {#if onLoadMore !== undefined}
                <button type="button" class="btn btn-ghost btn-xs" onclick={onLoadMore} disabled={loadingMore}>
                    {#if loadingMore}<span class="loading loading-xs loading-spinner"></span>{/if}
                    Load {Math.min(remaining, 500).toLocaleString()} more
                </button>
            {/if}
        </p>
    {/if}
</div>
