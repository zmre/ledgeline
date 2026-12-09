<!-- "Save as report" (plan 57 §6): the tracker detail as a `type: report`
     file in a folder of yours. A name already taken gets a number; nothing
     is ever written over. The new report opens. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {fetchFolders, saveReport} from "../api.js";
    import type {Interval} from "../types.js";

    let {journal, account, interval, name, onClose}: {journal: string; account: string; interval: Interval; name: string; onClose: () => void} = $props();

    registerKeys({id: "track-save-report", priority: PRIORITY.overlay, modal: true, bindings: []});

    let folders = $state<string[]>([""]);
    // The suggestion is only a starting value.
    // svelte-ignore state_referenced_locally
    let fileName = $state(name);
    let folder = $state("");
    let error = $state<string | null>(null);
    let saving = $state(false);

    onMount(() => {
        void fetchFolders().then(
            (list) => {
                folders = list;
                folder = list.includes("reports") ? "reports" : (list[0] ?? "");
            },
            (e: unknown) => (error = e instanceof Error ? e.message : String(e))
        );
    });

    async function save(): Promise<void> {
        saving = true;
        error = null;
        try {
            const saved = await saveReport({journal, tracker: account, interval, folder, name: fileName.trim() || undefined});
            onClose();
            app.say(`Saved ${saved.path}.`);
            await app.loadFolder();
            app.open(saved.path);
        } catch (e) {
            error = e instanceof Error ? e.message : String(e);
        } finally {
            saving = false;
        }
    }
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Save as report"
    data-testid="save-report"
    use:dismissible={{onDismiss: onClose, trap: true}}
>
    <form
        class="modal-box flex max-w-md flex-col gap-3"
        onsubmit={(event) => {
            event.preventDefault();
            void save();
        }}
    >
        <h3 class="text-lg font-semibold">Save as report</h3>
        <p class="text-sm text-base-content/70">
            A new <code>type: report</code> file with this detail's blocks, by {interval === "D"
                ? "day"
                : interval === "W"
                  ? "week"
                  : interval === "M"
                    ? "month"
                    : "year"}.
        </p>
        <label class="flex flex-col gap-1 text-sm">
            Folder
            <select class="select select-sm" bind:value={folder} data-testid="save-report-folder">
                {#each folders as f (f)}<option value={f}>{f === "" ? "(the folder itself)" : f}</option>{/each}
            </select>
        </label>
        <label class="flex flex-col gap-1 text-sm">
            Name
            <!-- svelte-ignore a11y_autofocus -->
            <span class="flex items-center gap-1">
                <input class="input flex-1 input-sm" bind:value={fileName} autofocus data-testid="save-report-name" />.md
            </span>
        </label>
        {#if error !== null}<p class="text-sm text-error" role="alert">{error}</p>{/if}
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control onclick={onClose}>Cancel</button>
            <button type="submit" class="btn btn-primary btn-sm" data-control disabled={saving}>Save</button>
        </div>
    </form>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={onClose}></button>
</div>
