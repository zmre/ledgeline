<!-- New block (`n`): a blank block opens in the editor; a ready-made block
     (top payees, spending by tag…) or a tracker's is added at once, at the end
     of the report. Spending by tag asks which tag first, in the same list.
     The filter field has the focus: typing filters the list (and picks the
     first match), ↑/↓ (or ctrl+n/p) move, Enter picks, Escape goes back from
     the tags, else closes. -->
<script lang="ts">
    import {inView} from "#lib/keys/inView.js";
    import {imeComposing} from "#ui/keys/ime.js";
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {moveSelection} from "#lib/chooser.js";
    import {fetchReadyBlocks, fetchTrackerBlocks} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import {matching} from "#lib/editor/authoring.js";
    import type {ReadyBlocks, TrackerBlock} from "#lib/editor/types.js";

    interface Row {
        id: string;
        label: string;
        note: string;
        /** The heading it is under. */
        group: string | null;
        pick: () => void;
    }

    registerKeys({id: "add-block", priority: PRIORITY.overlay, modal: true, bindings: []});

    let trackers = $state.raw<TrackerBlock[]>([]);
    let ready = $state.raw<ReadyBlocks>({blocks: [], tags: []});
    /** Whether the list is of tags, for the block that needs one. */
    let asking = $state(false);
    let query = $state("");
    /** The row the arrow keys chose, by its id: the lists arrive one after the other, and move the rows. */
    let chosen = $state<string | null>(null);
    let filter = $state<HTMLInputElement | null>(null);

    const add = (body: string) => () => void editor.addBody(body);
    const blank: Row = {id: "add-blank", label: "A new block…", note: "opens the editor", group: null, pick: () => void editor.openNewBlock(null)};
    const blocks = $derived<Row[]>([
        ...ready.blocks.map(({id, label, note, body}) => ({
            id: `add-ready-${id}`,
            label,
            note,
            group: "Ready-made",
            pick: body === null ? () => ask(true) : add(body),
        })),
        ...trackers.map(({account, kind, body}) => ({id: `add-tracker-${account}`, label: account, note: kind, group: "From a tracker", pick: add(body)})),
    ]);
    const tags = $derived<Row[]>(ready.tags.map(({name, body}) => ({id: `add-tag-${name}`, label: name, note: "", group: null, pick: add(body)})));
    const offered = $derived(asking ? tags : blocks);
    const found = $derived(matching(offered, query, (row) => `${row.label} ${row.note}`));
    const rows = $derived(asking ? found : [blank, ...found]);
    // Until the arrow keys choose, typing means one of those listed: the first match is picked.
    const first = $derived(!asking && query.trim() !== "" && found.length > 0 ? 1 : 0);
    const at = $derived(rows.findIndex((row) => row.id === chosen));
    const selected = $derived(at === -1 ? first : at);

    onMount(() => {
        fetchTrackerBlocks(app.path)
            .then((t) => (trackers = t))
            .catch(() => (trackers = []));
        fetchReadyBlocks(app.path)
            .then((r) => (ready = r))
            .catch(() => (ready = {blocks: [], tags: []}));
        filter?.focus();
    });

    /** Show the tags, or go back from them. */
    function ask(forTag: boolean): void {
        asking = forTag;
        query = "";
        chosen = null;
        filter?.focus();
    }

    function onFilter(event: Event): void {
        query = (event.currentTarget as HTMLInputElement).value;
        chosen = null;
    }

    function move(by: 1 | -1): void {
        chosen = rows[moveSelection(selected, by, rows.length)]?.id ?? null;
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n")) {
            event.preventDefault();
            move(1);
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p")) {
            event.preventDefault();
            move(-1);
        } else if (event.key === "Enter") {
            event.preventDefault();
            rows[selected]?.pick();
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label={asking ? "Spending by which tag?" : "New block"}
    data-testid="add-block"
    use:dismissible={{onDismiss: () => (asking ? ask(false) : (editor.addOpen = false)), trap: true}}
>
    <div class="modal-box flex max-w-xl flex-col gap-2 p-3">
        <h3 class="font-semibold">{asking ? "Spending by which tag?" : "New block at the end"}</h3>
        <input
            bind:this={filter}
            class="input w-full input-sm"
            placeholder={asking ? "Filter tags" : "Filter blocks"}
            aria-label={asking ? "Filter tags" : "Filter blocks"}
            aria-controls="add-block-list"
            aria-activedescendant="add-block-{selected}"
            data-testid="add-filter"
            value={query}
            oninput={onFilter}
            {onkeydown}
        />
        <ul
            id="add-block-list"
            class="menu max-h-[60vh] w-full flex-nowrap overflow-y-auto p-0"
            role="listbox"
            aria-label={asking ? "Tags on your spending" : "Blocks"}
        >
            {#each rows as row, i (row.id)}
                {#if row.group !== null && row.group !== rows[i - 1]?.group}<li class="menu-title">{row.group}</li>{/if}
                <li role="option" id="add-block-{i}" aria-selected={selected === i} use:inView={selected === i}>
                    <button type="button" data-control tabindex="-1" class:menu-active={selected === i} data-testid={row.id} onclick={row.pick}>
                        <span class="flex-1 text-left">{row.label}</span><span class="text-xs text-base-content/60">{row.note}</span>
                    </button>
                </li>
            {/each}
            {#if offered.length > 0 && found.length === 0}
                <li class="px-3 py-1 text-sm text-base-content/60">Nothing matches “{query}”.</li>
            {:else if asking && tags.length === 0}
                <li class="px-3 py-1 text-sm text-base-content/60">None of your expenses has a tag with a value yet, such as trip:rome.</li>
            {/if}
        </ul>
        {#if asking}
            <button type="button" class="btn self-start btn-ghost btn-sm" data-control data-testid="add-back" onclick={() => ask(false)}>Back</button>
        {/if}
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (editor.addOpen = false)}></button>
</div>
