<!-- The grouped income statement: ladder-ordered boxes instead of one
     long `hledger is` lookalike, mirroring BalanceSheetView beat for beat.

     The complaint this fixes: the old table printed a section roll-up, then each
     account under it, then a "Total Revenues" footer repeating the roll-up — the
     same number three times. A section's lines are GROUPS now, a group's total is
     summed over its members, and the accounts only exist inside an expanded
     disclosure. Nothing is printed twice.

     Boxes are ADAPTIVE: a section with no members is not sent, so an untagged
     personal journal gets exactly two boxes and a net income figure, with no
     empty headings and no GAAP jargon it never asked for. The ladder (Gross
     profit, EBITDA, Operating income, Income before taxes) materialises line by
     line as the journal's tags earn it.

     Ladder lines render RULED and BETWEEN the boxes, never inside one. A subtotal
     spans everything printed above it, so putting it in a box would claim it
     belonged to that box alone. They are also NOT cursorable — there is nothing
     to expand or drill into on a subtotal.

     Every figure is ONE number, because the engine values the whole report into a
     single base commodity; anything it could not convert is demoted to a small
     secondary line by the shared `amountCell`, rather than stacked as a second
     balance in the same cell.

     Two column layouts. Interval = Total: Amount, Prior and % change
     ((current − prior) / |prior|, `—` when the prior is zero). Any other
     interval: one column per bucket and a Total that sums them, with no prior
     and no percentage. There every box, ladder line and the net income row
     share ONE column template (statementGrid.ts): the same colgroup under
     fixed layout, the same width, inside one horizontal scroller. Auto layout
     gave each table its own label width once the buckets overflowed, so the
     ladder lines' figures sat under no heading at all. Each ladder line also
     carries the period headings (and the Actual/Projected band) itself.

     The Budget column, when the controls ask for it: one
     italic figure per line, the goals over the whole From–To, immediately
     after the Total (Total mode: after Amount, before Prior). A budgeted
     heading gains a ruled `Total <heading>` row; a goal spread over several
     groups is footnoted under its box and counted only in the box total.

     Keyboard: j/k walk every VISIBLE row — group headings included, so `j` does
     something on first load rather than nothing — and Enter either opens the
     disclosure (on a group) or drills into the journal (on an account). -->
<script lang="ts">
    import HScroll from "#ui/components/HScroll.svelte";
    import AccountRowLabel from "./AccountRowLabel.svelte";
    import type {AmountStyle} from "#lib/domain/types.js";
    import type {MixedAmount} from "#lib/domain/money.js";
    import {openFromReport} from "#lib/journal/openJournal.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import type {Amounts, IncomeStatementReport, IsSectionKind} from "#lib/reports/types.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {amountCell, fmtPct, isCursorRows, isDisplayModel, isGroupKey, type AmountCell, type IsDisplayRow} from "./incomeStatementRows";
    import CompareCells from "./CompareCells.svelte";
    import {AS_PROJECTED_SR} from "./compareColumns";
    import CompareHeadCells from "./CompareHeadCells.svelte";
    import FigureColgroup from "./FigureColgroup.svelte";
    import ProjectedHeadRow from "./ProjectedHeadRow.svelte";
    import {projectedEdge} from "./projectedColumns";
    import SankeyPanel from "./SankeyPanel.svelte";
    import {type FlowsPanel} from "./sankeyModel";
    import {statementMinWidth} from "./statementGrid";
    import {newOpenSeed, seedOpenGroups} from "./confDepth";
    import type {DepthSpec} from "#lib/settings/hledgerConfTypes.js";

    // `flows` is OPTIONAL with a null default deliberately: it keeps
    // IncomeStatementView.svelte.test.ts scoped exactly as it was written, and
    // the panels carry their own tests.
    // `projectedFrom`: the first FORECAST bucket on the Projections
    // tab, drawn as a divider under "Projected". Null — every Reports-tab
    // statement — changes nothing. `compareFrom`: the statement is a
    // projection comparison — actual buckets, then the same ones as projected
    // from here on — and the Total column becomes Δ and Δ% of the window sums.
    let {
        report,
        styles,
        flows = null,
        projectedFrom = null,
        compareFrom = null,
        compareLabel = null,
        compareBase = null,
        depthSpec = null,
        onAccount,
        keysOn = () => true,
    }: {
        report: IncomeStatementReport;
        styles: ReadonlyMap<string, AmountStyle>;
        flows?: FlowsPanel | null;
        projectedFrom?: number | null;
        /** The first as-projected bucket of a comparison, or null. */
        compareFrom?: number | null;
        /** The band's middle heading while comparing ("As projected from …"). */
        compareLabel?: string | null;
        /**
         * The commodity Δ% is figured in when the report itself names no
         * valuation base (no `P` prices, or not market value): the
         * projection's dominant commodity. Without it every Δ% read "—".
         */
        compareBase?: string | null;
        /** hledger.conf's `--depth` for `[incomestatement]`: which groups start expanded. Null: all start collapsed. */
        depthSpec?: DepthSpec | null;
        /**
         * A click (or Enter) on an account row: the Projections tab narrows its
         * scenario list to that account. Absent, Enter opens the journal and
         * the label is plain text.
         */
        onAccount?: (account: string) => void;
        /**
         * Whether the row keys (j/k, g g, G, Enter, Escape) are this view's
         * right now. The Projections tab hands them to its scenario list while
         * the reader is working there; everywhere else they always are.
         */
        keysOn?: () => boolean;
    } = $props();

    /**
     * Which groups are open, keyed by `IsDisplayRow.key`.
     *
     * A plain `$state` record rather than a flag per group, for one reason: the
     * keys are derived from the section kind and the group NAME, so they survive
     * a refetch. Changing the date range replaces the whole report object, and
     * anything anchored to object identity would silently slam every disclosure
     * shut under the user.
     */
    let open = $state<Record<string, true>>({});

    const isExpanded = (key: string): boolean => open[key] === true;

    // hledger.conf's depth opens groups on first sight (see `confDepth.ts`):
    // each group is decided once per spec, so one the user then collapses
    // stays collapsed across a refetch. The seed is a plain `let` — this effect
    // writes `open` and must not read what it writes.
    const seed = newOpenSeed();
    $effect(() => {
        for (const key of seedOpenGroups(
            seed,
            report.sections.flatMap((section) =>
                section.groups.map((group) => ({
                    key: isGroupKey(section.kind, group.name),
                    // The rows that print a figure: a heading only groups them.
                    accounts: group.rows.filter((row) => row.kind !== "heading").map((row) => row.account),
                }))
            ),
            depthSpec
        ))
            open[key] = true;
    });

    function toggle(key: string): void {
        if (open[key] === true) delete open[key];
        else open[key] = true;
    }

    // ONE model, built once: the template iterates `model.boxes[i].rows` and the
    // cursor indexes into the flattening of those very arrays, so a row can never
    // be reachable by `j` and absent from the screen (or the reverse).
    const model = $derived(isDisplayModel(report, isExpanded));
    const cursorable = $derived<IsDisplayRow[]>(isCursorRows(model));

    const cursor = listCursor(
        () => cursorable,
        (row) => row.key
    );

    function move(delta: number): void {
        cursor.move(delta);
        // Every row is mounted (nothing here is virtualized), so `scrollIntoView`
        // is honest. `scroll-mt-10` keeps the row clear of the sticky chrome.
        document.querySelector(`[data-is-row="${CSS.escape(String(cursor.key ?? ""))}"]`)?.scrollIntoView({block: "nearest"});
    }

    /** Enter: open a group's disclosure, or drill an outline row's account (a heading's whole subtree) into the journal. */
    function activate(): void {
        const row = cursor.item;
        if (row === null) return;
        if (row.kind === "group") {
            if (row.expandable) toggle(row.key);
            return;
        }
        // The report's range, not `preset: "all"`: unlike the balance sheet's
        // as-of date, a P&L's window IS the report — every figure on this screen
        // is "what happened between these dates", so a drill-down that widened to
        // the whole journal would show postings that are not in the number clicked.
        if (row.account === null) return;
        if (onAccount !== undefined) onAccount(row.account);
        else void openFromReport({accounts: [row.account], from: report.from, to: report.to});
    }

    /** What Enter does on a row, as `?` lists it: where an account leads depends on the page. */
    function enterLabel(): string {
        return `Expand a group, or ${onAccount === undefined ? "show an account in the journal" : "list the scenario entries that post to it"}`;
    }

    registerKeys({
        id: "income-statement",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next row", group: "Reports", enabled: () => keysOn(), run: () => move(1)},
            {keys: "ArrowDown", label: "Next row", group: "Reports", enabled: () => keysOn(), run: () => move(1)},
            {keys: "k", label: "Previous row", group: "Reports", enabled: () => keysOn(), run: () => move(-1)},
            {keys: "ArrowUp", label: "Previous row", group: "Reports", enabled: () => keysOn(), run: () => move(-1)},
            {keys: "g g", label: "First row", group: "Reports", enabled: () => keysOn(), run: () => (cursor.first(), move(0))},
            {keys: "G", label: "Last row", group: "Reports", enabled: () => keysOn(), run: () => (cursor.last(), move(0))},
            {keys: "Escape", label: "Clear the cursor", group: "Reports", enabled: () => keysOn(), run: () => cursor.clear()},
            {keys: "Enter", label: enterLabel(), group: "Reports", enabled: () => keysOn(), run: activate},
        ],
    });

    const cell = (ma: Amounts["current"] | undefined): AmountCell => amountCell(ma ?? new Map(), report.base, styles, report.commodities?.present);

    /** Per-box accent. Static literals so Tailwind's scanner sees every class. */
    const ACCENT: Record<IsSectionKind, {text: string; rule: string}> = {
        revenue: {text: "text-success", rule: "border-success/40"},
        cogs: {text: "text-warning", rule: "border-warning/40"},
        opex: {text: "text-error-text", rule: "border-error/40"},
        depreciation: {text: "text-secondary", rule: "border-secondary/40"},
        interest: {text: "text-accent", rule: "border-accent/40"},
        tax: {text: "text-warning", rule: "border-warning/40"},
        other: {text: "text-info", rule: "border-info/40"},
    };

    // The xlsx export reads the same `isSummary` (through `isDisplayModel`), so
    // the workbook cannot disagree with the page it came from.
    const summary = $derived(model.summary);
    const comparing = $derived(model.comparing);
    const buckets = $derived(model.buckets);
    /**
     * Interval mode: every table is on the shared column template, so the
     * line-name column takes its width from the colgroup (and truncates) rather
     * than claiming the whole row with `w-full`.
     */
    const grid = $derived(buckets !== null);
    const label = $derived(grid ? "truncate" : "w-full");
    /** How many figure cells a line has — for the empty-box row's colspan. */
    /** Comparing a projection with actuals (interval mode only). */
    const versus = $derived(compareFrom !== null && buckets !== null);
    const figureColumns = $derived((buckets !== null ? buckets.length + (versus ? 2 : 1) : comparing ? 3 : 1) + (model.budgeted && !versus ? 1 : 0));
    const split = $derived(compareFrom ?? 0);
    const edgeAt = $derived(versus ? compareFrom : projectedFrom);
    const band = $derived(versus ? compareLabel : null);
    /** The Budget column. Never beside a projection comparison, which asks for none. */
    const budgeted = $derived(model.budgeted && !versus);
    const trailing = $derived((versus ? 2 : 1) + (budgeted ? 1 : 0));

    const valuationLabel = $derived(
        report.value === "market" ? `Market value${report.base === null ? "" : ` in ${report.base}`}` : report.value === "cost" ? "At cost" : "As recorded"
    );

    /**
     * The kind of the first COST box this report actually prints, or null when
     * it prints none. "Money out" hangs off it rather than off `opex`, because
     * an adaptive statement may open its cost side with `cogs` instead, and a
     * diagram of the spending has to sit above the first box of it.
     */
    const COST_KINDS: readonly IsSectionKind[] = ["cogs", "opex", "depreciation", "interest", "tax"];
    const firstCost = $derived(model.boxes.find((box) => COST_KINDS.includes(box.kind))?.kind ?? null);
</script>

{#snippet amount(c: AmountCell, size: string)}
    <span class="{size} {c.negative ? 'text-error-text' : ''}">{c.text}</span>
    {#if c.extras.length > 0}
        <span class="block text-xs font-normal text-muted">{c.extras.join(" · ")}</span>
    {/if}
{/snippet}

<!-- The figure columns of one line. Widths are PINNED rather than left to the
     table's auto layout: each box is its own `<table>`, so without fixed numeric
     columns the amounts would land in a different place in every box and the
     ruled subtotals between them would line up with nothing. -->
<!-- The Budget cell: italic, beside the Total. Empty where no goal sits. -->
{#snippet budgetCell(budget: MixedAmount | null, emphasis: string)}
    <td class="w-32 {buckets !== null ? 'min-w-32' : ''} text-right align-top font-mono whitespace-nowrap text-muted italic tabular-nums" data-column="budget">
        {#if budget !== null}{@render amount(cell(budget), emphasis)}{/if}
    </td>
{/snippet}

{#snippet figures(amounts: Amounts, pct: number | null, emphasis: string, budget: MixedAmount | null = null)}
    {#if buckets !== null}
        {#each amounts.values ?? [] as value, i (i)}
            <td class="w-28 min-w-28 {projectedEdge(i, edgeAt)} text-right align-top font-mono whitespace-nowrap tabular-nums">
                {@render amount(cell(value), "")}
            </td>
        {/each}
        {#if versus}
            <CompareCells values={amounts.values ?? []} {split} reading="flow" base={report.base ?? compareBase} {styles} cellClass={emphasis} />
        {:else}
            <td class="w-32 min-w-32 text-right align-top font-mono whitespace-nowrap tabular-nums" data-column="total">
                {@render amount(cell(amounts.current), emphasis)}
            </td>
            {#if budgeted}{@render budgetCell(budget, emphasis)}{/if}
        {/if}
    {:else}
        <td class="w-32 text-right align-top font-mono whitespace-nowrap tabular-nums">{@render amount(cell(amounts.current), emphasis)}</td>
        {#if budgeted}{@render budgetCell(budget, emphasis)}{/if}
        {#if comparing}
            <td class="w-32 text-right align-top font-mono whitespace-nowrap text-muted tabular-nums">{@render amount(cell(amounts.prior), "")}</td>
            <td class="w-20 text-right align-top font-mono whitespace-nowrap text-muted tabular-nums" data-column="pct">{fmtPct(pct)}</td>
        {/if}
    {/if}
{/snippet}

<!-- An outline heading's figure cells: empty, one per column, so the row's
     cells (and the projected divider) line up with every other row. A heading
     prints no amount; the group's Total says it. -->
{#snippet blankFigures()}
    {#if buckets !== null}
        {#each buckets as bucket, i (bucket.key)}
            <td class="w-28 min-w-28 {projectedEdge(i, edgeAt)}"></td>
        {/each}
        <td colspan={(versus ? 2 : 1) + (budgeted ? 1 : 0)}></td>
    {:else}
        <td colspan={(comparing ? 3 : 1) + (budgeted ? 1 : 0)}></td>
    {/if}
{/snippet}

<!-- The column headings for those figures, in the same order. -->
{#snippet template()}
    {#if buckets !== null}<FigureColgroup periods={buckets.length} total={!versus} compare={versus} budget={budgeted} />{/if}
{/snippet}

{#snippet figureHeads()}
    {#if buckets !== null}
        {#each buckets as bucket, i (bucket.key)}
            <th class="w-28 min-w-28 {projectedEdge(i, edgeAt)} text-right font-normal" title="{bucket.from} to {bucket.to}">
                {bucket.label}{#if versus && i >= split}<span class="sr-only">{AS_PROJECTED_SR}</span>{/if}
            </th>
        {/each}
        {#if versus}
            <CompareHeadCells />
        {:else}
            <th class="w-32 min-w-32 text-right font-normal">Total</th>
            {#if budgeted}<th class="w-32 min-w-32 text-right font-normal italic">Budget</th>{/if}
        {/if}
    {:else}
        <th class="w-32 text-right font-normal">Amount</th>
        {#if budgeted}<th class="w-32 text-right font-normal italic">Budget</th>{/if}
        {#if comparing}
            <th class="w-32 text-right font-normal">Prior</th>
            <th class="w-20 text-right font-normal">% change</th>
        {/if}
    {/if}
{/snippet}

<!-- One Sankey, outside the statement's boxes the way the ladder subtotals are.

     The whole async slice goes down, not a resolved graph: `SankeyPanel` owns
     its own <AsyncSection> so its header and collapse arrow exist before the
     data does. Each panel has its OWN persisted flag; one flag made both arrows
     move together. -->
{#snippet flowPanel(panel: FlowsPanel, title: string, caption: string, inbound: boolean)}
    {#snippet sankey()}
        <SankeyPanel
            {title}
            {caption}
            {panel}
            {inbound}
            {styles}
            open={inbound ? settings.flowsInOpen : settings.flowsOutOpen}
            onToggle={(next) => (inbound ? (settings.flowsInOpen = next) : (settings.flowsOutOpen = next))}
        />
    {/snippet}
    {#if grid}
        <!-- Inside the interval-mode scroller, so pinned to its left edge at the
             scroller's own width (`100cqw`): the diagram stays on screen while
             the tables under it scroll sideways. -->
        <div class="sticky left-0 w-[100cqw]">{@render sankey()}</div>
    {:else}
        {@render sankey()}
    {/if}
{/snippet}

<div class="flex flex-col gap-4" data-testid="income-statement">
    <p class="-mb-1 text-xs text-muted">
        {valuationLabel} for {report.from} to {report.to}{#if report.prior !== null}, against {report.prior.from} to {report.prior.to}{/if}
    </p>

    <!-- Interval mode: ONE sideways scroller around the whole stack, held to one
         width, so every block keeps the same column edges and they all scroll
         together. Total mode: both wrappers are `contents`, so the boxes stay
         direct flex children and the page is exactly as it was. -->
    <HScroll enabled={grid} class="ll-sticky-col @container" testid="is-scroller">
        <div
            class={grid ? "flex flex-col gap-4" : "contents"}
            style:min-width={buckets !== null ? statementMinWidth(buckets.length, !versus, versus, budgeted) : undefined}
        >
            {#each model.boxes as box (box.kind)}
                {#if flows !== null && box.kind === "revenue"}
                    {@render flowPanel(flows, "Money in", "Where the period's income came from, and which accounts it landed in.", true)}
                {/if}
                {#if flows !== null && box.kind === firstCost}
                    {@render flowPanel(flows, "Money out", "Which accounts paid, and what the period spent it on.", false)}
                {/if}
                <!-- Total mode scrolls sideways rather than clipping; in interval mode the
             shared scroller around the stack does that. -->
                <!-- `overflow-clip`, not `hidden`: a hidden box is a scroll container, and
                     the sticky label column must stick to the scroller around it. In
                     Total mode only the table scrolls, so the title's background and
                     text stay where they are. -->
                <section class="overflow-clip rounded-box border border-base-content/10" data-testid="is-section-{box.kind}">
                    <h3
                        class="bg-base-200 {ACCENT[box.kind].rule} border-b-2 px-4 py-2.5 text-sm font-semibold tracking-wide uppercase {ACCENT[box.kind].text}"
                    >
                        <span class="ll-sticky-title">{box.title}</span>
                    </h3>
                    <div class={grid ? "contents" : "ll-sticky-col overflow-x-auto"}>
                        <table class="table table-sm {grid ? 'table-fixed' : ''}">
                            {@render template()}
                            <!-- Repeated per box rather than printed once above them: each box
                     is a separate table, so a single heading strip could not stay
                     aligned with the columns under it, and a table with no column
                     headers is a table a screen reader cannot narrate. -->
                            <thead>
                                <ProjectedHeadRow columns={buckets?.length ?? 0} projectedFrom={edgeAt} {trailing} fixed={grid} compareLabel={band} />
                                <tr class="text-[0.65rem] text-muted">
                                    <th class="{label} font-normal"><span class="sr-only">{box.title} line</span></th>
                                    {@render figureHeads()}
                                </tr>
                            </thead>
                            <tbody>
                                {#each box.rows as row (row.key)}
                                    <tr
                                        class="scroll-mt-10 {cursor.key === row.key ? 'bg-primary/25' : ''} {row.kind === 'group'
                                            ? 'font-medium'
                                            : ''} {row.kind === 'total' ? 'border-t border-base-content/20' : ''}"
                                        aria-current={cursor.key === row.key ? "true" : undefined}
                                        data-is-row={row.key}
                                        data-account={row.account ?? undefined}
                                    >
                                        <th class="{label} font-normal">
                                            {#if row.kind === "group"}
                                                {#if row.expandable}
                                                    <button
                                                        type="button"
                                                        class="flex cursor-pointer items-center gap-1.5 text-left font-medium hover:text-primary-text"
                                                        aria-expanded={row.expanded}
                                                        onclick={() => toggle(row.key)}
                                                    >
                                                        <span
                                                            class="inline-block w-3 shrink-0 text-[0.65rem] text-muted transition-transform {row.expanded
                                                                ? 'rotate-90'
                                                                : ''}"
                                                            aria-hidden="true"
                                                        >
                                                            ▶
                                                        </span>
                                                        {row.label}
                                                    </button>
                                                {:else}
                                                    <!-- A group the engine sent no accounts for. The spacer keeps its
                                             label on the same left edge as the groups that do. -->
                                                    <span class="flex items-center gap-1.5 font-medium">
                                                        <span class="inline-block w-3 shrink-0" aria-hidden="true"></span>{row.label}
                                                    </span>
                                                {/if}
                                            {:else}
                                                <!-- Inline padding, not a class: the level is data, and `ReportTable`
                                         indents its own rows the same way (1rem per level). The label is the
                                         engine's outline label; the full path is on hover. -->
                                                <AccountRowLabel
                                                    account={row.account ?? row.label}
                                                    onAccount={row.account === null ? undefined : onAccount}
                                                    class="whitespace-nowrap {row.kind === 'heading'
                                                        ? ''
                                                        : row.kind === 'total'
                                                          ? 'font-medium'
                                                          : 'text-muted'}"
                                                    style="padding-left: {row.indent}rem"
                                                >
                                                    {row.label}
                                                </AccountRowLabel>
                                            {/if}
                                        </th>
                                        {#if row.amounts === null}
                                            {@render blankFigures()}
                                        {:else}
                                            {@render figures(
                                                row.amounts,
                                                row.pct,
                                                row.kind === "group" || row.kind === "total" ? "font-medium" : "text-muted",
                                                row.budget
                                            )}
                                        {/if}
                                    </tr>
                                {/each}
                                {#if box.rows.length === 0}
                                    <tr>
                                        <th class="{label} font-normal text-muted">No {box.title.toLowerCase()}</th>
                                        <td colspan={figureColumns}></td>
                                    </tr>
                                {/if}
                            </tbody>
                            <tfoot>
                                <tr class="border-t-2 border-base-content/20 bg-base-200 text-sm font-bold text-base-content">
                                    <th class="{label} font-bold">Total {box.title}</th>
                                    {@render figures(box.total, box.totalPct, "font-bold", box.totalBudget)}
                                </tr>
                            </tfoot>
                        </table>
                    </div>
                    {#if budgeted && box.footnotes.length > 0}
                        <!-- A goal spread over several groups matches no one row. -->
                        <ul class="border-t border-base-content/10 px-4 py-2 text-xs text-muted italic" data-testid="is-budget-footnotes">
                            {#each box.footnotes as note (note)}<li>{note}</li>{/each}
                        </ul>
                    {/if}
                </section>

                <!-- The ladder. Between the boxes, ruled top and bottom, and outside every
             box's border precisely so it cannot be read as part of one. In
             interval mode it is its own block on the shared template, so it
             names its columns (and the projected band) like every box does:
             a row of bare figures is not readable on its own. -->
                {#each box.trailing as subtotal (subtotal.kind)}
                    <div
                        class="-my-1 {grid ? 'border-x border-x-transparent' : 'll-sticky-col overflow-x-auto'} border-y-2 border-base-content/30"
                        data-testid="is-subtotal-{subtotal.kind}"
                    >
                        <table class="table table-sm {grid ? 'table-fixed' : ''}">
                            {@render template()}
                            {#if grid}
                                <thead>
                                    <ProjectedHeadRow columns={buckets?.length ?? 0} projectedFrom={edgeAt} {trailing} fixed compareLabel={band} />
                                    <tr class="text-[0.65rem] text-muted">
                                        <th class="{label} font-normal"><span class="sr-only">{subtotal.label} line</span></th>
                                        {@render figureHeads()}
                                    </tr>
                                </thead>
                            {/if}
                            <tbody>
                                <tr>
                                    <th class="{label} text-sm font-semibold">{subtotal.label}</th>
                                    {@render figures(subtotal.amounts, subtotal.pct, "font-semibold", subtotal.budget)}
                                </tr>
                            </tbody>
                        </table>
                    </div>
                {/each}
            {/each}

            <!-- The summary: net income, and nothing else.

         A condensed "Total Revenue / Less: Cost of revenue / …" table stood here
         and has been removed. It was modelled on the balance sheet's tie-out,
         but the two are not analogous: that tie-out PROVES `A = L + E`, which a
         reader cannot otherwise check, while this one restated seven section
         totals that are each already in a box footer directly above it, with
         every intermediate figure already a rung of the ladder. Seven duplicated
         totals is the exact complaint this redesign exists to fix.

         What is left is the one figure that appears nowhere else on the page.

         In interval mode it is a ruled ROW instead, aligned under the bucket
         columns like the ladder lines: net income per month is the one figure a
         reader most wants there, and a single Total would hide it. -->
            {#if buckets !== null}
                <div
                    class="overflow-clip rounded-box border border-base-content/20 bg-base-200 [--ll-sticky-bg:var(--color-base-200)]"
                    data-testid="is-net-income"
                >
                    <table class="table table-fixed table-sm">
                        {@render template()}
                        <thead>
                            <ProjectedHeadRow columns={buckets.length} projectedFrom={edgeAt} {trailing} fixed compareLabel={band} />
                            <tr class="text-[0.65rem] text-muted">
                                <th class="{label} font-normal"><span class="sr-only">Net income</span></th>
                                {@render figureHeads()}
                            </tr>
                        </thead>
                        <tbody>
                            <tr>
                                <th class="{label} text-sm font-semibold tracking-wide uppercase">
                                    Net income
                                    <span class="ml-1 text-xs font-normal tracking-normal text-muted normal-case">(revenue − expenses)</span>
                                </th>
                                {@render figures(summary.netIncome, null, "font-semibold", summary.netBudget)}
                            </tr>
                        </tbody>
                    </table>
                </div>
            {:else}
                <div
                    class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 rounded-box border border-base-content/20 bg-base-200 px-4 py-3"
                    data-testid="is-net-income"
                >
                    <span class="text-sm font-semibold tracking-wide uppercase">
                        Net income
                        <span class="ml-1 text-xs font-normal tracking-normal text-muted normal-case">(revenue − expenses)</span>
                    </span>
                    <!-- Current, THEN prior, then the percentage — the same left-to-right order
             as the Amount / Prior / % change columns in every box above, and
             the order `setIsAmounts` writes to the workbook. This panel is the one
             place on the page where the figures carry no column header, so it is
             the one place a reader has nothing but the established order to go on:
             rendered prior-first it read as though net income were $14,880.79 when
             the period actually earned $8,883.52. -->
                    <span class="flex flex-wrap items-baseline justify-end gap-x-4">
                        <span class="text-right font-mono text-xl font-semibold tabular-nums">
                            {@render amount(cell(summary.netIncome.current), "")}
                        </span>
                        {#if budgeted}
                            <span class="text-right font-mono text-muted italic tabular-nums" data-testid="is-net-income-budget" title="Budget">
                                {#if summary.netBudget !== null}{@render amount(cell(summary.netBudget), "")}{:else}<span class="sr-only">No budget</span>{/if}
                            </span>
                        {/if}
                        {#if comparing}
                            <span class="text-right font-mono text-muted tabular-nums" data-testid="is-net-income-prior">
                                {@render amount(cell(summary.netIncome.prior), "")}
                            </span>
                            <span class="w-20 text-right font-mono text-muted tabular-nums" data-testid="is-net-income-pct">{fmtPct(summary.netPct)}</span>
                        {/if}
                    </span>
                </div>
            {/if}
        </div>
    </HScroll>
</div>
