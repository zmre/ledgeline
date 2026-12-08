<!-- The open folder's reports, as its own folder tree (plan 57 §7). Arrow
     keys or j/k move within the list, Enter opens. `g r` focuses it. -->
<script lang="ts">
    import ActionButton from "./ActionButton.svelte";
    import {app} from "#lib/app.svelte.js";
    import {groupByFolder} from "#lib/tree.js";

    const groups = $derived(groupByFolder(app.reports));
    let list = $state<HTMLElement | null>(null);

    function items(): HTMLAnchorElement[] {
        return list === null ? [] : Array.from(list.querySelectorAll<HTMLAnchorElement>("a[data-report]"));
    }

    function onkeydown(event: KeyboardEvent): void {
        if (event.ctrlKey || event.metaKey || event.altKey) return;
        const all = items();
        const at = all.indexOf(document.activeElement as HTMLAnchorElement);
        const delta = event.key === "j" || event.key === "ArrowDown" ? 1 : event.key === "k" || event.key === "ArrowUp" ? -1 : 0;
        if (delta === 0 || all.length === 0) return;
        event.preventDefault();
        all[Math.max(0, Math.min(all.length - 1, at < 0 ? 0 : at + delta))].focus();
    }

    $effect(() => {
        if (app.sidebarFocus === 0) return;
        const all = items();
        (all.find((a) => a.dataset.report === app.path) ?? all[0])?.focus();
    });
</script>

<nav class="flex w-full shrink-0 flex-col gap-2 border-base-300 bg-base-200 p-3 md:w-64 md:border-r" aria-label="Reports">
    <div class="flex items-center justify-between gap-2">
        <h1 class="truncate text-sm font-semibold" title={app.folder?.open ? app.folder.root : undefined}>
            {app.folder?.open ? app.folder.name : "Ledgeline Reporter"}
        </h1>
        <ActionButton action="chooser" class="btn btn-ghost btn-xs">Find</ActionButton>
        <!-- MERGE SEAM (editor) -->
        <ActionButton action="new-report" class="btn btn-ghost btn-xs">New</ActionButton>
    </div>
    {#if app.folder?.open}
        {#if app.reports.length === 0}
            <p class="text-sm text-base-content/70">No reports here yet. A report is a markdown file with <code>type: report</code>.</p>
        {/if}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <ul class="menu w-full menu-sm p-0" bind:this={list} {onkeydown} data-testid="report-tree">
            {#each groups as group (group.folder)}
                {#if group.folder !== ""}
                    <li class="truncate menu-title">{group.folder}</li>
                {/if}
                {#each group.reports as report (report.path)}
                    <li>
                        <!-- eslint-disable svelte/no-navigation-without-resolve -- a query on this page; the click goes through app.open, which resolve()s -->
                        <a
                            href={`?report=${encodeURIComponent(report.path)}`}
                            data-report={report.path}
                            class:menu-active={report.path === app.path}
                            aria-current={report.path === app.path ? "page" : undefined}
                            onclick={(event) => {
                                event.preventDefault();
                                app.open(report.path);
                            }}
                        >
                            <span class="truncate">{report.title}</span>
                        </a>
                        <!-- eslint-enable svelte/no-navigation-without-resolve -->
                    </li>
                {/each}
            {/each}
        </ul>
        {#each app.folder.problems as problem (problem)}
            <p class="text-xs text-warning">{problem}</p>
        {/each}
    {/if}
    <!-- MERGE SEAM (track): the Track and Accounts areas. -->
    {#if app.folder?.open}
        <div class="flex flex-wrap gap-1" data-testid="area-nav">
            <ActionButton action="go-track" class="btn btn-ghost btn-xs">Track</ActionButton>
            <ActionButton action="go-accounts" class="btn btn-ghost btn-xs">Accounts</ActionButton>
            <ActionButton action="quick-log" class="btn btn-ghost btn-xs" />
        </div>
    {/if}
    <div class="mt-auto flex flex-wrap gap-1">
        {#if app.capabilities.dialogs}
            <ActionButton action="open-folder" class="btn btn-ghost btn-xs" />
        {/if}
        {#if app.capabilities.openLedgeline && app.folder?.open}
            <ActionButton action="open-in-ledgeline" class="btn btn-ghost btn-xs" />
        {/if}
        <ActionButton action="settings" class="btn btn-ghost btn-xs">Appearance</ActionButton>
    </div>
</nav>
