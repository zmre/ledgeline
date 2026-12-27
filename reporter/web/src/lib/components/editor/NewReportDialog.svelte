<!-- New report (`mod+n`): a title, the file name it
     suggests (editable), the folder (the current report's, else reports/),
     the journals it reads (the folder's main one ticked; written relative to
     the report), then a layout: a preset, a starter from the books, or a
     gallery report. Keys: Tab moves between the parts; in the title, file
     name and folder ↑/↓ (ctrl+n/p) choose the layout; in the journal list
     Space ticks; Enter creates with the chosen layout. -->
<script lang="ts">
    import {inView} from "#lib/keys/inView.js";
    import {imeComposing} from "#lib/keys/ime.js";
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {moveSelection} from "#lib/chooser.js";
    import {defaultFolder, fileNameFor, initialTicks, shortFolder} from "#lib/editor/authoring.js";
    import {fetchFolders, fetchJournals, fetchNewOptions} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {JournalChoices, NewOptions} from "#lib/editor/types.js";
    import JournalChecklist from "./JournalChecklist.svelte";
    import {isDashboardPreset} from "#lib/layout/model.js";
    import {layoutEditor} from "#lib/layout/store.svelte.js";

    registerKeys({id: "new-report", priority: PRIORITY.overlay, modal: true, bindings: []});

    interface Row {
        kind: "preset" | "gallery" | "starter";
        id: string;
        label: string;
        note: string;
        group: string;
    }

    let options = $state<NewOptions | null>(null);
    let choices = $state<JournalChoices | null>(null);
    let folders = $state<string[]>([]);
    let error = $state<string | null>(null);
    let title = $state("");
    /** The file name, once the author edited it; until then it follows the title. */
    let editedName = $state<string | null>(null);
    let folder = $state(app.current?.folder ?? "");
    let ticked = $state<string[]>([]);
    let selected = $state(0);
    let creating = $state(false);
    const name = $derived(editedName ?? fileNameFor(title.trim() || "New report"));
    /** The author chose the file's name, by typing it or a title. */
    const named = $derived(editedName !== null || title.trim() !== "");

    const rows = $derived<Row[]>(
        options === null
            ? []
            : [
                  ...options.presets.map((p) => ({kind: "preset" as const, id: p.id, label: p.label, note: "", group: "Layout"})),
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

    const fail = (e: unknown): void => {
        error = e instanceof Error ? e.message : String(e);
    };

    onMount(() => {
        fetchNewOptions(app.path)
            .then((o) => (options = o))
            .catch(fail);
        fetchJournals(null)
            .then((c) => {
                choices = c;
                ticked = initialTicks(c.journals, c.main);
            })
            .catch(fail);
        fetchFolders()
            .then((f) => {
                folders = f;
                folder = defaultFolder(app.path === null ? null : (app.current?.folder ?? ""), f);
            })
            .catch(() => (folders = [""]));
    });

    function create(index: number): void {
        const row = rows[index];
        if (row === undefined || creating) return;
        const dashboard = row.kind === "preset" && isDashboardPreset(options?.presets ?? [], row.id);
        creating = true;
        void editor
            .create(
                {
                    kind: row.kind,
                    id: row.id,
                    title: row.kind === "preset" ? title.trim() || "New report" : undefined,
                    folder,
                    path: app.path ?? undefined,
                    journals: ticked,
                    name: row.kind === "preset" || named ? name : undefined,
                },
                row.kind === "gallery",
                // A dashboard preset opens in the layout editor.
                (path) => dashboard && layoutEditor.openAfterCreate(path)
            )
            .finally(() => (creating = false));
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        // The journal list keeps its own keys.
        if ((event.target as Element | null)?.closest?.("[data-testid=new-journals]")) return;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        const inField = event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n") || (!inField && event.key === "j")) {
            if (event.target instanceof HTMLSelectElement && !ctrl) return;
            event.preventDefault();
            selected = moveSelection(selected, 1, rows.length);
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p") || (!inField && event.key === "k")) {
            if (event.target instanceof HTMLSelectElement && !ctrl) return;
            event.preventDefault();
            selected = moveSelection(selected, -1, rows.length);
        } else if (event.key === "Enter" && !(event.target instanceof HTMLSelectElement)) {
            event.preventDefault();
            create(selected);
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[6vh]"
    role="dialog"
    aria-modal="true"
    aria-label="New report"
    data-testid="new-report"
    use:dismissible={{onDismiss: () => (editor.newOpen = false), trap: true}}
>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="modal-box flex max-w-2xl flex-col gap-3 p-4" {onkeydown}>
        <h3 class="text-lg font-semibold">New report</h3>
        <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <label class="flex flex-col gap-1 text-sm">
                <span>Title</span>
                <!-- svelte-ignore a11y_autofocus -->
                <input class="input w-full input-sm" data-testid="new-title" placeholder="New report" autofocus bind:value={title} />
            </label>
            <label class="flex flex-col gap-1 text-sm">
                <span>File name</span>
                <input
                    class="input w-full font-mono input-sm"
                    data-testid="new-name"
                    value={name}
                    oninput={(e) => (editedName = (e.currentTarget as HTMLInputElement).value)}
                />
            </label>
            <label class="flex flex-col gap-1 text-sm sm:col-span-2">
                <span>Folder</span>
                <select class="select w-full select-sm" data-testid="new-folder" bind:value={folder}>
                    {#each folders.includes(folder) ? folders : [folder, ...folders] as f (f)}
                        <option value={f} title={f}>{shortFolder(f, 3)}</option>
                    {/each}
                </select>
            </label>
        </div>
        <section class="flex flex-col gap-1 text-sm" data-testid="new-journals" aria-label="Journals">
            <span>Journals</span>
            {#if choices === null}
                <p class="text-base-content/60">Loading…</p>
            {:else}
                <JournalChecklist journals={choices.journals} main={choices.main} bind:ticked onsubmit={() => create(selected)} />
            {/if}
        </section>
        {#if error !== null}<p class="text-error" role="alert">{error}</p>{/if}
        <ul class="menu max-h-[36vh] w-full flex-nowrap overflow-y-auto p-0" role="listbox" aria-label="Layout">
            {#each rows as row, i (`${row.kind}:${row.id}`)}
                {#if i === 0 || rows[i - 1].group !== row.group}<li class="menu-title">{row.group}</li>{/if}
                <li role="option" aria-selected={i === selected} use:inView={i === selected}>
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
        <p class="text-xs text-base-content/60" data-testid="new-creates">
            {#if named || rows[selected] === undefined || rows[selected].kind === "preset"}
                Creates <code>{folder === "" ? "" : `${folder}/`}{name.endsWith(".md") ? name : `${name}.md`}</code>; Enter creates it.
            {:else}
                Creates the report under its own name{folder === "" ? "" : ` in ${folder}/`}; Enter creates it.
            {/if}
        </p>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (editor.newOpen = false)}></button>
</div>
