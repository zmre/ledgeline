<!-- A field an hledger query is written in, with help: suggestions for the
     word at the cursor as it is typed, and `?` for examples made of names
     these books have. The Journal's search and the reports' filter are both
     this field; what a filter does with the text is its owner's.

     Choosing a suggestion puts its query in the text, so the text is what
     teaches. Nothing is highlighted until an arrow key moves, so Enter always
     means "use what I typed", and typing never waits for a suggestion: they
     are asked for a moment after a keystroke, and an answer that arrives after
     the text has moved on is dropped.

     Keyboard: ↓ and ↑ move through the list, → opens a payee's spellings and ←
     closes them, Enter or Tab puts the highlighted one in. `?` in an empty
     field (or ↓ there, or the button) opens the examples, which are the same
     list. Escape leaves the field, or first gives up a row picked in the list.
     It never clears: a key that silently throws away a typed query is not
     something to find out by accident. -->
<script lang="ts">
    import {flushSync, tick, untrack} from "svelte";
    import {decodeFilterExamples, decodeFilterSuggestions} from "#lib/api/filterDecode.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {imeComposing} from "#ui/keys/ime.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {remToPx} from "#ui/theme/scale.js";
    import {liveViewport, popupPosition, portal} from "#ui/ui/anchoredPopup.js";
    import {pressGuard} from "#ui/ui/pressGuard.js";
    import {TYPING_ATTRIBUTE} from "#ui/ui/typing.js";
    import {exampleRows, suggestionRows, type FieldRow} from "./suggestions";
    import type {FilterExample, FilterPlace, FilterSuggestion} from "./types";

    let {
        value,
        place,
        label,
        placeholder,
        clearLabel,
        keyId,
        onInput,
        onApply,
        onReveal,
        active = false,
        problem = false,
        describedBy,
        testid,
    }: {
        value: string;
        place: FilterPlace;
        /** The field's accessible name, and its row in the `?` sheet. */
        label: string;
        placeholder: string;
        clearLabel: string;
        /** The id of the `/` key's layer. */
        keyId: string;
        /** Every keystroke. */
        onInput: (text: string) => void;
        /** The text is meant: Enter, a chosen suggestion, the ✕, or leaving the field. */
        onApply: (text: string) => void;
        /** About to take the keyboard: an owner that folds the field away shows it now. */
        onReveal?: () => void;
        /** Something is filtered by it: the field says so with its border. */
        active?: boolean;
        /** The text can't be used. */
        problem?: boolean;
        describedBy?: string;
        testid?: string;
    } = $props();

    /** Long enough that a burst of keys asks once, short enough to feel like typing. */
    const SUGGEST_AFTER_MS = 80;
    /** The list is wider than a narrow field: account names are long. */
    const LIST_WIDTH_REM = 30;
    const LIST_HEIGHT_REM = 22;

    /** What a plain word finds in each place. */
    const TYPE_HELP: Readonly<Record<FilterPlace, string>> = {
        journal: "Type any text",
        reports: "Type part of an account",
        holdings: "Type part of an account or a stock",
    };

    const uid = $props.id();
    const listId = `query-list-${uid}`;

    let field = $state<HTMLInputElement | null>(null);
    let popup = $state<HTMLElement | null>(null);
    let list = $state<"closed" | "suggestions" | "examples">("closed");
    let suggestions = $state.raw<readonly FilterSuggestion[]>([]);
    let examples = $state.raw<readonly FilterExample[]>([]);
    /** The row whose spellings are listed. */
    let opened = $state<string | null>(null);
    let highlighted = $state(-1);
    let placement = $state({top: 0, left: 0, width: 0, maxHeight: 0, below: true});

    const rows = $derived<readonly FieldRow[]>(
        list === "suggestions" ? suggestionRows(suggestions, opened) : list === "examples" ? exampleRows(examples, value) : []
    );
    const shown = $derived(rows.length > 0);

    let timer: ReturnType<typeof setTimeout> | null = null;
    /** Bumped by whatever makes an answer on its way out of date. */
    let asked = 0;

    function close(): void {
        if (timer !== null) clearTimeout(timer);
        timer = null;
        asked += 1;
        list = "closed";
        opened = null;
        highlighted = -1;
    }
    $effect(() => close);

    function reposition(): void {
        if (field === null) return;
        const box = (field.parentElement ?? field).getBoundingClientRect();
        placement = popupPosition(
            {top: box.top, bottom: box.bottom, left: box.left, width: Math.max(box.width, remToPx(LIST_WIDTH_REM))},
            liveViewport(),
            remToPx(LIST_HEIGHT_REM)
        );
    }

    /** Ask the engine for a list, and show it unless the field has moved on. Help that can't be had is left out, never an error. */
    async function ask(show: (api: LedgelineApi) => Promise<void>): Promise<void> {
        const serverUrl = settings.serverUrl;
        if (serverUrl === null) return;
        asked += 1;
        try {
            await show(new LedgelineApi(serverUrl));
        } catch {
            close();
        }
    }

    function suggest(): void {
        const before = value.slice(0, field?.selectionStart ?? value.length);
        const after = value.slice(before.length);
        void ask(async (api) => {
            const mine = asked;
            const found = decodeFilterSuggestions(await api.filterSuggest(place, before, after));
            if (mine !== asked) return;
            suggestions = found;
            opened = null;
            highlighted = -1;
            list = "suggestions";
            reposition();
        });
    }

    function showExamples(): void {
        if (timer !== null) clearTimeout(timer);
        timer = null;
        void ask(async (api) => {
            const mine = asked;
            const found = decodeFilterExamples(await api.filterExamples());
            if (mine !== asked) return;
            examples = found;
            highlighted = -1;
            list = "examples";
            reposition();
        });
    }

    function typed(text: string): void {
        onInput(text);
        if (timer !== null) clearTimeout(timer);
        timer = null;
        if (text.trim() === "") {
            close();
            return;
        }
        // An answer on its way is for older text. The list it would replace stays up meanwhile, so it doesn't
        // blink, but a row picked in it was picked for the older text too, and would undo what was just typed.
        asked += 1;
        highlighted = -1;
        if (list === "examples") close();
        timer = setTimeout(suggest, SUGGEST_AFTER_MS);
    }

    async function choose(row: FieldRow): Promise<void> {
        close();
        onInput(row.before + row.after);
        onApply(row.before + row.after);
        await tick();
        field?.focus();
        field?.setSelectionRange(row.before.length, row.before.length);
    }

    async function clear(): Promise<void> {
        close();
        onInput("");
        onApply("");
        await tick();
        focus();
    }

    async function highlight(at: number): Promise<void> {
        highlighted = at;
        await tick();
        popup?.querySelector(`[data-at="${at}"]`)?.scrollIntoView?.({block: "nearest"});
    }

    /** One step, round through "nothing": the text as typed. */
    function move(step: 1 | -1): void {
        const places = rows.length + 1;
        void highlight(((highlighted + 1 + step + places) % places) - 1);
    }

    /** → and ← on a payee: its spellings. Both do nothing (and stay the cursor's) elsewhere. */
    function openSpellings(open: boolean): boolean {
        const row = rows[highlighted];
        if (row === undefined) return false;
        if (open) {
            if (row.spellings === 0 || row.open) return false;
            opened = row.key;
            return true;
        }
        if (opened === null || !(row.open || row.nested)) return false;
        const parent = rows.findIndex((candidate) => candidate.open);
        opened = null;
        void highlight(parent);
        return true;
    }

    function onKeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const handled = (): boolean => {
            switch (event.key) {
                case "Escape":
                    if (shown && (highlighted >= 0 || list === "examples")) close();
                    else field?.blur();
                    return true;
                case "ArrowDown":
                    if (shown) move(1);
                    else if (value.trim() === "") showExamples();
                    else suggest();
                    return true;
                case "ArrowUp":
                    if (shown) move(-1);
                    return shown;
                case "ArrowRight":
                    return openSpellings(true);
                case "ArrowLeft":
                    return openSpellings(false);
                case "?":
                    if (value !== "") return false;
                    showExamples();
                    return true;
                case "Enter":
                case "Tab": {
                    const row = event.shiftKey ? undefined : rows[highlighted];
                    if (row !== undefined) {
                        void choose(row);
                        return true;
                    }
                    if (event.key === "Tab") return false;
                    close();
                    onApply(value);
                    return true;
                }
                default:
                    return false;
            }
        };
        if (handled()) event.preventDefault();
    }

    // A press on the list blurs the field; the blur's work waits for the click.
    const pressing = pressGuard(() => {
        if (field !== null && document.activeElement !== field) leave();
    });

    function leave(): void {
        if (pressing.pressing) return;
        close();
        onApply(value);
    }

    /** Focus with the text selected, so `/` then typing replaces the query, and `/` then Delete clears it. */
    export function focus(): void {
        // Shown first, and at once: a hidden field takes no focus, and a phone opens its keyboard only for the tap itself.
        if (onReveal !== undefined) flushSync(onReveal);
        field?.focus();
        field?.select();
    }

    // The component that owns the field registers its key: a page without one
    // has no `/`, and no list of such pages to keep.
    registerKeys(
        untrack(() => ({
            id: keyId,
            priority: PRIORITY.widget,
            bindings: [{keys: "/", label, group: "Filters", run: focus}],
        }))
    );

    const rowId = (at: number): string => `${listId}-${at}`;
</script>

<label
    class={["input flex w-full items-center gap-2 input-sm", problem ? "input-warning" : active && "border-primary bg-primary/5"]}
    {...{[TYPING_ATTRIBUTE]: ""}}
>
    <svg
        class="h-4 w-4 shrink-0 opacity-60"
        xmlns="http://www.w3.org/2000/svg"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        aria-hidden="true"
    >
        <circle cx="11" cy="11" r="7" />
        <path d="m21 21-4.3-4.3" stroke-linecap="round" />
    </svg>
    <input
        bind:this={field}
        type="text"
        role="combobox"
        class="min-w-0 grow"
        {value}
        {placeholder}
        aria-label={label}
        aria-expanded={shown}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={highlighted >= 0 && shown ? rowId(highlighted) : undefined}
        aria-invalid={problem}
        aria-describedby={describedBy}
        enterkeyhint="search"
        autocomplete="off"
        autocapitalize="off"
        autocorrect="off"
        spellcheck="false"
        data-testid={testid}
        oninput={(event) => typed(event.currentTarget.value)}
        onkeydown={onKeydown}
        onblur={leave}
    />
    {#if value !== ""}
        <button type="button" class="btn btn-circle shrink-0 btn-ghost btn-xs" onclick={() => void clear()} aria-label={clearLabel}>✕</button>
    {/if}
    <button
        type="button"
        class="btn -mr-1 btn-circle shrink-0 btn-ghost text-muted btn-xs"
        title="What can I type here?"
        aria-label="What can I type here?"
        onpointerdown={() => pressing.press()}
        onclick={() => {
            pressing.release();
            field?.focus();
            if (list === "examples") close();
            else showExamples();
        }}
    >
        ?
    </button>
</label>

{#if shown}
    <div
        use:portal
        bind:this={popup}
        class="fixed z-[1001] flex flex-col overflow-hidden rounded-box border border-base-300 bg-base-100 text-sm text-base-content shadow-lg"
        style="top: {placement.top}px; left: {placement.left}px; width: {placement.width}px; max-height: {placement.maxHeight}px"
        {...{[TYPING_ATTRIBUTE]: ""}}
        data-testid="query-list"
    >
        {#if list === "examples"}
            <p class="border-b border-base-300 px-3 py-2 text-xs text-muted">
                {TYPE_HELP[place]}, or use one of these. Words side by side must all match.
            </p>
        {/if}
        <ul id={listId} role="listbox" aria-label={list === "examples" ? "Examples" : "Suggestions"} class="min-h-0 overflow-y-auto p-1">
            {#each rows as row, at (row.key)}
                <!-- The field has the keyboard, and its keys choose a row. -->
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <li
                    id={rowId(at)}
                    data-at={at}
                    role="option"
                    aria-selected={at === highlighted}
                    class={[
                        "flex cursor-pointer items-baseline gap-2 rounded-field px-2 py-1.5",
                        at === highlighted ? "bg-primary/25" : "hover:bg-base-200",
                        row.nested && "pl-6",
                    ]}
                    onpointerdown={() => pressing.press()}
                    onclick={() => {
                        pressing.release();
                        void choose(row);
                    }}
                >
                    {#if list === "examples"}
                        <code class="shrink-0 rounded-selector bg-base-200 px-1.5 py-0.5 text-xs">{row.label}</code>
                        <span class="min-w-0 grow text-muted">{row.detail}</span>
                    {:else}
                        {#if !row.nested}<span class="w-18 shrink-0 text-xs text-muted">{row.kind}</span>{/if}
                        <span class="min-w-0 grow [overflow-wrap:anywhere]">{row.label}</span>
                        {#if row.spellings > 0}
                            <button
                                type="button"
                                class="shrink-0 link text-xs link-hover"
                                tabindex="-1"
                                aria-label="{row.open ? 'Hide' : 'Show'} the {row.spellings} spellings"
                                onclick={(event) => {
                                    event.stopPropagation();
                                    pressing.release();
                                    opened = row.open ? null : row.key;
                                    field?.focus();
                                }}
                            >
                                {row.spellings} spellings {row.open ? "▾" : "▸"}
                            </button>
                        {/if}
                        {#if row.count !== ""}<span class="shrink-0 text-xs text-muted tabular-nums">{row.count}</span>{/if}
                    {/if}
                </li>
            {/each}
        </ul>
        <p class="hidden gap-3 border-t border-base-300 px-3 py-1.5 text-xs text-muted sm:flex" aria-hidden="true">
            <span><kbd class="kbd kbd-xs">↓</kbd> choose</span>
            <span><kbd class="kbd kbd-xs">↵</kbd> {highlighted >= 0 ? "put it in" : "use what you typed"}</span>
            {#if rows.some((row) => row.spellings > 0)}<span><kbd class="kbd kbd-xs">→</kbd> spellings</span>{/if}
        </p>
    </div>
{/if}

<svelte:window onresize={() => shown && reposition()} onscroll={() => shown && reposition()} />
