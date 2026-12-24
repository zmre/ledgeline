<!-- New tracker (`N`): an account, what it counts, its unit and
     an optional goal. Writes the `account` directive (`track:`, `unit:`) and
     the `~` goal; then, if no `commodity` directive declares the unit, asks
     whether to add one. Money trackers need `from:`, set in Accounts.

     The books' own accounts and commodities are offered as you type; any
     other name makes a new one. -->
<script lang="ts">
    import {onMount} from "svelte";
    import Combobox from "#ui/components/Combobox.svelte";
    import {asOptions, matchAccountOptions} from "#ui/ui/comboMatch.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {newTracker} from "../api.js";
    import {newTrackerAccounts} from "../format.js";
    import {cardKey, track} from "../store.svelte.js";
    import {commoditiesOf, matchCommodityOptions} from "../suggest.js";
    import {GOAL_PERIODS, KIND_HINTS, KINDS, type GoalPeriodWord, type TrackerKind} from "../types.js";

    registerKeys({id: "new-tracker", priority: PRIORITY.overlay, modal: true, bindings: []});

    let account = $state("");
    let kind = $state<TrackerKind>("sum");
    let unit = $state("");
    let goalPeriod = $state<GoalPeriodWord>("weekly");
    let goalAmount = $state("");
    let journal = $state(track.list?.journals[0] ?? "");
    let error = $state<string | null>(null);
    let saving = $state(false);

    const journals = $derived(track.list?.journals ?? []);
    /** This journal's accounts, but for those that are trackers already. */
    const accounts = $derived(asOptions(newTrackerAccounts(track.entryData?.accounts ?? [], track.trackers, journal)));
    const commodities = $derived(asOptions(commoditiesOf(track.entryData, journal)));
    const noUnit = $derived(kind === "check");
    const noGoal = $derived(kind === "level");

    onMount(() => {
        if (track.entryData === null) void track.loadEntryData();
    });

    function close(): void {
        track.newOpen = false;
    }

    async function save(): Promise<void> {
        if (account.trim() === "") {
            error = "Name the account, like fitness:run.";
            return;
        }
        saving = true;
        error = null;
        try {
            const made = await newTracker({
                journal: journal || undefined,
                account: account.trim(),
                kind,
                unit: noUnit || unit.trim() === "" ? undefined : unit.trim(),
                goal: noGoal || goalAmount.trim() === "" ? undefined : {period: goalPeriod, amount: goalAmount.trim()},
            });
            close();
            app.say(
                made.goal?.error !== undefined ? `Made ${made.account}, but the goal wasn't written: ${made.goal.error}` : `Made the tracker ${made.account}.`,
                made.goal?.error ? "error" : "info"
            );
            if (made.missingCommodity !== null) track.commodity = {journal: made.journal, unit: made.missingCommodity, near: made.account};
            await track.load();
            track.focused = cardKey(made);
        } catch (e) {
            error = e instanceof Error ? e.message : String(e);
        } finally {
            saving = false;
        }
    }
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="New tracker"
    data-testid="new-tracker"
    use:dismissible={{onDismiss: close, trap: true}}
>
    <form
        class="modal-box flex max-w-lg flex-col gap-3"
        onsubmit={(event) => {
            event.preventDefault();
            void save();
        }}
    >
        <h3 class="text-lg font-semibold">New tracker</h3>
        <div class="flex flex-col gap-1 text-sm">
            Account
            <Combobox
                bind:value={account}
                options={accounts}
                match={matchAccountOptions}
                label="Account"
                placeholder="fitness:bike"
                suggestOnly
                chevron={false}
                autofocus
                testid="new-tracker-account"
            />
        </div>
        <fieldset class="flex flex-col gap-1 text-sm">
            <legend class="mb-1">What it counts</legend>
            {#each KINDS as k (k)}
                <label class="flex items-start gap-2">
                    <input type="radio" class="radio radio-sm" name="kind" value={k} bind:group={kind} data-testid="new-tracker-kind-{k}" />
                    <span><strong>{k}</strong> <span class="text-base-content/70">— {KIND_HINTS[k]}</span></span>
                </label>
            {/each}
        </fieldset>
        {#if !noUnit}
            <div class="flex flex-col gap-1 text-sm">
                Unit <span class="text-xs text-base-content/60">(mi, lb, pts, $ — leave empty for a bare number)</span>
                <div class="w-40">
                    <Combobox bind:value={unit} options={commodities} match={matchCommodityOptions} label="Unit" suggestOnly testid="new-tracker-unit" />
                </div>
            </div>
        {/if}
        {#if !noGoal}
            <div class="flex flex-col gap-1 text-sm">
                Goal <span class="text-xs text-base-content/60">(optional; an hledger budget)</span>
                <div class="flex gap-2">
                    <select class="select w-36 select-sm" aria-label="Goal period" bind:value={goalPeriod}>
                        {#each GOAL_PERIODS as p (p)}<option value={p}>{p}</option>{/each}
                    </select>
                    <input class="input w-28 input-sm" inputmode="decimal" aria-label="Goal amount" bind:value={goalAmount} data-testid="new-tracker-goal" />
                </div>
            </div>
        {/if}
        {#if journals.length > 1}
            <label class="flex flex-col gap-1 text-sm">
                Journal
                <select class="select select-sm" bind:value={journal}>
                    {#each journals as j (j)}<option value={j}>{j}</option>{/each}
                </select>
            </label>
        {/if}
        {#if error !== null}<p class="text-sm text-error" role="alert">{error}</p>{/if}
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control onclick={close}>Cancel</button>
            <button type="submit" class="btn btn-primary btn-sm" data-control disabled={saving} data-testid="new-tracker-save">Make tracker</button>
        </div>
    </form>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={close}></button>
</div>
