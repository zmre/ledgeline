<!-- A block, expanded (`f`; plan 57 §7): its chart, its table, and the
     hledger command to copy (`y`), or "computed by Reporter". -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {actionDef} from "#lib/keys/actions.js";

    const copy = actionDef("copy-command");
    registerKeys({
        id: "expand",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [{keys: copy.keys[0], label: copy.label, group: copy.group, run: () => void app.copyCommand()}],
    });

    const result = $derived(app.expanded);
    const grid = $derived(result?.grid ?? null);
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Expanded block"
    data-testid="expand-sheet"
    use:dismissible={{onDismiss: () => app.closeExpand(), trap: true}}
>
    <div class="modal-box flex h-[90vh] w-11/12 max-w-6xl flex-col gap-3">
        <div class="flex items-center gap-2">
            <h3 class="mr-auto text-lg font-semibold">{result?.alt || app.expand?.id}</h3>
            <button type="button" class="btn btn-sm" data-control onclick={() => app.closeExpand()}>Close</button>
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
            <div class="min-h-0 flex-1 overflow-auto">
                {#if result.svg !== null}
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's SVG: no script, handler or url(), journal text escaped -->
                    <div class="lr-expand-chart">{@html result.svg}</div>
                {/if}
                {#if grid !== null}
                    <div class="overflow-x-auto">
                        <table class="table table-sm" data-testid="expand-table">
                            <thead>
                                <tr>
                                    {#each grid.header as h, i (i)}<th class={i > 0 ? "text-right" : ""}>{h}</th>{/each}
                                </tr>
                            </thead>
                            <tbody>
                                {#each grid.rows as row, r (r)}
                                    <tr class:font-semibold={row.strong}>
                                        {#each row.cells as cell, c (c)}
                                            <td
                                                class={c > 0 ? "text-right tabular-nums" : ""}
                                                style:padding-left={c === 0 && row.depth ? `${row.depth + 0.75}rem` : undefined}
                                            >
                                                {cell.text}
                                            </td>
                                        {/each}
                                    </tr>
                                {/each}
                            </tbody>
                        </table>
                    </div>
                {:else if result.html !== null}
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's sanitised table HTML -->
                    <div>{@html result.html}</div>
                {/if}
            </div>
            <div class="flex items-center gap-2 border-t border-base-300 pt-2">
                {#if result.native || result.command === null}
                    <span class="text-sm text-base-content/70" data-testid="expand-command">Computed by Reporter</span>
                {:else}
                    <code class="min-w-0 flex-1 overflow-x-auto rounded bg-base-200 px-2 py-1 text-xs whitespace-nowrap" data-testid="expand-command">
                        {result.command}
                    </code>
                    <button type="button" class="btn btn-sm" data-control title="Copy the hledger command (y)" onclick={() => void app.copyCommand()}>
                        Copy
                    </button>
                {/if}
            </div>
        {/if}
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => app.closeExpand()}></button>
</div>
