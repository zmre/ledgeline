<!-- The goals themselves: what the journal says the plan is, grouped by how often
     it recurs.

     Grouped by PERIOD rather than by rule or by file. A user thinks "my monthly
     budget" and "what I expect to earn in a year"; which `~` block a goal is
     written in, and which file that block sits in, are facts about storage. They
     are shown (as the small line under each group, and in a goal's tooltip)
     because a plain-text ledger's whole promise is that you can go and look —
     but they are not the organising idea.

     A locked goal or rule is rendered, always, with the engine's own sentence
     for why it cannot be edited here. That is `aliases.rs`'s "when in doubt,
     opaque" carried to the screen: a rule Ledgeline will not rewrite is still a
     rule the user has, and hiding it would be a worse lie than showing it
     read-only.

     The budget TABLE above already shows, and
     edits, every goal that backs one of its rows. Listing those here as well
     would put each goal on screen twice, so the page passes `hidden` — the
     `rowGoals` keys of the goals the table represents — and this lists only the
     rest: goals on a parent hidden by a budgeted child, on accounts that are
     neither income nor expense, or on accounts with no row this span. It keeps
     "Add a budget goal". The empty state still reads the WHOLE listing, so a
     journal whose every goal is in the table is not told it has none. -->
<script lang="ts">
    import {goalAmountText, goalEditable, goalKey} from "#lib/budget/rowGoals.js";
    import {periodOf, sortBudgetLines, type BudgetSortKey, type SortDir} from "#lib/budget/sort.js";
    import {joinableRule} from "#lib/budget/target.js";
    import {BUDGET_PERIODS, type BudgetFile, type BudgetGoal, type BudgetListing, type BudgetRule} from "#lib/budget/types.js";
    import type {AmountStyle} from "#lib/domain/types.js";

    let {
        listing,
        styles,
        busy,
        sort,
        dir,
        removing,
        onAdd,
        onEdit,
        onRemove,
        onRemoveCancel,
        onRemoveConfirm,
        onCreateFile,
        hidden,
        filtered = false,
    }: {
        listing: BudgetListing;
        styles: ReadonlyMap<string, AmountStyle>;
        busy: boolean;
        /** The page's one order control — the bars above obey the same two values. */
        sort: BudgetSortKey;
        dir: SortDir;
        /** The goal a Remove click has armed, or null. Owned by the page, so a
         *  reload of the listing cannot leave a row armed for a goal that moved. */
        removing: {journalId: string; goal: BudgetGoal} | null;
        /** Add a goal. `rule` null means "in a new rule of this period". */
        onAdd: (journalId: string, rule: BudgetRule | null) => void;
        onEdit: (journalId: string, rule: BudgetRule, goal: BudgetGoal) => void;
        /** Arm the two-step removal for this goal. */
        onRemove: (journalId: string, goal: BudgetGoal) => void;
        onRemoveCancel: () => void;
        onRemoveConfirm: (journalId: string, goal: BudgetGoal) => void;
        onCreateFile: () => void;
        /** `goalKey`s of goals shown elsewhere (the budget table) and so left out here. Absent: list everything. */
        hidden?: ReadonlySet<string>;
        /** Some of `hidden` are there because the reports' filter leaves them out, so the list says so. */
        filtered?: boolean;
    } = $props();

    /** Whether this row is the one awaiting a removal confirmation. */
    function armed(row: Row): boolean {
        return removing !== null && removing.journalId === row.file.journalId && removing.goal.index === row.goal.index;
    }

    /** One goal, with the file and rule it belongs to carried alongside. */
    interface Row {
        file: BudgetFile;
        rule: BudgetRule;
        goal: BudgetGoal;
    }

    /** One period's worth of goals, and the rules they came from. */
    interface Group {
        period: string;
        label: string;
        rows: Row[];
        /** The rule a new goal of this period joins, and the file it is in. */
        target: {file: BudgetFile; rule: BudgetRule} | null;
    }

    const allRows = $derived<Row[]>(listing.files.flatMap((file) => file.rules.flatMap((rule) => rule.goals.map((goal) => ({file, rule, goal})))));
    /** What this list shows: everything, less what the table above already does. */
    const rows = $derived<Row[]>(hidden === undefined ? allRows : allRows.filter((row) => !hidden.has(goalKey(row.file.journalId, row.goal))));

    /**
     * Sort within one period group, by the page's one order control.
     *
     * The grouping is NOT disturbed: it is the organising idea, and the sort
     * operates inside it. Goals rank by the engine's `annual` figure — the
     * typed magnitude normalised to a year — which inside a single period group
     * is a constant factor and therefore the same order the written figures
     * give, and across the "Other periods" list is the only order that means
     * anything. The engine leaves `annual` null for a rule it will not model,
     * which ranks last.
     */
    const ordered = (items: Row[]): Row[] => sortBudgetLines(items, sort, dir, (row) => ({account: row.goal.account, amount: row.goal.annual}));

    /**
     * The goals, grouped by period, in the order the editor offers periods, and
     * sorted inside each group by the page's control.
     *
     * A period with no goals is omitted rather than shown empty: the "Add a
     * budget goal" button offers every period, so an empty group would be a
     * second, worse way to reach the same place.
     */
    const groups = $derived.by((): Group[] =>
        BUDGET_PERIODS.map(({id, label}) => ({
            period: id,
            label,
            rows: ordered(rows.filter((row) => periodOf(row.rule) === id)),
            // The rule a new goal joins. Asked of `joinableRule` rather than
            // worked out here, because the page asks the same question again when
            // the modal comes back — and two Add paths answering it differently
            // is how the tab came to write a fresh rule per goal.
            target: joinableRule(listing, id),
        })).filter((group) => group.rows.length > 0)
    );

    /**
     * Goals in a period the editor does not offer still have to appear.
     *
     * Two kinds land here: a period hledger has and the tab does not offer (a
     * `~ daily` rule), and a period the engine will not rewrite at all, whose
     * `simple` is null (`~ every 2 weeks`, `~ monthly from 2027`). The null
     * falls into this bucket on its own — no new UI was needed for the period
     * grammar, only the raw text to label it with.
     */
    const otherRows = $derived(ordered(rows.filter((row) => !BUDGET_PERIODS.some((p) => p.id === periodOf(row.rule)))));

    /** The file a brand-new rule goes in: the engine's own default target. */
    const defaultFile = $derived(listing.files.find((file) => file.journalId === listing.defaultTarget) ?? null);

    /**
     * The files goals are read from, by path relative to the main journal —
     * only the `include`d files that hold `~` rules. Said on the page so two
     * budget files feeding one report are visible, not a surprise.
     */
    const sourceFiles = $derived(listing.files.filter((file) => file.rules.length > 0).map((file) => file.journalId));

    /** The magnitude to show: the entry when there is one, else the raw amount. */
    const shown = (goal: BudgetGoal): string => goalAmountText(goal, styles);

    /** Whether this goal can be changed here at all. */
    const editable = (row: Row): boolean => goalEditable(listing, row.file, row.rule, row.goal);

    /** Where this goal is written, for the tooltip — the promise plain text makes. */
    function whereabouts(row: Row): string {
        const named = row.rule.description === "" ? "" : ` — “${row.rule.description}”`;
        return `${row.file.journalId} line ${row.goal.line}${named}`;
    }
</script>

<section class="flex flex-col gap-4" data-testid="budget-editor">
    <div class="flex flex-wrap items-center justify-between gap-2">
        <h2 class="text-base font-semibold">{hidden === undefined ? "Budget goals" : "Other budget goals"}</h2>
        {#if listing.editable && defaultFile !== null}
            <button type="button" class="btn btn-primary btn-sm" disabled={busy} onclick={() => onAdd(defaultFile.journalId, null)} data-testid="add-goal">
                Add a budget goal
            </button>
        {/if}
    </div>

    {#if sourceFiles.length > 0}
        <p class="-mt-2 text-xs break-words text-muted" data-testid="budget-files">
            Goals from
            {#each sourceFiles as file, at (file)}{#if at > 0},{/if} <code class="rounded bg-base-200 px-1">{file}</code>{/each}
        </p>
    {/if}

    {#if !listing.editable}
        <div class="alert py-2 text-sm alert-info" role="status" data-testid="budget-readonly">
            <span>This journal is open read-only, so its budget can be viewed but not changed.</span>
        </div>
    {/if}

    {#if allRows.length === 0}
        <div class="rounded-box border border-base-content/10 px-4 py-8 text-center" data-testid="no-goals">
            <p class="font-medium">No budget goals yet.</p>
            <p class="mx-auto mt-1 max-w-prose text-sm text-muted">
                A budget is a set of <code class="rounded bg-base-200 px-1">~</code> rules in your journal saying what you plan to spend or earn each period.
            </p>
            {#if listing.canCreateFile}
                <p class="mx-auto mt-3 max-w-prose text-sm text-muted">
                    Ledgeline can start one for you: it will create
                    <code class="rounded bg-base-200 px-1">{listing.createFileName}</code>
                    beside your journal and add an <code class="rounded bg-base-200 px-1">include</code> line at the end of the main file. Nothing else changes.
                </p>
                <button type="button" class="btn mt-4 btn-primary btn-sm" disabled={busy} onclick={onCreateFile} data-testid="create-budget-file">
                    Create {listing.createFileName}
                </button>
            {:else if listing.editable && defaultFile !== null}
                <button type="button" class="btn mt-4 btn-primary btn-sm" disabled={busy} onclick={() => onAdd(defaultFile.journalId, null)}>
                    Add your first goal
                </button>
            {/if}
        </div>
    {:else}
        {#if rows.length === 0}
            <p class="text-sm text-muted" data-testid="budget-editor-all-in-table">
                {filtered ? "Every goal in this filter" : "Every goal"} is in the table above. Click a budgeted amount to change it.
            </p>
        {:else if hidden !== undefined}
            <p class="text-sm text-muted">
                Goals the table above can't show: on a parent account whose subaccounts have goals of their own, or on accounts with no row in this period.
            </p>
        {/if}
        {#each groups as group (group.period)}
            <div class="flex flex-col gap-1">
                <div class="flex flex-wrap items-baseline justify-between gap-x-3">
                    <h3 class="text-sm font-semibold">{group.label}</h3>
                    {#if listing.editable && group.target !== null}
                        <button
                            type="button"
                            class="btn btn-ghost btn-xs"
                            disabled={busy}
                            onclick={() => onAdd(group.target!.file.journalId, group.target!.rule)}
                            data-testid="add-goal-{group.period}"
                        >
                            + Add {group.label.toLowerCase()} goal
                        </button>
                    {/if}
                </div>

                <ul class="flex flex-col">
                    {#each group.rows as row (`${row.file.journalId}#${row.goal.index}`)}
                        {@const locked = row.rule.locked ?? row.goal.locked}
                        <li
                            class="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-base-content/5 px-1 py-2 last:border-b-0"
                            data-goal-file={row.file.journalId}
                            data-goal-line={row.goal.line}
                        >
                            <span class="min-w-0 grow truncate font-medium" title={whereabouts(row)}>{row.goal.account}</span>
                            <span class="font-mono text-sm tabular-nums">{shown(row.goal)}</span>
                            {#if editable(row)}
                                {#if armed(row)}
                                    <!-- An inline two-step, like the transaction
                                         popup's delete: the question is asked in
                                         place, and answering it is one click. -->
                                    <span class="flex shrink-0 items-center gap-1">
                                        <span class="text-xs">Remove it?</span>
                                        <button
                                            type="button"
                                            class="btn btn-error btn-xs"
                                            disabled={busy}
                                            onclick={() => onRemoveConfirm(row.file.journalId, row.goal)}
                                            data-testid="confirm-remove"
                                        >
                                            Confirm
                                        </button>
                                        <button type="button" class="btn btn-ghost btn-xs" disabled={busy} onclick={onRemoveCancel}>Keep</button>
                                    </span>
                                {:else}
                                    <span class="flex shrink-0 gap-1">
                                        <button
                                            type="button"
                                            class="btn btn-ghost btn-xs"
                                            disabled={busy}
                                            onclick={() => onEdit(row.file.journalId, row.rule, row.goal)}
                                        >
                                            Edit
                                        </button>
                                        <button
                                            type="button"
                                            class="btn btn-ghost text-error-text btn-xs"
                                            disabled={busy}
                                            onclick={() => onRemove(row.file.journalId, row.goal)}
                                        >
                                            Remove
                                        </button>
                                    </span>
                                {/if}
                            {:else if locked !== null}
                                <!-- The engine's own sentence, verbatim. It says
                                     what stopped it, which is the only thing that
                                     makes a read-only row actionable. -->
                                <span class="shrink-0 text-xs text-muted" title={locked} data-testid="goal-locked">🔒 read-only</span>
                            {:else if !row.file.writable}
                                <span class="shrink-0 text-xs text-muted" title="This file is not a regular file inside the journal's directory.">
                                    🔒 read-only
                                </span>
                            {/if}
                        </li>
                    {/each}
                </ul>
            </div>
        {/each}

        {#if otherRows.length > 0}
            <div class="flex flex-col gap-1">
                <h3 class="text-sm font-semibold">Other periods</h3>
                <ul class="flex flex-col">
                    {#each otherRows as row (`${row.file.journalId}#${row.goal.index}`)}
                        <li
                            class="flex flex-wrap items-center gap-x-3 border-b border-base-content/5 px-1 py-2 last:border-b-0"
                            data-goal-file={row.file.journalId}
                            data-goal-line={row.goal.line}
                        >
                            <span class="min-w-0 grow truncate font-medium" title={whereabouts(row)}>{row.goal.account}</span>
                            <span class="badge badge-ghost badge-sm">{row.rule.period.raw}</span>
                            <span class="font-mono text-sm tabular-nums">{shown(row.goal)}</span>
                        </li>
                    {/each}
                </ul>
            </div>
        {/if}
    {/if}
</section>
