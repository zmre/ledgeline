<!-- New report (`mod+n`; plan 57 §7, §12): a preset (document, four
     dashboard layouts, slides), a starter from what the books hold, or a
     report from the gallery, copied into the folder with `journal:` set to
     these books and opened in the editor. ↑/↓ (ctrl+n/p) move through the
     list, Enter creates; Tab reaches the title and the folder. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {moveSelection} from "#lib/chooser.js";
    import {fetchNewOptions} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {NewOptions} from "#lib/editor/types.js";
    import {isDashboardPreset} from "#lib/layout/model.js"; // MERGE SEAM (E)
    import {layoutEditor} from "#lib/layout/store.svelte.js"; // MERGE SEAM (E)

    registerKeys({id: "new-report", priority: PRIORITY.overlay, modal: true, bindings: []});

    interface Row {
        kind: "preset" | "gallery" | "starter";
        id: string;
        label: string;
        note: string;
        group: string;
    }

    let options = $state<NewOptions | null>(null);
    let error = $state<string | null>(null);
    let title = $state("");
    let folder = $state(app.current?.folder ?? "");
    let selected = $state(0);
    const folders = $derived([...new Set(["", ...app.reports.map((r) => r.folder)])].sort());

    const rows = $derived<Row[]>(
        options === null
            ? []
            : [
                  ...options.presets.map((p) => ({kind: "preset" as const, id: p.id, label: p.label, note: "", group: "New"})),
                  ...options.starters.map((s) => ({kind: "starter" as const, id: s.id, label: s.title, note: s.description, group: "From your books"})),
                  ...options.gallery.map((g) => ({
                      kind: "gallery" as const,
                      id: g.id,
                      label: g.title,
                      note: g.description,
                      group: `From the gallery: ${g.group}`,
                  })),
              ]
    );

    onMount(() => {
        fetchNewOptions(app.path)
            .then((o) => (options = o))
            .catch((e: unknown) => (error = e instanceof Error ? e.message : String(e)));
    });

    function create(index: number): void {
        const row = rows[index];
        if (row === undefined) return;
        // MERGE SEAM (E): a dashboard preset opens in the layout editor.
        if (row.kind === "preset" && isDashboardPreset(options?.presets ?? [], row.id)) layoutEditor.openAfterCreate();
        void editor.create(
            {kind: row.kind, id: row.id, title: row.kind === "preset" ? title.trim() || "New report" : undefined, folder, path: app.path ?? undefined},
            row.kind === "gallery"
        );
    }

    function onkeydown(event: KeyboardEvent): void {
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        const inField = event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n") || (!inField && event.key === "j")) {
            event.preventDefault();
            selected = moveSelection(selected, 1, rows.length);
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p") || (!inField && event.key === "k")) {
            event.preventDefault();
            selected = moveSelection(selected, -1, rows.length);
        } else if (event.key === "Enter" && !(event.target instanceof HTMLSelectElement)) {
            event.preventDefault();
            create(selected);
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[8vh]"
    role="dialog"
    aria-modal="true"
    aria-label="New report"
    data-testid="new-report"
    use:dismissible={{onDismiss: () => (editor.newOpen = false), trap: true}}
>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="modal-box flex max-w-2xl flex-col gap-3 p-4" {onkeydown}>
        <h3 class="text-lg font-semibold">New report</h3>
        <div class="flex flex-wrap gap-2">
            <label class="flex flex-1 flex-col gap-1 text-sm">
                <span>Title (for a new layout)</span>
                <!-- svelte-ignore a11y_autofocus -->
                <input class="input w-full input-sm" data-testid="new-title" placeholder="New report" autofocus bind:value={title} />
            </label>
            <label class="flex flex-col gap-1 text-sm">
                <span>Folder</span>
                <select class="select select-sm" data-testid="new-folder" bind:value={folder}>
                    {#each folders as f (f)}<option value={f}>{f === "" ? "(top)" : f}</option>{/each}
                </select>
            </label>
        </div>
        {#if error !== null}<p class="text-error" role="alert">{error}</p>{/if}
        <ul class="menu max-h-[55vh] w-full flex-nowrap overflow-y-auto p-0" role="listbox" aria-label="Kinds of report">
            {#each rows as row, i (`${row.kind}:${row.id}`)}
                {#if i === 0 || rows[i - 1].group !== row.group}<li class="menu-title">{row.group}</li>{/if}
                <li role="option" aria-selected={i === selected}>
                    <button
                        type="button"
                        data-control
                        class:menu-active={i === selected}
                        data-testid="new-{row.kind}-{row.id}"
                        onclick={() => create(i)}
                        onfocus={() => (selected = i)}
                    >
                        <span class="flex-1 text-left">{row.label}</span>
                        {#if row.note !== ""}<span class="text-xs text-base-content/60">{row.note}</span>{/if}
                    </button>
                </li>
            {:else}
                <li class="p-2 text-sm text-base-content/60">{error === null ? "Loading…" : ""}</li>
            {/each}
        </ul>
        {#if options?.journal}<p class="text-xs text-base-content/60">New reports read {options.journal}.</p>{/if}
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (editor.newOpen = false)}></button>
</div>
