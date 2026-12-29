<!-- One `= QUERY` auto-posting rule, edited as a form.

     "When a posting to MATCH ACCOUNT is projected, add these postings below
     it": each a percentage of the matched amount or a fixed amount, plus a
     counter-account that takes the balance. The engine turns the form into
     the `=` block (`auto_form::render`): a forecast-only query on the account
     (anchored to it, unless the rule was written to match the name anywhere), the
     counter as the opposite multiplier, and every sign inferred from the
     accounts' types — so the user types POSITIVE figures meaning "this account
     grows by". The one-line preview under the form says what that comes to.

     Reusable on purpose: it edits a bare `AutoRuleForm` and knows nothing of
     any store. The Projections table hosts one per scenario rule (`scope`
     "forecast": the rule fires on projected transactions, and the engine
     always writes it forecast-only); Settings › Automatic postings hosts one
     per journal rule (`scope` "journal": it fires on recorded transactions,
     and a checkbox says whether stock hledger should limit it to forecasts).
     The host owns persistence and is told of every committed edit through
     `onChange`.

     Edits mutate `form` in place (it is the host's `$state`), and `onChange`
     fires on COMMIT — a change event, an account chosen — never per keystroke,
     the same rhythm as the projections table's own cells, and never for passing
     through a field unchanged. -->
<script lang="ts">
    import {decToInput, parseAmountInput} from "#lib/api/editMapping.js";
    import type {AmountStyle} from "#lib/domain/types.js";
    import {untrack} from "svelte";
    import {SvelteMap} from "svelte/reactivity";
    import AccountInput from "#ui/components/AccountInput.svelte";
    import {blankPosting, ruleFormNeedsCounter, rulePreview, ruleFormToWire, type AutoRuleForm, type AutoRuleFormPosting, type RuleAmount} from "./ruleForm";

    let {
        form,
        accountNames,
        name,
        commodity,
        sample = null,
        styles,
        scope = "forecast",
        onChange,
    }: {
        /** The rule being edited. Mutated in place. */
        form: AutoRuleForm;
        accountNames: string[];
        /** The rule's accessible name ("rule 2"), unique on the page: every field's label is built from it. */
        name: string;
        /** The commodity a new fixed amount opens in. */
        commodity: string;
        /** A typical amount on the matched account, for the preview; null when the host knows none. */
        sample?: RuleAmount | null;
        styles: ReadonlyMap<string, AmountStyle>;
        /** Which transactions the rule is edited for: a scenario's projected ones, or the main journal's. */
        scope?: "forecast" | "journal";
        /** Called after every committed edit. */
        onChange: () => void;
    } = $props();

    /** Open while there are extra terms, or once the user asks for them. */
    let advanced = $state(false);
    const showAdvanced = $derived(advanced || form.extraQuery.trim() !== "");

    /** The text of a number box the user left unreadable, per posting, so the box keeps it and says so. */
    const invalid = new SvelteMap<AutoRuleFormPosting, string>();
    /** A commodity typed before its posting's number, per posting. */
    const pendingCommodity = new SvelteMap<AutoRuleFormPosting, string>();

    /** The commodity a fixed posting is in, or will be once it has a number. */
    const commodityOf = (posting: AutoRuleFormPosting): string => posting.amount?.commodity ?? pendingCommodity.get(posting) ?? commodity;

    const preview = $derived(rulePreview(form, sample, styles));
    /** hledger stops reading at the first transaction an unbalanced rule fires on. */
    const needsCounter = $derived(ruleFormNeedsCounter(form));

    const written = (): string => JSON.stringify(ruleFormToWire(form));
    /** The form as the host last had it. */
    let told = "";
    $effect.pre(() => {
        void form;
        told = untrack(written);
    });

    function changed(): void {
        onChange();
        // After: the host may settle the form further (a scenario's rule becomes forecast-only).
        told = written();
    }

    /** An account field also commits when it is only left: that is no edit, and must not have the rule rewritten. */
    function accountCommitted(): void {
        if (written() !== told) changed();
    }

    function matchSubtreeOnly(): void {
        form.matchAnywhere = false;
        changed();
    }

    function setKind(posting: AutoRuleFormPosting, kind: "percent" | "fixed"): void {
        if (posting.kind === kind) return;
        posting.kind = kind;
        // The other mode's number means something else; start this one empty.
        posting.percent = null;
        posting.amount = null;
        invalid.delete(posting);
        changed();
    }

    function setNumber(posting: AutoRuleFormPosting, text: string): void {
        const parsed = parseAmountInput(text);
        if (parsed === null && text.trim() !== "") {
            invalid.set(posting, text);
            return;
        }
        invalid.delete(posting);
        if (posting.kind === "percent") {
            posting.percent = parsed;
        } else {
            posting.amount = parsed === null ? null : {commodity: commodityOf(posting), quantity: parsed, precision: parsed.p};
        }
        changed();
    }

    function setCommodity(posting: AutoRuleFormPosting, text: string): void {
        if (posting.amount === null) {
            pendingCommodity.set(posting, text.trim());
            return;
        }
        posting.amount.commodity = text.trim();
        changed();
    }

    function addPosting(): void {
        form.postings.push(blankPosting());
        changed();
    }

    function dropPosting(at: number): void {
        form.postings.splice(at, 1);
        changed();
    }

    function numberText(posting: AutoRuleFormPosting): string {
        const unread = invalid.get(posting);
        if (unread !== undefined) return unread;
        if (posting.kind === "percent") return posting.percent === null ? "" : decToInput(posting.percent);
        return posting.amount === null ? "" : decToInput(posting.amount.quantity);
    }
</script>

<div class="flex flex-col gap-2 text-xs" data-testid="auto-rule-editor">
    <div class="flex flex-wrap items-center gap-2">
        <span class="text-muted">When a posting to {form.matchAnywhere ? "an account with" : ""}</span>
        <div class="w-64">
            <AccountInput
                bind:value={form.matchAccount}
                {accountNames}
                size="xs"
                label="Matched account for {name}"
                placeholder="account"
                onCommit={accountCommitted}
            />
        </div>
        <span class="text-muted">{form.matchAnywhere ? "in its name" : "or one of its subaccounts"} is {scope === "journal" ? "posted" : "projected"}</span>
        {#if form.matchAnywhere}
            <button
                type="button"
                class="btn btn-ghost btn-xs"
                title="The rule's query is a plain word, which hledger looks for anywhere in an account's name: revenue:sales also matches revenue:sales-tax."
                onclick={matchSubtreeOnly}
            >
                Match only this account and its subaccounts
            </button>
        {/if}
        {#if scope === "journal"}
            <label
                class="flex items-center gap-1 text-muted"
                title="Adds tag:_generated-transaction to the query, so stock hledger applies the rule only to `--forecast` transactions. Ledgeline forecasts nothing in the main journal, so such a rule never fires here."
            >
                <input
                    type="checkbox"
                    class="checkbox checkbox-xs"
                    bind:checked={form.forecastOnly}
                    aria-label="Forecast transactions only for {name}"
                    onchange={changed}
                />
                forecasts only
            </label>
        {:else if form.forecastOnly}
            <span
                class="badge badge-ghost badge-xs"
                title="The rule is written with tag:_generated-transaction, so `hledger --auto` applies it to forecast transactions only, as Ledgeline does, even if your main journal includes this file."
            >
                forecasts only
            </span>
        {/if}
        {#if !showAdvanced}
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (advanced = true)}>+ query terms</button>
        {/if}
    </div>
    {#if showAdvanced}
        <label class="flex items-center gap-2">
            <span class="text-muted" title="hledger query terms, such as desc:acme or amt:>1000, combined with the account as hledger combines them">
                and also
            </span>
            <input
                type="text"
                class="input w-full max-w-md font-mono input-xs"
                placeholder="desc:acme amt:>1000"
                bind:value={form.extraQuery}
                aria-label="Extra query terms for {name}"
                onchange={changed}
            />
        </label>
    {/if}

    <table class="table w-auto table-xs">
        <thead>
            <tr>
                <th class="w-64">Add a posting to</th>
                <th class="w-36">Of</th>
                <th class="w-40">Amount</th>
                <th class="w-8"><span class="sr-only">Remove</span></th>
            </tr>
        </thead>
        <tbody>
            {#each form.postings as posting, at (at)}
                <tr data-testid="auto-rule-posting">
                    <td>
                        <AccountInput
                            bind:value={posting.account}
                            {accountNames}
                            size="xs"
                            label="Account for posting {at + 1} of {name}"
                            placeholder="account"
                            onCommit={accountCommitted}
                        />
                    </td>
                    <td>
                        <select
                            class="select w-full select-xs"
                            value={posting.kind}
                            aria-label="Amount kind for posting {at + 1} of {name}"
                            onchange={(e) => setKind(posting, e.currentTarget.value === "fixed" ? "fixed" : "percent")}
                        >
                            <option value="percent">% of matched</option>
                            <option value="fixed">fixed amount</option>
                        </select>
                    </td>
                    <td>
                        <label class="input flex items-center gap-1 input-xs" class:input-error={invalid.has(posting)}>
                            {#if posting.kind === "fixed"}
                                <input
                                    type="text"
                                    class="w-10 text-muted"
                                    value={commodityOf(posting)}
                                    aria-label="Commodity for posting {at + 1} of {name}"
                                    onchange={(e) => setCommodity(posting, e.currentTarget.value)}
                                />
                            {/if}
                            <input
                                type="text"
                                inputmode="decimal"
                                class="w-full grow"
                                placeholder={posting.kind === "percent" ? "3.5" : "0.00"}
                                value={numberText(posting)}
                                aria-label="{posting.kind === 'percent' ? 'Percent' : 'Amount'} for posting {at + 1} of {name}"
                                aria-invalid={invalid.has(posting)}
                                onchange={(e) => setNumber(posting, e.currentTarget.value)}
                            />
                            {#if posting.kind === "percent"}
                                <span class="text-muted">%</span>
                            {/if}
                        </label>
                    </td>
                    <td>
                        {#if form.postings.length > 1}
                            <button
                                type="button"
                                class="btn btn-ghost text-error-text btn-xs"
                                aria-label="Remove posting {at + 1} of {name}"
                                onclick={() => dropPosting(at)}
                            >
                                ✕
                            </button>
                        {/if}
                    </td>
                </tr>
            {/each}
        </tbody>
    </table>
    <div class="flex flex-wrap items-center gap-2">
        <button type="button" class="btn btn-ghost btn-xs" onclick={addPosting}>+ Add a posting</button>
        <span
            class="text-muted"
            title="Takes the opposite of the postings above, so each firing balances. Leave it empty only when the postings balance by themselves."
        >
            balanced against
        </span>
        <div class="w-64">
            <AccountInput
                bind:value={() => form.counter ?? "", (next) => (form.counter = next.trim() === "" ? null : next)}
                {accountNames}
                size="xs"
                label="Counter-account for {name}"
                placeholder="none"
                onCommit={accountCommitted}
            />
        </div>
        <input type="text" class="input w-56 input-xs" placeholder="comment" bind:value={form.comment} aria-label="Comment for {name}" onchange={changed} />
    </div>
    {#if needsCounter}
        <p class="text-warning" data-testid="auto-rule-needs-counter">
            Choose the account this rule is balanced against. A posting with nothing to balance it leaves every matched transaction unbalanced, and hledger then
            refuses the {scope === "journal" ? "whole journal" : "scenario"} under <code>--auto</code>.
        </p>
    {/if}
    {#if preview !== null}
        <p class="text-muted" data-testid="auto-rule-preview">{preview}</p>
    {/if}
</div>
