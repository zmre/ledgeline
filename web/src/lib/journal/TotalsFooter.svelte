<script lang="ts">
    // Journal footer: filtered transaction count and active period label
    // on the left; the right-aligned "Visible Journal Total" on the right — the
    // most used commodity's net (income − expenses) of the filtered view, from the
    // engine's journal summary (`visibleNet`, crates/ledgeline-core/src/view/
    // series.rs). Expenses read negative, revenue positive, and equal refunds
    // offset, so filtering by e.g. a store shows the net spent there.
    //
    // While the table draws Debit and Credit columns, a second block totals
    // them per commodity (`debitCredit`): "Debits · Credits", plus the net when
    // they differ, labelled with the accounts counted when the filter narrows
    // them.
    import type {Snippet} from "svelte";
    import {formatAmount} from "#lib/domain/money.js";
    import type {Amount} from "#lib/domain/types.js";
    import type {DebitCreditFooter} from "./debitCreditFooter";

    let {
        count,
        period,
        total,
        noun = "transaction",
        hiddenRecognition = 0,
        debitCredit = null,
        actions,
    }: {
        count: number;
        period: string;
        total: Amount[];
        /** What `count` counts: "row" once a transfer pair is collapsed into one. */
        noun?: "transaction" | "row";
        /** Posted recognition entries the chip hides from the rows but every figure still counts. */
        hiddenRecognition?: number;
        /** The debit and credit totals, or null when the Debit and Credit columns are not drawn. */
        debitCredit?: DebitCreditFooter | null;
        /** Footer controls beside the count (the journal's exports). */
        actions?: Snippet;
    } = $props();
</script>

<footer class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 rounded-box bg-base-200 px-4 py-2">
    <div class="flex flex-wrap items-center gap-3 text-sm text-muted">
        <span class="whitespace-nowrap"><span class="font-medium text-base-content">{count}</span> {count === 1 ? noun : `${noun}s`}</span>
        <span class="whitespace-nowrap">{period}</span>
        {#if hiddenRecognition > 0}
            <span class="whitespace-nowrap" data-testid="footer-recognition-hidden">
                incl. {hiddenRecognition} hidden recognition {hiddenRecognition === 1 ? "entry" : "entries"}
            </span>
        {/if}
        {@render actions?.()}
    </div>
    {#if debitCredit !== null}
        <div class="flex flex-wrap items-baseline justify-end gap-x-2 text-sm" data-testid="footer-debit-credit">
            <span class="max-w-80 truncate text-muted" title={debitCredit.label}>{debitCredit.label}</span>
            <span class="text-right font-mono tabular-nums">
                {#each debitCredit.lines as line (line.commodity)}
                    <span class="block whitespace-nowrap" data-testid="footer-debit-credit-line">
                        <span class="font-sans text-muted">Debits</span>
                        {formatAmount(line.debit)}
                        <span class="font-sans text-muted">· Credits</span>
                        {formatAmount(line.credit)}
                        {#if line.net !== null}
                            <span class="font-sans text-muted">· Net {line.net.side}</span>
                            <span data-testid="footer-debit-credit-net">{formatAmount(line.net.amount)}</span>
                        {/if}
                    </span>
                {/each}
            </span>
        </div>
    {/if}
    <div class="ml-auto flex flex-wrap items-baseline justify-end gap-x-2 text-sm">
        <span class="whitespace-nowrap text-muted">Visible Journal Total</span>
        <span class="text-right font-mono font-semibold tabular-nums">
            {#each total as amount (amount.commodity)}
                <span class={["block whitespace-nowrap", amount.qty.m < 0n && "text-error-text"]}>{formatAmount(amount)}</span>
            {:else}
                <span class="block text-muted">&mdash;</span>
            {/each}
        </span>
    </div>
</footer>
