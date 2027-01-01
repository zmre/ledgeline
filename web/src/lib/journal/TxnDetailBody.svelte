<script lang="ts">
    // A transaction, read-only and whole: date, status and description, the
    // comment, the "Tags:" line, then every posting with its full account,
    // amount and comment. The body of the journal card's detail sheet,
    // and of a settlement card's "Details", where
    // `highlight` marks the posting the card matched so it stands out among
    // the transaction's others. Comments show their free text only: the tags
    // they carry are already on the "Tags:" line.
    import {commentFreeText} from "#lib/api/editMapping.js";
    import {isReadTag} from "#lib/domain/comments.js";
    import {formatAmount} from "#lib/domain/money.js";
    import type {Posting, Transaction, TxnStatus} from "#lib/domain/types.js";
    import {DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
    import {lotNote} from "./legs";
    import {csvNote} from "./rowModel";
    import StatusBadge from "./StatusBadge.svelte";

    let {
        txn,
        reconciled = false,
        note = null,
        highlight = null,
        compact = false,
    }: {
        txn: Transaction;
        /** On a statement that agreed with the books. */
        reconciled?: boolean;
        /** A line under the heading, e.g. a transfer's two accounts or a rejection. */
        note?: string | null;
        /** The posting (index into `txn.postings`) to mark, or null. */
        highlight?: number | null;
        /** Inside a card: the description is a line of text, not the sheet's heading. */
        compact?: boolean;
    } = $props();

    const STATUS_LABEL: Record<TxnStatus, string> = {cleared: "Cleared", pending: "Pending", unmarked: "Unmarked"};

    const tagText = (tags: [string, string][]): string => tags.map(([name, value]) => (value === "" ? name : `${name}:${value}`)).join(", ");
    const amountText = (posting: Posting): string => (posting.amounts.length === 0 ? "—" : posting.amounts.map((amount) => formatAmount(amount)).join(", "));
    const origin = $derived(csvNote(txn));
    const readTags = $derived(txn.tags.filter(([name, value]) => isReadTag(name, value)));
    const txnComment = $derived(commentFreeText(txn.comment));
    const negative = (posting: Posting): boolean => posting.amounts.length > 0 && posting.amounts.every((amount) => amount.qty.m < 0n);
    /** A commodity's style, from the transaction's own amounts (a lot's cost carries none). */
    const styleOf = $derived.by(() => {
        const styles = new Map(txn.postings.flatMap((posting) => posting.amounts.map((amount) => [amount.commodity, amount.style] as const)));
        return (commodity: string) => styles.get(commodity) ?? DEFAULT_AMOUNT_STYLE;
    });
</script>

<div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm text-muted">
    <span class="font-mono whitespace-nowrap tabular-nums" data-testid="detail-date">{txn.date}</span>
    {#if txn.date2 !== undefined}<span class="font-mono text-xs" title="Secondary date">={txn.date2}</span>{/if}
    <StatusBadge status={txn.status} {reconciled} />
    <span>{reconciled ? "Reconciled" : STATUS_LABEL[txn.status]}</span>
    {#if txn.code !== ""}<span class="font-mono text-xs">({txn.code})</span>{/if}
</div>
{#if compact}
    <p class="mt-1 font-semibold [overflow-wrap:anywhere]" data-testid="detail-description">{txn.description || "(no description)"}</p>
{:else}
    <h2 class="mt-1 text-lg font-semibold [overflow-wrap:anywhere]" data-testid="detail-description">{txn.description || "(no description)"}</h2>
{/if}
{#if note !== null}<p class="mt-1 text-sm [overflow-wrap:anywhere] text-muted">{note}</p>{/if}
{#if origin !== null}<p class="mt-1 text-sm [overflow-wrap:anywhere] text-muted" data-testid="detail-csv">{origin}</p>{/if}
{#if txnComment !== ""}
    <p class="mt-2 text-sm [overflow-wrap:anywhere] whitespace-pre-wrap text-muted" data-testid="detail-comment">{txnComment}</p>
{/if}
{#if readTags.length > 0}
    <p class="mt-2 text-sm [overflow-wrap:anywhere] text-muted" data-testid="detail-tags">Tags: {tagText(readTags)}</p>
{/if}
<ul class="mt-3 flex flex-col divide-y divide-base-300 rounded-box border border-base-300" data-testid="detail-postings">
    {#each txn.postings as posting, index (index)}
        {@const postingComment = commentFreeText(posting.comment)}
        {@const lot = lotNote(posting, styleOf)}
        {@const lotGenerated = posting.lot?.generated === true}
        <li
            class={["flex min-w-0 flex-col gap-0.5 px-3 py-2", highlight === index && "border-l-4 border-l-primary bg-primary/10"]}
            aria-current={highlight === index ? "true" : undefined}
            data-highlighted={highlight === index ? "" : undefined}
        >
            <div class="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3">
                <span class={["min-w-0 font-medium [overflow-wrap:anywhere]", lotGenerated && "italic"]}>
                    {posting.account}
                    {#if posting.generated !== undefined}
                        <span class="badge border-dashed badge-ghost badge-sm font-normal italic" title="Added by = {posting.generated.query}">auto</span>
                    {/if}
                </span>
                <span
                    class={[
                        "ml-auto shrink-0 text-right font-mono text-sm tabular-nums",
                        negative(posting) && "text-error-text",
                        (posting.elided || lotGenerated) && "text-muted italic",
                    ]}
                    title={posting.elided
                        ? posting.balanceAssertion !== undefined
                            ? "Not written in the file: a balance assignment, the amount that brings the account to the asserted balance"
                            : "Not written in the file: the amount that balances the transaction"
                        : lotGenerated
                          ? "Not written in the file: hledger 2's lot tracking infers it on every read"
                          : undefined}
                >
                    {amountText(posting)}
                </span>
            </div>
            {#if lot !== ""}
                <span class="font-mono text-xs [overflow-wrap:anywhere] text-muted" data-testid="detail-posting-lot">{lot}</span>
            {/if}
            {#if postingComment !== ""}
                <span class="text-xs [overflow-wrap:anywhere] whitespace-pre-wrap text-muted" data-testid="detail-posting-comment">{postingComment}</span>
            {/if}
        </li>
    {/each}
</ul>
