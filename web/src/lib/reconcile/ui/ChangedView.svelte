<script lang="ts">
    // A finished statement that no longer matches its entries. It says by how
    // much, shows the entries it could be, newcomers first, and offers three
    // ways to put it right. When none stands out it says that too: there is no
    // old copy to compare with. With no account named it shows every one's.
    import {tick} from "svelte";
    import {goto} from "$app/navigation";
    import {classify} from "#lib/api/editFailure.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {shortDay} from "#lib/format/dates.js";
    import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
    import type {Dec} from "#lib/domain/money.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {accounts} from "../accounts.svelte";
    import {reconcileHref} from "../href";
    import type {ChangedPeriod, LikelyCause} from "../types";
    import {accountName, asPrinted, longDay, moneyOf, periodName, size} from "../words";
    import {absorbChange, fetchChanged} from "../wire";

    let {account, commodity, canFinish, onLeave}: {account?: string; commodity?: string; canFinish: boolean; onLeave: () => void} = $props();

    const today = localToday();
    const known = (period: ChangedPeriod) => accounts.find(period.account, period.commodity);
    const money = (period: ChangedPeriod, quantity: Dec): string => moneyOf(period.commodity, journal.reportStyles)(quantity);

    let periods = $state.raw<ChangedPeriod[] | null>(null);
    /** The generation of the books `periods` was read from. */
    let readAt = $state<string | null>(null);
    let error = $state<string | null>(null);
    let busy = $state(false);
    let root = $state<HTMLElement | null>(null);

    // Read again whenever the books change: putting one entry right may be all of it.
    $effect(() => {
        const url = settings.serverUrl;
        const generation = journal.generation;
        if (url === null || generation === null) return;
        let stale = false;
        fetchChanged(new LedgelineApi(url), account, commodity).then(
            (answer) => {
                if (stale) return;
                periods = answer;
                readAt = generation;
                error = null;
            },
            (cause: unknown) => {
                if (!stale) error = classify(cause).message;
            }
        );
        return () => {
            stale = true;
        };
    });

    interface Suspect {
        period: ChangedPeriod;
        cause: LikelyCause;
    }
    const suspects = $derived((periods ?? []).flatMap((period) => period.likely.map((cause): Suspect => ({period, cause}))));
    const periodKey = (period: ChangedPeriod): string => `${period.account} ${period.commodity} ${period.date}`;
    const keyOf = ({period, cause}: Suspect): string => `${periodKey(period)} ${cause.index}`;
    const cursor = listCursor(() => suspects, keyOf);
    const at = $derived(Math.max(0, cursor.index));
    const canEdit = $derived(canFinish && editing.canEdit);
    const isNewest = (period: ChangedPeriod): boolean => known(period)?.reconciled?.date === period.date;

    function move(delta: number): void {
        if (cursor.index === -1) cursor.to(delta > 0 ? 1 : 0);
        else cursor.move(delta);
        void tick().then(() => root?.querySelectorAll<HTMLElement>("[data-cause]")[at]?.scrollIntoView({block: "nearest"}));
    }

    async function act(run: () => Promise<{ok: boolean} | {ok: false; failure: Parameters<typeof editing.reportFailure>[0]}>): Promise<void> {
        // Until the list is read again it shows entries as they were: one just
        // deleted is still on it, and its double may have its place.
        if (busy || editing.busy || readAt !== journal.generation) return;
        busy = true;
        const result = await run();
        busy = false;
        if (!result.ok && "failure" in result) editing.reportFailure(result.failure);
    }

    const remove = ({cause}: Suspect): Promise<void> => act(() => editing.remove(cause));

    const setAside = ({cause}: Suspect): Promise<void> => {
        const {index, fingerprint} = cause;
        if (fingerprint === null) return Promise.resolve();
        return act(() => editing.write((api) => absorbChange(api, {entries: [{index, fingerprint}]})));
    };

    function reopen(period: ChangedPeriod | undefined): void {
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query
        if (period !== undefined) void goto(reconcileHref({account: period.account, commodity: period.commodity, date: period.date, reopen: true}));
    }

    const newest = $derived(periods?.find(isNewest));
    const withSuspect = (run: (suspect: Suspect) => void) => () => {
        const suspect = suspects[at];
        if (suspect !== undefined) run(suspect);
    };

    registerKeys({
        id: "reconcile-changed",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next entry", group: "Reconcile", enabled: () => suspects.length > 0, run: () => move(1)},
            {keys: "k", label: "Previous entry", group: "Reconcile", enabled: () => suspects.length > 0, run: () => move(-1)},
            {
                keys: "Enter",
                label: "Open the entry",
                group: "Reconcile",
                run: () => {
                    if (!activateFocused() && canEdit) withSuspect(({cause}) => txnModal.openEdit(cause.index))();
                },
            },
            {
                keys: "x",
                label: "It's a duplicate: delete it",
                group: "Reconcile",
                enabled: () => canEdit && suspects.length > 0,
                once: true,
                run: withSuspect((suspect) => void remove(suspect)),
            },
            {
                keys: "w",
                label: "It wasn't on that statement",
                group: "Reconcile",
                enabled: () => canEdit && suspects.length > 0,
                once: true,
                run: withSuspect((suspect) => void setAside(suspect)),
            },
            {keys: "r", label: "Reopen the statement", group: "Reconcile", enabled: () => canFinish && newest !== undefined, run: () => reopen(newest)},
            {keys: "Escape", label: "Back to the accounts", group: "Reconcile", run: onLeave},
        ],
    });

    function why({cause}: Suspect): string {
        const like = cause.likeIndex === null ? null : suspects.find((other) => other.cause.index === cause.likeIndex)?.cause.date;
        const notes = [
            cause.likeIndex === null ? null : `Looks like another entry${like === null || like === undefined ? "" : ` on ${shortDay(like, today)}`}`,
            cause.uncleared ? "Never marked cleared" : null,
            cause.whole ? "Exactly what it is off by" : null,
        ].filter((note) => note !== null);
        return notes.join(" · ");
    }
</script>

<div class="flex flex-col gap-4" bind:this={root} data-testid="reconcile-changed">
    {#if error !== null}
        <p class="alert text-sm alert-error" role="alert">{error}</p>
    {:else if periods === null}
        <div class="h-32 skeleton rounded-box opacity-40" aria-busy="true" aria-label="Loading what changed"></div>
    {:else if periods.length === 0}
        <div class="flex flex-col items-start gap-3 rounded-box border border-success p-6" data-testid="reconcile-changed-none">
            <h2 class="font-semibold">{account === undefined ? "Every statement matches again." : `Every ${accountName(account)} statement matches again.`}</h2>
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
            <a class="btn btn-primary btn-sm" href={reconcileHref({account, commodity})}>
                {account === undefined ? "Pick an account" : "Go on to the next statement"}
            </a>
        </div>
    {:else}
        {#each periods as period (periodKey(period))}
            {@const name = periodName(period.date, today)}
            <section class="flex flex-col gap-3 rounded-box border border-warning p-4 sm:p-6" data-testid="changed-period">
                <div class="flex flex-col gap-1">
                    <h2 class="text-lg font-semibold">{longDay(period.date, today)} no longer matches your {accountName(period.account)} statement.</h2>
                    <p class="text-sm">It's off by {money(period, size(period.off))} since you reconciled it.</p>
                </div>
                {#if period.likely.length > 0}
                    <p class="text-sm text-base-content/80">It could be {period.likely.length === 1 ? "this" : "one of these"}:</p>
                    <ul class="flex flex-col divide-y divide-base-300 rounded-box border border-base-300">
                        {#each period.likely as cause (cause.index)}
                            {@const suspect = {period, cause}}
                            {@const position = suspects.findIndex((other) => keyOf(other) === keyOf(suspect))}
                            <li
                                class={["flex flex-col gap-2 p-3", position === at && "bg-primary/10 shadow-[inset_3px_0_0_0_var(--color-primary)]"]}
                                data-cause={cause.index}
                                aria-current={position === at ? "true" : undefined}
                            >
                                <div class="flex items-baseline gap-3 text-sm">
                                    <span class="w-14 shrink-0 text-muted tabular-nums">{shortDay(cause.date, today)}</span>
                                    <span class="min-w-0 grow break-words">{cause.description || "(no description)"}</span>
                                    <span class="font-mono tabular-nums">{money(period, asPrinted(cause.quantity, known(period)?.owed ?? false))}</span>
                                </div>
                                {#if why(suspect) !== ""}<p class="text-xs text-muted">{why(suspect)}</p>{/if}
                                {#if canEdit}
                                    <div class="flex flex-wrap gap-2">
                                        <button type="button" class="btn btn-xs" disabled={busy} onclick={() => (cursor.to(position), void setAside(suspect))}>
                                            It wasn't on that statement <kbd class="kbd kbd-xs">w</kbd>
                                        </button>
                                        <button type="button" class="btn btn-xs" disabled={busy} onclick={() => (cursor.to(position), void remove(suspect))}>
                                            It's a duplicate, delete it <kbd class="kbd kbd-xs">x</kbd>
                                        </button>
                                        <button
                                            type="button"
                                            class="btn btn-ghost btn-xs"
                                            onclick={() => (cursor.to(position), txnModal.openEdit(cause.index))}
                                        >
                                            Open it <kbd class="kbd kbd-xs">↵</kbd>
                                        </button>
                                    </div>
                                {/if}
                            </li>
                        {/each}
                    </ul>
                {:else}
                    <p class="max-w-prose text-sm text-base-content/80">
                        Nothing stands out. An entry from that statement was changed or deleted since, and there is no copy of how it was, so it can't be named
                        here.
                    </p>
                {/if}
                {#if canFinish && isNewest(period)}
                    <div class="flex flex-wrap items-center gap-3 text-sm">
                        <button type="button" class="btn btn-sm" onclick={() => reopen(period)}>
                            Reopen {name.replace(/^The /, "the ")} <kbd class="kbd kbd-xs">r</kbd>
                        </button>
                        <span class="text-muted">Go through it again with the paper. Nothing changes until you finish.</span>
                    </div>
                {:else if canFinish}
                    <p class="text-sm text-muted">You have reconciled later statements since, so this one can't be reopened until those are taken back.</p>
                {/if}
            </section>
        {/each}
    {/if}
</div>
