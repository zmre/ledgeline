<!-- One linked account on the Accounts tab: its name and where
     it goes, one line of how the last sync went, and any problem with its fix.
     The name opens the account's drawer. -->
<script lang="ts">
    import {reconcileHref} from "#lib/reconcile/href.js";
    import type {ProblemEffect} from "../problemAction";
    import {accountLine} from "../statusLine";
    import {syncStore} from "../syncStore.svelte";
    import type {WireLinkedAccount} from "../types";
    import ProblemNotice from "./ProblemNotice.svelte";

    let {
        account,
        now,
        connected,
        elsewhere = false,
        notHere = false,
        onOpen,
        onEffect,
    }: {
        account: WireLinkedAccount;
        now: number;
        /** Its connection exists on this computer — a problem's re-sync can only target one that does. */
        connected: boolean;
        /** Its connection syncs on another computer: this one has no history of its own to show. */
        elsewhere?: boolean;
        /** Its connection isn't set up on this device (someone else syncs it): no history, nothing to fix here. */
        notHere?: boolean;
        onOpen: (key: string) => void;
        onEffect: (effect: ProblemEffect) => void;
    } = $props();

    // Held rows included: "2 transactions need a look" with its Review is the
    // warning that makes the header's sync icon amber, so it shows where it is.
    const problems = $derived(notHere ? [] : account.problems.filter((p) => p.severity !== "info"));
    /** The line says the books and the bank disagree: reconciling is how to find where. */
    const differs = $derived(!notHere && !elsewhere && account.enabled && account.ledgerBalance !== null && account.balanceDiff !== null);
    const line = $derived(notHere ? "Not set up on this device" : elsewhere ? "Synced on another computer" : accountLine(account, now));
</script>

<li class="flex flex-col gap-1 border-b border-base-content/5 px-3 py-2 last:border-b-0" data-testid="sync-linked-row" data-key={account.key}>
    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
        <button type="button" class="link font-medium link-hover" onclick={() => onOpen(account.key)}>{account.label}</button>
        <span class="truncate font-mono text-xs text-muted">→ {account.journalAccount}</span>
    </div>
    <div class="flex flex-wrap items-baseline gap-x-2 text-xs">
        <span class="text-muted" data-testid="sync-linked-line">{line}</span>
        {#if differs}
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
            <a class="link" href={reconcileHref({account: account.journalAccount})} data-testid="sync-reconcile">Find out why</a>
        {/if}
    </div>
    {#each problems as problem, i (i)}
        <ProblemNotice {problem} scope={{connectionId: connected ? account.connectionId : null, accountKey: account.key}} {onEffect} busy={syncStore.running} />
    {/each}
</li>
