<script lang="ts">
    // A text field with a list of suggestions: the generic sibling of
    // AccountInput (same keyboard and popup rules, read its comments), for
    // customers, templates, catalog items and field values. Matching is a
    // plain substring, since these lists are names, not colon paths.
    //
    // Keyboard: typing filters the list; ArrowDown (or Alt+ArrowDown), a
    // click in the field, or the chevron button opens it with every option
    // (the current one highlighted) until something is typed; ArrowUp/Down
    // (Ctrl+P/N) move; Enter chooses; Escape closes the list first and only
    // then reaches the page; Tab always leaves (the chevron isn't a tab stop).
    // The optional "Add new" entry is the last option whenever the text is
    // non-empty and names no option exactly.
    import {imeComposing} from "#ui/keys/ime.js";
    import {tick} from "svelte";
    import {matchOptions, type ComboOption} from "#ui/ui/comboMatch.js";
    import {TYPING_ATTRIBUTE} from "#ui/ui/typing.js";
    import {pressGuard} from "#ui/ui/pressGuard.js";
    import {remToPx} from "#ui/theme/scale.js";
    import {popupPosition, portal, liveViewport} from "#ui/ui/anchoredPopup.js";

    let {
        value = $bindable(""),
        options,
        label,
        placeholder = "",
        onChoose,
        addNewLabel,
        onAddNew,
        onCommit,
        disabled = false,
        size = "sm",
        chevron = true,
        testid,
        id,
        passAltArrows = false,
        suggestOnly = false,
        match = matchOptions,
        autofocus = false,
        dataField,
    }: {
        value?: string;
        options: readonly ComboOption[];
        /** The field's accessible name. */
        label: string;
        placeholder?: string;
        onChoose?: (option: ComboOption) => void;
        /** The "Add new" entry's text for what was typed; with `onAddNew`, offers it. */
        addNewLabel?: (text: string) => string;
        onAddNew?: (text: string) => void;
        /** Enter with the list closed, or leaving the field. */
        onCommit?: () => void;
        disabled?: boolean;
        size?: "sm" | "xs";
        /** A button that opens the full list (off for dense grids, where a click in the field does it). */
        chevron?: boolean;
        testid?: string;
        id?: string;
        /**
         * Leave Alt+↑ / Alt+↓ to the page, untouched (the invoicer's grids
         * move the row with them). Otherwise Alt+↓ opens the list, as
         * an ARIA combobox's does.
         */
        passAltArrows?: boolean;
        /**
         * Any text is as good as a listed one: nothing is highlighted until an
         * arrow key moves, so Enter keeps what was typed.
         */
        suggestOnly?: boolean;
        /** The options for a text, best first; it keeps the list short (`COMBO_LIMIT`). */
        match?: (text: string, options: readonly ComboOption[]) => ComboOption[];
        autofocus?: boolean;
        /** The field's `data-field`, for a form that finds its fields by it. */
        dataField?: string;
    } = $props();

    const VISIBLE_ROWS = 8;
    const ROW_HEIGHT_REM = 1.75;

    let open = $state(false);
    /** Every option, not just those matching the text: opened by a gesture, nothing typed since. */
    let browsing = $state(false);
    let highlighted = $state(0);
    let field = $state<HTMLInputElement | null>(null);
    let popup = $state<HTMLUListElement | null>(null);
    let placement = $state({top: 0, left: 0, width: 0, maxHeight: 0, below: true});
    // A press on the list or chevron holds the field's blur; one that ends
    // without a click does the skipped blur's work (see pressGuard).
    const choosing = pressGuard(() => {
        if (field !== null && document.activeElement !== field) onBlur();
    });

    type Entry = {kind: "option"; option: ComboOption} | {kind: "add"; text: string};

    const entries = $derived.by((): Entry[] => {
        if (!open) return [];
        const found: Entry[] = match(browsing ? "" : value, options).map((option) => ({kind: "option", option}));
        const text = value.trim();
        const exact = options.some((o) => o.value.toLowerCase() === text.toLowerCase() || o.label.toLowerCase() === text.toLowerCase());
        if (!browsing && onAddNew !== undefined && addNewLabel !== undefined && text !== "" && !exact) found.push({kind: "add", text});
        return found;
    });

    /** What is highlighted before any arrow key: `-1` is nothing. */
    const start = $derived(suggestOnly ? -1 : 0);
    const uid = $props.id();
    const listId = `combo-list-${uid}`;

    function reposition(): void {
        if (field === null) return;
        placement = popupPosition(field.getBoundingClientRect(), liveViewport(), VISIBLE_ROWS * remToPx(ROW_HEIGHT_REM));
    }

    /** Open the list: filtered by the text (typing), or every option with the current one highlighted (`all`). */
    async function show(all = false): Promise<void> {
        if (disabled) return;
        browsing = all;
        open = true;
        highlighted = start;
        await tick();
        if (all) {
            const current = entries.findIndex((e) => e.kind === "option" && e.option.value === value);
            if (current > start) {
                highlighted = current;
                await tick();
                popup?.querySelector(`[data-at="${current}"]`)?.scrollIntoView?.({block: "nearest"});
            }
        }
        reposition();
    }

    function hide(): void {
        open = false;
        browsing = false;
        highlighted = 0;
    }

    function toggle(): void {
        if (open) hide();
        else void show(true);
        field?.focus();
    }

    function choose(entry: Entry): void {
        hide();
        if (entry.kind === "add") {
            onAddNew?.(entry.text);
            return;
        }
        value = entry.option.value;
        onChoose?.(entry.option);
        field?.focus();
    }

    function move(delta: number): void {
        if (entries.length === 0) return;
        const next = highlighted + delta;
        highlighted = next < 0 ? entries.length - 1 : next >= entries.length ? 0 : next;
        popup?.querySelector(`[data-at="${highlighted}"]`)?.scrollIntoView?.({block: "nearest"});
    }

    function onKeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (passAltArrows && event.altKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) return;
        if (event.key === "Escape") {
            if (open) {
                event.preventDefault();
                hide();
            }
            return;
        }
        if (event.key === "ArrowDown" || (event.ctrlKey && event.key === "n")) {
            event.preventDefault();
            if (open && !event.altKey) move(1);
            else if (!open) void show(true);
            return;
        }
        if (event.key === "ArrowUp" || (event.ctrlKey && event.key === "p")) {
            event.preventDefault();
            if (open) move(-1);
            return;
        }
        if (event.key === "Enter") {
            const picked = open ? entries[highlighted] : undefined;
            if (picked !== undefined) {
                event.preventDefault();
                choose(picked);
                return;
            }
            hide();
            onCommit?.();
            return;
        }
        if (event.key === "Tab") hide();
    }

    function onBlur(): void {
        if (choosing.pressing) return;
        if (open) hide();
        onCommit?.();
    }

    // As AccountInput's: focus follows an explicit press.
    function focusOnMount(node: HTMLInputElement): void {
        if (autofocus) node.focus();
    }

    const entryId = (at: number): string => `${listId}-${at}`;
</script>

<div class="relative" {...{[TYPING_ATTRIBUTE]: ""}}>
    <input
        bind:this={field}
        {id}
        type="text"
        class="input {size === 'xs' ? 'input-xs' : 'input-sm'} w-full {chevron ? 'pr-7' : ''}"
        bind:value
        {placeholder}
        {disabled}
        role="combobox"
        aria-label={label}
        aria-expanded={open}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={open && entries[highlighted] !== undefined ? entryId(highlighted) : undefined}
        autocomplete="off"
        spellcheck="false"
        data-testid={testid}
        data-field={dataField}
        use:focusOnMount
        oninput={() => void show()}
        onclick={() => {
            if (!open) void show(true);
        }}
        onkeydown={onKeydown}
        onblur={onBlur}
    />
    {#if chevron && !disabled && options.length > 0}
        <button
            type="button"
            class="absolute inset-y-0 right-0 flex w-7 items-center justify-center text-base-content/50 hover:text-base-content"
            tabindex="-1"
            aria-label="Show all"
            aria-controls={listId}
            aria-expanded={open}
            onpointerdown={(event) => {
                // Keep the field's focus: its blur would close the list this reopens.
                event.preventDefault();
                choosing.press();
            }}
            onclick={() => {
                choosing.release();
                toggle();
            }}
            data-testid={testid === undefined ? undefined : `${testid}-chevron`}
        >
            <svg viewBox="0 0 20 20" class="size-3.5" aria-hidden="true" fill="currentColor">
                <path d="M5.3 7.3a1 1 0 0 1 1.4 0L10 10.6l3.3-3.3a1 1 0 1 1 1.4 1.4l-4 4a1 1 0 0 1-1.4 0l-4-4a1 1 0 0 1 0-1.4Z" />
            </svg>
        </button>
    {/if}
</div>

{#if open && entries.length > 0}
    <ul
        use:portal
        bind:this={popup}
        id={listId}
        role="listbox"
        aria-label="{label} suggestions"
        class="menu fixed z-[1001] flex-nowrap overflow-y-auto rounded-box border border-base-300 bg-base-200 p-1 shadow-lg"
        style="top: {placement.top}px; left: {placement.left}px; width: {placement.width}px; max-height: {placement.maxHeight}px"
        {...{[TYPING_ATTRIBUTE]: ""}}
    >
        {#each entries as entry, at (at)}
            <li>
                <button
                    type="button"
                    id={entryId(at)}
                    data-at={at}
                    role="option"
                    aria-selected={at === highlighted}
                    class="block w-full truncate px-2 py-1 text-left text-sm {at === highlighted ? 'bg-primary/25' : ''} {entry.kind === 'add'
                        ? 'font-medium text-primary-text'
                        : ''}"
                    tabindex="-1"
                    onpointerdown={() => choosing.press()}
                    onclick={() => {
                        choosing.release();
                        choose(entry);
                    }}
                >
                    {#if entry.kind === "add"}
                        {addNewLabel?.(entry.text)}
                    {:else}
                        {entry.option.label}
                        {#if entry.option.detail}<span class="ml-1 text-xs text-base-content/60">{entry.option.detail}</span>{/if}
                    {/if}
                </button>
            </li>
        {/each}
    </ul>
{/if}

<svelte:window onresize={() => open && reposition()} onscroll={() => open && reposition()} />
