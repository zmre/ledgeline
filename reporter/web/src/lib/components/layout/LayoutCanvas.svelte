<!-- The layout canvas (plan 58 E): an ARIA grid of the template's cells with
     the areas drawn over them. Keyboard: arrows move the cursor,
     shift+arrows mark out a rectangle, Enter makes it an area (or, on an
     area, edits it), Delete removes the area under the cursor, Tab and
     shift+Tab go from area to area (and on out of the canvas past the
     last), Escape drops a selection. Mouse: drag out a rectangle; it snaps
     to the cells it covers, and one that overlaps an area is refused.
     Sections dragged from the list drop onto an area. -->
<script lang="ts">
    import {areaAt, canvasKey, colourSlot, cycleArea, overlapping, rectFrom, type Area, type Cell, type Cursor} from "#lib/layout/model.js";
    import type {LayoutDraft} from "#lib/layout/store.svelte.js";
    import {SECTION_DRAG_TYPE} from "./drag.js";

    let {draft, at = $bindable(), onedit}: {draft: LayoutDraft; at: Cursor; onedit: (area: Area) => void} = $props();

    const layout = $derived(draft.layout);
    const selection = $derived(rectFrom(at.anchor, at.cursor));
    const marking = $derived(at.anchor.row !== at.cursor.row || at.anchor.column !== at.cursor.column);
    const clash = $derived(marking ? overlapping(layout, selection) : undefined);
    const current = $derived(areaAt(layout, at.cursor));
    let dragging = $state(false);
    let focused = $state(false);
    let grid = $state<HTMLDivElement | null>(null);

    const cellId = (cell: Cell): string => `lr-layout-cell-${cell.row}-${cell.column}`;

    function commit(): void {
        const area = draft.draw(selection);
        if (area !== null) at = {cursor: {row: area.row, column: area.column}, anchor: {row: area.row, column: area.column}};
    }

    function onkeydown(event: KeyboardEvent): void {
        if (event.metaKey || event.ctrlKey || event.altKey) return;
        if (event.key === "Tab") {
            const next = cycleArea(layout, at.cursor, event.shiftKey);
            if (next === null) return;
            event.preventDefault();
            at = {cursor: {row: next.row, column: next.column}, anchor: {row: next.row, column: next.column}};
            draft.status = `Area “${next.name}”, ${next.rows} by ${next.columns}.`;
            return;
        }
        const command = canvasKey(layout, at, event.key, event.shiftKey);
        if (command === null) return;
        event.preventDefault();
        switch (command.kind) {
            case "move":
            case "collapse":
                at = command.cursor;
                break;
            case "commit":
                commit();
                break;
            case "edit":
                onedit(command.area);
                break;
            case "delete":
                draft.remove(command.area.name);
                break;
        }
    }

    function onpointerdown(event: PointerEvent, cell: Cell): void {
        if (event.button !== 0) return;
        event.preventDefault();
        // Touch captures the pointer to the first cell; let the others see it.
        if (event.target instanceof Element && event.target.hasPointerCapture(event.pointerId)) event.target.releasePointerCapture(event.pointerId);
        grid?.focus();
        dragging = true;
        at = {cursor: cell, anchor: cell};
    }

    function onpointerenter(cell: Cell): void {
        if (dragging) at = {cursor: cell, anchor: at.anchor};
    }

    function onpointerup(): void {
        if (!dragging) return;
        dragging = false;
        if (marking) commit();
    }

    function ondragover(event: DragEvent, cell: Cell): void {
        if (event.dataTransfer?.types.includes(SECTION_DRAG_TYPE) && areaAt(layout, cell) !== undefined) event.preventDefault();
    }

    function ondrop(event: DragEvent, cell: Cell): void {
        const area = areaAt(layout, cell);
        const index = Number(event.dataTransfer?.getData(SECTION_DRAG_TYPE));
        if (area === undefined || !Number.isInteger(index)) return;
        event.preventDefault();
        draft.place(index, area.name);
        at = {cursor: {row: area.row, column: area.column}, anchor: {row: area.row, column: area.column}};
    }

    const place = (r: {row: number; column: number; rows: number; columns: number}): string =>
        `${r.row + 1} / ${r.column + 1} / span ${r.rows} / span ${r.columns}`;

    function cellLabel(cell: Cell): string {
        const area = areaAt(layout, cell);
        return `Row ${cell.row + 1}, column ${cell.column + 1}: ${area === undefined ? "empty" : `area ${area.name}`}`;
    }
</script>

<svelte:window {onpointerup} onpointercancel={onpointerup} />

<div
    bind:this={grid}
    class="lr-canvas relative grid touch-none rounded-box border border-base-300 bg-base-200/40 outline-none select-none focus-visible:ring-2 focus-visible:ring-primary/60"
    style:grid-template-columns="repeat({layout.columns.length}, minmax(0, 1fr))"
    style:grid-template-rows="repeat({layout.rows.length}, 2rem)"
    role="grid"
    tabindex="0"
    aria-label="Layout canvas, {layout.rows.length} rows by {layout.columns.length} columns"
    aria-rowcount={layout.rows.length}
    aria-colcount={layout.columns.length}
    aria-activedescendant={cellId(at.cursor)}
    aria-multiselectable="true"
    data-testid="layout-canvas"
    {onkeydown}
    onfocus={() => (focused = true)}
    onblur={() => (focused = false)}
>
    {#each layout.rows, r (r)}
        <div role="row" aria-rowindex={r + 1} class="contents">
            {#each layout.columns, c (c)}
                {@const cell = {row: r, column: c}}
                <div
                    id={cellId(cell)}
                    role="gridcell"
                    tabindex="-1"
                    aria-colindex={c + 1}
                    aria-selected={marking &&
                        selection.row <= r &&
                        r < selection.row + selection.rows &&
                        selection.column <= c &&
                        c < selection.column + selection.columns}
                    aria-label={cellLabel(cell)}
                    class="border-r border-b border-dashed border-base-300/70"
                    style:grid-area="{r + 1} / {c + 1}"
                    onpointerdown={(e) => onpointerdown(e, cell)}
                    onpointerenter={() => onpointerenter(cell)}
                    ondragover={(e) => ondragover(e, cell)}
                    ondrop={(e) => ondrop(e, cell)}
                ></div>
            {/each}
        </div>
    {/each}

    {#each layout.areas as area (area.name)}
        {@const section = draft.sectionIn(area.name)}
        <div
            class="lr-area lr-slot-{colourSlot(
                layout,
                area.name
            )} pointer-events-none z-10 m-0.5 flex min-w-0 flex-col justify-center overflow-hidden rounded-md border-2 px-2 text-xs"
            class:lr-area-current={current?.name === area.name}
            style:grid-area={place(area)}
            aria-hidden="true"
            data-testid="layout-area-{area.name}"
        >
            <span class="truncate font-mono font-semibold">{area.name}</span>
            <span class="truncate opacity-70">{section?.title ?? "No section"}</span>
        </div>
    {/each}

    {#if marking}
        <div
            class="pointer-events-none z-20 m-0.5 rounded-md border-2 border-dashed {clash === undefined
                ? 'border-primary bg-primary/15'
                : 'border-error bg-error/15'}"
            style:grid-area={place(selection)}
            aria-hidden="true"
            data-testid="layout-selection"
        ></div>
    {/if}
    {#if focused || dragging}
        <div
            class="pointer-events-none z-30 rounded-sm ring-2 ring-primary"
            style:grid-area="{at.cursor.row + 1} / {at.cursor.column + 1}"
            aria-hidden="true"
        ></div>
    {/if}
</div>
{#if clash !== undefined}
    <p class="mt-1 text-xs text-error" data-testid="layout-clash">That overlaps “{clash.name}”: areas can't share cells.</p>
{/if}
