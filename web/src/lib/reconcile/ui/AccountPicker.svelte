<script lang="ts">
    // Step one: which account? Banks and cards first, most in need first, each
    // saying where it stands: reconciled through when, how much is new since,
    // and what the bank says now. `j`/`k` and Enter, or a click.
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {syncStore} from "#lib/sync/syncStore.svelte.js";
    import {shortDay} from "#lib/format/dates.js";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {accounts, inNeed} from "../accounts.svelte";
    import {bankBalanceOf} from "../bank";
    import {reconcileHref} from "../href";
    import type {ReconcileAccount} from "../types";
    import {accountName, asPrinted, moneyOf, plural} from "../words";

    const today = localToday();
    let showAll = $state(false);

    const keyOf = (entry: ReconcileAccount): string => `${entry.account} ${entry.commodity}`;
    const main = $derived(accounts.list.filter((entry) => entry.kind !== "other"));
    const others = $derived(accounts.list.filter((entry) => entry.kind === "other"));
    /** With no bank or card declared, the others are all there is to show. */
    const shown = $derived(showAll || main.length === 0 ? [...main, ...others] : main);
    const needing = $derived(main.filter(inNeed).length);
    /** Two accounts that end in the same word are told apart by their whole names, which are shown anyway; the title is short. */
    const cursor = listCursor(() => shown, keyOf);
    let list = $state<HTMLElement | null>(null);

    const href = (entry: ReconcileAccount): string => reconcileHref({account: entry.account, commodity: entry.commodity, changed: entry.changed});

    function open(entry: ReconcileAccount | null): void {
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query
        if (entry !== null) void goto(href(entry));
    }

    function move(delta: number): void {
        cursor.move(delta);
        list?.querySelectorAll<HTMLElement>("[data-account]")[cursor.index]?.scrollIntoView({block: "nearest"});
    }

    registerKeys({
        id: "reconcile-accounts",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next account", group: "Reconcile", run: () => move(1)},
            {keys: "k", label: "Previous account", group: "Reconcile", run: () => move(-1)},
            {keys: "ArrowDown", label: "Next account", group: "Reconcile", help: false, run: () => move(1)},
            {keys: "ArrowUp", label: "Previous account", group: "Reconcile", help: false, run: () => move(-1)},
            {
                keys: "Enter",
                label: "Open the account",
                group: "Reconcile",
                run: () => {
                    if (!activateFocused()) open(cursor.item ?? shown[0] ?? null);
                },
            },
            {
                keys: "a",
                label: "Show all accounts, or only banks and cards",
                group: "Reconcile",
                enabled: () => others.length > 0,
                run: () => (showAll = !showAll),
            },
        ],
    });

    function standing(entry: ReconcileAccount): string {
        const since = entry.entriesSince === 0 ? "nothing new since" : `${plural(entry.entriesSince, "entry", "entries")} since`;
        if (entry.reconciled === null)
            return entry.entriesSince === 0 ? "Never reconciled" : `Never reconciled · ${plural(entry.entriesSince, "entry", "entries")}`;
        return `Reconciled through ${shortDay(entry.reconciled.date, today)} · ${since}`;
    }

    function bankSays(entry: ReconcileAccount): string | null {
        const bank = bankBalanceOf(syncStore.status?.accounts ?? [], entry.account, entry.commodity, journal.dominantCommodity);
        if (bank === null) return null;
        return `Bank says ${moneyOf(entry.commodity, journal.reportStyles)(asPrinted(bank.amount, entry.owed))} on ${shortDay(bank.date, today)}`;
    }
</script>

{#if accounts.data === null}
    {#if accounts.error !== null}
        <div role="alert" class="alert alert-error">
            <span>{accounts.error}</span>
            <button type="button" class="btn btn-sm" onclick={() => void accounts.load()}>Try again</button>
        </div>
    {:else}
        <div class="flex flex-col gap-2" aria-busy="true" aria-label="Loading accounts">
            {#each [1, 2, 3] as row (row)}<div class="h-20 skeleton rounded-box opacity-40"></div>{/each}
        </div>
    {/if}
{:else if shown.length === 0}
    <div class="flex flex-col items-start gap-3 rounded-box border border-base-300 p-6" data-testid="reconcile-no-accounts">
        <h2 class="font-semibold">No bank or card accounts yet</h2>
        <p class="max-w-prose text-sm text-base-content/80">
            Reconciling checks an account against its statement. Ledgeline needs to know which of your accounts are banks and cards: say so in Settings, and
            they show up here.
        </p>
        <a class="btn btn-primary btn-sm" href="{resolve('/settings')}?tab=accounts">Set account types</a>
    </div>
{:else}
    <p class="text-sm text-base-content/80">
        {#if needing === 0 && main.length > 0}
            Everything is up to date. Come back when the next statement arrives.
        {:else}
            Have the statement in front of you, on paper or on screen, and pick its account.
        {/if}
    </p>
    <ul class="flex flex-col divide-y divide-base-300 overflow-hidden rounded-box border border-base-300" bind:this={list} data-testid="reconcile-accounts">
        {#each shown as entry, i (keyOf(entry))}
            {@const bank = bankSays(entry)}
            <li>
                <!-- eslint-disable svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
                <a
                    href={href(entry)}
                    class={[
                        "flex items-center gap-3 px-4 py-3 transition-colors hover:bg-base-200 focus-visible:-outline-offset-2",
                        cursor.index === i && "bg-primary/10 shadow-[inset_3px_0_0_0_var(--color-primary)]",
                    ]}
                    aria-current={cursor.index === i ? "true" : undefined}
                    data-account={entry.account}
                    onfocus={() => cursor.to(i)}
                >
                    <span class="flex min-w-0 grow flex-col gap-0.5">
                        <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
                            <span class="text-base font-semibold">{accountName(entry.account)}</span>
                            {#if entry.changed}
                                <span class="badge badge-sm badge-warning">Changed since</span>
                            {/if}
                            {#if entry.draft !== null}
                                <span class="badge badge-sm badge-info">In progress · {plural(entry.draft.ticked, "tick")}</span>
                            {/if}
                        </span>
                        <span class="truncate text-xs text-muted" title={entry.account}>{entry.account}</span>
                        <span class="text-sm text-base-content/80">{standing(entry)}</span>
                        {#if bank !== null}<span class="text-sm text-base-content/80">
                                {bank} <span class="text-xs text-muted">(from bank sync)</span>
                            </span>{/if}
                    </span>
                    <span class="flex shrink-0 flex-col items-end">
                        <span class="font-mono text-base tabular-nums">
                            {moneyOf(entry.commodity, journal.reportStyles)(asPrinted(entry.balance, entry.owed))}
                        </span>
                        <span class="text-xs text-muted">{entry.owed ? "owed now" : "now"}</span>
                    </span>
                    <svg viewBox="0 0 24 24" class="size-4 shrink-0 text-muted" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                        <path d="m9 6 6 6-6 6" stroke-linecap="round" stroke-linejoin="round" />
                    </svg>
                </a>
                <!-- eslint-enable svelte/no-navigation-without-resolve -->
            </li>
        {/each}
    </ul>
    {#if others.length > 0 && main.length > 0}
        <button
            type="button"
            class="btn self-start btn-ghost btn-sm"
            aria-expanded={showAll}
            onclick={() => (showAll = !showAll)}
            data-testid="reconcile-show-all"
        >
            {showAll ? "Only banks and cards" : `Show all (${others.length} more)`} <kbd class="kbd kbd-xs">a</kbd>
        </button>
    {/if}
{/if}
