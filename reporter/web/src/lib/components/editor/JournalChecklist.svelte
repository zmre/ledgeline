<!-- The journals a report reads: a filterable checklist of the
     folder's standalone journals, the main one marked. Keys: type to filter;
     ↓ from the filter enters the list; in the list ↑/↓ (j/k) move, Space
     ticks, ↑ at the top goes back to the filter, Enter submits (`onsubmit`). -->
<script lang="ts">
    import {inView} from "#lib/keys/inView.js";
    import {imeComposing} from "#ui/keys/ime.js";
    import {onMount, tick} from "svelte";
    import {filterJournals, toggleTick} from "#lib/editor/authoring.js";

    let {
        journals,
        ticked = $bindable([]),
        main = [],
        autofocus = false,
        onsubmit,
        testid = "journal-checklist",
    }: {
        journals: string[];
        ticked?: string[];
        main?: string[];
        autofocus?: boolean;
        onsubmit?: () => void;
        testid?: string;
    } = $props();

    const uid = $props.id();
    let query = $state("");
    let active = $state(0);
    let filter = $state<HTMLInputElement | null>(null);
    let list = $state<HTMLElement | null>(null);
    const shown = $derived(filterJournals(journals, query));

    $effect(() => {
        // A new filter starts at the first match.
        void query;
        active = 0;
    });

    onMount(() => {
        if (autofocus) filter?.focus();
    });

    function toggle(journal: string): void {
        ticked = toggleTick(journals, ticked, journal);
    }

    async function enterList(): Promise<void> {
        if (shown.length === 0) return;
        active = Math.min(active, shown.length - 1);
        await tick();
        list?.focus();
    }

    function onFilterKey(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (event.key === "ArrowDown") {
            event.preventDefault();
            void enterList();
        } else if (event.key === "Enter" && onsubmit !== undefined) {
            event.preventDefault();
            event.stopPropagation();
            onsubmit();
        }
    }

    function onListKey(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const bare = !event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || (bare && event.key === "j")) {
            event.preventDefault();
            active = Math.min(shown.length - 1, active + 1);
        } else if (event.key === "ArrowUp" || (bare && event.key === "k")) {
            event.preventDefault();
            if (active === 0) filter?.focus();
            else active -= 1;
        } else if (event.key === " ") {
            event.preventDefault();
            const journal = shown[active];
            if (journal !== undefined) toggle(journal);
        } else if (event.key === "Enter" && onsubmit !== undefined) {
            event.preventDefault();
            event.stopPropagation();
            onsubmit();
        }
    }
</script>

<div class="flex flex-col gap-1" data-testid={testid}>
    <input
        bind:this={filter}
        bind:value={query}
        class="input w-full input-sm"
        placeholder="Filter journals"
        aria-label="Filter journals"
        aria-controls="{uid}-list"
        data-testid="journal-filter"
        onkeydown={onFilterKey}
    />
    <ul
        bind:this={list}
        id="{uid}-list"
        class="max-h-48 overflow-y-auto rounded-box border border-base-300 p-1 text-sm"
        role="listbox"
        aria-label="Journals"
        aria-multiselectable="true"
        aria-activedescendant={shown[active] === undefined ? undefined : `${uid}-${active}`}
        tabindex="0"
        onkeydown={onListKey}
    >
        {#each shown as journal, i (journal)}
            <li
                id="{uid}-{i}"
                role="option"
                use:inView={i === active}
                aria-selected={ticked.includes(journal)}
                class="flex items-center gap-2 rounded px-2 py-1 {i === active ? 'bg-base-200' : ''}"
                title={journal}
            >
                <input
                    type="checkbox"
                    class="checkbox checkbox-xs"
                    tabindex="-1"
                    checked={ticked.includes(journal)}
                    aria-label={journal}
                    data-testid="journal-{journal}"
                    onchange={() => {
                        active = i;
                        toggle(journal);
                    }}
                />
                <span class="min-w-0 flex-1 truncate">{journal}</span>
                {#if main.includes(journal)}<span class="badge badge-ghost badge-xs">main</span>{/if}
            </li>
        {:else}
            <li class="px-2 py-1 text-base-content/60">{journals.length === 0 ? "No journals in this folder." : "No journal matches."}</li>
        {/each}
    </ul>
    <p class="text-xs text-base-content/60" aria-live="polite">
        {ticked.length === 0 ? "None ticked: the folder's own choice applies." : `Reads ${ticked.join(", ")}.`}
    </p>
</div>
