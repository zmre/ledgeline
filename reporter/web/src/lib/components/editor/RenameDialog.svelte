<!-- Rename or move the report shown (plan 58 B; `report.rename`): a folder
     and a file name. Moving rewrites its relative `journal:` paths so they
     still resolve; it is all or nothing, and refused if the report changed
     on disk since. Enter moves it, Escape closes. -->
<script lang="ts">
    import {imeComposing} from "#lib/keys/ime.js";
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {joinPath, shortFolder, splitPath} from "#lib/editor/authoring.js";
    import {fetchFolders} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";

    registerKeys({id: "rename-report", priority: PRIORITY.overlay, modal: true, bindings: []});

    const start = splitPath(app.path ?? "");
    let folder = $state(start.folder);
    let name = $state(start.name);
    let folders = $state<string[]>([start.folder]);
    let input = $state<HTMLInputElement | null>(null);
    let moving = $state(false);
    const target = $derived(joinPath(folder, name));
    const unchanged = $derived(target === app.path || name.trim() === "");

    onMount(() => {
        input?.focus();
        // The name without `.md` selected, so typing replaces it.
        input?.setSelectionRange(0, Math.max(0, name.length - 3));
        fetchFolders()
            .then((f) => (folders = f.includes(start.folder) ? f : [start.folder, ...f]))
            .catch(() => undefined);
    });

    function move(): void {
        if (unchanged || moving) return;
        moving = true;
        void editor.rename(target).finally(() => (moving = false));
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (event.key === "Enter" && !(event.target instanceof HTMLSelectElement)) {
            event.preventDefault();
            move();
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Rename or move the report"
    data-testid="rename-report"
    use:dismissible={{onDismiss: () => (editor.renameOpen = false), trap: true}}
>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="modal-box flex max-w-xl flex-col gap-3 p-4" {onkeydown}>
        <h3 class="text-lg font-semibold">Rename or move</h3>
        <label class="flex flex-col gap-1 text-sm">
            <span>File name</span>
            <input bind:this={input} class="input w-full font-mono input-sm" data-testid="rename-name" bind:value={name} />
        </label>
        <label class="flex flex-col gap-1 text-sm">
            <span>Folder</span>
            <select class="select w-full select-sm" data-testid="rename-folder" bind:value={folder}>
                {#each folders as f (f)}<option value={f} title={f}>{shortFolder(f, 3)}</option>{/each}
            </select>
        </label>
        <p class="text-xs text-base-content/60">
            {#if unchanged}That is where it is now.{:else}Moves it to <code>{target}</code>; its journals are rewritten to still resolve.{/if}
        </p>
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control onclick={() => (editor.renameOpen = false)}>Cancel</button>
            <button type="button" class="btn btn-primary btn-sm" data-control data-testid="rename-save" disabled={unchanged || moving} onclick={move}>
                Move
            </button>
        </div>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (editor.renameOpen = false)}></button>
</div>
