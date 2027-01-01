<script lang="ts">
    // Step two: what does the statement say? Its last day and its balance, on
    // one line, with last time's beside them. What the bank or the books suggest
    // is offered as a button that says where it came from; nothing is filled in
    // unseen. On a card the balance is what is owed, typed as it is printed.
    import {amountInputProblem, decToInput, markFor, parseAmountInput} from "#lib/api/editMapping.js";
    import type {Dec} from "#lib/domain/money.js";
    import {shortDay} from "#lib/format/dates.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {syncStore} from "#lib/sync/syncStore.svelte.js";
    import DateInput from "#ui/components/DateInput.svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {untrack} from "svelte";
    import {bankBalanceOf} from "../bank";
    import {accounts} from "../accounts.svelte";
    import {reconcileHref} from "../href";
    import {sheet} from "../sheet.svelte";
    import {startingPoint} from "../tally";
    import type {Session} from "../types";
    import {accountName, asPrinted, longDay, moneyOf, periodInline, plural} from "../words";
    import {removeStatement} from "../wire";
    import {goto} from "$app/navigation";
    import {editing} from "#lib/stores/editing.svelte.js";

    let {session, canFinish, onLeave}: {session: Session; canFinish: boolean; onLeave: () => void} = $props();

    const today = localToday();
    const money = $derived(moneyOf(session.commodity, journal.reportStyles));
    const mark = $derived(markFor(session.commodity));

    let date = $state(untrack(() => session.date));
    const stated = untrack(() => (sheet.statement === null ? "" : decToInput(sheet.statement, mark)));
    let balance = $state(stated);
    let problem = $state<string | null>(null);
    let balanceInput = $state<HTMLInputElement | null>(null);

    $effect(() => balanceInput?.focus());
    $effect(() => holdUnsaved({what: "the statement’s balance", dirty: () => balance !== stated}));

    const bank = $derived(bankBalanceOf(syncStore.status?.accounts ?? [], session.account, session.commodity, journal.dominantCommodity));
    /** Not offered when it is what is already typed. */
    const bankOffer = $derived(
        bank !== null && bank.date > (session.previous?.date ?? "") ? {date: bank.date, statement: asPrinted(bank.amount, session.owed)} : null
    );
    const start = $derived(sheet.reopen === null ? startingPoint(session) : null);

    /** Why `date` can't be a statement's last day, or null. */
    function dateProblem(): string | null {
        if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) return "Which day does the statement end on?";
        const now = localToday();
        return date > now ? `${longDay(date, now)} hasn't come yet, so no statement can end on it. Check the date.` : null;
    }

    function changeDate(): void {
        problem = date === "" ? null : dateProblem();
        if (date !== "" && problem === null) void sheet.look(date);
    }

    function useBank(offer: {date: string; statement: Dec}): void {
        date = offer.date;
        balance = decToInput(offer.statement, mark);
        problem = null;
        void sheet.look(offer.date);
        balanceInput?.focus();
    }

    function submit(event: SubmitEvent): void {
        event.preventDefault();
        const typed = parseAmountInput(balance.replace(session.commodity, ""), mark);
        problem = dateProblem() ?? (typed === null ? (amountInputProblem(balance, mark) ?? "What balance does the statement end with?") : null);
        if (problem === null && typed !== null) void sheet.begin(date, typed);
    }

    /** The statement says the same as the books: start from there, with those entries ticked. */
    function startHere(): void {
        if (start !== null) void sheet.begin(session.date, start.statement, start.ids);
    }

    /** Escape: back to the ticks when there are some to go back to, else out. */
    function escape(): void {
        if (sheet.statement === null) onLeave();
        else void sheet.keepStatement();
    }

    registerKeys({
        id: "reconcile-statement",
        priority: PRIORITY.widget,
        bindings: [{keys: "Escape", label: "Back", group: "Reconcile", fields: true, run: escape}],
    });

    // --- The last one, once more ----------------------------------------------

    /** The newest finished statement, which can be done again or taken back. */
    const last = $derived(sheet.reopen === null && canFinish ? (accounts.find(session.account, session.commodity)?.reconciled ?? null) : null);
    let taking = $state(false);

    async function takeBack(date: string): Promise<void> {
        taking = false;
        const result = await editing.write((api) => removeStatement(api, session.account, session.commodity, date));
        if (!result.ok) editing.reportFailure(result.failure);
    }
</script>

<form class="flex flex-col gap-4 rounded-box border border-base-300 bg-base-200/40 p-4 sm:p-6" onsubmit={submit} data-testid="statement-form">
    <div class="flex flex-col gap-1">
        <h2 class="text-lg font-semibold">What does the statement say?</h2>
        {#if session.previous !== null}
            <p class="text-sm text-muted" data-testid="statement-previous">
                Last time: {shortDay(session.previous.date, today)}{session.previous.statement === null ? "" : `, ${money(session.previous.statement)}`}
            </p>
        {/if}
    </div>
    <div class="flex flex-wrap items-end gap-x-4 gap-y-3">
        <label class="flex flex-col gap-1">
            <span class="text-sm">Statement ends on</span>
            <DateInput bind:value={date} class="w-44" onchange={changeDate} aria-label="Statement ends on" data-testid="statement-date" />
        </label>
        <label class="flex flex-col gap-1">
            <span class="text-sm">{session.owed ? "What you owe" : "Balance on it"}</span>
            <span class={["input w-48 font-mono tabular-nums input-sm", problem !== null && "input-error"]}>
                <span class="text-muted">{session.commodity}</span>
                <input
                    bind:this={balanceInput}
                    bind:value={balance}
                    type="text"
                    inputmode="decimal"
                    autocomplete="off"
                    class="grow text-right"
                    aria-label={session.owed ? "What you owe" : "Balance on the statement"}
                    aria-invalid={problem !== null}
                    aria-describedby={problem === null ? undefined : "statement-problem"}
                    data-testid="statement-balance"
                />
            </span>
        </label>
        <button type="submit" class="btn btn-primary btn-sm" disabled={sheet.loading} data-testid="statement-begin">
            {#if sheet.loading}<span class="loading loading-xs loading-spinner"></span>{/if}
            Start ticking <kbd class="font-sans opacity-80" aria-hidden="true">↵</kbd>
        </button>
    </div>
    {#if problem !== null}<p id="statement-problem" class="text-sm text-error-text" role="alert">{problem}</p>{/if}
    {#if sheet.error !== null}<p class="text-sm text-error-text" role="alert">{sheet.error}</p>{/if}
    {#if sheet.notice !== null}<p class="text-sm" role="status" data-testid="statement-notice">{sheet.notice}</p>{/if}

    {#if start !== null}
        <!-- Nobody should have to tick years of old entries: one question starts the account from where its books already are. -->
        <div class="flex flex-col gap-3 rounded-box border border-primary/40 bg-base-100 p-4" data-testid="starting-point">
            <p class="max-w-prose text-sm">
                This is {accountName(session.account)}'s first statement, so pick one you trust.
                {start.which === "cleared" ? "The entries you have marked cleared" : "All your entries"} through {longDay(session.date, today)} come to
                <strong class="font-mono tabular-nums">{money(start.statement)}</strong>. Is that what the statement says?
            </p>
            <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
                <button type="button" class="btn btn-sm" disabled={sheet.loading} onclick={startHere} data-testid="starting-point-yes">
                    Yes, start from there
                </button>
                <span class="text-xs text-muted">{plural(start.ids.length, "entry", "entries")}. If not, type what it says above.</span>
            </div>
        </div>
    {/if}
    {#if bankOffer !== null}
        <div class="flex flex-wrap items-center gap-x-3 gap-y-2 text-sm" data-testid="bank-offer">
            <span>
                Your bank said {money(bankOffer.statement)} on {shortDay(bankOffer.date, today)}
                <span class="text-muted">(from bank sync, not a statement)</span>
            </span>
            <button type="button" class="btn btn-xs" onclick={() => useBank(bankOffer)}>Use it</button>
        </div>
    {/if}
    {#if last !== null}
        {@const name = periodInline(last.date, today)}
        <div class="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-base-300 pt-3 text-sm text-muted" data-testid="statement-last">
            {#if taking}
                <span class="text-base-content">
                    Forget that {name} was reconciled? Its entries stay cleared, and wait to be ticked again.
                </span>
                <button type="button" class="btn btn-warning btn-xs" onclick={() => void takeBack(last.date)}>Take it back</button>
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => (taking = false)}>Keep it</button>
            {:else}
                <span>Something wrong with {name}?</span>
                <!-- eslint-disable svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
                <button
                    type="button"
                    class="btn btn-ghost btn-xs"
                    onclick={() => void goto(reconcileHref({account: session.account, commodity: session.commodity, date: last.date, reopen: true}))}
                >
                    Do it again
                </button>
                <!-- eslint-enable svelte/no-navigation-without-resolve -->
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => (taking = true)}>Take it back</button>
            {/if}
        </div>
    {/if}
</form>
