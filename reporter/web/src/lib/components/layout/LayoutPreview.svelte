<!-- The layout editor's live preview (plan 58 E): the report's sections as
     cards, laid out by the template as the dashboard view lays them out
     (CSS grid, sections in their areas, the rest placed after them), and
     stacked in source order below 40rem, as MBR's theme does. It is drawn
     at a page's width and scaled to fit; "Narrow" shows the stacked form. -->
<script lang="ts">
    import {colourSlot, type Assignment, type Layout, type SectionInfo} from "#lib/layout/model.js";

    let {layout, template, sections, assignment}: {layout: Layout; template: string; sections: SectionInfo[]; assignment: Assignment} = $props();

    const WIDE_PX = 1120;
    const NARROW_PX = 520;
    let narrow = $state(false);
    let outer = $state(0);
    let inner = $state(0);
    const width = $derived(narrow ? NARROW_PX : WIDE_PX);
    const scale = $derived(outer > 0 ? Math.min(1, outer / width) : 1);
    const kinds: Record<SectionInfo["source"], string> = {heading: "Heading", "block-title": "Block", command: "Block", text: "Text", none: "Section"};
</script>

<div class="flex items-center gap-2">
    <h4 class="text-sm font-semibold">Preview</h4>
    <div class="join ml-auto" role="group" aria-label="Preview width">
        <button type="button" data-control class="btn join-item btn-xs {narrow ? '' : 'btn-primary'}" aria-pressed={!narrow} onclick={() => (narrow = false)}>
            Wide
        </button>
        <button type="button" data-control class="btn join-item btn-xs {narrow ? 'btn-primary' : ''}" aria-pressed={narrow} onclick={() => (narrow = true)}>
            Narrow
        </button>
    </div>
</div>
<div
    class="mt-1 overflow-hidden rounded-box border border-base-300 bg-base-100"
    bind:clientWidth={outer}
    style:height="{Math.ceil(inner * scale) + 2}px"
    data-testid="layout-preview"
>
    <div class="lr-preview origin-top-left p-4" style:width="{width}px" style:transform="scale({scale})" bind:offsetHeight={inner}>
        <div class="lr-preview-grid" style:grid-template={template} style:gap={layout.gap ?? "1rem"}>
            {#each sections as section (section.index)}
                {@const area = assignment[section.index] ?? null}
                <div
                    class="lr-preview-card flex min-h-20 flex-col gap-1 rounded-lg border p-3 {area === null
                        ? 'border-dashed border-base-300'
                        : `lr-area lr-slot-${colourSlot(layout, area)}`}"
                    style:grid-area={area ?? "auto"}
                    data-testid="preview-section-{section.index}"
                >
                    <span class="text-[0.7rem] tracking-wide uppercase opacity-60">
                        {kinds[section.source]}{section.blocks > 0 ? ` · ${section.blocks} block${section.blocks === 1 ? "" : "s"}` : ""}
                    </span>
                    <span class="line-clamp-2 font-semibold">{section.title}</span>
                    <span class="mt-auto font-mono text-xs opacity-60">{area ?? "after the areas"}</span>
                </div>
            {/each}
        </div>
    </div>
</div>

<style>
    .lr-preview {
        container: lr-preview / inline-size;
    }
    .lr-preview-grid {
        display: grid;
    }
    /* MBR's theme stacks a dashboard in source order below 40rem. */
    @container lr-preview (width < 40rem) {
        .lr-preview-grid {
            display: flex;
            flex-direction: column;
        }
    }
</style>
