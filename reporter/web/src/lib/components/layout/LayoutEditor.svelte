<!-- The dashboard layout editor ("Layout…"): the report's
     `grid-template` as a canvas to draw on, the sections to put in its
     areas, and a live preview. mod+s saves the most compact equivalent
     template (Revision-checked; only the frontmatter keys and the `area=`
     attributes that MBR's order needs change); Escape closes, asking first
     when there are changes. A template the canvas can't draw (repeat(),
     minmax(), line names…) opens as text, with the reason. -->
<script lang="ts">
    import {commitField} from "#lib/keys/commitField.js";
    import {imeComposing} from "#lib/keys/ime.js";
    import "./layout.css";
    import {onMount, tick, untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {keysText} from "#ui/keys/chord.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {areaAt, colourSlot, cssTemplate, MAX_TRACKS, normalizeGap, normalizeTrack, resize, setTrack, type Area, type Cursor} from "#lib/layout/model.js";
    import {layoutEditor, type LayoutDraft} from "#lib/layout/store.svelte.js";
    import SaveConflict from "../editor/SaveConflict.svelte";
    import LayoutCanvas from "./LayoutCanvas.svelte";
    import LayoutPreview from "./LayoutPreview.svelte";
    import {SECTION_DRAG_TYPE} from "./drag.js";

    let {draft}: {draft: LayoutDraft} = $props();

    registerKeys({
        id: "layout-editor",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [{keys: "mod+s", label: "Save the layout", group: "Report", fields: true, run: save}],
    });

    let at = $state<Cursor>({cursor: {row: 0, column: 0}, anchor: {row: 0, column: 0}});
    let nameInput = $state<HTMLInputElement | null>(null);
    let nameError = $state<string | null>(null);
    let trackError = $state<string | null>(null);
    let gapText = $state(untrack(() => draft.layout.gap ?? ""));
    let gapError = $state<string | null>(null);
    let gapInput = $state<HTMLInputElement | null>(null);
    /** The key or press being handled made a field refuse its value and go
     *  back to the old one: a Save by the same action must not save that. */
    let refused = false;

    const layout = $derived(draft.layout);
    const current = $derived(areaAt(layout, at.cursor));
    const currentSection = $derived(current === undefined ? null : draft.assignment.indexOf(current.name));
    const previewTemplate = $derived(draft.compact ?? cssTemplate(layout));

    // The compact template follows the canvas (the server writes it).
    $effect(() => {
        void JSON.stringify(draft.layout);
        untrack(() => draft.scheduleCompact());
    });

    onMount(() => {
        // The canvas (or the raw field) takes the keys from the start.
        void tick().then(() =>
            document.querySelector<HTMLElement>(draft.mode === "canvas" ? "[data-testid='layout-canvas']" : "[data-testid='layout-raw']")?.focus()
        );
    });

    function save(): void {
        commitField();
        if (draft.mode === "canvas") {
            if (gapError !== null) return gapInput?.focus();
            if (refused) return;
        }
        void layoutEditor.save();
    }

    function close(): void {
        commitField();
        layoutEditor.requestClose();
    }

    async function edit(area: Area): Promise<void> {
        at = {cursor: {row: area.row, column: area.column}, anchor: {row: area.row, column: area.column}};
        await tick();
        nameInput?.focus();
        nameInput?.select();
    }

    function rename(event: Event & {currentTarget: HTMLInputElement}): void {
        if (current === undefined) return;
        nameError = draft.rename(current.name, event.currentTarget.value);
        if (nameError === null) return;
        refused = true;
        event.currentTarget.value = current.name;
    }

    function setCount(axis: "columns" | "rows", value: string): void {
        const {layout: next, removed} = resize(draft.layout, axis, Number(value));
        draft.setLayout(next, removed);
        const cursor = {row: Math.min(at.cursor.row, next.rows.length - 1), column: Math.min(at.cursor.column, next.columns.length - 1)};
        at = {cursor, anchor: cursor};
    }

    function setSize(axis: "columns" | "rows", index: number, input: HTMLInputElement): void {
        const size = normalizeTrack(input.value);
        if (size === null) {
            trackError = `“${input.value}” isn't a size the editor draws: use fr, auto, px or rem (for example 1fr, 200px, 12rem).`;
            input.value = draft.layout[axis][index];
            refused = true;
            return;
        }
        trackError = null;
        input.value = size;
        draft.setLayout(setTrack(draft.layout, axis, index, size));
    }

    function setGap(): void {
        const gap = normalizeGap(gapText);
        if (gap === undefined) {
            gapError = "Use one or two lengths: 0, px, rem, em or % (for example 1rem or 1rem 2rem).";
            return;
        }
        gapError = null;
        gapText = gap ?? "";
        draft.setLayout({...draft.layout, gap});
    }

    function ondragstart(event: DragEvent, index: number): void {
        event.dataTransfer?.setData(SECTION_DRAG_TYPE, String(index));
        if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
    }

    const axisLabel = {columns: "Column", rows: "Row"} as const;
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-labelledby="lr-layout-title"
    data-testid="layout-editor"
    onkeydowncapture={() => (refused = false)}
    onpointerdowncapture={() => (refused = false)}
    use:dismissible={{onDismiss: close, trap: true}}
>
    <div class="modal-box flex h-[94vh] w-[96vw] max-w-[110rem] flex-col gap-3 p-4">
        <header class="flex flex-wrap items-center gap-2">
            <h3 id="lr-layout-title" class="text-lg font-semibold">Layout</h3>
            <span class="truncate text-sm text-base-content/60">{draft.path}</span>
            <span class="ml-auto"></span>
            {#if draft.mode === "canvas"}
                <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    data-control
                    data-testid="layout-as-text"
                    disabled={draft.switching}
                    onclick={() => void draft.editAsText()}
                >
                    Edit as text
                </button>
            {/if}
            <button
                type="button"
                class="btn btn-primary btn-sm"
                data-control
                title={hint("Save", keysText("mod+s"))}
                data-testid="layout-save"
                disabled={draft.saving || (draft.mode === "canvas" && draft.compactError !== null)}
                onclick={save}
            >
                Save
            </button>
            <button type="button" class="btn btn-sm" data-control title="Close (Escape)" onclick={() => layoutEditor.requestClose()}>Close</button>
        </header>

        {#if draft.confirmDiscard}
            <div class="flex items-center gap-2 rounded bg-warning/15 px-2 py-1 text-sm" role="alert" data-testid="layout-confirm-discard">
                <span class="mr-auto">Discard your changes? Escape again discards.</span>
                <button type="button" class="btn btn-warning btn-xs" data-control onclick={() => layoutEditor.requestClose()}>Discard</button>
                <button type="button" class="btn btn-xs" data-control onclick={() => (draft.confirmDiscard = false)}>Keep editing</button>
            </div>
        {/if}
        {#if draft.conflict !== null}
            <SaveConflict
                message={draft.conflict}
                testid="layout-conflict"
                onReload={() => void layoutEditor.reload()}
                onCopy={() => void layoutEditor.copyDraft()}
            />
        {/if}
        {#if draft.saveError !== null}<p class="rounded bg-error/10 px-2 py-1 text-sm text-error" role="alert" data-testid="layout-save-error">
                {draft.saveError}
            </p>{/if}

        {#if draft.mode === "raw"}
            <section class="flex min-h-0 flex-col gap-3" aria-label="Template as text">
                {#if draft.undrawable !== null}
                    <p class="rounded bg-warning/15 px-3 py-2 text-sm" role="note" data-testid="layout-undrawable">
                        This template can't be drawn on the canvas: {draft.undrawable}. Edit it as text, or draw a new layout.
                    </p>
                {/if}
                <label class="flex flex-col gap-1 text-sm">
                    <span>grid-template</span>
                    <textarea class="textarea w-full font-mono text-sm" rows="5" spellcheck="false" data-testid="layout-raw" bind:value={draft.rawTemplate}
                    ></textarea>
                </label>
                <label class="flex max-w-sm flex-col gap-1 text-sm">
                    <span>grid-gap <span class="text-base-content/60">(blank for the theme's)</span></span>
                    <input class="input font-mono input-sm" spellcheck="false" data-testid="layout-raw-gap" bind:value={draft.rawGap} />
                </label>
                <p class="text-xs text-base-content/60">
                    Saved as written, if MBR's grid grammar allows it (no <code>;</code>, <code>url(</code> or braces). Sections keep their <code>area=</code>.
                </p>
                {#if draft.confirmCanvas}
                    <div class="flex items-center gap-2 rounded bg-warning/15 px-2 py-1 text-sm" role="alert" data-testid="layout-confirm-canvas">
                        <span class="mr-auto">The canvas won't have your changes to the text.</span>
                        <button type="button" class="btn btn-warning btn-xs" data-control onclick={() => draft.requestCanvas()}>Drop them</button>
                        <button type="button" class="btn btn-xs" data-control onclick={() => (draft.confirmCanvas = false)}>Keep editing</button>
                    </div>
                {:else}
                    <div>
                        <button type="button" class="btn btn-sm" data-control data-testid="layout-draw-instead" onclick={() => draft.requestCanvas()}>
                            {draft.undrawable === null ? "Back to the canvas" : "Draw a new layout instead"}
                        </button>
                    </div>
                {/if}
            </section>
        {:else}
            <div class="grid min-h-0 flex-1 gap-4 overflow-y-auto lg:grid-cols-[minmax(0,1fr)_20rem]">
                <section class="flex min-w-0 flex-col gap-2" aria-label="Canvas">
                    <div class="flex flex-wrap items-end gap-3 text-sm">
                        <label class="flex flex-col gap-1">
                            <span>Columns</span>
                            <input
                                type="number"
                                min="1"
                                max={MAX_TRACKS}
                                class="input w-20 input-sm"
                                data-testid="layout-columns"
                                value={layout.columns.length}
                                onchange={(e) => setCount("columns", e.currentTarget.value)}
                            />
                        </label>
                        <label class="flex flex-col gap-1">
                            <span>Rows</span>
                            <input
                                type="number"
                                min="1"
                                max={MAX_TRACKS}
                                class="input w-20 input-sm"
                                data-testid="layout-rows"
                                value={layout.rows.length}
                                onchange={(e) => setCount("rows", e.currentTarget.value)}
                            />
                        </label>
                        <label class="flex flex-col gap-1">
                            <span>Gap</span>
                            <input
                                class="input w-32 font-mono input-sm"
                                placeholder="theme's"
                                spellcheck="false"
                                data-testid="layout-gap"
                                bind:this={gapInput}
                                bind:value={gapText}
                                onchange={setGap}
                                aria-invalid={gapError !== null}
                            />
                        </label>
                        <p class="min-w-0 flex-1 text-xs text-base-content/60">
                            Arrows move, <kbd class="kbd kbd-xs">shift</kbd>+arrows mark out an area, <kbd class="kbd kbd-xs">Enter</kbd> makes it (one cell is
                            fine), <kbd class="kbd kbd-xs">alt</kbd>+arrows move the area,
                            <kbd class="kbd kbd-xs">alt</kbd>+<kbd class="kbd kbd-xs">shift</kbd>+arrows resize it,
                            <kbd class="kbd kbd-xs">Delete</kbd> removes it, <kbd class="kbd kbd-xs">Tab</kbd> goes from area to area. With the mouse: drag out an
                            area or click a cell, drag an area to move it or its edges to resize it, double-click to name it.
                        </p>
                    </div>
                    {#if gapError !== null}<p class="text-xs text-error" role="alert">{gapError}</p>{/if}

                    <!-- Track sizes beside the canvas, one field per column and row. -->
                    <div class="grid gap-1" style:grid-template-columns="4.5rem minmax(0, 1fr)">
                        <span></span>
                        <div
                            class="grid gap-px"
                            style:grid-template-columns="repeat({layout.columns.length}, minmax(0, 1fr))"
                            role="group"
                            aria-label="Column sizes"
                        >
                            {#each layout.columns as size, c (`${c}:${size}`)}
                                <input
                                    class="input w-full min-w-0 px-1 text-center font-mono input-xs"
                                    value={size}
                                    spellcheck="false"
                                    aria-label="{axisLabel.columns} {c + 1} size"
                                    data-testid="layout-column-size-{c}"
                                    onchange={(e) => setSize("columns", c, e.currentTarget)}
                                />
                            {/each}
                        </div>
                        <div class="grid gap-px" style:grid-template-rows="repeat({layout.rows.length}, 4rem)" role="group" aria-label="Row sizes">
                            {#each layout.rows as size, r (`${r}:${size}`)}
                                <input
                                    class="input h-full w-full px-1 text-center font-mono input-xs"
                                    value={size}
                                    spellcheck="false"
                                    aria-label="{axisLabel.rows} {r + 1} size"
                                    data-testid="layout-row-size-{r}"
                                    onchange={(e) => setSize("rows", r, e.currentTarget)}
                                />
                            {/each}
                        </div>
                        <div>
                            <LayoutCanvas {draft} bind:at onedit={(area) => void edit(area)} />
                        </div>
                    </div>
                    {#if trackError !== null}<p class="text-xs text-error" role="alert">{trackError}</p>{/if}

                    <div class="rounded-box bg-base-200 px-3 py-2 font-mono text-xs break-all" data-testid="layout-output">
                        <span class="text-base-content/60">grid-template:</span>
                        {#if draft.compactError !== null}
                            <span class="text-error">{draft.compactError}</span>
                        {:else}
                            {draft.compact ?? "…"}
                        {/if}
                        {#if layout.gap !== null}<br /><span class="text-base-content/60">grid-gap:</span> {layout.gap}{/if}
                    </div>
                </section>

                <aside class="flex min-w-0 flex-col gap-3" aria-label="Areas and sections">
                    <section class="rounded-box border border-base-300 p-3" aria-label="Area" data-testid="layout-area-panel">
                        {#if current === undefined}
                            <p class="text-sm text-base-content/60">
                                Move to an area (<kbd class="kbd kbd-xs">Tab</kbd>) to name it or choose its section.
                            </p>
                        {:else}
                            <div class="flex items-center gap-2">
                                <span class="lr-swatch lr-slot-{colourSlot(layout, current.name)} size-3 rounded-sm"></span>
                                <h4 class="text-sm font-semibold">Area</h4>
                                <span class="ml-auto text-xs text-base-content/60">{current.rows} × {current.columns} cells</span>
                            </div>
                            <label class="mt-2 flex flex-col gap-1 text-sm">
                                <span>Name</span>
                                <input
                                    bind:this={nameInput}
                                    class="input font-mono input-sm"
                                    value={current.name}
                                    spellcheck="false"
                                    data-testid="layout-area-name"
                                    aria-invalid={nameError !== null}
                                    onchange={rename}
                                    onkeydown={(e) => {
                                        if (e.key === "Enter" && !imeComposing(e)) {
                                            e.preventDefault();
                                            e.currentTarget.blur();
                                            document.querySelector<HTMLElement>("[data-testid='layout-canvas']")?.focus();
                                        }
                                    }}
                                />
                            </label>
                            {#if nameError !== null}<p class="mt-1 text-xs text-error" role="alert">{nameError}</p>{/if}
                            <label class="mt-2 flex flex-col gap-1 text-sm">
                                <span>Section</span>
                                <select
                                    class="select select-sm"
                                    data-testid="layout-area-section"
                                    value={currentSection === null || currentSection < 0 ? "" : String(currentSection)}
                                    onchange={(e) => {
                                        const area = current;
                                        if (area === undefined) return;
                                        const value = e.currentTarget.value;
                                        const previous = draft.assignment.indexOf(area.name);
                                        if (value === "") {
                                            if (previous >= 0) draft.place(previous, null);
                                        } else draft.place(Number(value), area.name);
                                    }}
                                >
                                    <option value="">None (empty)</option>
                                    {#each draft.sections as section (section.index)}
                                        <option value={String(section.index)}>{section.index + 1}. {section.title}</option>
                                    {/each}
                                </select>
                            </label>
                            <button
                                type="button"
                                class="btn mt-3 btn-ghost btn-xs"
                                data-control
                                data-testid="layout-area-remove"
                                onclick={() => current && draft.remove(current.name)}
                            >
                                Remove area
                            </button>
                        {/if}
                    </section>

                    <section class="flex min-h-0 flex-col gap-2" aria-labelledby="lr-layout-sections">
                        <h4 id="lr-layout-sections" class="text-sm font-semibold">Sections</h4>
                        <p class="text-xs text-base-content/60">Drag a section onto an area, or choose its area.</p>
                        <ol class="flex flex-col gap-1" data-testid="layout-sections">
                            {#each draft.sections as section (section.index)}
                                {@const area = draft.assignment[section.index] ?? null}
                                <li
                                    class="flex cursor-grab items-center gap-2 rounded-md border border-base-300 bg-base-100 px-2 py-1.5"
                                    draggable="true"
                                    ondragstart={(e) => ondragstart(e, section.index)}
                                    data-testid="layout-section-{section.index}"
                                >
                                    <span
                                        class="size-3 shrink-0 rounded-sm {area === null
                                            ? 'border border-dashed border-base-content/40'
                                            : `lr-swatch lr-slot-${colourSlot(layout, area)}`}"
                                    ></span>
                                    <span class="min-w-0 flex-1">
                                        <span class="block truncate text-sm">{section.title}</span>
                                        <span class="block text-xs text-base-content/60">{section.blocks} block{section.blocks === 1 ? "" : "s"}</span>
                                    </span>
                                    <select
                                        class="select w-28 font-mono select-xs"
                                        aria-label="Area for {section.title}"
                                        data-testid="layout-section-area-{section.index}"
                                        value={area ?? ""}
                                        onchange={(e) => draft.place(section.index, e.currentTarget.value === "" ? null : e.currentTarget.value)}
                                    >
                                        <option value="">after the areas</option>
                                        {#each layout.areas as a (a.name)}<option value={a.name}>{a.name}</option>{/each}
                                    </select>
                                </li>
                            {/each}
                        </ol>
                    </section>
                </aside>

                <section class="lg:col-span-2" aria-label="Preview">
                    <LayoutPreview {layout} template={previewTemplate} sections={draft.sections} assignment={draft.assignment} />
                </section>
            </div>
        {/if}
        <p class="sr-only" role="status" aria-live="polite" data-testid="layout-status">{draft.status}</p>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => layoutEditor.requestClose()}></button>
</div>
