<!-- The Metrics tab's options bar (plan 58 U3), the Reports bar's twin: where
     you are on the left (Today, or Today / a tracker), the tab's options on
     the right. -->
<script lang="ts">
    import type {Snippet} from "svelte";
    import {tabHref} from "#lib/nav.js";
    import {shell} from "#lib/shell.svelte.js";

    let {tracker = null, children}: {tracker?: string | null; children?: Snippet} = $props();
</script>

<div
    class="flex min-h-11 shrink-0 flex-wrap items-center gap-2 border-b border-base-300 px-3 py-1.5"
    class:hidden={shell.chromeHidden}
    role="toolbar"
    aria-label="Metrics"
    data-testid="metrics-bar"
>
    <!-- eslint-disable svelte/no-navigation-without-resolve -- the shell's hrefs come from nav.ts, which resolve()s the path; only the query is added -->
    <nav class="mr-auto flex min-w-0 items-center gap-1 text-sm" aria-label="Breadcrumb">
        {#if tracker === null}
            <h2 class="truncate font-semibold">Today</h2>
        {:else}
            <a href={tabHref("metrics")} class="link text-base-content/70 link-hover">Today</a>
            <span class="text-base-content/40" aria-hidden="true">/</span>
            <h2 class="min-w-0 truncate font-semibold" title={tracker}>{tracker}</h2>
        {/if}
    </nav>
    <!-- eslint-enable svelte/no-navigation-without-resolve -->
    <!-- MERGE SEAM (A): section C's filter field, New tracker and sorting go
         here (plan 58 C), passed in as `children` by MetricsTab or written in
         place. -->
    <div class="flex flex-wrap items-center gap-1" data-testid="metrics-options">
        {@render children?.()}
    </div>
</div>
