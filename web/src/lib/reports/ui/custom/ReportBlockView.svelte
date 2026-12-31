<!-- A report's block as Reporter draws it: its chart, its table, or its
     template's text. The arrow keys, the pointer and a tap read a chart's
     marks one by one, as they do in Reporter. -->
<script lang="ts">
    import {tick} from "svelte";
    import {focusMark, MARK_SELECTOR, marksOf, nextMarkIndex, tooltipText} from "#ui/report/marks.js";
    import type {ReportBlock} from "./customReport";

    let {block}: {block: ReportBlock} = $props();

    const parts = $derived((block.htmlFirst ? [block.html, block.svg] : [block.svg, block.html]).filter((part) => part !== null));

    let box = $state<HTMLElement>();
    let tip = $state<HTMLElement>();
    let mark = $state<{text: string; left: number; top: number} | null>(null);

    const markAt = (target: EventTarget | null): Element | null => (target instanceof Element ? target.closest(MARK_SELECTOR) : null);

    /** Name the mark above itself, kept inside the box so it never widens the page. */
    async function point(at: Element | null): Promise<void> {
        if (at === null || box === undefined) {
            mark = null;
            return;
        }
        const around = box.getBoundingClientRect();
        const of = at.getBoundingClientRect();
        const middle = of.left + of.width / 2 - around.left;
        const text = tooltipText(at);
        mark = {text, left: middle, top: of.top - around.top};
        await tick();
        const half = (tip?.offsetWidth ?? 0) / 2;
        if (mark !== null && mark.text === text) mark = {...mark, left: Math.max(half, Math.min(around.width - half, middle))};
    }

    function onKey(event: KeyboardEvent): void {
        if (event.ctrlKey || event.metaKey || event.altKey || !(event.target instanceof Element)) return;
        const svg = event.target.closest("svg");
        if (svg === null) return;
        const marks = marksOf(svg);
        const next = nextMarkIndex(marks.indexOf(event.target), event.key, marks.length);
        if (next === null) return;
        event.preventDefault();
        focusMark(marks, next);
    }

    // Another drawing has other marks.
    $effect(() => {
        void block;
        mark = null;
    });
</script>

<!-- The chart and its marks inside are focusable and named; this only listens for them. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
    bind:this={box}
    class="relative"
    data-testid="report-block"
    onpointerover={(event) => void point(markAt(event.target))}
    onpointerleave={() => void point(null)}
    onfocusin={(event) => void point(markAt(event.target))}
    onfocusout={() => void point(null)}
    onkeydown={onKey}
>
    <div class="drawn">
        {#each parts as part, i (i)}
            <div class="overflow-x-auto">
                <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's own output: its SVG has no script, handler or url() and escapes all journal text; its HTML is sanitised -->
                {@html part}
            </div>
        {/each}
    </div>
    {#if mark !== null}
        <div
            bind:this={tip}
            class="pointer-events-none absolute z-10 w-max max-w-full -translate-x-1/2 -translate-y-[calc(100%+6px)] rounded bg-neutral px-2 py-1 text-xs text-neutral-content tabular-nums"
            style:left="{mark.left}px"
            style:top="{mark.top}px"
            aria-hidden="true"
            data-testid="report-block-tip"
        >
            {mark.text}
        </div>
    {/if}
</div>

<style>
    /* A template's HTML stays in its box: paint containment clips it and
       holds anything `position: fixed` inside, as Reporter does. */
    .drawn {
        position: relative;
        overflow: hidden;
        contain: paint;
        isolation: isolate;
    }

    /* Drawn at the box's width, so it only ever shrinks to fit. */
    .drawn :global(svg) {
        display: block;
        width: auto;
        height: auto;
        max-width: 100%;
    }
    .drawn :global(svg:focus) {
        outline: none;
    }
    .drawn :global(svg:focus-visible) {
        outline: 2px solid var(--color-primary);
        outline-offset: -2px;
    }

    .drawn :global(table) {
        font-size: 0.875rem;
        border-collapse: collapse;
    }
    .drawn :global(:is(th, td)) {
        padding: 0.375rem 0.75rem;
        text-align: left;
        white-space: nowrap;
        border-bottom: 1px solid color-mix(in oklab, var(--color-base-content) 8%, transparent);
    }
    .drawn :global(th) {
        font-weight: 600;
        color: var(--color-muted);
    }
    .drawn :global(.num) {
        text-align: right;
        font-variant-numeric: tabular-nums;
    }
    .drawn :global(tr.strong) {
        font-weight: 600;
    }

    /* A template's text, which the app's reset leaves unstyled. */
    .drawn :global(.lr-template :is(h1, h2, h3, h4)) {
        font-weight: 600;
        margin-block: 0.75rem 0.25rem;
    }
    .drawn :global(.lr-template :is(p, ul, ol)) {
        margin-block: 0.5rem;
    }
    .drawn :global(.lr-template ul) {
        list-style: disc;
        padding-left: 1.25rem;
    }
    .drawn :global(.lr-template ol) {
        list-style: decimal;
        padding-left: 1.25rem;
    }
</style>
