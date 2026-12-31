<script lang="ts">
    // Inline status toggle (native engine only): clicking a transaction's
    // cleared/pending indicator CYCLES its status unmarked → pending → cleared →
    // unmarked, committing each step with a surgical PATCH {status} via
    // editing.setStatus (which refetches the journal on success). Mirrors the
    // description/account inline edits: gated by editing.canEdit (a read-only
    // StatusBadge otherwise) and reporting non-conflict failures as a toast.
    // A cycle button has no text draft, so there is no Esc/blur state to manage —
    // Enter/Space activate it natively; the store's 409/refetch handling is unchanged.

    import type {Transaction} from "#lib/domain/types.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {quickEdit} from "./quickEdit.svelte";
    import StatusBadge from "./StatusBadge.svelte";
    // Shared with the table's `s` keybinding, so the click and the keystroke
    // cannot drift into cycling in different orders.
    import {nextStatus} from "./rowModel";

    let {txn, reconciled = false}: {txn: Transaction; reconciled?: boolean} = $props();

    const canEdit = $derived(editing.canEdit && txn.csv === undefined);

    let busy = $state(false);

    async function cycle(): Promise<void> {
        if (!canEdit || busy) return;
        busy = true;
        await quickEdit.saved();
        const result = await editing.setStatus(quickEdit.shown(txn), txn.status, nextStatus(txn.status), reconciled);
        busy = false;
        if (!result.ok && result.failure.kind !== "conflict") editing.reportFailure(result.failure);
    }
</script>

{#if canEdit}
    <button
        type="button"
        class="cursor-pointer disabled:cursor-wait"
        onclick={cycle}
        disabled={busy}
        title="Status: {reconciled ? 'reconciled' : txn.status} · click to cycle"
        aria-label="Cycle status (currently {reconciled ? 'reconciled' : txn.status})"
    >
        <StatusBadge status={txn.status} {reconciled} />
    </button>
{:else}
    <StatusBadge status={txn.status} {reconciled} />
{/if}
