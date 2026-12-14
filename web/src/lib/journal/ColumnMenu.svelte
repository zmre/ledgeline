<script lang="ts">
    // The journal's View menu: the column checkboxes
    // (`columns.*` ui-prefs), "Show every posting" (the `d` key), the automatic
    // running balance (`journalAutoRunning`) and the
    // amounts style (Signed, or Debit and credit). In auto and detail rows the
    // Accounts and Amount checkboxes are disabled: posting lines draw their
    // accounts and amounts there, so the table keeps both on.
    //
    // # Why `<details>` and not daisyUI's default dropdown
    //
    // daisyUI hides `.dropdown-content` with
    // `:not(details,.dropdown-open,.dropdown-hover:hover,:focus-within)`, so the
    // plain version opens on FOCUS and nothing else. This trigger is a real
    // `<button>`, and on macOS WebKit — Safari, and the WKWebView this app ships
    // in — clicking a button does not focus it. The menu therefore could not be
    // opened by mouse at all on that engine; daisyUI's own examples use
    // `<div tabindex="0" role="button">` precisely to dodge this, which is a
    // focusable div standing in for a button rather than a fix.
    //
    // `<details>` toggles on click in every engine, with no dependence on focus
    // behaviour, and daisyUI supports it explicitly (`&:is(details)`). It is
    // also the only variant whose open state is REAL DOM rather than a CSS
    // pseudo-class, which is what lets ColumnMenu.svelte.test.ts assert that the
    // menu opens — jsdom has no CSS engine and could never have caught this.
    import {settings, type ColumnConfig} from "#lib/stores/settings.svelte.js";
    import type {JournalAmounts} from "#lib/settings/uiPrefs.js";
    import {requestedRowsMode} from "./rowModel";

    /**
     * Cards (narrow widths) never draw posting lines or debit and credit
     * columns, so the menu offers only the columns there.
     */
    let {cards = false}: {cards?: boolean} = $props();

    const defs: {key: keyof ColumnConfig; label: string}[] = [
        {key: "date", label: "Date"},
        {key: "status", label: "Status"},
        {key: "description", label: "Description"},
        {key: "accounts", label: "Accounts"},
        {key: "amount", label: "Amount"},
    ];

    /** Columns posting lines draw in: on, and not switchable, outside compact rows. */
    const POSTING_COLUMNS: ReadonlySet<keyof ColumnConfig> = new Set(["accounts", "amount"]);
    const AMOUNTS: {value: JournalAmounts; label: string}[] = [
        {value: "signed", label: "Signed"},
        {value: "debitCredit", label: "Debit and credit"},
    ];
    const postingLines = $derived(!cards && requestedRowsMode(settings) !== "compact");
    const lockedTitle = "Posting lines show accounts and amounts here. Choose compact rows in Settings › Journal to hide it.";

    let open = $state(false);
    let root = $state<HTMLDetailsElement | null>(null);

    function toggle(key: keyof ColumnConfig): void {
        settings.columns = {...settings.columns, [key]: !settings.columns[key]};
    }

    // Dismissal, attached only while open so there is no idle document listener.
    $effect(() => {
        if (!open || root === null) return;
        const node = root;
        const onPointerDown = (event: PointerEvent): void => {
            if (!node.contains(event.target as Node)) open = false;
        };
        const onKeyDown = (event: KeyboardEvent): void => {
            if (event.key === "Escape") open = false;
        };
        document.addEventListener("pointerdown", onPointerDown, true);
        document.addEventListener("keydown", onKeyDown);
        return () => {
            document.removeEventListener("pointerdown", onPointerDown, true);
            document.removeEventListener("keydown", onKeyDown);
        };
    });
</script>

<details bind:this={root} bind:open class="dropdown dropdown-end">
    <summary class="btn btn-ghost btn-xs" aria-label="View options" title="View options" data-testid="view-menu">
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor" class="h-4 w-4" aria-hidden="true">
            <path
                fill-rule="evenodd"
                d="M6.955 1.45c.083-.5.514-.867 1.02-.867h.05c.507 0 .938.368 1.02.868l.114.685c.06.366.31.669.645.826.334.158.723.153 1.037-.048l.585-.373a1.033 1.033 0 0 1 1.4.253l.03.04a1.034 1.034 0 0 1-.132 1.415l-.47.478c-.263.267-.36.65-.288 1.014.072.365.293.68.622.85l.616.316c.45.232.665.755.51 1.235l-.015.048a1.034 1.034 0 0 1-1.24.688l-.667-.174a1.098 1.098 0 0 0-1.01.24 1.098 1.098 0 0 0-.383.968l.073.685a1.034 1.034 0 0 1-.905 1.138l-.05.005a1.034 1.034 0 0 1-1.12-.827l-.135-.678a1.098 1.098 0 0 0-.663-.79 1.098 1.098 0 0 0-1.03.09l-.575.39a1.033 1.033 0 0 1-1.404-.226l-.031-.04a1.034 1.034 0 0 1 .105-1.417l.462-.487c.257-.272.347-.657.267-1.02a1.098 1.098 0 0 0-.638-.837l-.622-.304a1.034 1.034 0 0 1-.533-1.225l.014-.048c.146-.487.65-.775 1.146-.657l.67.161c.36.087.734-.019 1.005-.26.27-.24.402-.605.343-.972l-.11-.685ZM8 10.25a2.25 2.25 0 1 0 0-4.5 2.25 2.25 0 0 0 0 4.5Z"
                clip-rule="evenodd"
            />
        </svg>
        View
    </summary>
    <ul class="dropdown-content menu z-20 w-56 rounded-box border border-base-300 bg-base-200 p-2 shadow-lg">
        <li class="menu-title px-1 py-1 text-xs">Columns</li>
        {#each defs as def (def.key)}
            {@const locked = postingLines && POSTING_COLUMNS.has(def.key)}
            <li class={[locked && "menu-disabled"]}>
                <label class={["label justify-start gap-2 py-1", locked ? "cursor-not-allowed" : "cursor-pointer"]} title={locked ? lockedTitle : undefined}>
                    <input
                        type="checkbox"
                        class="checkbox checkbox-xs"
                        checked={locked || settings.columns[def.key]}
                        disabled={locked}
                        onchange={() => toggle(def.key)}
                    />
                    <span class="label-text text-sm">{def.label}</span>
                </label>
            </li>
        {/each}
        {#if !cards}
            <li class="mt-1 border-t border-base-content/10 pt-1">
                <label class="label cursor-pointer justify-start gap-2 py-1">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-xs"
                        checked={settings.journalDetail}
                        onchange={() => (settings.journalDetail = !settings.journalDetail)}
                    />
                    <span class="label-text grow text-sm">Show every posting</span>
                    <kbd class="kbd kbd-xs">d</kbd>
                </label>
            </li>
            <li>
                <label class="label cursor-pointer justify-start gap-2 py-1" title="Show the running balance whenever exactly one account is selected">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-xs"
                        checked={settings.journalAutoRunning}
                        onchange={() => (settings.journalAutoRunning = !settings.journalAutoRunning)}
                        data-testid="view-menu-auto-running"
                    />
                    <span class="label-text grow text-sm">Running balance for one account</span>
                </label>
            </li>
            <li class="menu-title px-1 pt-2 pb-1 text-xs" id="view-menu-amounts">Amounts</li>
            {#each AMOUNTS as choice (choice.value)}
                <li>
                    <label class="label cursor-pointer justify-start gap-2 py-1">
                        <input
                            type="radio"
                            class="radio radio-xs"
                            name="view-menu-amounts"
                            aria-describedby="view-menu-amounts"
                            checked={settings.journalAmounts === choice.value}
                            onchange={() => (settings.journalAmounts = choice.value)}
                        />
                        <span class="label-text text-sm">{choice.label}</span>
                    </label>
                </li>
            {/each}
        {/if}
    </ul>
</details>
