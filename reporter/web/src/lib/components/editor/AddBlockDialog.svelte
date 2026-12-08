<!-- New block (`n`; plan 57 §7): a blank block opens in the editor, or a
     tracker's block is added at once, after the focused block. ↑/↓ (or
     ctrl+n/p) move, Enter picks, Escape closes. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {moveSelection} from "#lib/chooser.js";
    import {fetchTrackerBlocks} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {TrackerBlock} from "#lib/editor/types.js";

    registerKeys({id: "add-block", priority: PRIORITY.overlay, modal: true, bindings: []});

    let trackers = $state<TrackerBlock[]>([]);
    let selected = $state(0);
    let list = $state<HTMLElement | null>(null);
    const count = $derived(trackers.length + 1);

    onMount(() => {
        fetchTrackerBlocks(app.path)
            .then((t) => (trackers = t))
            .catch(() => (trackers = []));
        list?.focus();
    });

    function pick(index: number): void {
        if (index === 0) void editor.openNewBlock(app.focusedBlock);
        else {
            const tracker = trackers[index - 1];
            if (tracker !== undefined) void editor.addBody(tracker.body);
        }
    }

    function onkeydown(event: KeyboardEvent): void {
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || event.key === "j" || (ctrl && event.key === "n")) {
            event.preventDefault();
            selected = moveSelection(selected, 1, count);
        } else if (event.key === "ArrowUp" || event.key === "k" || (ctrl && event.key === "p")) {
            event.preventDefault();
            selected = moveSelection(selected, -1, count);
        } else if (event.key === "Enter") {
            event.preventDefault();
            pick(selected);
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label="New block"
    data-testid="add-block"
    use:dismissible={{onDismiss: () => (editor.addOpen = false), trap: true}}
>
    <div class="modal-box flex max-w-xl flex-col gap-2 p-3">
        <h3 class="font-semibold">New block {app.focusedBlock === null ? "at the end" : "after this one"}</h3>
        <ul
            class="menu max-h-[60vh] w-full flex-nowrap overflow-y-auto p-0"
            role="listbox"
            aria-label="Blocks"
            tabindex="0"
            aria-activedescendant="add-block-{selected}"
            bind:this={list}
            {onkeydown}
        >
            <li role="option" id="add-block-0" aria-selected={selected === 0}>
                <button type="button" data-control class:menu-active={selected === 0} data-testid="add-blank" onclick={() => pick(0)}>
                    <span class="flex-1 text-left">A new block…</span><span class="text-xs text-base-content/60">opens the editor</span>
                </button>
            </li>
            {#if trackers.length > 0}<li class="menu-title">From a tracker</li>{/if}
            {#each trackers as tracker, i (tracker.account)}
                <li role="option" id="add-block-{i + 1}" aria-selected={selected === i + 1}>
                    <button
                        type="button"
                        data-control
                        class:menu-active={selected === i + 1}
                        data-testid="add-tracker-{tracker.account}"
                        onclick={() => pick(i + 1)}
                    >
                        <span class="flex-1 text-left">{tracker.account}</span><span class="text-xs text-base-content/60">{tracker.kind}</span>
                    </button>
                </li>
            {/each}
        </ul>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (editor.addOpen = false)}></button>
</div>
