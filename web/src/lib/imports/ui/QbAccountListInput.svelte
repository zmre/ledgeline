<script lang="ts">
    // QuickBooks' Account List report, given beside the Journal export: an
    // optional second file whose types, detail types and descriptions become
    // the declarations of the accounts the import adds. A plain file button
    // (keyboard reachable, like every button), the engine's own summary of
    // how the list lines up with the export, and Remove.
    import type {QbAccountListFit} from "../importTypes";
    import {accountListSummary} from "../qbJournalModel";

    let {
        fit,
        busy,
        error,
        onFile,
        onRemove,
    }: {
        /** The list held with the stage, or null. */
        fit: QbAccountListFit | null;
        busy: boolean;
        error: string | null;
        onFile: (file: File) => void;
        onRemove: () => void;
    } = $props();

    let input = $state<HTMLInputElement | null>(null);

    function picked(event: Event): void {
        const target = event.currentTarget as HTMLInputElement;
        const file = target.files?.[0];
        if (file !== undefined) onFile(file);
        // The same file can be picked again after a Remove.
        target.value = "";
    }
</script>

<div class="flex flex-col gap-1" data-testid="qb-account-list">
    <span class="text-xs font-semibold">Account List (optional)</span>
    <p class="text-xs text-muted">
        QuickBooks Online: <strong>Reports → Account List → Export to Excel</strong> (or CSV). Its account types, detail types and descriptions are used to declare
        the accounts this import adds.
    </p>
    <div class="flex flex-wrap items-center gap-2">
        <input bind:this={input} type="file" class="hidden" accept=".xlsx,.xls,.ods,.csv" onchange={picked} data-testid="qb-account-list-input" />
        <button type="button" class="btn btn-sm" disabled={busy} onclick={() => input?.click()} data-testid="qb-account-list-pick">
            {#if busy}<span class="loading loading-xs loading-spinner"></span>{/if}
            {fit === null ? "Add Account List…" : "Replace…"}
        </button>
        {#if fit !== null}
            <button type="button" class="btn btn-ghost btn-sm" disabled={busy} onclick={onRemove} data-testid="qb-account-list-remove">Remove</button>
            <span class="text-sm" data-testid="qb-account-list-summary">{accountListSummary(fit)}</span>
        {/if}
    </div>
    {#if fit !== null && fit.missing.length > 0}
        <details class="text-xs" data-testid="qb-account-list-missing">
            <summary class="cursor-pointer">Not in the Account List — their types come from the account number or the postings</summary>
            <ul class="list-inside list-disc font-mono">
                {#each fit.missing as name (name)}<li>{name}</li>{/each}
            </ul>
        </details>
    {/if}
    {#if fit !== null && fit.unused.length > 0}
        <details class="text-xs" data-testid="qb-account-list-unused">
            <summary class="cursor-pointer">In the Account List but not used by this export (not declared)</summary>
            <ul class="list-inside list-disc font-mono">
                {#each fit.unused as name (name)}<li>{name}</li>{/each}
            </ul>
        </details>
    {/if}
    {#if error !== null}
        <span class="text-sm text-error-text" role="alert" data-testid="qb-account-list-error">{error}</span>
    {/if}
</div>
