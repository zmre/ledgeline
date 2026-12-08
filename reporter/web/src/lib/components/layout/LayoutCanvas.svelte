<!-- The layout canvas (plan 58 E): an ARIA grid of the template's cells with
     the areas drawn over them. Keyboard: arrows move the cursor,
     shift+arrows mark out a rectangle, Enter makes it an area (one cell is
     fine; on an area, Enter edits it), alt+arrows move the area under the
     cursor, alt+shift+arrows resize it, Delete removes it, Tab and
     shift+Tab go from area to area (and on out of the canvas past the
     last), Escape drops a selection. Mouse: drag out a rectangle (a click
     on an empty cell makes a one-cell area); drag an area to move it, or an
     edge or corner handle to resize it; double-click to name it. A shape
     that would overlap another area is refused. Sections dragged from the
     list drop onto an area. -->
<script lang="ts">
    import {
        areaAt,
        canvasKey,
        colourSlot,
        cycleArea,
        moveRect,
        overlapping,
        rectFrom,
        resizeTo,
        type Area,
        type Cell,
        type Cursor,
        type Edges,
        type Rect,
    } from "#lib/layout/model.js";
    import type {LayoutDraft} from "#lib/layout/store.svelte.js";
    import {SECTION_DRAG_TYPE} from "./drag.js";

    let {draft, at = $bindable(), onedit}: {draft: LayoutDraft; at: Cursor; onedit: (area: Area) => void} = $props();

    const layout = $derived(draft.layout);
    const selection = $derived(rectFrom(at.anchor, at.cursor));
    const marking = $derived(at.anchor.row !== at.cursor.row || at.anchor.column !== at.cursor.column);
    const clash = $derived(marking ? overlapping(layout, selection) : undefined);
    const current = $derived(areaAt(layout, at.cursor));
    /** A mouse gesture under way: drawing a new area, or moving or resizing an existing one. */
    type Drag = {kind: "draw"} | {kind: "move"; area: Area; grab: Cell; rect: Rect; moved: boolean} | {kind: "resize"; area: Area; edges: Edges; rect: Rect};
    let drag = $state<Drag | null>(null);
    const dragging = $derived(drag !== null);
    /** Where a move or resize would put the area. */
    const ghost = $derived(drag !== null && drag.kind !== "draw" && (drag.kind === "resize" || drag.moved) ? drag.rect : null);
    const ghostClash = $derived(drag !== null && drag.kind !== "draw" && ghost !== null ? overlapping(layout, ghost, drag.area.name) : undefined);
    let focused = $state(false);
    let grid = $state<HTMLDivElement | null>(null);

    const cellId = (cell: Cell): string => `lr-layout-cell-${cell.row}-${cell.column}`;

    function commit(): void {
        const area = draft.draw(selection);
        if (area !== null) at = {cursor: {row: area.row, column: area.column}, anchor: {row: area.row, column: area.column}};
    }

    function onkeydown(event: KeyboardEvent): void {
        if (event.metaKey || event.ctrlKey) return;
        if (event.key === "Tab") {
            const next = cycleArea(layout, at.cursor, event.shiftKey);
            if (next === null) return;
            event.preventDefault();
            at = {cursor: {row: next.row, column: next.column}, anchor: {row: next.row, column: next.column}};
            draft.status = `Area “${next.name}”, ${next.rows} by ${next.columns}.`;
            return;
        }
        if (event.altKey && event.key === "Tab") return;
        const command = canvasKey(layout, at, event.key, event.shiftKey, event.altKey);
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
            case "reshape":
                if (draft.reshape(command.area.name, command.rect)) follow(command.area, command.rect);
                break;
        }
    }

    /** Keep the cursor on the same cell of an area that moved (inside it if it shrank). */
    function follow(from: Rect, to: Rect): void {
        const row = Math.min(to.row + to.rows - 1, at.cursor.row - from.row + to.row);
        const column = Math.min(to.column + to.columns - 1, at.cursor.column - from.column + to.column);
        const cursor = {row: Math.max(to.row, row), column: Math.max(to.column, column)};
        at = {cursor, anchor: cursor};
    }

    /** The cell under a pointer, clamped to the grid. */
    function cellAt(event: PointerEvent): Cell | null {
        if (grid === null) return null;
        const box = grid.getBoundingClientRect();
        if (box.width === 0 || box.height === 0) return null;
        const clampTo = (n: number, max: number) => Math.max(0, Math.min(max - 1, n));
        return {
            row: clampTo(Math.floor(((event.clientY - box.top) / box.height) * layout.rows.length), layout.rows.length),
            column: clampTo(Math.floor(((event.clientX - box.left) / box.width) * layout.columns.length), layout.columns.length),
        };
    }

    function begin(event: PointerEvent): boolean {
        if (event.button !== 0) return false;
        event.preventDefault();
        // Touch captures the pointer to the first element; let the window see it.
        if (event.target instanceof Element && event.target.hasPointerCapture(event.pointerId)) event.target.releasePointerCapture(event.pointerId);
        grid?.focus();
        return true;
    }

    function onpointerdown(event: PointerEvent, cell: Cell): void {
        if (!begin(event)) return;
        at = {cursor: cell, anchor: cell};
        const area = areaAt(layout, cell);
        drag =
            area === undefined
                ? {kind: "draw"}
                : {kind: "move", area, grab: {row: cell.row - area.row, column: cell.column - area.column}, rect: area, moved: false};
    }

    function onhandledown(event: PointerEvent, area: Area, edges: Edges): void {
        event.stopPropagation();
        if (!begin(event)) return;
        at = {cursor: {row: area.row, column: area.column}, anchor: {row: area.row, column: area.column}};
        drag = {kind: "resize", area, edges, rect: area};
    }

    function onpointermove(event: PointerEvent): void {
        if (drag === null) return;
        const cell = cellAt(event);
        if (cell === null) return;
        if (drag.kind === "draw") {
            if (cell.row !== at.cursor.row || cell.column !== at.cursor.column) at = {cursor: cell, anchor: at.anchor};
        } else if (drag.kind === "move") {
            const rect = moveRect(layout, drag.area, cell.row - drag.grab.row - drag.area.row, cell.column - drag.grab.column - drag.area.column);
            if (rect.row !== drag.rect.row || rect.column !== drag.rect.column) drag = {...drag, rect, moved: true};
        } else {
            const rect = resizeTo(drag.area, drag.edges, cell);
            if (rect.row !== drag.rect.row || rect.column !== drag.rect.column || rect.rows !== drag.rect.rows || rect.columns !== drag.rect.columns)
                drag = {...drag, rect};
        }
    }

    function onpointerup(): void {
        const done = drag;
        if (done === null) return;
        drag = null;
        if (done.kind === "draw") {
            // A click on an empty cell makes a one-cell area; a drag, the rectangle.
            commit();
        } else if (done.kind === "move" ? done.moved : true) {
            const {rect} = done;
            const same = rect.row === done.area.row && rect.column === done.area.column && rect.rows === done.area.rows && rect.columns === done.area.columns;
            if (!same && draft.reshape(done.area.name, rect)) at = {cursor: {row: rect.row, column: rect.column}, anchor: {row: rect.row, column: rect.column}};
        }
    }

    function ondblclick(cell: Cell): void {
        const area = areaAt(layout, cell);
        if (area !== undefined) onedit(area);
    }

    const HANDLES: {id: string; edges: Edges; class: string}[] = [
        {id: "n", edges: {top: true, bottom: false, left: false, right: false}, class: "inset-x-2 top-0 h-1.5 cursor-ns-resize"},
        {id: "s", edges: {top: false, bottom: true, left: false, right: false}, class: "inset-x-2 bottom-0 h-1.5 cursor-ns-resize"},
        {id: "w", edges: {top: false, bottom: false, left: true, right: false}, class: "inset-y-2 left-0 w-1.5 cursor-ew-resize"},
        {id: "e", edges: {top: false, bottom: false, left: false, right: true}, class: "inset-y-2 right-0 w-1.5 cursor-ew-resize"},
        {id: "nw", edges: {top: true, bottom: false, left: true, right: false}, class: "top-0 left-0 size-2.5 cursor-nwse-resize"},
        {id: "ne", edges: {top: true, bottom: false, left: false, right: true}, class: "top-0 right-0 size-2.5 cursor-nesw-resize"},
        {id: "sw", edges: {top: false, bottom: true, left: true, right: false}, class: "bottom-0 left-0 size-2.5 cursor-nesw-resize"},
        {id: "se", edges: {top: false, bottom: true, left: false, right: true}, class: "right-0 bottom-0 size-2.5 cursor-nwse-resize"},
    ];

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

<svelte:window {onpointermove} {onpointerup} onpointercancel={onpointerup} />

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
                    class:cursor-move={areaAt(layout, cell) !== undefined}
                    style:grid-area="{r + 1} / {c + 1}"
                    onpointerdown={(e) => onpointerdown(e, cell)}
                    ondblclick={() => ondblclick(cell)}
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
            )} pointer-events-none relative z-10 m-0.5 flex min-w-0 flex-col justify-center overflow-hidden rounded-md border-2 px-2 text-xs"
            class:lr-area-current={current?.name === area.name}
            class:opacity-40={drag !== null && drag.kind !== "draw" && drag.area.name === area.name && ghost !== null}
            style:grid-area={place(area)}
            aria-hidden="true"
            data-testid="layout-area-{area.name}"
        >
            <span class="truncate font-mono font-semibold">{area.name}</span>
            <span class="truncate opacity-70">{section?.title ?? "No section"}</span>
            {#each HANDLES as handle (handle.id)}
                <!-- svelte-ignore a11y_no_static_element_interactions (the mouse's resize grip; alt+shift+arrows do it from the keyboard) -->
                <div
                    class="lr-handle pointer-events-auto absolute {handle.class}"
                    onpointerdown={(e) => onhandledown(e, area, handle.edges)}
                    data-testid="layout-handle-{area.name}-{handle.id}"
                ></div>
            {/each}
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
    {#if ghost !== null}
        <div
            class="pointer-events-none z-20 m-0.5 rounded-md border-2 border-dashed {ghostClash === undefined
                ? 'border-primary bg-primary/15'
                : 'border-error bg-error/15'}"
            style:grid-area={place(ghost)}
            aria-hidden="true"
            data-testid="layout-ghost"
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
{#if (clash ?? ghostClash) !== undefined}
    <p class="mt-1 text-xs text-error" data-testid="layout-clash">That overlaps “{(clash ?? ghostClash)?.name}”: areas can't share cells.</p>
{/if}
