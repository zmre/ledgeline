<!-- Step 1, What (plan 58 B): the command, then accounts from a searchable
     tree of the books (or typed), or a tracker's ready-made block. In the
     filter field ↑/↓ move through the tree and Enter ticks or unticks the
     account; the tree's rows are buttons too. -->
<script lang="ts">
    import {imeComposing} from "#lib/keys/ime.js";
    import {joinTerms, splitTerms} from "#lib/editor/body.js";
    import {accountRows, testIdPart, toggleAccount} from "#lib/editor/builder.js";
    import {editor, type BlockDraft} from "#lib/editor/editor.svelte.js";
    import type {SourceForm} from "#lib/editor/types.js";
    import {builderNav} from "./nav.svelte.js";

    let {draft, form, change, takes}: {draft: BlockDraft; form: SourceForm; change: (patch: Partial<SourceForm>) => void; takes: (flag: string) => boolean} =
        $props();

    const uid = $props.id();
    /** Rows drawn at most (a big repo has thousands of accounts; the filter finds the rest). */
    const MAX_ROWS = 300;

    let filter = $state("");
    let active = $state(0);
    const schema = $derived(editor.schema);
    const books = $derived(builderNav.books);
    const rows = $derived(accountRows(books?.accounts ?? [], filter));
    const shown = $derived(rows.slice(0, MAX_ROWS));
    const trackers = $derived(books?.trackers ?? []);

    $effect(() => {
        // A new filter starts at the first row.
        void filter;
        active = 0;
    });

    function toggle(name: string): void {
        change({accounts: toggleAccount(form.accounts, name)});
    }

    function onFilterKey(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n")) {
            event.preventDefault();
            active = Math.min(shown.length - 1, active + 1);
            document.getElementById(`${uid}-row-${active}`)?.scrollIntoView({block: "nearest"});
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p")) {
            event.preventDefault();
            active = Math.max(0, active - 1);
            document.getElementById(`${uid}-row-${active}`)?.scrollIntoView({block: "nearest"});
        } else if (event.key === "Enter") {
            event.preventDefault();
            const row = shown[active];
            if (row !== undefined) toggle(row.name);
        }
    }

    const inputValue = (event: Event): string => (event.currentTarget as HTMLInputElement | HTMLSelectElement).value;
    const text = (value: string): string | null => (value.trim() === "" ? null : value.trim());
</script>

<div class="flex flex-col gap-2">
    <label class="flex flex-col gap-1">
        <span>Command</span>
        <select class="select w-full select-sm" data-testid="builder-command" value={form.command} onchange={(e) => change({command: inputValue(e)})}>
            {#if schema !== null}
                <optgroup label="hledger">
                    {#each schema.commands.filter((c) => !c.native) as c (c.name)}<option value={c.name}>{c.alias ?? c.name} — {c.label}</option>{/each}
                </optgroup>
                <optgroup label="Reporter">
                    {#each schema.commands.filter((c) => c.native) as c (c.name)}<option value={c.name}>{c.name} — {c.label}</option>{/each}
                </optgroup>
            {/if}
        </select>
    </label>

    <label class="flex flex-col gap-1">
        <span>Accounts</span>
        <input
            class="input w-full input-sm"
            data-testid="builder-accounts"
            placeholder="expenses fitness:run"
            value={joinTerms(form.accounts)}
            onchange={(e) => change({accounts: splitTerms(inputValue(e))})}
        />
    </label>

    {#if books !== null && books.accounts.length > 0}
        <div class="flex flex-col gap-1 rounded border border-base-300 p-2">
            <input
                class="input w-full input-sm"
                type="search"
                placeholder="Find an account (↑/↓, Enter ticks it)"
                aria-label="Find an account"
                aria-controls="{uid}-tree"
                aria-activedescendant={shown.length > 0 ? `${uid}-row-${active}` : undefined}
                data-testid="builder-account-filter"
                bind:value={filter}
                onkeydown={onFilterKey}
            />
            <ul
                id="{uid}-tree"
                class="max-h-48 overflow-y-auto"
                role="listbox"
                aria-label="Accounts"
                aria-multiselectable="true"
                data-testid="builder-account-tree"
            >
                {#each shown as row, i (row.name)}
                    {@const on = form.accounts.includes(row.name)}
                    <li id="{uid}-row-{i}" role="option" aria-selected={on}>
                        <button
                            type="button"
                            tabindex="-1"
                            data-control
                            class="flex w-full items-center gap-2 rounded px-1 py-0.5 text-left {i === active ? 'bg-base-200' : ''}"
                            style:padding-left="{row.depth * 0.9 + 0.25}rem"
                            data-testid="builder-account-{testIdPart(row.name)}"
                            onclick={() => toggle(row.name)}
                        >
                            <span class="w-4 text-primary" aria-hidden="true">{on ? "✓" : ""}</span>
                            <span class="flex-1 truncate" title={row.name}>{row.leaf}</span>
                            {#if row.kind !== null}<span class="text-xs text-base-content/50">{row.kind}</span>{/if}
                        </button>
                    </li>
                {:else}
                    <li class="px-1 text-base-content/60">No account matches.</li>
                {/each}
                {#if rows.length > MAX_ROWS}
                    <li class="px-1 text-xs text-base-content/60">{rows.length - MAX_ROWS} more: narrow the search.</li>
                {/if}
            </ul>
        </div>
    {:else if builderNav.booksError !== null}
        <p class="text-xs text-base-content/60">The books' accounts didn't load ({builderNav.booksError}); type the accounts above.</p>
    {/if}

    {#if trackers.length > 0}
        <details class="rounded border border-base-300 p-2">
            <summary class="cursor-pointer" data-testid="builder-trackers">Or start from a tracker</summary>
            <p class="my-1 text-xs text-base-content/60">Replaces this block's source and displays with the tracker's own.</p>
            <ul class="flex flex-wrap gap-1">
                {#each trackers as tracker (tracker.account)}
                    <li>
                        <button
                            type="button"
                            class="btn btn-xs"
                            data-control
                            data-testid="builder-tracker-{testIdPart(tracker.account)}"
                            onclick={() => void draft.load(tracker.body)}
                        >
                            {tracker.account} <span class="text-base-content/60">{tracker.kind}</span>
                        </button>
                    </li>
                {/each}
            </ul>
        </details>
    {/if}

    <label class="flex flex-col gap-1">
        <span>Filters <span class="text-base-content/60">(tag:, desc:, payee:, amt:, not: …)</span></span>
        <input
            class="input w-full input-sm"
            data-testid="builder-filters"
            value={joinTerms(form.filters)}
            onchange={(e) => change({filters: splitTerms(inputValue(e))})}
        />
    </label>

    {#if takes("by") || takes("buckets") || takes("detail")}
        <div class="flex flex-wrap items-end gap-3">
            {#if takes("by")}
                <label class="flex flex-col gap-1">
                    <span>Party</span>
                    <select class="select select-sm" value={form.by ?? ""} onchange={(e) => change({by: text(inputValue(e))})}>
                        <option value="">The usual party</option>
                        <option value="customer">customer</option>
                        <option value="vendor">vendor</option>
                    </select>
                </label>
            {/if}
            {#if takes("buckets")}
                <label class="flex flex-col gap-1">
                    <span>Buckets (days)</span>
                    <input class="input input-sm" placeholder="30,60,90" value={form.buckets ?? ""} onchange={(e) => change({buckets: text(inputValue(e))})} />
                </label>
            {/if}
            {#if takes("detail")}
                <label class="flex items-center gap-2">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-sm"
                        checked={form.detail}
                        onchange={(e) => change({detail: (e.currentTarget as HTMLInputElement).checked})}
                    /> One row per item
                </label>
            {/if}
        </div>
    {/if}
</div>
