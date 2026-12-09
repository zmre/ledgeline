<!-- "Use as template…" (plan 59 F5): one of the tracker detail's recent
     entries becomes a template, `template:NAME` added to its header comment
     and nothing else in the file moved. `↑`/`↓` choose the entry, the name
     field has the keys, `Enter` saves, `Escape` cancels. Entries in time
     files can't be templates. The name is checked again by the server. -->
<script lang="ts">
    import {onMount, tick, untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {markTemplate} from "../api.js";
    import {track} from "../store.svelte.js";
    import {withUnit} from "../format.js";
    import type {Entry} from "../types.js";

    let {journal, entries, start, onClose}: {journal: string; entries: Entry[]; start: number; onClose: () => void} = $props();

    registerKeys({id: "track-use-template", priority: PRIORITY.overlay, modal: true, bindings: []});

    const isTimeFile = (file: string): boolean => /\.(timedot|timeclock)$/i.test(file);
    // The name field takes the keys when the dialog opens (`autofocus`
    // loses to the trap's own first focus and to a click's focus).
    let nameField = $state<HTMLInputElement | null>(null);
    onMount(() => void tick().then(() => nameField?.focus()));

    // The row it opened on; the choice is the dialog's own after that.
    let selected = $state(untrack(() => Math.max(0, Math.min(start, entries.length - 1))));
    let name = $state("");
    let error = $state<string | null>(null);
    let saving = $state(false);
    const entry = $derived(entries[selected]);

    async function save(): Promise<void> {
        if (entry === undefined || saving) return;
        if (isTimeFile(entry.file)) {
            error = "An entry in a time file can't be a template; pick a journal entry.";
            return;
        }
        saving = true;
        error = null;
        try {
            const marked = await markTemplate({journal, file: entry.file, line: entry.line, date: entry.date, note: entry.note, name});
            onClose();
            app.say(`The entry of ${entry.date} is the template ${marked.name} now (${marked.file}).`);
            track.entryData = null;
            track.slots = null;
            await track.load();
        } catch (e) {
            error = e instanceof Error ? e.message : String(e);
        } finally {
            saving = false;
        }
    }

    function onkeydown(event: KeyboardEvent): void {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            const n = entries.length;
            selected = (selected + (event.key === "ArrowDown" ? 1 : -1) + n) % n;
        }
    }
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Use as template"
    data-testid="use-template"
    use:dismissible={{onDismiss: onClose, trap: true}}
>
    <form
        class="modal-box flex max-w-lg flex-col gap-3"
        onsubmit={(event) => {
            event.preventDefault();
            void save();
        }}
    >
        <h3 class="text-lg font-semibold">Use as template</h3>
        <p class="text-sm text-base-content/70">
            The entry gets <code>template:NAME</code> in its header. Its rows then prefill a full entry (amounts as hints); new entries don't carry the tag.
        </p>
        <ul class="menu max-h-56 w-full flex-nowrap overflow-auto p-0" role="listbox" aria-label="Entries">
            {#each entries as e, i (i)}
                <li role="option" aria-selected={i === selected}>
                    <button type="button" data-control class:menu-active={i === selected} disabled={isTimeFile(e.file)} onclick={() => (selected = i)}>
                        <span class="tabular-nums">{e.date}</span>
                        <span class="tabular-nums">{withUnit(e.value, e.unit)}</span>
                        <span class="truncate">{e.note}</span>
                        <span class="ml-auto truncate text-base-content/60">{e.file}:{e.line}</span>
                    </button>
                </li>
            {/each}
        </ul>
        <label class="flex flex-col gap-1 text-sm">
            Template name
            <input
                class="input input-sm"
                bind:this={nameField}
                bind:value={name}
                placeholder="Lift"
                autocomplete="off"
                {onkeydown}
                data-testid="use-template-name"
            />
        </label>
        <p class="text-xs text-base-content/60">
            <kbd class="kbd kbd-xs">↑</kbd><kbd class="kbd kbd-xs">↓</kbd> choose the entry · <kbd class="kbd kbd-xs">Enter</kbd> saves
        </p>
        {#if error !== null}<p class="text-sm text-error" role="alert" data-testid="use-template-error">{error}</p>{/if}
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control onclick={onClose}>Cancel</button>
            <button type="submit" class="btn btn-primary btn-sm" data-control disabled={saving || name.trim() === ""}>Save</button>
        </div>
    </form>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={onClose}></button>
</div>
