<!-- The accounts editor: a full-width table of every
     account the journal knows, with its type, tracker, last use and
     tags as chips. `Enter` opens a row in place as a sheet; `space` selects
     rows for a bulk tag edit with a floating action bar.

     Shared by Ledgeline (Settings → Accounts) and Ledgeline Reporter. The
     host hands in the listing, the write routes (`api`) and everything that
     differs between the two apps (`config`); see `../api.ts`. -->
<script lang="ts">
    import {tick, untrack} from "svelte";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import type {AccountsApi, AccountsEditorConfig} from "../api";
    import {
        CLEARING_TAG,
        declarations,
        effectiveType,
        getTag,
        inheritedTag,
        inView,
        isClosed,
        matchesQuery,
        mergedRows,
        planBulk,
        planEdits,
        specFor,
        tagText,
        targetFileFor,
        toForm,
        toggled,
        trackerKind,
        TYPE_LABELS,
        validateName,
        VIEW_LABELS,
        VIEWS,
        type AccountRow,
        type AccountView,
        type RowFacts,
    } from "../model";
    import {attentionCount, childrenIndex, dismissKey, languagesText, typeOffers} from "../suggestions";
    import type {AccountListing} from "../types";
    import AccountSheet from "./AccountSheet.svelte";
    import Kbd from "./Kbd.svelte";

    let {
        listing,
        api,
        config,
        accountNames = [],
    }: {
        listing: AccountListing;
        api: AccountsApi;
        config: AccountsEditorConfig;
        /** Extra names the host knows (an older engine's listing has no `accounts`). */
        accountNames?: readonly string[];
    } = $props();

    let query = $state("");
    let view = $state<AccountView>("all");
    let openName = $state<string | null>(null);
    /** A name typed into New account that nothing else knows yet. */
    let draft = $state<string | null>(null);
    let newOpen = $state(false);
    let newName = $state("");
    let newProblem = $state<string | null>(null);
    let selection = $state<ReadonlySet<string>>(new Set());
    let bulkKey = $state("issection");
    let bulkOther = $state("");
    let bulkValue = $state("");
    let bulkSaving = $state(false);
    let bulkError = $state<string | null>(null);
    let conflict = $state(false);
    let createError = $state<string | null>(null);
    let creating = $state(false);
    let sheetDirty = $state(false);
    let notice = $state<string | null>(null);
    let filterInput = $state<HTMLInputElement | null>(null);
    let newInput = $state<HTMLInputElement | null>(null);
    let bulkKeySelect = $state<HTMLSelectElement | null>(null);
    let sheet = $state<AccountSheet | null>(null);

    const editable = $derived(listing.editable);
    const declared = $derived(declarations(listing.files));
    const rows = $derived.by(() => {
        const merged = mergedRows(accountNames, listing.files, listing.accounts);
        // A new name, and an account being edited whose declaration went away on disk, are in no listing.
        for (const kept of [draft, sheetDirty ? openName : null]) {
            if (kept !== null && !merged.some((row) => row.name === kept)) merged.unshift({name: kept, entry: null, info: null});
        }
        return merged;
    });
    const childrenOf = $derived(childrenIndex(rows, declared));

    function factsOf(row: AccountRow): RowFacts {
        const form = toForm(row.name, row.entry);
        const closed = row.info?.closed ?? getTag(form, "closed") ?? inheritedTag(row.name, "closed", declared)?.value ?? null;
        return {
            type: effectiveType(form, row.info, declared).code,
            tracker: trackerKind(form, row.info, declared)?.kind ?? null,
            attention: attentionCount({
                row,
                form,
                childrenOf,
                declared,
                app: config.app,
                bankLinked: config.bankLink?.(row.name) != null,
                dismissed: config.dismissed,
            }),
            closed: closed === "" ? null : closed,
        };
    }
    const facts = $derived(new Map(rows.map((row) => [row.name, factsOf(row)])));
    const factOf = (name: string): RowFacts => facts.get(name) ?? {type: null, tracker: null, attention: 0, closed: null};
    const counts = $derived(Object.fromEntries(VIEWS.map((v) => [v, rows.filter((row) => inView(factOf(row.name), v)).length])) as Record<AccountView, number>);
    // The open account stays listed whatever the filter says: its sheet, and any edits in it, live under its row.
    const visible = $derived(
        rows.filter((row) => row.name === draft || row.name === openName || (inView(factOf(row.name), view) && matchesQuery(row, factOf(row.name), query)))
    );
    const openRow = $derived(openName === null ? null : (rows.find((row) => row.name === openName) ?? null));

    const cursor = listCursor(
        () => visible,
        (row) => row.name
    );

    // ---- bulk ----
    const BULK_KEYS = ["issection", "type", "kpi", "bsgroup", "bsterm", "cfsection", "holdings", "valuation", CLEARING_TAG, "closed", "track"] as const;
    const bulkTag = $derived(bulkKey === "other" ? bulkOther.trim() : bulkKey);
    const bulkOptions = $derived(specFor(bulkTag)?.kind === "closed" ? (specFor(bulkTag)?.options ?? []) : []);
    let bulkRemove = $state(false);
    /** What a save would write: a tag with a fixed list takes only what is on it. */
    const bulkWrites = $derived(
        bulkTag === CLEARING_TAG || (bulkOptions.length > 0 && !bulkOptions.some((option) => option.value === bulkValue)) ? "" : bulkValue
    );
    const bulkPlan = $derived(
        selection.size === 0 || bulkTag === ""
            ? null
            : planBulk([...selection], {key: bulkTag, value: bulkRemove ? null : bulkWrites}, listing.files, (name) =>
                  targetFileFor(name, listing.files, declared)
              )
    );
    const pending = $derived(new Map((bulkPlan?.lines ?? []).filter((line) => !line.same).map((line) => [line.name, line])));
    const bulkReady = $derived(
        bulkPlan !== null && bulkPlan.changed > 0 && bulkPlan.problem === null && (bulkRemove || bulkTag === CLEARING_TAG || bulkWrites.trim() !== "")
    );

    function toggle(name: string): void {
        selection = toggled(selection, name);
    }

    // ---- "Declare these types": names that are types in another language ----
    const offers = $derived(editable ? typeOffers(rows, declared, config.dismissed) : []);
    const offerPlan = $derived(
        offers.length === 0
            ? null
            : planEdits(
                  offers.map((offer) => ({name: offer.account, op: {key: "type", value: offer.type}})),
                  listing.files,
                  (name) => targetFileFor(name, listing.files, declared)
              )
    );
    let offerSaving = $state(false);
    let offerError = $state<string | null>(null);

    async function declareOffers(): Promise<void> {
        if (offerPlan === null || offerPlan.problem !== null || offerSaving || sheetDirty) return;
        offerSaving = true;
        offerError = null;
        const outcome = await api.saveFiles(offerPlan.body);
        offerSaving = false;
        if (!outcome.ok) {
            offerError = outcome.failure.message;
            if (outcome.failure.conflict) conflict = true;
            return;
        }
        config.reload();
    }

    function putOffersAside(): void {
        for (const offer of offers) config.onDismiss(dismissKey("S10", offer.account));
    }

    async function saveBulk(): Promise<void> {
        if (bulkPlan === null || !bulkReady || bulkSaving) return;
        bulkSaving = true;
        bulkError = null;
        const outcome = await api.saveFiles(bulkPlan.body);
        bulkSaving = false;
        if (!outcome.ok) {
            bulkError = outcome.failure.message;
            if (outcome.failure.conflict) conflict = true;
            return;
        }
        selection = new Set();
        bulkValue = "";
        bulkRemove = false;
        config.reload();
    }

    // ---- opening ----
    async function scrollTo(name: string): Promise<void> {
        await tick();
        document.querySelector(`[data-testid='accounts-row'][data-account="${CSS.escape(name)}"]`)?.scrollIntoView({block: "nearest"});
    }

    function open(name: string): void {
        if (openName !== null && openName !== name && sheetDirty) {
            notice = `Save or revert ${openName} first.`;
            return;
        }
        notice = null;
        renamedTo = null;
        openName = name;
        const at = visible.findIndex((row) => row.name === name);
        if (at !== -1) cursor.to(at);
        void scrollTo(name).then(() => document.querySelector<HTMLElement>("[data-testid='accounts-sheet']")?.focus());
    }

    /** The account just renamed to: opened once the reloaded listing has it. */
    let renamedTo = $state<string | null>(null);
    $effect(() => {
        const to = renamedTo;
        if (to !== null && rows.some((row) => row.name === to)) untrack(() => open(to));
    });

    function close(): void {
        if (openName !== null && draft === openName) draft = null;
        openName = null;
        notice = null;
        const at = cursor.index;
        void tick().then(() => document.querySelectorAll<HTMLElement>("[data-testid='accounts-row-open']")[at]?.focus());
    }

    function step(delta: number): void {
        if (openName === null) return;
        const at = visible.findIndex((row) => row.name === openName);
        const next = visible[Math.min(visible.length - 1, Math.max(0, at + delta))];
        if (next !== undefined && next.name !== openName) open(next.name);
    }

    function startNew(): void {
        newOpen = true;
        newProblem = null;
        void tick().then(() => newInput?.focus());
    }

    function submitNew(event: SubmitEvent): void {
        event.preventDefault();
        const name = newName.trim();
        const problem = validateName(name);
        if (problem !== null) {
            newProblem = problem;
            return;
        }
        if (!rows.some((row) => row.name === name)) draft = name;
        newName = "";
        newOpen = false;
        newProblem = null;
        open(name);
    }

    async function createFile(): Promise<void> {
        creating = true;
        createError = null;
        const outcome = await api.createFile();
        creating = false;
        if (!outcome.ok) {
            createError = outcome.failure.message;
            return;
        }
        config.reload();
    }

    function reloadDiscarding(): void {
        conflict = false;
        openName = null;
        draft = null;
        selection = new Set();
        config.reload();
    }

    /** Run a cursor move and show the row. A button left focused by a click lets go, so Enter and Space act on that row. */
    function moveCursor(move: () => void): void {
        move();
        const focused = document.activeElement;
        if (focused instanceof HTMLElement && focused.matches("button, input")) focused.blur();
        const row = cursor.item;
        if (row !== null) void scrollTo(row.name);
    }

    /** Enter, unless a focused button wants it: a row's own button is the row, and a checkbox does nothing with Enter. */
    function openFromKey(): void {
        if (activateFocused("[data-testid='accounts-row-open'], input")) return;
        if (cursor.item !== null) open(cursor.item.name);
    }

    const group = untrack(() => config.keyGroup);
    registerKeys({
        id: "accounts-list",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next account", group, run: () => moveCursor(() => cursor.move(1))},
            {keys: "ArrowDown", label: "Next account", group, run: () => moveCursor(() => cursor.move(1)), help: false},
            {keys: "k", label: "Previous account", group, run: () => moveCursor(() => cursor.move(-1))},
            {keys: "ArrowUp", label: "Previous account", group, run: () => moveCursor(() => cursor.move(-1)), help: false},
            {keys: "g g", label: "First account", group, run: () => moveCursor(() => cursor.first())},
            {keys: "G", label: "Last account", group, run: () => moveCursor(() => cursor.last())},
            {keys: "Enter", label: "Open the account", group, enabled: () => cursor.item !== null, run: openFromKey},
            {keys: "e", label: "Edit the account", group, enabled: () => cursor.item !== null, run: () => cursor.item !== null && open(cursor.item.name)},
            {keys: "/", label: "Filter (type:X, track:, undeclared, closed)", group, run: () => filterInput?.focus()},
            {keys: "n", label: "New account", group, enabled: () => editable, run: startNew},
            {
                keys: " ",
                label: "Select or deselect for bulk",
                group,
                enabled: () => editable && cursor.item !== null,
                run: () => {
                    if (activateFocused("[data-testid='accounts-row-open']")) return;
                    if (cursor.item !== null) toggle(cursor.item.name);
                },
            },
            {
                keys: "mod+a",
                label: "Select every account shown",
                group,
                enabled: () => editable,
                run: () => (selection = new Set(visible.map((row) => row.name))),
            },
            {
                keys: "v",
                label: "Next view: All, Money, Trackers, Needs a look",
                group,
                run: () => (view = VIEWS[(VIEWS.indexOf(view) + 1) % VIEWS.length] ?? "all"),
            },
            {
                keys: "t",
                label: "Set a tag on the selection",
                group,
                enabled: () => selection.size > 0 && openName === null,
                run: () => bulkKeySelect?.focus(),
            },
            {
                keys: "mod+s",
                label: "Save the selection's tag",
                group,
                fields: true,
                enabled: () => selection.size > 0 && openName === null && bulkReady,
                run: () => void saveBulk(),
            },
            {
                keys: "Escape",
                label: "Clear the selection, or the cursor",
                group,
                run: () => {
                    if (selection.size > 0) selection = new Set();
                    else if (newOpen) newOpen = false;
                    else cursor.clear();
                },
            },
        ],
    });

    function chips(row: AccountRow): string[] {
        return (row.entry?.tags ?? []).filter((tag) => tag.name.toLowerCase() !== "type").map(tagText);
    }
</script>

<div class="flex flex-col gap-3" data-testid="accounts-editor">
    {#if !editable}
        <div class="alert items-start rounded-box py-2 text-sm alert-info" role="status" data-testid="accounts-read-only">
            <span>This server has no journal open for editing, so these are shown but cannot be changed.</span>
        </div>
    {/if}
    {#if listing.canCreateFile}
        <div class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm alert-info" data-testid="accounts-empty-state">
            <span>This journal declares no accounts yet. Create {listing.createFileName} to give them a home of their own.</span>
            <button type="button" class="btn btn-sm" disabled={!editable || creating} onclick={() => void createFile()} data-testid="accounts-create-file">
                {#if creating}<span class="loading loading-xs loading-spinner"></span>{/if}
                Create {listing.createFileName}
            </button>
            {#if createError !== null}<span class="text-error-text">{createError}</span>{/if}
        </div>
    {/if}
    {#if conflict}
        <div class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm alert-warning" role="alert" data-testid="accounts-conflict">
            <span>This journal changed on disk since you opened it, so nothing was written. Reload it and re-apply your edit.</span>
            <button type="button" class="btn btn-sm" onclick={reloadDiscarding}>Reload and discard my changes</button>
        </div>
    {/if}

    {#if offers.length > 0}
        <div class="alert flex flex-col items-start gap-2 rounded-box py-2 text-sm alert-info" role="status" data-testid="accounts-type-offer">
            <span>
                {offers.length === 1 ? "This name is an account type" : "These names are account types"} in another language, but hledger reads only English names
                as types, and nothing declares {offers.length === 1 ? "it" : "them"}. Until something does, reports can't tell what {offers.length === 1
                    ? "this account is"
                    : "these accounts are"}.
            </span>
            <ul class="flex flex-col gap-0.5">
                {#each offers as offer (offer.account)}
                    <li data-testid="accounts-type-offer-line" data-account={offer.account}>
                        <code>{offer.account}</code> → {TYPE_LABELS[offer.type]}
                        <span class="text-xs text-muted">({languagesText(offer.languages)})</span>
                    </li>
                {/each}
            </ul>
            <div class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={offerSaving || sheetDirty || offerPlan === null || offerPlan.problem !== null}
                    onclick={() => void declareOffers()}
                    data-testid="accounts-type-offer-declare"
                >
                    {#if offerSaving}<span class="loading loading-xs loading-spinner"></span>{/if}
                    Declare {offers.length === 1 ? "this type" : `these ${offers.length} types`}
                </button>
                <button type="button" class="btn btn-ghost btn-sm" onclick={putOffersAside} data-testid="accounts-type-offer-dismiss">Not now</button>
            </div>
            {#if offerPlan?.problem}<p class="text-xs text-error-text">{offerPlan.problem}</p>{/if}
            {#if offerError !== null}<p class="text-xs text-error-text" role="alert">{offerError}</p>{/if}
        </div>
    {/if}

    <div class="flex flex-wrap items-center gap-2">
        <label class="input w-full max-w-xs input-sm">
            <input
                bind:this={filterInput}
                type="text"
                placeholder="Filter accounts or tags (type:X, track:)"
                bind:value={query}
                onkeydown={(event) => {
                    if (event.key === "Escape") event.currentTarget.blur();
                }}
                data-testid="accounts-filter"
            />
            <Kbd keys="/" />
        </label>
        <div role="tablist" class="tabs-box tabs tabs-xs" aria-label="Show">
            {#each VIEWS as id (id)}
                <button
                    type="button"
                    role="tab"
                    class="tab gap-1 {view === id ? 'tab-active' : ''}"
                    aria-selected={view === id}
                    onclick={() => (view = id)}
                    data-testid="accounts-view-{id}"
                >
                    {VIEW_LABELS[id]}
                    <span class="badge badge-xs {id === 'attention' && counts[id] > 0 ? 'badge-warning' : 'badge-ghost'}">{counts[id]}</span>
                </button>
            {/each}
        </div>
        <span class="grow"></span>
        {#if newOpen}
            <form class="flex items-center gap-2" onsubmit={submitNew}>
                <input
                    bind:this={newInput}
                    type="text"
                    placeholder="New account name (e.g. assets:bank:new)"
                    class="input-bordered input w-72 font-mono input-sm"
                    bind:value={newName}
                    onkeydown={(event) => {
                        if (event.key === "Escape") newOpen = false;
                    }}
                    data-testid="accounts-new-name"
                />
                <button type="submit" class="btn btn-primary btn-sm" data-testid="accounts-new-open">Open</button>
            </form>
        {:else}
            <button type="button" class="btn btn-sm" disabled={!editable} onclick={startNew} data-testid="accounts-new">New account <Kbd keys="n" /></button>
        {/if}
    </div>
    {#if newProblem !== null}<p class="text-xs text-error-text" data-testid="accounts-new-problem">{newProblem}</p>{/if}
    {#if notice !== null}<p class="text-xs text-warning-content" role="status">{notice}</p>{/if}

    <div class="overflow-x-auto">
        <table class="table table-sm" data-testid="accounts-editor-table">
            <thead>
                <tr>
                    <th class="w-8"><span class="sr-only">Select</span></th>
                    <th class="w-full">Account</th>
                    <th class="hidden md:table-cell">Type</th>
                    <th class="hidden md:table-cell">Tracker</th>
                    <th class="hidden lg:table-cell">Last used</th>
                    <th class="hidden min-w-44 sm:table-cell">Tags</th>
                </tr>
            </thead>
            <tbody>
                {#each visible as row, at (row.name)}
                    {@const fact = factOf(row.name)}
                    {@const isOpen = row.name === openName}
                    {@const line = pending.get(row.name)}
                    {@const cut = row.name.lastIndexOf(":")}
                    <tr
                        class="align-top {cursor.index === at ? 'bg-base-200' : ''} {isOpen ? 'bg-primary/5' : ''} {isClosed(fact.closed, config.today)
                            ? 'opacity-60'
                            : ''}"
                        aria-selected={selection.has(row.name)}
                        data-testid="accounts-row"
                        data-account={row.name}
                    >
                        <td>
                            <input
                                type="checkbox"
                                class="checkbox checkbox-xs"
                                checked={selection.has(row.name)}
                                disabled={!editable}
                                aria-label="Select {row.name}"
                                onchange={() => toggle(row.name)}
                                data-testid="accounts-row-select"
                            />
                        </td>
                        <!-- All the width the others leave. A long name breaks
                             between words, or anywhere when it must. -->
                        <td>
                            <button
                                type="button"
                                class="text-left wrap-anywhere hover:underline {row.entry === null ? 'italic' : ''}"
                                aria-expanded={isOpen}
                                title={row.entry === null ? `${row.name} (not declared)` : row.name}
                                onclick={() => (isOpen ? sheet?.requestClose() : open(row.name))}
                                data-testid="accounts-row-open"
                            >
                                <span class="text-muted">{row.name.slice(0, cut + 1)}</span>{row.name.slice(cut + 1)}
                            </button>
                            {#if fact.attention > 0}<span class="ml-1 inline-block size-2 rounded-full bg-warning" title="{fact.attention} to look at"
                                ></span>{/if}
                            {#if row.entry === null}<span class="badge badge-ghost badge-xs">undeclared</span>{/if}
                            {#if isClosed(fact.closed, config.today)}<span class="badge badge-xs badge-neutral">closed</span>{/if}
                        </td>
                        <td class="hidden md:table-cell">
                            {#if fact.type !== null}
                                {@const source = effectiveType(toForm(row.name, row.entry), row.info, declared).source}
                                <span class={source === "name" ? "text-muted italic underline decoration-dashed" : source === "inherited" ? "text-muted" : ""}>
                                    {TYPE_LABELS[fact.type]}
                                </span>
                            {:else}<span class="text-muted">—</span>{/if}
                        </td>
                        <td class="hidden md:table-cell">
                            {#if fact.tracker !== null}{fact.tracker}{:else}<span class="text-muted">—</span>{/if}
                        </td>
                        <td class="hidden text-xs whitespace-nowrap lg:table-cell">{row.info?.last ?? ""}</td>
                        <td class="hidden sm:table-cell">
                            <div class="flex flex-wrap gap-1">
                                {#each chips(row) as chip, i (i)}<span class="badge badge-ghost font-mono badge-xs">{chip}</span>{/each}
                                {#if line !== undefined}
                                    {#if bulkRemove}
                                        <span class="badge badge-soft font-mono badge-xs line-through badge-error" data-testid="accounts-pending-chip">
                                            {bulkTag}:
                                        </span>
                                    {:else}
                                        <span class="badge badge-soft font-mono badge-xs badge-success" data-testid="accounts-pending-chip">
                                            + {tagText({name: bulkTag, value: bulkWrites})}
                                        </span>
                                    {/if}
                                {/if}
                            </div>
                        </td>
                    </tr>
                    {#if isOpen && openRow !== null}
                        <tr class="hover:bg-transparent">
                            <td colspan="6" class="p-1">
                                <AccountSheet
                                    bind:this={sheet}
                                    row={openRow}
                                    {listing}
                                    {declared}
                                    {childrenOf}
                                    {api}
                                    {config}
                                    onClose={close}
                                    onStep={step}
                                    onConflict={() => (conflict = true)}
                                    onDirty={(dirty) => (sheetDirty = dirty)}
                                    onRenamed={(to) => {
                                        openName = null;
                                        sheetDirty = false;
                                        renamedTo = to;
                                    }}
                                />
                            </td>
                        </tr>
                    {/if}
                {/each}
                {#if visible.length === 0}
                    <tr><td colspan="6" class="text-xs text-muted">No accounts match.</td></tr>
                {/if}
            </tbody>
        </table>
    </div>

    {#if selection.size > 0}
        <div
            class="sticky bottom-2 z-10 flex flex-wrap items-center gap-2 rounded-box border border-base-content/15 bg-base-100 p-2 text-sm shadow-lg"
            role="toolbar"
            aria-label="Selection"
            data-testid="accounts-bulkbar"
        >
            <span class="font-medium">{selection.size} selected</span>
            <span class="text-xs text-muted">Set</span>
            <select
                bind:this={bulkKeySelect}
                class="select-bordered select w-auto select-sm"
                bind:value={bulkKey}
                onchange={() => (bulkValue = "")}
                data-testid="accounts-bulk-key"
            >
                {#each BULK_KEYS as key (key)}<option value={key}>{key}:</option>{/each}
                <option value="other">other tag…</option>
            </select>
            {#if bulkKey === "other"}
                <input
                    type="text"
                    class="input-bordered input w-28 font-mono input-sm"
                    placeholder="tag"
                    bind:value={bulkOther}
                    data-testid="accounts-bulk-other"
                />
            {/if}
            {#if !bulkRemove && bulkTag !== CLEARING_TAG}
                {#if bulkOptions.length > 0}
                    <select class="select-bordered select w-auto select-sm" bind:value={bulkValue} data-testid="accounts-bulk-value">
                        <option value="">Pick a value</option>
                        {#each bulkOptions as option (option.value)}<option value={option.value}>{option.label}</option>{/each}
                    </select>
                {:else}
                    <input
                        type="text"
                        class="input-bordered input w-40 input-sm"
                        placeholder={bulkTag === "closed" ? "YYYY-MM-DD" : "value"}
                        bind:value={bulkValue}
                        data-testid="accounts-bulk-value"
                    />
                {/if}
            {/if}
            <label class="flex items-center gap-1 text-xs">
                <input type="checkbox" class="checkbox checkbox-xs" bind:checked={bulkRemove} data-testid="accounts-bulk-remove" /> Remove this tag instead
            </label>
            <span class="grow"></span>
            {#if bulkPlan !== null}
                <span class="text-xs text-muted" data-testid="accounts-bulk-summary">
                    {bulkPlan.changed} line{bulkPlan.changed === 1 ? "" : "s"} change{bulkPlan.added > 0 ? `, ${bulkPlan.added} new` : ""}
                </span>
            {/if}
            <button type="button" class="btn btn-ghost btn-sm" onclick={() => (selection = new Set())} data-testid="accounts-bulk-clear">
                Clear <Kbd keys="Escape" />
            </button>
            <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={!bulkReady || bulkSaving}
                onclick={() => void saveBulk()}
                data-testid="accounts-bulk-save"
            >
                {#if bulkSaving}<span class="loading loading-xs loading-spinner"></span>{/if}
                Save <Kbd keys="mod+s" />
            </button>
            {#if bulkPlan?.problem}<p class="w-full text-xs text-error-text">{bulkPlan.problem}</p>{/if}
            {#if bulkError !== null}<p class="w-full text-xs text-error-text" role="alert" data-testid="accounts-bulk-error">{bulkError}</p>{/if}
        </div>
    {/if}
</div>
