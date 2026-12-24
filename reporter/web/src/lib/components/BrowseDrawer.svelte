<!-- Browse: the folder's reports as a tree, in a drawer over
     the page. Type to filter (every word, in the title or the path); ↑/↓ or
     Ctrl+N/P move, Enter opens, Esc closes. Opened from a breadcrumb it holds
     that folder's reports, shown as a chip that Backspace in an empty field
     takes off. Deep folders show their last segments, the whole path in the
     tooltip, and nothing is wider than the drawer. -->
<script lang="ts">
    import {imeComposing} from "#lib/keys/ime.js";
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {isNative} from "#ui/native/detect.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {moveSelection} from "#lib/chooser.js";
    import {browseGroups, shortFolder} from "#lib/shell.js";
    import {shell} from "#lib/shell.svelte.js";

    registerKeys({id: "browse", priority: PRIORITY.overlay, modal: true, bindings: []});

    let query = $state("");
    let folder = $state(shell.browse?.folder ?? "");
    let selected = $state(0);
    let field = $state<HTMLInputElement | null>(null);
    let list = $state<HTMLElement | null>(null);

    const groups = $derived(browseGroups(app.reports, query, folder));
    const rows = $derived(groups.flatMap((g) => g.reports));

    // Start on the open report when it is listed.
    onMount(() => {
        const at = rows.findIndex((r) => r.path === app.path);
        if (at >= 0) selected = at;
        // `autofocus` is ignored on a dynamically mounted element. In the app
        // the keyboard would cover the list.
        if (!isNative()) field?.focus();
    });

    // Keep the selected row in view.
    $effect(() => {
        const row = list?.querySelector<HTMLElement>(`[data-index="${selected}"]`);
        row?.scrollIntoView?.({block: "nearest"});
    });

    function close(): void {
        shell.browse = null;
    }

    function open(index: number): void {
        const row = rows[index];
        if (row === undefined) return;
        close();
        app.open(row.path);
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n")) {
            event.preventDefault();
            selected = moveSelection(selected, 1, rows.length);
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p")) {
            event.preventDefault();
            selected = moveSelection(selected, -1, rows.length);
        } else if (event.key === "Enter") {
            event.preventDefault();
            open(selected);
        } else if (event.key === "Backspace" && query === "" && folder !== "") {
            event.preventDefault();
            folder = "";
            selected = 0;
        }
    }

    const indexOf = (path: string): number => rows.findIndex((r) => r.path === path);
</script>

<div
    class="browse-drawer fixed inset-0 z-40 flex"
    role="dialog"
    aria-modal="true"
    aria-label="Browse reports"
    data-testid="browse-drawer"
    use:dismissible={{onDismiss: close, trap: true}}
>
    <aside class="relative z-10 flex h-full w-80 max-w-[85vw] min-w-0 flex-col gap-2 overflow-hidden bg-base-200 p-3 shadow-xl">
        <div class="flex items-center gap-2">
            <h2 class="mr-auto text-base font-semibold">Browse</h2>
            <button type="button" class="btn btn-circle btn-ghost btn-xs" data-control aria-label="Close" title="Close (Escape)" onclick={close}>✕</button>
        </div>
        <div class="flex min-w-0 items-center gap-2 rounded-field border border-base-300 bg-base-100 px-2">
            {#if folder !== ""}
                <span class="badge max-w-32 shrink-0 truncate badge-sm badge-primary" title={folder} data-testid="browse-folder">{shortFolder(folder)}</span>
            {/if}
            <input
                bind:this={field}
                class="input w-full min-w-0 border-0 input-ghost px-0 focus:outline-none"
                placeholder="Filter reports…"
                aria-label="Filter reports"
                aria-controls="browse-list"
                bind:value={query}
                oninput={() => (selected = 0)}
                {onkeydown}
                data-testid="browse-filter"
            />
        </div>
        <p class="text-xs text-base-content/60" class:hidden={isNative()}>
            <kbd class="kbd kbd-xs">↑</kbd><kbd class="kbd kbd-xs">↓</kbd> move · <kbd class="kbd kbd-xs">Enter</kbd> open ·
            <kbd class="kbd kbd-xs">Esc</kbd> close{folder !== "" ? " · ⌫ all folders" : ""}
        </p>
        <ul
            id="browse-list"
            class="min-h-0 flex-1 overflow-x-hidden overflow-y-auto"
            role="listbox"
            aria-label="Reports"
            bind:this={list}
            data-testid="browse-list"
        >
            {#each groups as group (group.folder)}
                {#if group.folder !== ""}
                    <li role="presentation" class="truncate px-2 pt-2 pb-1 text-xs font-semibold text-base-content/60" title={group.folder}>
                        {shortFolder(group.folder)}
                    </li>
                {/if}
                {#each group.reports as report (report.path)}
                    {@const i = indexOf(report.path)}
                    <li role="option" aria-selected={i === selected} data-index={i}>
                        <button
                            type="button"
                            data-control
                            data-report={report.path}
                            class="flex w-full min-w-0 items-center rounded-field px-2 py-1 text-left text-sm hover:bg-base-300 {i === selected
                                ? 'bg-base-300'
                                : ''} {report.path === app.path ? 'font-semibold' : ''}"
                            title={report.path}
                            aria-current={report.path === app.path ? "page" : undefined}
                            onclick={() => open(i)}
                        >
                            <span class="truncate">{report.title}</span>
                        </button>
                    </li>
                {/each}
            {:else}
                <li class="p-2 text-sm text-base-content/60">
                    {app.reports.length === 0 ? "No reports in this folder yet." : "No report matches."}
                </li>
            {/each}
        </ul>
    </aside>
    <button type="button" class="flex-1 cursor-default bg-black/30" data-control aria-label="Close" onclick={close}></button>
</div>
