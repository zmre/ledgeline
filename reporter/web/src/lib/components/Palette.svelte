<!-- The command palette (`mod+shift+p`): every action that can run now,
     searchable, each with its key; with a query, the reports
     and trackers it names come first, marked as such. -->
<script lang="ts">
    import {inView} from "#lib/keys/inView.js";
    import {imeComposing} from "#lib/keys/ime.js";
    import {formatKeys} from "#ui/keys/chord.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {moveSelection} from "#lib/chooser.js";
    import {filterRows, paletteRows} from "#lib/keys/actions.js";
    import {handlerFor, runAction} from "#lib/keys/registry.svelte.js";
    // MERGE SEAM (metrics): reports and trackers found by name.
    import {findRows, type FindRow} from "#lib/track/find.js";
    import {openTracker} from "#lib/track/open.js";
    import {track} from "#lib/track/store.svelte.js";

    registerKeys({id: "palette", priority: PRIORITY.overlay, modal: true, bindings: []});

    let query = $state("");
    let selected = $state(0);
    const rows = $derived(filterRows(paletteRows(handlerFor), query));
    // MERGE SEAM (metrics): found reports and trackers, after the commands.
    if (track.list === null && app.folder?.open === true) void track.load();
    const finds = $derived(findRows(query, app.reports, track.trackers));
    const count = $derived(finds.length + rows.length);

    function open(find: FindRow): void {
        app.paletteOpen = false;
        if (find.kind === "report") app.open(find.path);
        else openTracker(find.journal, find.account);
    }

    // Commands first (a command word often also matches a report's name),
    // then the reports and trackers found.
    function run(index: number): void {
        if (index >= rows.length) {
            const find = finds[index - rows.length];
            if (find !== undefined) open(find);
            return;
        }
        const row = rows[index];
        if (row === undefined) return;
        app.paletteOpen = false;
        // After the palette closes, so a dialog the action opens gets focus.
        queueMicrotask(() => runAction(row.id));
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n")) {
            event.preventDefault();
            selected = moveSelection(selected, 1, count);
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p")) {
            event.preventDefault();
            selected = moveSelection(selected, -1, count);
        } else if (event.key === "Enter") {
            event.preventDefault();
            run(selected);
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Command palette"
    data-testid="palette"
    use:dismissible={{onDismiss: () => (app.paletteOpen = false), trap: true}}
>
    <div class="modal-box flex max-w-xl flex-col gap-2 p-3">
        <!-- svelte-ignore a11y_autofocus -->
        <input
            class="input w-full"
            placeholder="Type a command, report or tracker…"
            aria-label="Command"
            autofocus
            bind:value={query}
            oninput={() => (selected = 0)}
            {onkeydown}
        />
        <ul class="menu max-h-[60vh] w-full flex-nowrap overflow-y-auto p-0" role="listbox" aria-label="Commands">
            {#each rows as row, i (row.id)}
                <li role="option" aria-selected={i === selected} use:inView={i === selected}>
                    <button type="button" data-control class:menu-active={i === selected} onclick={() => run(i)}>
                        <span class="flex-1 text-left">{row.label}</span>
                        <span class="text-xs text-base-content/60">{row.group}</span>
                        {#if row.keys !== null}
                            <span class="flex gap-1">
                                {#each formatKeys(row.keys) as token, t (t)}<kbd class="kbd kbd-xs">{token.text}</kbd>{/each}
                            </span>
                        {/if}
                    </button>
                </li>
            {/each}
            {#each finds as find, f (find.key)}
                {@const i = f + rows.length}
                <li role="option" aria-selected={i === selected} use:inView={i === selected} data-testid="palette-find" data-kind={find.kind}>
                    <button type="button" data-control class:menu-active={i === selected} onclick={() => run(i)}>
                        <span class="badge badge-sm {find.kind === 'tracker' ? 'badge-secondary' : 'badge-ghost'}">
                            {find.kind === "tracker" ? "Tracker" : "Report"}
                        </span>
                        <span class="flex-1 truncate text-left">{find.label}</span>
                        <span class="truncate text-xs text-base-content/60">{find.detail}</span>
                    </button>
                </li>
            {/each}
            {#if count === 0}<li class="p-2 text-sm text-base-content/60">No command, report or tracker matches.</li>{/if}
        </ul>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (app.paletteOpen = false)}></button>
</div>
