<!-- The statement of cash flows: net income, then the change in
     every non-cash balance-sheet account sorted into operating, investing and
     financing, then the net change in cash and the cash balances either side of
     it.

     Laid out like IncomeStatementView: each section is its own table, and with
     one column per period plus a Total every block (sections, the ruled lines,
     the cash balances) shares ONE column template (statementGrid.ts) inside one
     horizontal scroller, so their columns line up and scroll together; the
     ruled lines carry the period headings themselves. A single Amount column
     when Interval is Total.

     Every line reads as its effect on cash: an asset that grew is negative (cash
     went into it), a liability that grew is positive. The engine guarantees the
     sections add up to the change in the cash accounts; the footnote at the
     bottom appears only if a posting date splits a transaction across two
     columns.

     Cash lines start OPEN (the per-account cash detail this tab used to show);
     section lines start closed. An open line lists the engine's outline of its
     accounts: indented by level, headings without amounts, and the
     full account path on hover over every label. Keyboard: j/k walk every visible row, Enter opens
     a line or shows an account's postings for the report's dates. -->
<script lang="ts">
    import HScroll from "#ui/components/HScroll.svelte";
    import InfoTip from "#ui/components/InfoTip.svelte";
    import AccountRowLabel from "./AccountRowLabel.svelte";
    import type {MixedAmount} from "#lib/domain/money.js";
    import type {AmountStyle} from "#lib/domain/types.js";
    import {openFromReport} from "#lib/journal/openJournal.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import type {CashFlowStatement, CfColumns, CfSectionKind} from "#lib/reports/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {amountCell, type AmountCell} from "./amountCell";
    import {cfCursorRows, cfDisplayModel, cfFoldKey, isOutlineRow, type CfDisplayRow} from "./cashFlowRows";
    import CompareCells from "./CompareCells.svelte";
    import {AS_PROJECTED_SR} from "./compareColumns";
    import type {WindowReading} from "./compareColumns";
    import CompareHeadCells from "./CompareHeadCells.svelte";
    import FigureColgroup from "./FigureColgroup.svelte";
    import ProjectedHeadRow from "./ProjectedHeadRow.svelte";
    import {projectedEdge} from "./projectedColumns";
    import {statementMinWidth} from "./statementGrid";

    // `projectedFrom`: the first FORECAST column on the Projections
    // tab, drawn as a divider under "Projected". Null changes nothing.
    // `compareFrom`: a projection comparison; the Total becomes Δ and
    // Δ% — of the window sum for a flow, of the first beginning cash and the
    // last ending cash for the two cash blocks.
    let {
        report,
        styles,
        base,
        projectedFrom = null,
        compareFrom = null,
        compareLabel = null,
        compareBase = null,
        filtered = false,
        onAccount,
        keysOn = () => true,
    }: {
        report: CashFlowStatement;
        styles: ReadonlyMap<string, AmountStyle>;
        base: string | null;
        /** The Commodities choice leaves some out, so one side of a transaction may be missing (Reports only). */
        filtered?: boolean;
        projectedFrom?: number | null;
        compareFrom?: number | null;
        compareLabel?: string | null;
        /**
         * The commodity Δ% is figured in when the report itself names no
         * valuation base (no `P` prices, or not market value): the
         * projection's dominant commodity. Without it every Δ% read "—".
         */
        compareBase?: string | null;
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

    /** Folds the user has flipped from their starting state, keyed by `cfFoldKey`, so they survive a refetch. */
    let flipped = $state<Record<string, boolean>>({});

    const isOpen = (key: string, startsOpen: boolean): boolean => flipped[key] ?? startsOpen;

    function toggle(row: CfDisplayRow): void {
        if (!row.expandable) return;
        flipped[cfFoldKey(row)] = !row.expanded;
    }

    const model = $derived(cfDisplayModel(report, isOpen));
    const cursorable = $derived(cfCursorRows(model));
    const cursor = listCursor(
        () => cursorable,
        (row) => row.key
    );

    function move(delta: number): void {
        cursor.move(delta);
        document.querySelector(`[data-cf-row="${CSS.escape(String(cursor.key ?? ""))}"]`)?.scrollIntoView({block: "nearest"});
    }

    /** Enter: open a line, or show an account's postings over the report's dates. */
    function activate(): void {
        const row = cursor.item;
        if (row === null) return;
        if (row.expandable) {
            toggle(row);
            return;
        }
        if (row.account === null) return;
        if (onAccount !== undefined) onAccount(row.account);
        else void openFromReport({accounts: [row.account], from: report.from, to: report.to});
    }

    /** What Enter does on a row, as `?` lists it: where an account leads depends on the page. */
    function enterLabel(): string {
        return `Expand a line, or ${onAccount === undefined ? "show an account in the journal" : "list the scenario entries that post to it"}`;
    }

    registerKeys({
        id: "cash-flow",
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

    const cell = (ma: MixedAmount): AmountCell => amountCell(ma, base, styles);
    const buckets = $derived(model.buckets);
    /** Interval mode: every block on the shared fixed column template (statementGrid.ts). */
    const grid = $derived(buckets !== null);
    const label = $derived(grid ? "truncate" : "w-full");
    const versus = $derived(compareFrom !== null && buckets !== null);
    const split = $derived(compareFrom ?? 0);
    const edgeAt = $derived(versus ? compareFrom : projectedFrom);
    const band = $derived(versus ? compareLabel : null);
    const trailing = $derived(versus ? 2 : 1);

    /** Static literals so Tailwind's scanner sees every class. */
    const ACCENT: Record<CfSectionKind, {text: string; rule: string}> = {
        operating: {text: "text-info", rule: "border-info/40"},
        investing: {text: "text-secondary", rule: "border-secondary/40"},
        financing: {text: "text-accent", rule: "border-accent/40"},
    };
</script>

{#snippet amount(c: AmountCell, size: string)}
    <span class="{size} {c.negative ? 'text-error-text' : ''}">{c.text}</span>
    {#if c.extras.length > 0}
        <span class="block text-xs font-normal text-muted">{c.extras.join(" · ")}</span>
    {/if}
{/snippet}

{#snippet figures(columns: CfColumns, emphasis: string, reading: WindowReading = "flow")}
    {#if buckets !== null}
        {#each columns.values as value, i (i)}
            <td class="w-28 min-w-28 {projectedEdge(i, edgeAt)} text-right align-top font-mono whitespace-nowrap tabular-nums">
                {@render amount(cell(value), "")}
            </td>
        {/each}
        {#if versus}
            <CompareCells values={columns.values} {split} {reading} base={base ?? compareBase} {styles} cellClass={emphasis} />
        {:else}
            <td class="w-32 min-w-32 text-right align-top font-mono whitespace-nowrap tabular-nums" data-column="total">
                {@render amount(cell(columns.total), emphasis)}
            </td>
        {/if}
    {:else}
        <td class="w-32 text-right align-top font-mono whitespace-nowrap tabular-nums">{@render amount(cell(columns.total), emphasis)}</td>
    {/if}
{/snippet}

<!-- A heading's row: its label groups the rows beneath it, so every figure cell is empty. -->
{#snippet blankFigures()}
    {#if buckets !== null}
        {#each buckets as bucket, i (bucket.key)}<td class="w-28 min-w-28 {projectedEdge(i, edgeAt)}"></td>{/each}
        {#if versus}
            <CompareCells values={[]} {split} reading="flow" base={base ?? compareBase} {styles} blank />
        {:else}
            <td class="w-32 min-w-32" data-column="total"></td>
        {/if}
    {:else}
        <td class="w-32"></td>
    {/if}
{/snippet}

{#snippet template()}
    {#if buckets !== null}<FigureColgroup periods={buckets.length} total={!versus} compare={versus} />{/if}
{/snippet}

{#snippet figureHeads(name: string)}
    <th class="{label} font-normal"><span class="sr-only">{name}</span></th>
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
        {/if}
    {:else}
        <th class="w-32 text-right font-normal">Amount</th>
    {/if}
{/snippet}

{#snippet rowCells(row: CfDisplayRow, reading: WindowReading = "flow")}
    <tr
        class="scroll-mt-10 {cursor.key === row.key ? 'bg-primary/25' : ''} {isOutlineRow(row) ? '' : 'font-medium'}"
        aria-current={cursor.key === row.key ? "true" : undefined}
        data-cf-row={row.key}
        data-account={row.account ?? undefined}
    >
        <th class="{label} font-normal">
            {#if row.expandable}
                <button
                    type="button"
                    class="flex cursor-pointer items-center gap-1.5 text-left font-medium hover:text-primary-text"
                    aria-expanded={row.expanded}
                    title={row.path ?? undefined}
                    onclick={() => toggle(row)}
                >
                    <span class="inline-block w-3 shrink-0 text-[0.65rem] text-muted transition-transform {row.expanded ? 'rotate-90' : ''}" aria-hidden="true">
                        ▶
                    </span>
                    {row.label}
                </button>
            {:else if isOutlineRow(row) && row.account !== null && onAccount !== undefined}
                <AccountRowLabel
                    account={row.account}
                    {onAccount}
                    class="whitespace-nowrap {row.kind === 'heading' ? 'font-medium text-base-content/80' : 'text-muted'}"
                    style="padding-left: {row.indent * 1.25}rem"
                >
                    {row.label}
                </AccountRowLabel>
            {:else if isOutlineRow(row)}
                <span
                    class="whitespace-nowrap {row.kind === 'heading' ? 'font-medium text-base-content/80' : 'text-muted'}"
                    style="padding-left: {row.indent * 1.25}rem"
                    title={row.path ?? undefined}
                >
                    {row.label}
                </span>
            {:else}
                <span class="flex items-center gap-1.5 font-medium" title={row.path ?? undefined}>
                    <span class="inline-block w-3 shrink-0" aria-hidden="true"></span>{row.label}
                </span>
            {/if}
        </th>
        {#if row.amounts === null}
            {@render blankFigures()}
        {:else}
            {@render figures(row.amounts, isOutlineRow(row) ? "text-muted" : "font-medium", reading)}
        {/if}
    </tr>
{/snippet}

{#snippet ruled(title: string, columns: CfColumns, testid: string, help: string | null = null)}
    <div class="-my-1 {grid ? 'border-x border-x-transparent' : 'll-sticky-col overflow-x-auto'} border-y-2 border-base-content/30" data-testid={testid}>
        <table class="table table-sm {grid ? 'table-fixed' : ''}">
            {@render template()}
            <!-- In interval mode a ruled line is a row of bare figures between
                 two blocks, so it names its own columns. -->
            {#if grid}
                <thead>
                    <ProjectedHeadRow columns={buckets?.length ?? 0} projectedFrom={edgeAt} {trailing} fixed compareLabel={band} />
                    <tr class="text-[0.65rem] text-muted">{@render figureHeads(`${title} line`)}</tr>
                </thead>
            {/if}
            <tbody>
                <tr>
                    <th class="{label} text-sm font-semibold">
                        {#if help === null}
                            {title}
                        {:else}
                            <span class="inline-flex items-center gap-1">{title}<InfoTip label={title} text={help} placement="bottom-start" /></span>
                        {/if}
                    </th>
                    {@render figures(columns, "font-semibold")}
                </tr>
            </tbody>
        </table>
    </div>
{/snippet}

<div class="flex flex-col gap-4" data-testid="cash-flow-statement">
    <p class="-mb-1 text-xs text-muted">At cost, for {report.from} to {report.to}</p>

    <!-- Interval mode: one sideways scroller, one width, so every block keeps
         the same column edges. Total mode: `contents`, exactly as before. -->
    <HScroll enabled={grid} class="ll-sticky-col" testid="cf-scroller">
        <div
            class={grid ? "flex flex-col gap-4" : "contents"}
            style:min-width={buckets !== null ? statementMinWidth(buckets.length, !versus, versus) : undefined}
        >
            {#each model.boxes as box (box.kind)}
                <!-- `overflow-clip`: see the income statement's boxes. -->
                <section class="overflow-clip rounded-box border border-base-content/10" data-testid="cf-section-{box.kind}">
                    <h3
                        class="bg-base-200 {ACCENT[box.kind].rule} border-b-2 px-4 py-2.5 text-sm font-semibold tracking-wide uppercase {ACCENT[box.kind].text}"
                    >
                        <span class="ll-sticky-title">{box.title}</span>
                    </h3>
                    <div class={grid ? "contents" : "ll-sticky-col overflow-x-auto"}>
                        <table class="table table-sm {grid ? 'table-fixed' : ''}">
                            {@render template()}
                            <thead>
                                <ProjectedHeadRow columns={buckets?.length ?? 0} projectedFrom={edgeAt} {trailing} fixed={grid} compareLabel={band} />
                                <tr class="text-[0.65rem] text-muted">{@render figureHeads(`${box.title} line`)}</tr>
                            </thead>
                            <tbody>
                                {#each box.rows as row (row.key)}
                                    {@render rowCells(row)}
                                {/each}
                            </tbody>
                            <tfoot>
                                <tr class="border-t-2 border-base-content/20 bg-base-200 text-sm font-bold text-base-content">
                                    <th class="{label} font-bold">{box.totalLabel}</th>
                                    {@render figures(box.total, "font-bold")}
                                </tr>
                            </tfoot>
                        </table>
                    </div>
                </section>
            {/each}

            {#if model.exchange !== null}
                {@render ruled("Effect of exchange rates on cash", model.exchange, "cf-exchange")}
            {/if}
            {#each model.scope as line (line.key)}
                {@render ruled(line.title, line.columns, `cf-${line.key}`, line.text)}
            {/each}
            {@render ruled("Net change in cash", model.netChange, "cf-net-change")}

            {#each [model.beginning, model.ending] as block (block.kind)}
                <section
                    class="{grid
                        ? 'overflow-clip'
                        : 'll-sticky-col overflow-x-auto'} rounded-box border border-base-content/20 bg-base-200/40 [--ll-sticky-bg:color-mix(in_oklab,var(--color-base-200)_40%,var(--color-base-100))]"
                    data-testid="cf-cash-{block.kind}"
                >
                    <table class="table table-sm {grid ? 'table-fixed' : ''}">
                        {@render template()}
                        <thead>
                            <ProjectedHeadRow columns={buckets?.length ?? 0} projectedFrom={edgeAt} {trailing} fixed={grid} compareLabel={band} />
                            <tr class="text-[0.65rem] text-muted">{@render figureHeads(block.title)}</tr>
                        </thead>
                        <tbody>
                            <tr class="text-sm">
                                <th class="{label} font-semibold tracking-wide uppercase">{block.title}</th>
                                {@render figures(block.total, "font-semibold", block.kind === "beginning" ? "opening" : "balance")}
                            </tr>
                            {#each block.rows as row (row.key)}
                                {@render rowCells(row, block.kind === "beginning" ? "opening" : "balance")}
                            {/each}
                        </tbody>
                    </table>
                </section>
            {/each}
        </div>
    </HScroll>

    <!-- A footnote, not a warning: it is almost always a posting date putting
         one side of a transaction in the next period, the Total column still
         agrees, and nothing needs fixing. -->
    {#if !report.reconciles && filtered}
        <p class="text-xs text-muted" role="note" data-testid="cf-unreconciled">
            The net change in cash differs from the change in cash balances because some commodities are left out: a transaction can lose one of its sides.
            Include every commodity to see the statement reconcile.
        </p>
    {:else if !report.reconciles}
        <p class="text-xs text-muted" role="note" data-testid="cf-unreconciled">
            In some periods the net change in cash differs from the change in cash balances. A posting date can do this by placing one side of a transaction in
            a different period from the other. The Total column still agrees.
        </p>
    {/if}
</div>
