<!-- A block, expanded (`f`): it fills the window. The
     chart takes the space; the table is sized to its content and centred, up
     to the full width and height. Show entries (`s`) lists the transactions
     behind the numbers: the block's own query and period as `print`, run
     through the same allowlist. The hledger command to copy (`y`), or
     "computed by Reporter". -->
<script lang="ts">
    import {untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {fetchEntries} from "#lib/editor/api.js";
    import type {Entries} from "#lib/editor/types.js";
    import {actionDef} from "#lib/keys/actions.js";
    import type {BlockResult, Grid} from "#lib/types.js";

    const copy = actionDef("copy-command");
    registerKeys({
        id: "expand",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [
            {keys: copy.keys[0], label: copy.label, group: copy.group, run: copyShown},
            {keys: "s", label: "Show entries", group: "Block", run: () => toggleEntries()},
        ],
    });

    const result = $derived(app.expanded);
    const grid = $derived(result?.grid ?? null);
    const canList = $derived(result !== null && !result.native && result.command !== null);

    let showEntries = $state(false);
    let entries = $state<Entries | null>(null);
    let entriesError = $state<string | null>(null);
    /** The render the entries were listed for: a change on disk draws the block again. */
    let listed: BlockResult | null = null;
    /** The command behind what is shown: the entries', or the block's own. */
    const command = $derived((showEntries ? entries?.command : null) ?? result?.command ?? null);

    function toggleEntries(): void {
        if (!canList) return;
        showEntries = !showEntries;
        if (showEntries) void loadEntries();
    }

    async function loadEntries(): Promise<void> {
        const path = app.path;
        const block = app.expanded;
        if (path === null || block === null || listed === block) return;
        // The same block's older entries stay until the new ones are in.
        if (listed?.id !== block.id) entries = null;
        entriesError = null;
        try {
            const loaded = await fetchEntries(path, block.id);
            if (app.expanded !== block) return;
            entries = loaded;
            listed = block;
        } catch (error) {
            if (app.expanded !== block) return;
            entriesError = error instanceof Error ? error.message : String(error);
        }
    }

    // Drawn again with the entries showing: list them again.
    $effect(() => {
        void result;
        untrack(() => {
            if (showEntries && canList) void loadEntries();
        });
    });

    function copyShown(): void {
        void app.copyCommand(result === null ? null : {command, native: result.native});
    }

    const shownGrid = $derived<Grid | null>(showEntries ? (entries?.grid ?? null) : grid);
</script>

{#snippet table(g: Grid, testid: string)}
    <table class="table w-auto table-sm" data-testid={testid}>
        <thead>
            <tr>
                {#each g.header as h, i (i)}<th class={i > 0 ? "text-right" : ""}>{h}</th>{/each}
            </tr>
        </thead>
        <tbody>
            {#each g.rows as row, r (r)}
                <tr class:font-semibold={row.strong}>
                    {#each row.cells as cell, c (c)}
                        <td class={c > 0 ? "text-right tabular-nums" : ""} style:padding-left={c === 0 && row.depth ? `${row.depth + 0.75}rem` : undefined}>
                            {cell.text}
                        </td>
                    {/each}
                </tr>
            {/each}
        </tbody>
    </table>
{/snippet}

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Expanded block"
    data-testid="expand-sheet"
    use:dismissible={{onDismiss: () => app.closeExpand(), trap: true}}
>
    <div class="modal-box flex h-screen max-h-screen w-screen max-w-none flex-col gap-2 rounded-none p-4">
        <div class="flex items-center gap-2">
            <h3 class="mr-auto truncate text-lg font-semibold">{result?.alt || app.expand?.id}</h3>
            {#if canList}
                <label class="flex items-center gap-2 text-sm" title="Show entries (s)">
                    <input type="checkbox" class="toggle toggle-sm" data-testid="expand-entries-toggle" checked={showEntries} onchange={toggleEntries} />
                    Show entries
                </label>
            {/if}
            <button type="button" class="btn btn-sm" data-control title="Close (Escape)" onclick={() => app.closeExpand()}>Close</button>
        </div>
        {#if app.expandError !== null}
            <p class="text-error" role="alert">{app.expandError}</p>
        {:else if result === null}
            <p class="text-base-content/60">Loading…</p>
        {:else}
            {#if result.error !== null}
                <p class="text-error" role="alert">{result.error}</p>
            {/if}
            {#if app.expand?.mark}
                <p class="text-sm" data-testid="expand-mark">{app.expand.mark.series} · {app.expand.mark.x}: {app.expand.mark.value}</p>
            {/if}
            {#if result.svg !== null && !showEntries}
                <!-- The chart takes the space; it keeps its proportions. -->
                <div class="lr-expand-chart flex min-h-0 flex-1 items-center justify-center [&_svg]:h-full [&_svg]:max-h-full [&_svg]:w-full">
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's SVG: no script, handler or url(), journal text escaped -->
                    {@html result.svg}
                </div>
            {/if}
            {#if !showEntries}
                {#each result.notes ?? [] as note (note)}
                    <p class="text-center text-sm text-base-content/70" data-testid="expand-note">{note}</p>
                {/each}
            {/if}
            {#if showEntries}
                <div class="flex min-h-0 flex-1 flex-col items-center overflow-auto" data-testid="expand-entries">
                    {#if entriesError !== null}
                        <p class="text-error" role="alert">{entriesError}</p>
                    {:else if entries === null}
                        <p class="text-base-content/60">Listing the entries…</p>
                    {:else}
                        {#if entries.note}
                            <p class="mb-2 text-sm text-base-content/70" data-testid="expand-entries-note">{entries.note}</p>
                        {/if}
                        {#if entries.grid.rows.length === 0}
                            <p class="text-base-content/60">No entries in this period.</p>
                        {:else if shownGrid !== null}
                            {@render table(shownGrid, "expand-entries-table")}
                        {/if}
                    {/if}
                </div>
            {:else if grid !== null}
                <!-- Sized to its content and centred; up to the whole window when there is no chart. -->
                <div class="flex justify-center overflow-auto {result.svg !== null ? 'max-h-[40vh] shrink-0' : 'min-h-0 flex-1 items-start'}">
                    {@render table(grid, "expand-table")}
                </div>
            {:else if result.html !== null}
                <div class="lr-contained flex min-h-0 flex-1 justify-center overflow-auto">
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's sanitised table HTML -->
                    <div class="w-fit max-w-full">{@html result.html}</div>
                </div>
            {/if}
            <div class="flex items-center gap-2 border-t border-base-300 pt-2">
                {#if result.native || result.command === null}
                    <span class="text-sm text-base-content/70" data-testid="expand-command">Computed by Reporter</span>
                {:else}
                    <code class="min-w-0 flex-1 overflow-x-auto rounded bg-base-200 px-2 py-1 text-xs whitespace-nowrap" data-testid="expand-command">
                        {command}
                    </code>
                    <button type="button" class="btn btn-sm" data-control title="Copy the hledger command (y)" onclick={copyShown}> Copy </button>
                {/if}
            </div>
        {/if}
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => app.closeExpand()}></button>
</div>
