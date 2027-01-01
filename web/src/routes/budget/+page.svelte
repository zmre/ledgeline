<script lang="ts">
    // The Budget tab: how you are doing, and what you said you would do.
    //
    // It was a report tab. It is its own top-level tab now because the second
    // half — the editor — is a write surface, and a write surface does not belong
    // behind a strip labelled "Reports". The bars above and the goals below are
    // the same subject read two ways, so they share a page and a refresh: a save
    // reloads both (`budgetStore.afterWrite`), because a screen whose top half
    // disagrees with its bottom half about the budget is worse than one that is
    // briefly blank.
    //
    // The two halves merge: `BudgetTable` puts each goal on the
    // row of its progress, its Budgeted figure opening the same modal and the
    // same two-step remove the editor uses, and the editor below shrinks to the
    // goals the table has no row for (`rowGoals.ts`). One layout at every
    // width — the table folds its rows by a container query of its own.
    //
    // The controls, the URL mirroring and the export follow the reports page
    // verbatim — same `searchMirror`, same FE-1 gate on the export (the workbook
    // is named from the CURRENT controls and built from the HELD report, so those
    // two may only be combined when they answer the same question).
    import {onMount, untrack} from "svelte";
    import FoldedControls from "#ui/components/FoldedControls.svelte";
    import ChoiceNotKept from "#lib/components/ChoiceNotKept.svelte";
    import CommoditiesControl from "#lib/components/CommoditiesControl.svelte";
    import ConversionNotices from "#lib/components/ConversionNotices.svelte";
    import Refreshing from "#lib/components/Refreshing.svelte";
    import {
        choiceLabel,
        choiceNote,
        choiceOffer,
        commodityQuery,
        followRemembered,
        isAsRecorded,
        offersChoice,
        showsChoice,
        type CommodityChoice,
    } from "#lib/components/commodityChoice.js";
    import {
        activeBudgetPreset,
        budgetParamsToSearch,
        budgetPresetRange,
        budgetSpan,
        BUDGET_PRESETS,
        defaultBudgetParams,
        searchToBudgetParams,
        type BudgetParams,
        type BudgetPreset,
    } from "#lib/budget/params.js";
    import {budgetStore, REFERENCE_PERIODS, sameBudgetQuery, type BudgetReportQuery} from "#lib/budget/budgetStore.svelte.js";
    import {BUDGET_SORT_KEYS, SORT_DIRS, type BudgetSortKey, type SortDir} from "#lib/budget/sort.js";
    import {alreadyBudgeted, goalDestination, goalChange} from "#lib/budget/target.js";
    import type {BudgetChange} from "#lib/api/native.js";
    import type {BudgetGoal, BudgetPeriod, BudgetRule, GoalDraft, GoalSubmission} from "#lib/budget/types.js";
    import BudgetEditor from "#lib/budget/ui/BudgetEditor.svelte";
    import BudgetGaps from "#lib/budget/ui/BudgetGaps.svelte";
    import GoalModal from "#lib/budget/ui/GoalModal.svelte";
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import ErrorToast from "#ui/components/ErrorToast.svelte";
    import DepthSlider from "#lib/insights/DepthSlider.svelte";
    import {decToInput, markFor} from "#lib/api/editMapping.js";
    import {exportBudgetXlsx} from "#lib/export/xlsx.js";
    import BudgetTable from "#lib/reports/ui/BudgetTable.svelte";
    import {filteredNames} from "#lib/export/filtered.js";
    import FilterNotes from "#lib/filters/FilterNotes.svelte";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {rowGoals, type GoalRef, type RowGoals} from "#lib/budget/rowGoals.js";
    import ExportButton from "#ui/components/ExportButton.svelte";
    import {today} from "#lib/reports/periods.js";
    import {dataView} from "#lib/stores/loadState.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {loadJournalWhenReady, onServerReady} from "#lib/stores/serverWatch.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {searchMirror} from "#lib/url/searchSync.js";
    import {editorBinding} from "#lib/externalEditor/binding.js";
    import {goalTargetOf, type GoalTarget} from "#lib/budget/goalTarget.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";

    const startingParams = (): BudgetParams => defaultBudgetParams(undefined, settings.reportCommodities.budget);
    let params = $state<BudgetParams>(startingParams());
    let restored = $state(false);
    let unfolded = $state(false);

    onMount(() => {
        if (window.location.search !== "") Object.assign(params, searchToBudgetParams(window.location.search, startingParams()));
        restored = true;
        return () => mirror.stop();
    });

    // Remember a Commodities choice per ledger, as the reports page does: only
    // one made in the control, never one a link carried.
    let rememberedCommodities = untrack(() => settings.reportCommodities.budget);
    function chooseCommodities(choice: CommodityChoice): void {
        params.commodities = choice;
        settings.setReportCommodities("budget", choice);
        rememberedCommodities = settings.reportCommodities.budget;
    }
    // Another ledger's choice when the book changes under the page; a
    // reconnect re-reading the same choice keeps a link's (`followRemembered`).
    // A plain `let` latch: the effect must not depend on it.
    $effect(() => {
        const now = settings.reportCommodities.budget;
        if (now === rememberedCommodities) return;
        const before = rememberedCommodities;
        rememberedCommodities = now;
        params.commodities = followRemembered(
            untrack(() => params.commodities),
            before,
            now
        );
    });

    // Mirror params → URL, debounced, replaceState (no history entries, no loops).
    // Reading `params` before the `restored` guard is deliberate: the effect has
    // to depend on them even on the run where it declines to write.
    const mirror = searchMirror();
    $effect(() => {
        const search = reportFilter.inSearch(budgetParamsToSearch(params));
        if (!restored) return;
        mirror.write(search);
    });

    // Styles + account names come from the journal wire feed; the report and the
    // goals are native. Never a gate — `formatTotals` falls back per commodity.
    loadJournalWhenReady();
    const styles = $derived(journal.reportStyles);
    const maxDepth = $derived(journal.accountNames.reduce((max, name) => Math.max(max, name.split(":").length), 1));

    // --- The bars ------------------------------------------------------------

    // budgetSpan, not params: the bars cover whole months, so the query (and the
    // journal link under each bar) has to cover the same span or the rows won't
    // add up to the bar.
    const span = $derived(budgetSpan(params.from, params.to));

    /**
     * "Today", for the bars' pace mark — sent to the engine, which measures pace
     * at it, so the server's time zone cannot move a bar. Read ONCE, here:
     * re-reading it per render would let a bar move at midnight under a user who
     * is looking at it.
     */
    const asOf = today();
    const reportQuery = $derived<BudgetReportQuery>({
        from: params.from,
        end: span.to,
        count: span.count,
        depth: params.depth,
        asOf,
        ...commodityQuery(params.commodities),
        ...reportFilter.param,
    });
    // The nonce is in the key because a reconnect usually leaves the URL
    // identical (the engine restarted on the same port), and keying on the URL
    // alone meant a page never retried after one (FE-5d).
    // `journal.changes`: a refresh or a change on disk redraws what is on screen.
    const loadKey = $derived({url: settings.serverUrl, nonce: settings.serverNonce, changes: journal.changes, query: reportQuery});
    $effect(() => {
        const {url, query} = loadKey;
        if (url !== null) void budgetStore.report.load(url, query);
    });

    // --- The gaps ------------------------------------------------------------
    //
    // The disclosure state GATES THE FETCH, which is the whole point of
    // defaulting it collapsed: a section nobody opens costs no request on a page
    // that already refetches its report on every control change and every save.
    // Read once into a local so the effect below depends on it explicitly.
    const gapsOpen = $derived(settings.budgetGapsOpen);
    const gaps = $derived(budgetStore.gaps);
    const gapsView = $derived(dataView(gaps.status, gaps.value !== null));
    $effect(() => {
        const {url, query} = loadKey;
        // `gapsOpen` FIRST, so the effect depends on it even on the run where
        // there is no server to load from.
        if (gapsOpen && url !== null) void budgetStore.gaps.load(url, query);
    });

    const activePreset = $derived(activeBudgetPreset(params.from, params.to));
    function applyPreset(preset: BudgetPreset): void {
        const range = budgetPresetRange(preset);
        params.from = range.from;
        params.to = range.to;
    }

    const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
    function setDate(key: "from" | "to", value: string): void {
        if (ISO_DATE.test(value)) params[key] = value;
    }

    /**
     * The sort control's buttons, derived from the unions rather than written out
     * — adding a key to `BUDGET_SORT_KEYS` must not leave a control that cannot
     * reach it. The labels are the human words for the same two things.
     */
    const SORT_KEY_LABELS: {id: BudgetSortKey; label: string}[] = BUDGET_SORT_KEYS.map((id) => ({id, label: id === "account" ? "Name" : "Amount"}));
    /** The arrow is the label a mouse reads; `aria` is the one a screen reader does. */
    const SORT_DIR_LABELS: {id: SortDir; label: string; aria: string}[] = SORT_DIRS.map((id) =>
        id === "asc" ? {id, label: "↑", aria: "Ascending"} : {id, label: "↓", aria: "Descending"}
    );

    const held = $derived(budgetStore.report);
    const reportView = $derived(dataView(held.status, held.value !== null));
    /** What the reports' filter did to the bars, and whether it left them no figures: a goal is for a whole account. */
    const filter = $derived(reportView === "data" ? held.value?.filter : undefined);
    const noFigures = $derived(filter?.applied === false);
    /**
     * The Commodities control's offer: the held report's, so the control
     * stays put while a new choice loads, and while the engine refuses one
     * (`choiceOffer`). A book in one commodity is offered nothing and sees no
     * control.
     */
    const commodityOffer = $derived(choiceOffer(held.value?.commodities, held.status, held.error));
    const offeredCommodities = $derived(commodityOffer.offer);

    /**
     * Below `sm` the controls fold behind one line saying what they are set
     * to (`FoldedControls`): open, they are a phone's whole first screen
     * before any budget shows. From `sm` up they are always shown.
     */
    const controlsSummary = $derived(
        [
            BUDGET_PRESETS.find((preset) => preset.id === activePreset)?.label ?? `${params.from} – ${params.to}`,
            `depth ${params.depth}`,
            `${SORT_KEY_LABELS.find((option) => option.id === params.sort)?.label ?? ""} ${SORT_DIR_LABELS.find((option) => option.id === params.dir)?.label ?? ""}`,
            ...(offersChoice(offeredCommodities) && !isAsRecorded(params.commodities) ? [choiceLabel(params.commodities, offeredCommodities.present)] : []),
        ].join(" · ")
    );

    /**
     * The report the export button may act on: the one being shown AND answering
     * exactly the query the controls currently describe. `exportInfo` builds the
     * filename and the title from `params`, so anything less lets the user
     * download a workbook labelled with a span it does not hold (FE-1).
     */
    const exportable = $derived.by(() => {
        const q = held.query;
        const shown = held.value;
        if (shown === null || q === null || shown.filter?.applied === false) return null;
        return sameBudgetQuery(q, reportQuery) ? shown : null;
    });

    // --- The goals -----------------------------------------------------------

    onServerReady((url) => void budgetStore.ensureListing(url, settings.serverNonce));
    const listing = $derived(budgetStore.listing);
    const listingView = $derived(dataView(listing.status, listing.value !== null));

    let draft = $state<GoalDraft | null>(null);
    /** The engine's own sentence for the last refused write, shown in the modal or as a toast. */
    let writeError = $state<string | null>(null);

    const reference = $derived(budgetStore.reference);
    const referenceView = $derived(dataView(reference.status, reference.value !== null));

    /** Refetch the history strip for the account and period the modal is showing. */
    function loadReference(account: string, period: BudgetPeriod): void {
        const url = settings.serverUrl;
        if (url === null) return;
        void budgetStore.loadReference(url, {account, interval: period, count: REFERENCE_PERIODS});
    }

    function openAdd(journalId: string, rule: BudgetRule | null): void {
        writeError = null;
        draft = {
            goal: null,
            rule,
            journalId,
            // A new goal joins the rule it was added from; a brand-new rule — and
            // one whose recurrence the editor cannot state — opens on monthly,
            // which is what almost every budget line is.
            period: rule?.period.simple ?? "monthly",
            account: "",
            amount: "",
        };
    }

    function openEdit(journalId: string, rule: BudgetRule, goal: BudgetGoal): void {
        writeError = null;
        draft = {
            goal,
            rule,
            journalId,
            period: rule.period.simple ?? "monthly",
            account: goal.account,
            // The magnitude, exactly as the engine offers it — never the signed
            // amount, so an income goal opens showing what the user typed.
            amount: goal.entry === null ? "" : decToInput(goal.entry.value, markFor(goal.entry.commodity)),
        };
    }

    /** The revision to quote for a save into `journalId`, or null when it is not listed. */
    function revisionFor(journalId: string): string | null {
        return listing.value?.files.find((file) => file.journalId === journalId)?.revision ?? null;
    }

    async function apply(journalId: string, change: BudgetChange): Promise<boolean> {
        const revision = revisionFor(journalId);
        if (revision === null) {
            writeError = "That budget file is no longer listed. Reload and try again.";
            return false;
        }
        const outcome = await budgetStore.save(journalId, revision, change, reportQuery);
        if (outcome.ok) {
            writeError = null;
            return true;
        }
        writeError = outcome.failure.message;
        return false;
    }

    async function submitGoal(submission: GoalSubmission): Promise<void> {
        const current = draft;
        if (current === null) return;
        // Which of the three shapes this is, and which file it goes to, is
        // `goalChange`'s to decide — the same module the per-period "+ Add"
        // button asks, so that a goal added from the top of the page joins the
        // rule that button would have added it to instead of opening a second
        // one beside it.
        const {journalId, change} = goalChange(listing.value, current, submission);
        if (await apply(journalId, change)) draft = null;
    }

    /**
     * The goal a Remove click has armed, awaiting confirmation.
     *
     * An inline two-step, like the transaction popup's delete — not
     * `window.confirm`, which this app uses nowhere and which cannot be styled,
     * tested or dismissed with Escape.
     */
    let removing = $state<{journalId: string; goal: BudgetGoal} | null>(null);

    async function removeGoal(journalId: string, goal: BudgetGoal): Promise<void> {
        removing = null;
        await apply(journalId, {kind: "remove", index: goal.index});
    }

    /** The goal modal's own Remove: closes the modal on success, else shows the refusal in it. */
    async function removeEditedGoal(): Promise<void> {
        const current = draft;
        if (current?.goal == null) return;
        if (await apply(current.journalId, {kind: "remove", index: current.goal.index})) draft = null;
    }

    // --- The table's goals -------------------------------------

    /**
     * Which goals stand behind each row of the report being SHOWN, at the depth
     * it was computed at — the held query's, not the controls', which run ahead
     * of it while a new depth loads. Null without both halves: then the table
     * edits nothing and the editor hides nothing.
     */
    const tableGoals = $derived.by((): RowGoals | null => {
        const shown = held.value;
        const goals = listing.value;
        if (shown === null || goals === null) return null;
        const accounts = shown.summary.sections.flatMap((section) => section.bars.map((bar) => bar.account));
        return rowGoals(goals, accounts, held.query?.depth ?? params.depth, shown.filter?.goals);
    });
    /**
     * The goals the editor leaves to the table. Undefined — the editor lists
     * everything — only while the table cannot show them (no report or no
     * listing yet, or a failed load), so no goal is ever on screen nowhere.
     */
    const hiddenFromEditor = $derived(tableGoals?.represented);
    const NO_GOALS: ReadonlyMap<string, readonly GoalRef[]> = new Map<string, readonly GoalRef[]>();

    async function createFile(): Promise<void> {
        const outcome = await budgetStore.createFile(reportQuery);
        writeError = outcome.ok ? null : outcome.failure.message;
    }

    // --- `E`: the goal you are on, in your own editor ------------------------
    //
    // No row cursor here, so "the goal you are on" is the goal row holding
    // focus (Tab to its Budgeted figure or Edit), else the one under the
    // pointer. Listened for on the page's root rather than per row.
    let page = $state<HTMLElement | null>(null);
    let focusedGoal = $state<GoalTarget | null>(null);
    let hoveredGoal = $state<GoalTarget | null>(null);
    $effect(() => {
        const root = page;
        if (root === null) return;
        const onFocus = (event: FocusEvent) => (focusedGoal = goalTargetOf(event.target));
        const onBlur = (event: FocusEvent) => {
            if (!root.contains(event.relatedTarget as Node | null)) focusedGoal = null;
        };
        const onOver = (event: PointerEvent) => (hoveredGoal = goalTargetOf(event.target));
        const onLeave = () => (hoveredGoal = null);
        root.addEventListener("focusin", onFocus);
        root.addEventListener("focusout", onBlur);
        root.addEventListener("pointerover", onOver);
        root.addEventListener("pointerleave", onLeave);
        return () => {
            root.removeEventListener("focusin", onFocus);
            root.removeEventListener("focusout", onBlur);
            root.removeEventListener("pointerover", onOver);
            root.removeEventListener("pointerleave", onLeave);
        };
    });
    registerKeys({
        id: "budget-editor",
        priority: PRIORITY.page,
        bindings: [
            editorBinding("Budget", () => {
                const goal = focusedGoal ?? hoveredGoal;
                return goal === null ? null : {journalId: goal.journalId, line: goal.line};
            }),
        ],
    });

    function retryListing(): void {
        const url = settings.serverUrl;
        if (url !== null) void budgetStore.reloadListing(url);
    }
</script>

<svelte:head><title>Ledgeline — Budget</title></svelte:head>

<div class="flex flex-col gap-6" bind:this={page}>
    <div class="flex flex-wrap items-center justify-between gap-2">
        <h1 class="text-lg font-semibold">Budget</h1>
        {#if exportable !== null}
            {@const current = exportable}
            <ExportButton
                run={() => {
                    const span = `${params.from} to ${params.to}, depth ${params.depth}`;
                    const names = filteredNames(
                        {
                            title: "Budget",
                            params: [span, choiceNote(params.commodities)].filter((part) => part !== "").join(", "),
                            filename: `budget-${params.from}-to-${params.to}.xlsx`,
                        },
                        current.filter?.query
                    );
                    return exportBudgetXlsx(current, names, names.filename);
                }}
            />
        {/if}
    </div>

    <FoldedControls
        id="budget-controls"
        summary={controlsSummary}
        testid="budget-controls"
        bind:open={unfolded}
        class="flex-wrap items-end gap-x-4 gap-y-2 rounded-box bg-base-200 px-3 py-2"
    >
        <div class="form-control max-w-full">
            <span class="label-text mb-1 block text-xs text-muted">Period</span>
            <!-- Wraps when a big interface scale leaves too few rem for the presets on one line. -->
            <div class="join flex-wrap" role="group" aria-label="Budget period">
                {#each BUDGET_PRESETS as preset (preset.id)}
                    <button
                        type="button"
                        class="btn join-item btn-sm {activePreset === preset.id ? 'btn-active btn-primary' : ''}"
                        aria-pressed={activePreset === preset.id}
                        onclick={() => applyPreset(preset.id)}
                    >
                        {preset.label}
                    </button>
                {/each}
            </div>
        </div>
        <label class="form-control">
            <span class="label-text mb-1 block text-xs text-muted">From</span>
            <input type="date" class="input w-40 input-sm" value={params.from} onchange={(e) => setDate("from", e.currentTarget.value)} aria-label="From" />
        </label>
        <label class="form-control">
            <span class="label-text mb-1 block text-xs text-muted">To</span>
            <input type="date" class="input w-40 input-sm" value={params.to} onchange={(e) => setDate("to", e.currentTarget.value)} aria-label="To" />
        </label>
        <!-- Keyed on maxDepth for the reason the reports bar keys it: the slider
             can mount while accounts are still loading (max=1), and the browser
             clamps the input's value to that max without updating bound state. -->
        {#key maxDepth}
            <DepthSlider bind:depth={params.depth} max={maxDepth} />
        {/key}
        <!-- ONE order control for the whole page. The bars above and the goals
             below are the same subject read two ways, so a screen whose halves
             disagreed about order would be harder to scan than the file order
             this replaces. -->
        <div class="form-control">
            <span class="label-text mb-1 block text-xs text-muted">Sort by</span>
            <div class="flex flex-wrap gap-2">
                <div class="join" role="group" aria-label="Sort budget goals by">
                    {#each SORT_KEY_LABELS as option (option.id)}
                        <button
                            type="button"
                            class="btn join-item btn-sm {params.sort === option.id ? 'btn-active btn-primary' : ''}"
                            aria-pressed={params.sort === option.id}
                            onclick={() => (params.sort = option.id)}
                        >
                            {option.label}
                        </button>
                    {/each}
                </div>
                <div class="join" role="group" aria-label="Sort direction">
                    {#each SORT_DIR_LABELS as option (option.id)}
                        <button
                            type="button"
                            class="btn join-item btn-sm {params.dir === option.id ? 'btn-active btn-primary' : ''}"
                            aria-pressed={params.dir === option.id}
                            aria-label={option.aria}
                            title={option.aria}
                            onclick={() => (params.dir = option.id)}
                        >
                            {option.label}
                        </button>
                    {/each}
                </div>
            </div>
        </div>
        <!-- Shown only when the books hold two commodities or more, or the
             choice already narrows or converts something. -->
        {#if showsChoice(offeredCommodities, params.commodities)}
            <div class="form-control min-w-0">
                <span class="label-text mb-1 block text-xs text-muted" aria-hidden="true">Commodities</span>
                <CommoditiesControl
                    offer={offeredCommodities}
                    choice={params.commodities}
                    onChoose={chooseCommodities}
                    openKey="c"
                    keyGroup="Budget"
                    onReveal={() => (unfolded = true)}
                    refusal={commodityOffer.refusal}
                />
            </div>
        {/if}
    </FoldedControls>

    <ChoiceNotKept />
    <ConversionNotices meta={held.value?.meta} />
    <Refreshing busy={held.refreshing || (gapsOpen && gaps.refreshing)} class="flex flex-col gap-6">
        <FilterNotes {filter} />

        {#if !noFigures}
            <AsyncSection
                view={reportView}
                value={held.value}
                error={held.error}
                testid="budget-error"
                label="the budget"
                loadingLabel="Loading budget"
                onRetry={() => void budgetStore.report.load(settings.serverUrl ?? "", reportQuery)}
            >
                {#snippet children(current)}
                    <BudgetTable
                        report={current}
                        {styles}
                        from={span.from}
                        to={span.to}
                        {asOf}
                        sort={params.sort}
                        dir={params.dir}
                        listing={budgetStore.available ? listing.value : null}
                        goalsByAccount={tableGoals?.byAccount ?? NO_GOALS}
                        busy={budgetStore.saving}
                        {removing}
                        onEdit={openEdit}
                        onRemove={(journalId, goal) => (removing = {journalId, goal})}
                        onRemoveCancel={() => (removing = null)}
                        onRemoveConfirm={(journalId, goal) => void removeGoal(journalId, goal)}
                    />
                {/snippet}
            </AsyncSection>

            <!-- What the bars are silent about. Below them and collapsed, because it is
         context for the chart rather than a second chart — and because the
         disclosure is what decides whether it is fetched at all. -->
            <BudgetGaps
                gaps={gaps.value}
                view={gapsView}
                error={gaps.error}
                {styles}
                from={span.from}
                to={span.to}
                open={gapsOpen}
                onToggle={(open) => (settings.budgetGapsOpen = open)}
                onRetry={() => void budgetStore.gaps.load(settings.serverUrl ?? "", reportQuery)}
            />
        {/if}
    </Refreshing>

    {#if !noFigures}
        <div class="divider my-0"></div>

        {#if budgetStore.available}
            <AsyncSection
                view={listingView}
                value={listing.value}
                error={listing.error}
                testid="budget-lines-error"
                label="your budget goals"
                loadingLabel="Loading budget goals"
                onRetry={retryListing}
            >
                {#snippet children(current)}
                    <BudgetEditor
                        listing={current}
                        {styles}
                        busy={budgetStore.saving}
                        sort={params.sort}
                        dir={params.dir}
                        onAdd={openAdd}
                        onEdit={openEdit}
                        {removing}
                        onRemove={(journalId, goal) => (removing = {journalId, goal})}
                        onRemoveCancel={() => (removing = null)}
                        onRemoveConfirm={(journalId, goal) => void removeGoal(journalId, goal)}
                        onCreateFile={() => void createFile()}
                        hidden={hiddenFromEditor}
                        filtered={filter?.applied === true}
                    />
                {/snippet}
            </AsyncSection>
        {/if}
    {/if}

    {#if budgetStore.conflict}
        <div class="alert py-2 text-sm alert-warning" role="alert" data-testid="budget-conflict">
            <span class="grow">Your journal changed on disk, so nothing was written. Reload to pick up the new version.</span>
            <button type="button" class="btn btn-sm" onclick={retryListing}>Reload</button>
        </div>
    {/if}
</div>

{#if draft !== null}
    {@const current = draft}
    <!-- Keyed on which goal is being edited, so opening a second one gets fresh
         fields. The modal seeds its inputs from the draft ONCE (typing must not
         be undone by the parent's copy), and "once" only means what it should if
         the component is remounted per goal. -->
    {#key `${current.journalId}#${current.goal?.index ?? "new"}#${current.rule?.block ?? "norule"}`}
        <GoalModal
            draft={current}
            accountNames={journal.openAccountNames}
            reference={reference.value}
            {referenceView}
            referenceError={reference.error}
            {styles}
            saving={budgetStore.saving}
            error={writeError}
            isBudgeted={(account, period) => alreadyBudgeted(listing.value, current, period, account)}
            destination={(period) => goalDestination(listing.value, current, period)}
            onAccountChange={loadReference}
            onSubmit={(submission) => void submitGoal(submission)}
            onRemove={() => void removeEditedGoal()}
            onCancel={() => {
                draft = null;
                writeError = null;
            }}
        />
    {/key}
{/if}

<!-- A write that failed with no modal open (a removal, or the create-file
     button) still has to say so. -->
{#if draft === null}
    <ErrorToast message={writeError} onRetry={() => (writeError = null)} />
{/if}
