<!-- Money: only the groups that apply to the account's type. Income statement
     for revenue and expenses; Balance sheet and Cash flow for assets,
     liabilities and equity; Holdings for non-cash assets; then Roles. A tag
     that doesn't apply still shows in Advanced and is kept on save. -->
<script lang="ts">
    import DateInput from "#ui/components/DateInput.svelte";
    import {CLEARING_TAG, getTag, inheritedTag, KPI_BY_MAIN, mainOf, setTag, specFor, type SpecialTagOption} from "../model";
    import type {MainType} from "../types";
    import {fieldId, problemFor, type SheetContext} from "./sheet";

    let {ctx}: {ctx: SheetContext} = $props();

    const main = $derived<MainType | null>(ctx.type.code === null ? null : mainOf(ctx.type.code));
    const own = (key: string): string => getTag(ctx.form, key) ?? "";
    const inherited = (key: string) => inheritedTag(ctx.name, key, ctx.declared);
    const set = (key: string, value: string): void => ctx.setForm(setTag(ctx.form, key, value));

    /** The options a closed tag offers here: `kpi` filtered by type, others in full. */
    function optionsFor(key: string): readonly SpecialTagOption[] {
        if (key === "kpi") return main === null ? [] : KPI_BY_MAIN[main];
        return specFor(key)?.options ?? [];
    }

    function labelOf(key: string, value: string): string {
        return specFor(key)?.options?.find((o) => o.value === value)?.label ?? value;
    }

    const clearingOwn = $derived(getTag(ctx.form, CLEARING_TAG) !== null);
    const clearingFrom = $derived(inherited(CLEARING_TAG)?.from ?? null);
    const closedFrom = $derived(inherited("closed"));
</script>

{#snippet closedField(key: string, help = "", ghost = "")}
    {@const spec = specFor(key)}
    {@const from = inherited(key)}
    <div class="flex flex-col gap-1">
        <label class="flex items-center gap-2 text-xs" for={fieldId(ctx.name, key)}>
            <span class="font-medium">{spec?.label}</span><code class="text-muted">{key}:</code>
        </label>
        <select
            id={fieldId(ctx.name, key)}
            class="select-bordered select w-full select-sm {from !== null && own(key) === '' ? 'italic' : ''}"
            value={optionsFor(key).some((o) => o.value === own(key)) ? own(key) : ""}
            disabled={ctx.disabled}
            onchange={(event) => set(key, event.currentTarget.value)}
        >
            <option value="">{from !== null ? `${labelOf(key, from.value)} (inherited)` : ghost !== "" ? ghost : "Not set"}</option>
            {#each optionsFor(key) as option (option.value)}
                <option value={option.value}>{option.label}</option>
            {/each}
        </select>
        {#if from !== null && own(key) === ""}
            <p class="text-xs text-muted">Inherited from <code>{from.from}</code>: {labelOf(key, from.value)}. Set it here to override.</p>
        {/if}
        {#if help !== ""}<p class="text-xs text-muted">{help}</p>{/if}
        {#if problemFor(ctx, key)}<p class="text-xs text-error-text">{problemFor(ctx, key)}</p>{/if}
    </div>
{/snippet}

{#snippet freeField(key: string, placeholder: string, help = "")}
    {@const spec = specFor(key)}
    {@const from = inherited(key)}
    <div class="flex flex-col gap-1">
        <label class="flex items-center gap-2 text-xs" for={fieldId(ctx.name, key)}>
            <span class="font-medium">{spec?.label}</span><code class="text-muted">{key}:</code>
        </label>
        <input
            id={fieldId(ctx.name, key)}
            type="text"
            class="input-bordered input w-full input-sm"
            placeholder={from !== null ? from.value : placeholder}
            list={spec?.suggestions ? `${fieldId(ctx.name, key)}-list` : undefined}
            value={own(key)}
            disabled={ctx.disabled}
            oninput={(event) => set(key, event.currentTarget.value)}
        />
        {#if spec?.suggestions}
            <datalist id={`${fieldId(ctx.name, key)}-list`}>
                {#each spec.suggestions as suggestion (suggestion)}<option value={suggestion}></option>{/each}
            </datalist>
        {/if}
        {#if from !== null && own(key) === ""}<p class="text-xs text-muted">Inherited from <code>{from.from}</code>. Type here to override.</p>{/if}
        {#if help !== ""}<p class="text-xs text-muted">{help}</p>{/if}
        {#if problemFor(ctx, key)}<p class="text-xs text-error-text">{problemFor(ctx, key)}</p>{/if}
    </div>
{/snippet}

{#snippet group(title: string, help: string)}
    <legend class="text-sm font-semibold">{title}</legend>
    {#if help !== ""}<p class="text-xs text-muted">{help}</p>{/if}
{/snippet}

<div class="flex flex-col gap-4" data-testid="accounts-money">
    {#if main === null}
        <p class="text-sm text-muted">
            No money type, so no statement places this account. Set a type in Basics to place it on the balance sheet or the income statement.
        </p>
    {:else}
        {#if main === "R" || main === "X"}
            <fieldset class="flex flex-col gap-2">
                {@render group("Income statement", "Which box and line of the P&L this account lands in.")}
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    {@render closedField("issection")}
                    {@render freeField("isgroup", "Your own label", "Accounts with the same label share a line.")}
                </div>
            </fieldset>
        {:else}
            <fieldset class="flex flex-col gap-2">
                {@render group("Balance sheet", "The line this balance prints under, and whether it is short or long term.")}
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    {@render freeField("bsgroup", "e.g. Accounts receivable")}
                    {@render closedField("bsterm")}
                </div>
            </fieldset>
            <fieldset class="flex flex-col gap-2">
                {@render group("Cash flow", "Unset, it follows the account's type and term.")}
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    {@render closedField("cfsection", "", ctx.type.code === "C" ? "Cash (from type: C)" : "")}
                    {@render freeField("cfgroup", "Your own label")}
                </div>
            </fieldset>
        {/if}
        {#if main === "A" && ctx.type.code !== "C"}
            <fieldset class="flex flex-col gap-2">
                {@render group("Holdings", "Where the balance shows in Holdings, and what it represents.")}
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    {@render closedField("holdings")}
                    {@render closedField("valuation")}
                </div>
            </fieldset>
        {/if}
    {/if}

    <fieldset class="flex flex-col gap-2">
        {@render group("Roles", "")}
        <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {#if main !== null && KPI_BY_MAIN[main].length > 0}
                {@render closedField(
                    "kpi",
                    main === "A" || main === "L"
                        ? "Receivable and payable feed aging, customer balances and the recognition helpers."
                        : "Feeds startup metrics on Insights. Changes no statement."
                )}
            {/if}
            <div class="flex flex-col gap-1" data-testid="accounts-clearing">
                <span class="flex items-center gap-2 text-xs"><span class="font-medium">Clearing account</span><code class="text-muted">clearing:</code></span>
                <label class="flex items-center gap-2 text-sm">
                    {#if clearingFrom !== null && !clearingOwn}
                        <input type="checkbox" class="checkbox checkbox-sm" checked disabled data-testid="accounts-clearing-box" />
                    {:else}
                        <input
                            type="checkbox"
                            class="checkbox checkbox-sm"
                            checked={clearingOwn}
                            disabled={ctx.disabled}
                            onchange={(event) =>
                                ctx.setForm(
                                    setTag(
                                        ctx.form,
                                        CLEARING_TAG,
                                        event.currentTarget.checked ? (ctx.base?.tags.find((t) => t.name === CLEARING_TAG)?.value ?? "") : null
                                    )
                                )}
                            data-testid="accounts-clearing-box"
                        />
                    {/if}
                    <span>Transfers between my own accounts pass through it</span>
                </label>
                {#if clearingFrom !== null}
                    <p class="text-xs text-muted" data-testid="accounts-clearing-inherited">Inherited from <code>{clearingFrom}</code>.</p>
                {/if}
                <p class="text-xs text-muted">Find Matches pairs the two halves here. Subaccounts inherit it.</p>
            </div>
            <div class="flex flex-col gap-1">
                <label class="flex items-center gap-2 text-xs" for={fieldId(ctx.name, "closed")}>
                    <span class="font-medium">Closed</span><code class="text-muted">closed:</code>
                </label>
                <DateInput
                    id={fieldId(ctx.name, "closed")}
                    value={own("closed")}
                    disabled={ctx.disabled}
                    class="w-full"
                    oninput={(event) => set("closed", event.currentTarget.value)}
                    data-testid="accounts-closed"
                />
                {#if closedFrom !== null && own("closed") === ""}<p class="text-xs text-muted">
                        Inherited from <code>{closedFrom.from}</code>: closed {closedFrom.value}.
                    </p>{/if}
                <p class="text-xs text-muted">After this date it is hidden from account pickers, and a later posting gets a warning in Problems.</p>
                {#if problemFor(ctx, "closed")}<p class="text-xs text-error-text">{problemFor(ctx, "closed")}</p>{/if}
            </div>
        </div>
    </fieldset>

    {#if ctx.bankLink !== null}
        <div class="flex flex-col gap-1 rounded-box bg-base-200 p-2 text-xs" data-testid="accounts-bank-link">
            <div>
                <span class="font-medium">Bank link</span>
                {ctx.bankLink.provider} · {ctx.bankLink.label}{#if ctx.bankLink.last !== ""}&nbsp;· synced {ctx.bankLink.last}{/if}
            </div>
            <span class="text-muted">Set up in {ctx.bankLinkWhere}. Stored in ledgeline.toml, not in this line.</span>
        </div>
    {/if}
</div>
