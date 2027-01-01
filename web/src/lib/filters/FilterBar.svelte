<script lang="ts">
    // Top filter bar: date range + account tree + search in a wrapping
    // row (single row on desktop; controls wrap/stack at 375px, with the
    // account tree in a compact dropdown popover). Removable chips appear when
    // filters differ from the default, the first for the filter of the report
    // the journal was opened from. A pinned running balance gets
    // its own chip, and each account chip a ⚖ button that pins that account.
    import {accrual} from "#lib/accrual/store.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import type {RecognitionRows} from "#lib/settings/uiPrefs.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {defaultFilter, filters} from "#lib/stores/filters.svelte.js";
    import {journalView} from "#lib/stores/journalView.svelte.js";
    import {effectivePin} from "#lib/journal/runningBalance.js";
    import {toggleSubtreeRoot} from "./treeSelect";
    import AccountTreeSelect from "./AccountTreeSelect.svelte";
    import DateRangePicker from "./DateRangePicker.svelte";
    import FilterOffers from "./FilterOffers.svelte";
    import RunningPinChip from "./RunningPinChip.svelte";
    import SearchInput from "./SearchInput.svelte";

    let {accountNames}: {accountNames: string[]} = $props();

    /**
     * Coalescing window for account checkbox clicks.
     *
     * Each toggle re-derives the whole journal view (279 ms at 150k transactions
     * in node under "All time", and this ships in WKWebView), so selecting three
     * accounts in a row paid for three. 200 ms — the shortest of the three
     * windows in this bar, because clicks are deliberate and spaced, so a longer
     * one would defer work without coalescing any more of it.
     *
     * The delay costs the user NOTHING they can see: `pending` below drives the
     * checkboxes and the chips, so both respond on the click. Only the charts,
     * table and footer wait.
     */
    const ACCOUNT_DEBOUNCE_MS = 200;

    /** Locally-applied selection awaiting commit, or null when there is nothing pending. */
    let pending = $state<ReadonlySet<string> | null>(null);
    let timer: ReturnType<typeof setTimeout> | null = null;

    /** What the UI shows: the optimistic set while one is pending, else the committed one. */
    const accounts = $derived(pending ?? filters.value.accounts);

    function commitAccounts(): void {
        timer = null;
        if (pending === null) return;
        const next = pending;
        pending = null;
        filters.setAccounts(next);
    }

    function toggleAccount(name: string): void {
        pending = toggleSubtreeRoot(accounts, name);
        if (timer !== null) clearTimeout(timer);
        timer = setTimeout(commitAccounts, ACCOUNT_DEBOUNCE_MS);
    }

    /** Drop a queued selection — for the actions that REPLACE it outright. */
    function cancelPending(): void {
        if (timer !== null) clearTimeout(timer);
        timer = null;
        pending = null;
    }

    function clearAccounts(): void {
        cancelPending();
        filters.clearAccounts();
    }

    function resetAll(): void {
        cancelPending();
        filters.reset();
    }

    // Navigating away with a selection still queued must not discard it: the
    // checkbox showed as ticked, so the filter has to end up ticked too.
    $effect(() => () => {
        if (timer !== null) {
            clearTimeout(timer);
            commitAccounts();
        }
    });

    /** The running balance on show: the explicit pin, or the automatic one (`journalAutoRunning`). */
    const pin = $derived(effectivePin(filters.value, settings.journalAutoRunning));

    /** Hide the running balance: unpin, or for the automatic one, turn the preference off. */
    function hidePin(): void {
        if (pin?.auto === true) settings.journalAutoRunning = false;
        else filters.unpin();
    }

    /**
     * `b`: hide the running balance when one shows; otherwise pin the one
     * account the filter is on. Off (and so absent from the help sheet) when
     * neither applies — with two accounts selected there is no telling which
     * one was meant.
     */
    function togglePin(): void {
        if (pin !== null) hidePin();
        else if (accounts.size === 1) filters.pin([...accounts][0]);
    }

    registerKeys({
        id: "journal-running-pin",
        priority: PRIORITY.widget,
        bindings: [
            {
                keys: "b",
                label: "Pin or unpin the running balance",
                group: "Filters",
                enabled: () => pin !== null || accounts.size === 1,
                run: togglePin,
            },
            {
                keys: "\\",
                label: "Remove the report's filter",
                group: "Filters",
                enabled: () => within !== undefined || notWithin !== undefined,
                run: () => filters.clearWithin(),
            },
        ],
    });

    const dflt = defaultFilter();
    const rangeChanged = $derived(filters.value.from !== dflt.from || filters.value.to !== dflt.to);
    /** The filter of the report the journal was opened from. */
    const within = $derived(filters.value.within);
    /** …when the journal can't be held to it. */
    const notWithin = $derived(filters.value.notWithin);
    const hasChips = $derived(within !== undefined || rangeChanged || accounts.size > 0 || filters.value.query !== "" || pin !== null);
    const rangeLabel = $derived(
        filters.value.from === null && filters.value.to === null ? "All dates" : `${filters.value.from ?? "…"} → ${filters.value.to ?? "…"}`
    );
    const selectedAccounts = $derived([...accounts].sort());

    /** The search finds nothing, or isn't one: time to offer what might have been meant. */
    const searchFails = $derived(filters.value.query !== "" && (journalView.total === 0 || journalView.rowsRefused));

    // How the journal shows posted recognition entries — one row
    // per month (Grouped), left out of the rows (Hidden; every total and chart
    // still counts them), or every entry a row (Shown). Remembered as the
    // `recognitionRows` UI preference; offered only when the accrual helpers
    // are on for this ledger.
    const RECOGNITION_LABELS: Record<RecognitionRows, string> = {group: "Grouped", hide: "Hidden", show: "Shown"};
    const RECOGNITION_NEXT: Record<RecognitionRows, RecognitionRows> = {group: "hide", hide: "show", show: "group"};
    const recognitionMode = $derived(settings.recognitionRows);
</script>

<div class="flex flex-col gap-2 rounded-box bg-base-200 p-2">
    <!-- `relative`: below `md` the Accounts panel hangs from this row (`ll-hang-from-row`). -->
    <div class="relative flex flex-wrap items-center gap-2">
        <DateRangePicker />
        <!-- `a`, not `/`: on this page `/` belongs to the free-text SearchInput
             below, which is the box people reach for first. -->
        <AccountTreeSelect {accountNames} selected={accounts} onToggle={toggleAccount} onClear={clearAccounts} searchKey="a" />
        {#if accrual.enabled}
            <!-- A cycling chip: Grouped → Hidden → Shown. A pinned running
                 balance shows every entry anyway (each row needs its balance). -->
            <button
                type="button"
                class={["badge h-auto min-h-(--size) cursor-pointer gap-1 badge-outline", recognitionMode !== "group" && "badge-info"]}
                title={pin !== null
                    ? "Every recognition entry is a row while a running balance is pinned"
                    : `Recognition entries: ${RECOGNITION_LABELS[recognitionMode]}. Click for ${RECOGNITION_LABELS[RECOGNITION_NEXT[recognitionMode]]}.`}
                aria-label="Recognition entries: {RECOGNITION_LABELS[recognitionMode]}"
                onclick={() => (settings.recognitionRows = RECOGNITION_NEXT[recognitionMode])}
                data-testid="recognition-chip"
                data-mode={recognitionMode}
            >
                Recognition: {RECOGNITION_LABELS[recognitionMode]}
            </button>
        {/if}
        <div class="w-full min-w-0 sm:ml-auto sm:w-64 sm:min-w-48">
            <SearchInput />
        </div>
    </div>
    {#if searchFails}
        <div class="text-sm"><FilterOffers text={filters.value.query} place="journal" onUse={(text) => filters.setQuery(text)} /></div>
    {/if}
    {#if notWithin !== undefined}
        <p class="flex flex-wrap items-center gap-x-2 text-sm" role="status" data-testid="report-filter-missed">
            <span>
                The report's filter <code class="[overflow-wrap:anywhere]">{notWithin}</code> can't be used in the journal, so this lists more than the report counted.
            </span>
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => filters.clearWithin()}>
                Dismiss <kbd class="kbd hidden kbd-xs sm:inline-flex" aria-hidden="true">\</kbd>
            </button>
        </p>
    {/if}
    {#if hasChips}
        <div class="flex flex-wrap items-center gap-1">
            {#if within !== undefined}
                <span class="badge h-auto min-h-(--size) max-w-full gap-1 badge-primary" title="Only what the report counted" data-testid="report-filter-chip">
                    <span class="min-w-0 [overflow-wrap:anywhere]">From the report: <code>{within}</code></span>
                    <button type="button" class="cursor-pointer" aria-label="Remove the report's filter {within}" onclick={() => filters.clearWithin()}>
                        ✕
                    </button>
                </span>
            {/if}
            {#if rangeChanged}
                <span class="badge h-auto min-h-(--size) max-w-full gap-1 badge-outline">
                    <span class="[overflow-wrap:anywhere]">{rangeLabel}</span>
                    <button type="button" class="cursor-pointer" aria-label="Reset date range" onclick={() => filters.setRange(dflt.from, dflt.to)}>✕</button>
                </span>
            {/if}
            {#each selectedAccounts as name (name)}
                <span class="badge h-auto min-h-(--size) max-w-full gap-1 badge-outline">
                    <span class="truncate">{name}</span>
                    {#if pin?.account !== name}
                        <!-- Pins this account's running balance and keeps the filter: how you pin from inside the journal. -->
                        <button
                            type="button"
                            class="cursor-pointer opacity-60 hover:opacity-100"
                            title="Show the running balance of {name}"
                            aria-label="Show running balance of {name}"
                            onclick={() => filters.pin(name)}
                        >
                            ⚖
                        </button>
                    {/if}
                    <button type="button" class="cursor-pointer" aria-label="Remove account filter {name}" onclick={() => toggleAccount(name)}>✕</button>
                </span>
            {/each}
            {#if filters.value.query !== ""}
                <span class="badge h-auto min-h-(--size) max-w-full gap-1 badge-outline">
                    <span class="truncate">“{filters.value.query}”</span>
                    <button type="button" class="cursor-pointer" aria-label="Clear search filter" onclick={() => filters.setQuery("")}>✕</button>
                </span>
            {/if}
            {#if pin !== null}
                <RunningPinChip {pin} onRemove={hidePin} />
            {/if}
            <button type="button" class="btn btn-ghost btn-xs" onclick={resetAll}>Reset all</button>
        </div>
    {/if}
</div>
