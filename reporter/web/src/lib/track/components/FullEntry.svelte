<!-- Full entry: the quick logger as a small form, for an
     entry of several postings (a book's `1 book` and `540 min`, a lift's
     reps, volume and weight). A description, tags (`name:value, …`, the
     first row's chips), a note, and rows of account, amount, commodity,
     level and real. The server reads it back as you type and shows the
     transaction it will write, or says why it can't (real rows that don't
     balance); `Enter` writes only the entry shown.

     Rows: `mod+Enter` adds one after the focused row, `mod+Backspace` removes
     it, `alt+↑`/`alt+↓` move it (the quick logger's key layer runs these
     here). A row's commodity starts as its account's `unit:`, else its last
     commodity. From a template, amounts are empty with the template's own
     as placeholders, and `Tab` walks them. Everything from the books
     (accounts, template names and values) is shown as text. -->
<script lang="ts">
    import {keysText} from "#ui/keys/chord.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {imeComposing} from "#ui/keys/ime.js";
    import {tick, untrack} from "svelte";
    import Combobox from "#ui/components/Combobox.svelte";
    import {asOptions, matchAccountOptions} from "#ui/ui/comboMatch.js";
    import {fullEntry} from "../api.js";
    import {defaultCommodity, entryInput, insertRow, journalOf, moveRow, nextHinted, removeRow, toggleTag, type EntryDraft} from "../fullentry.js";
    import {track} from "../store.svelte.js";
    import {commoditiesOf, matchCommodityOptions} from "../suggest.js";
    import type {EntryAnswer, EntryPreview} from "../types.js";

    let {
        draft = $bindable(),
        dateWord,
        onWritten,
        onDate,
    }: {
        draft: EntryDraft;
        /** The logger's date chip (`yesterday`, `mon`, ISO); "" is today. */
        dateWord: string;
        onWritten: (answer: EntryAnswer, draft: EntryDraft) => void;
        /** The date the entry would have, once read back. */
        onDate: (date: string | null) => void;
    } = $props();

    const PREVIEW_MS = 200;

    let preview = $state<{sig: string; value: EntryPreview} | null>(null);
    let problem = $state<{sig: string; text: string} | null>(null);
    let busy = $state(false);
    let focused = $state(0);
    let root = $state<HTMLDivElement | null>(null);
    let timer: ReturnType<typeof setTimeout> | undefined;
    let asked = 0;

    const today = track.today();
    const accounts = $derived(track.entryData?.accounts ?? []);
    const names = $derived(asOptions([...new Set(accounts.map((a) => a.account))]));
    const commodities = $derived(asOptions(commoditiesOf(track.entryData, journalOf(draft, accounts) ?? "")));
    const made = $derived(entryInput(draft, {date: dateWord, today, log: false, accounts}));
    const sig = $derived(JSON.stringify(made));
    const current = $derived(preview !== null && preview.sig === sig ? preview.value : null);
    const currentProblem = $derived(problem !== null && problem.sig === sig ? problem.text : null);
    const chips = $derived(track.trackers.find((t) => t.account === draft.rows[0]?.account.trim())?.chips ?? []);

    async function read(): Promise<void> {
        const mine = ++asked;
        const at = sig;
        if ("error" in made) return;
        try {
            const answer = await fullEntry(made.input);
            if (mine !== asked) return;
            preview = {sig: at, value: answer.preview};
            problem = null;
        } catch (e) {
            if (mine !== asked) return;
            preview = null;
            problem = {sig: at, text: e instanceof Error ? e.message : String(e)};
        }
    }

    // Read the entry back a moment after typing stops.
    $effect(() => {
        void sig;
        clearTimeout(timer);
        if ("error" in made) return;
        timer = setTimeout(() => void read(), PREVIEW_MS);
        return () => clearTimeout(timer);
    });

    $effect(() => {
        const date = current?.date ?? null;
        untrack(() => onDate(date));
    });

    /** Write the entry shown (a newer form is read first). */
    export async function submit(): Promise<void> {
        if (busy) return;
        if (current === null) {
            clearTimeout(timer);
            await read();
            return;
        }
        if ("error" in made) return;
        busy = true;
        asked += 1;
        try {
            const answer = await fullEntry({...made.input, log: true});
            onWritten(answer, draft);
        } catch (e) {
            problem = {sig, text: e instanceof Error ? e.message : String(e)};
        } finally {
            busy = false;
        }
    }

    /** Focus `field` of the row with `id`, once drawn. */
    async function focusRow(id: number | undefined, field = "account"): Promise<void> {
        await tick();
        if (id === undefined) return;
        root?.querySelector<HTMLInputElement>(`[data-row-id="${id}"] [data-field="${field}"]`)?.focus();
    }

    /** Focus the first field worth typing in: the first empty amount, else the description. */
    export async function focusFirst(): Promise<void> {
        await tick();
        const empty = draft.rows.find((r) => r.account !== "" && r.amount === "" && !(r.real && r.hint === null));
        if (empty !== undefined) await focusRow(empty.id, "amount");
        else root?.querySelector<HTMLInputElement>('[data-testid="full-entry-description"]')?.focus();
    }

    /** `mod+Enter`: a row after the focused one. */
    export function addRow(): void {
        draft.rows = insertRow(draft.rows, focused);
        void focusRow(draft.rows[Math.min(focused + 1, draft.rows.length - 1)]?.id);
    }

    /** `mod+Backspace`: drop the focused row. */
    export function dropRow(): void {
        const at = Math.min(focused, draft.rows.length - 1);
        draft.rows = removeRow(draft.rows, at);
        focused = Math.min(at, draft.rows.length - 1);
        void focusRow(draft.rows[focused]?.id);
    }

    /** `alt+↑`/`alt+↓`: move the focused row, keeping the field focused. */
    export function shiftRow(delta: -1 | 1): void {
        const field = document.activeElement instanceof HTMLElement ? (document.activeElement.dataset.field ?? "account") : "account";
        const id = draft.rows[focused]?.id;
        draft.rows = moveRow(draft.rows, focused, delta);
        focused = Math.max(0, Math.min(draft.rows.length - 1, focused + delta));
        void focusRow(id, field);
    }

    /** A row's account settled: start its commodity in the account's unit. */
    function accountChanged(at: number): void {
        const row = draft.rows[at];
        if (row !== undefined && row.commodity === "") row.commodity = defaultCommodity(row.account.trim(), accounts, journalOf(draft, accounts));
    }

    function onkeydown(event: KeyboardEvent): void {
        // A field that took Enter chose from its list.
        if (imeComposing(event) || event.defaultPrevented) return;
        if (event.key === "Enter" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) {
            if (event.target instanceof HTMLButtonElement) return;
            event.preventDefault();
            void submit();
        }
    }

    /** `Tab` in a template's amount walks to the next one. */
    function onAmountKey(event: KeyboardEvent, at: number): void {
        if (event.key !== "Tab" || event.shiftKey) return;
        const next = nextHinted(draft.rows, at);
        if (next === null) return;
        event.preventDefault();
        void focusRow(draft.rows[next]?.id, "amount");
    }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="flex flex-col gap-2" data-testid="full-entry" bind:this={root} {onkeydown}>
    <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
        <input
            class="input w-full input-sm sm:col-span-2"
            aria-label="Description"
            placeholder="Description (The Left Hand of Darkness, Lift)"
            autocomplete="off"
            bind:value={draft.description}
            data-testid="full-entry-description"
        />
        <input
            class="input w-full input-sm"
            aria-label="Tags: name:value, comma between tags"
            placeholder="Tags: author:Le Guin, format:audio"
            autocomplete="off"
            spellcheck="false"
            bind:value={draft.tags}
            data-testid="full-entry-tags"
        />
        <input class="input w-full input-sm" aria-label="Note" placeholder="Note" autocomplete="off" bind:value={draft.note} data-testid="full-entry-note" />
    </div>
    {#if chips.length > 0}
        <div class="flex flex-wrap gap-1 text-xs" aria-label="Tags used before" data-testid="full-entry-chips">
            {#each chips as chip (chip.name)}
                {#each chip.values.slice(0, 4) as value (value)}
                    <button
                        type="button"
                        class="badge cursor-pointer badge-outline badge-sm"
                        data-control
                        onclick={() => (draft.tags = toggleTag(draft.tags, chip.name, value))}
                    >
                        {chip.name}:{value}
                    </button>
                {/each}
            {/each}
        </div>
    {/if}

    <ol class="flex flex-col gap-1" aria-label="Rows" data-testid="full-entry-rows">
        {#each draft.rows as row, i (row.id)}
            <li
                class="flex flex-wrap items-center gap-1 rounded-box p-1 {focused === i ? 'bg-base-200' : ''}"
                data-row-id={row.id}
                data-testid="full-entry-row"
                onfocusin={() => (focused = i)}
            >
                <div class="min-w-40 flex-1">
                    <Combobox
                        bind:value={row.account}
                        options={names}
                        match={matchAccountOptions}
                        label="Row {i + 1} account"
                        placeholder="account"
                        suggestOnly
                        chevron={false}
                        passAltArrows
                        onCommit={() => accountChanged(i)}
                        dataField="account"
                        testid="full-entry-account"
                    />
                </div>
                <input
                    class="input w-24 text-right tabular-nums input-sm"
                    inputmode="decimal"
                    aria-label="Row {i + 1} amount"
                    placeholder={row.hint ?? (row.real ? "balance" : "amount")}
                    autocomplete="off"
                    bind:value={row.amount}
                    onkeydown={(event) => onAmountKey(event, i)}
                    data-field="amount"
                    data-testid="full-entry-amount"
                />
                <div class="w-20">
                    <Combobox
                        bind:value={row.commodity}
                        options={commodities}
                        match={matchCommodityOptions}
                        label="Row {i + 1} commodity"
                        placeholder="unit"
                        suggestOnly
                        chevron={false}
                        passAltArrows
                        dataField="commodity"
                        testid="full-entry-commodity"
                    />
                </div>
                <label class="flex items-center gap-1 text-xs" title="A level: a balance assignment (= 225 lb)">
                    <input type="checkbox" class="checkbox checkbox-xs" bind:checked={row.level} data-field="level" data-testid="full-entry-level" />
                    Level
                </label>
                <label class="flex items-center gap-1 text-xs" title="A real posting (no parentheses): real rows must balance">
                    <input type="checkbox" class="checkbox checkbox-xs" bind:checked={row.real} data-field="real" data-testid="full-entry-real" />
                    Real
                </label>
                <input
                    class="input w-28 input-sm"
                    aria-label="Row {i + 1} comment"
                    placeholder="comment"
                    autocomplete="off"
                    bind:value={row.comment}
                    data-field="comment"
                    data-testid="full-entry-comment"
                />
                <button
                    type="button"
                    class="btn btn-square btn-ghost btn-xs"
                    data-control
                    aria-label="Remove row {i + 1}"
                    title={hint("Remove the row", keysText("mod+Backspace"))}
                    onclick={() => {
                        focused = i;
                        dropRow();
                    }}
                    data-testid="full-entry-remove"
                >
                    ×
                </button>
            </li>
        {/each}
    </ol>
    <div class="flex flex-wrap items-center gap-2 text-sm">
        <button
            type="button"
            class="btn btn-ghost btn-xs"
            data-control
            onclick={() => {
                focused = draft.rows.length - 1;
                addRow();
            }}
            data-testid="full-entry-add"
        >
            + Row
        </button>
        <label class="ml-auto flex items-center gap-1">
            <input type="checkbox" class="checkbox checkbox-xs" bind:checked={draft.saveAs} data-testid="full-entry-save" />
            Save as template named
        </label>
        <input
            class="input w-36 input-xs"
            aria-label="Template name"
            placeholder="Lift"
            autocomplete="off"
            disabled={!draft.saveAs}
            bind:value={draft.saveName}
            data-testid="full-entry-save-name"
        />
    </div>

    <div aria-live="polite" class="min-h-6 text-sm">
        {#if currentProblem !== null}
            <p class="text-error" data-testid="full-entry-error">{currentProblem}</p>
        {:else if "error" in made}
            <p class="text-base-content/60" data-testid="full-entry-hint">{made.error}</p>
        {:else if current !== null}
            <div data-testid="full-entry-preview">
                <pre class="rounded-box bg-base-200 p-2 text-xs" data-testid="full-entry-text">{current.text}</pre>
                <p class="text-base-content/60">
                    <kbd class="kbd kbd-xs">Enter</kbd> writes it to <span data-testid="full-entry-file">{current.file}</span> ({current.why})
                </p>
            </div>
        {/if}
    </div>
    <button
        type="button"
        class="btn self-end btn-primary btn-sm"
        data-control
        disabled={busy || current === null}
        onclick={() => void submit()}
        data-testid="full-entry-submit"
    >
        Log
    </button>
    <p class="text-xs text-base-content/60">
        <kbd class="kbd kbd-xs">{keysText("mod+Enter")}</kbd> adds a row · <kbd class="kbd kbd-xs">{keysText("mod+Backspace")}</kbd> removes it ·
        <kbd class="kbd kbd-xs">{keysText("alt+ArrowUp")}</kbd><kbd class="kbd kbd-xs">{keysText("alt+ArrowDown")}</kbd> move it. Rows are virtual unless Real; real
        rows must balance, or leave one amount empty.
    </p>
</div>
