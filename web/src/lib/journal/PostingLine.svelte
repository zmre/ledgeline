<script lang="ts">
    // One drawn row of an expanded transaction (plan 52 D1, D4–D6): a posting
    // line's first row (its own status and date, its note under Description,
    // its account under Accounts, its first amount), or a further amount of
    // the same posting (D5: a leg with two commodities takes two rows).
    //
    // It is a `<tr>` of its own, a sibling of the transaction's header row in
    // the same `<tbody>`, as an expanded transfer's halves are: one row per
    // `h-7` line keeps every row exactly the height lineGeometry.ts laid the
    // window out with. It carries `data-slot` (a click puts the cursor on its
    // transaction) but not `data-txn` or `aria-current`: there is no cursor
    // on a posting line (D14), and the header row speaks for the transaction.
    //
    // Nothing here is editable inline (D15): a posting line's account is one
    // of many, and the editor (`e`, Enter) is where a multi-leg entry changes.
    import {openAutoRule} from "#lib/autoRules/openRule.js";
    import {accountMatches} from "#lib/domain/accounts.js";
    import type {ColumnConfig} from "#lib/stores/settings.svelte.js";
    import type {AmountCell, LegRow} from "./legs";
    import StatusBadge from "./StatusBadge.svelte";

    let {
        row,
        label,
        columns,
        debitCredit = false,
        pinned = null,
        at,
        lineClass = "",
        shadow = "none",
        last = false,
    }: {
        row: LegRow;
        /** The account as drawn: shortened at the transaction's one depth (D4). The full name is the tooltip. */
        label: string;
        columns: ColumnConfig;
        /** Two amount columns, Debit then Credit (D6), instead of one signed Amount. */
        debitCredit?: boolean;
        /** The pinned running balance's account (plan 36): a line in its subtree is marked ▸; Change and Balance stay on the header. */
        pinned?: string | null;
        /** The transaction's display slot, so a click cursors it. */
        at?: number;
        /** The band's background (D12): alternate, cursor or pulse. */
        lineClass?: string;
        /** The band's left rule and review stripe (`rowShadow`), on the first cell as the header has it. */
        shadow?: string;
        /** The band's last row keeps the table's hairline below it. */
        last?: boolean;
    } = $props();

    // A balance assignment (`acct  = $0`) is elided too: its amount is the one
    // that brings the account to the asserted balance.
    const ELIDED_TITLE = "Not written in the file: the amount that balances the transaction, or that a balance assignment sets";
    const LOT_TITLE = "Not written in the file: hledger 2's lot tracking infers it on every read";

    const line = $derived(row.line);
    const touches = $derived(pinned !== null && accountMatches(pinned, line.account));
    const open = $derived(line.virtual === "virtual" ? "(" : line.virtual === "balancedVirtual" ? "[" : "");
    const close = $derived(line.virtual === "virtual" ? ")" : line.virtual === "balancedVirtual" ? "]" : "");
    const autoTitle = $derived(line.generated === null ? "" : `Added by = ${line.generated.query} — open the rule`);
</script>

{#snippet amountCell(cell: AmountCell | null, testid: string)}
    <td class="py-0 text-right font-mono text-sm whitespace-nowrap tabular-nums" data-testid={testid}>
        {#if cell !== null}
            <span
                class={[cell.elided && "italic", cell.muted && "text-muted"]}
                title={cell.elided
                    ? line.lotGenerated
                        ? LOT_TITLE
                        : ELIDED_TITLE
                    : cell.muted
                      ? "Unbalanced virtual posting: outside the balance"
                      : undefined}
                data-elided={cell.elided ? "" : undefined}
            >
                {cell.text}
            </span>
        {/if}
    </td>
{/snippet}

<tr
    class={["h-7 text-sm [&>td]:py-0 [&>td:first-child]:[box-shadow:var(--row-shadow)]", !last && "[&>td]:border-b-0", lineClass]}
    style:--row-shadow={shadow}
    data-slot={at}
    data-posting-line={line.postingIndexes.join(",")}
    data-testid="posting-line"
>
    {#if columns.date}
        <td class="font-mono text-xs whitespace-nowrap text-muted" data-testid="posting-date">{row.first && line.date !== null ? line.date : ""}</td>
    {/if}
    {#if columns.status}
        <td data-testid="posting-status">
            {#if row.first && line.status !== null}<StatusBadge status={line.status} />{/if}
        </td>
    {/if}
    {#if columns.description}
        <td class="max-w-0">
            {#if row.first && line.note !== ""}
                <div class="truncate pl-4 text-xs text-muted" title={line.noteTitle} data-testid="posting-note">{line.note}</div>
            {/if}
        </td>
    {/if}
    {#if columns.accounts}
        <td class="max-w-0">
            {#if row.first}
                <div
                    class={["flex min-w-0 items-center gap-1 pl-4 text-xs", touches ? "font-medium text-base-content" : "text-base-content/80"]}
                    data-testid="posting-account"
                >
                    {#if touches}<span class="shrink-0" aria-label="In {pinned}" data-testid="posting-pinned">▸</span>{/if}
                    <!-- The brackets hug the name (no gap): `(budget:food)`, as written. -->
                    <span class="flex min-w-0">
                        {#if open !== ""}<span class="shrink-0 text-muted" aria-hidden="true">{open}</span>{/if}<span
                            class={["truncate text-left", (line.generated !== null || line.lotGenerated) && "italic"]}
                            dir="rtl"
                            title={line.account}
                        >
                            {#if label === line.account}<bdi>{line.account}</bdi>{:else}<span class="sr-only">{line.account}</span><bdi aria-hidden="true">
                                    {label}
                                </bdi>{/if}
                        </span>{#if close !== ""}<span class="shrink-0 text-muted" aria-hidden="true">{close}</span>{/if}
                    </span>
                    {#if line.generated !== null}
                        {@const rule = line.generated.rule}
                        <button
                            type="button"
                            class="badge shrink-0 cursor-pointer border-dashed badge-ghost badge-xs font-normal text-muted italic hover:badge-outline"
                            title={autoTitle}
                            aria-label={autoTitle}
                            data-testid="posting-auto"
                            onclick={() => void openAutoRule(rule)}
                        >
                            auto
                        </button>
                    {/if}
                    {#if line.lotGenerated}
                        <span
                            class="badge shrink-0 border-dashed badge-ghost badge-xs font-normal text-muted italic"
                            title={LOT_TITLE}
                            data-testid="posting-lot-inferred"
                        >
                            inferred
                        </span>
                    {/if}
                </div>
            {/if}
        </td>
    {/if}
    {#if columns.amount}
        {#if row.amount === null}
            <td class="py-0"></td>
            {#if debitCredit}<td class="py-0"></td>{/if}
        {:else if row.amount.kind === "debitCredit"}
            {@render amountCell(row.amount.debit, "posting-debit")}
            {@render amountCell(row.amount.credit, "posting-credit")}
        {:else}
            {@render amountCell(row.amount.cell, "posting-amount")}
            {#if debitCredit}<td class="py-0"></td>{/if}
        {/if}
    {/if}
    {#if pinned !== null}
        <td></td>
        <td></td>
    {/if}
</tr>
