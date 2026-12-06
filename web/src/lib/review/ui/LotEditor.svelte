<script lang="ts">
    // A posting amount's lot (plan 55 WP6): its acquisition date, label and
    // cost basis, each optional, under the posting row it belongs to.
    //
    // - On a buy or an opening balance it describes the new lot: "bought on
    //   2024-03-01 for $50 each". Left blank, the date is the entry's own.
    // - On a sale it can name the lot sold. "Pick a held lot" lists the lots
    //   the account held the day before the entry (`/api/holdings/lots`);
    //   choosing one fills the three parts in. Blank lets the reduction method
    //   choose.
    // - Split adds another posting of the same holding below, for a second
    //   lot (an opening balance bought at two prices).
    //
    // The engine writes the lot in the least syntax that holds it (D9): a
    // lot that says no more than a `lots:` tag already implies goes back to a
    // plain `@`, a hand-written lot left unchanged keeps its spelling.
    //
    // Every control is a plain field in tab order; `L` on the card opens this
    // and puts the caret in the date.
    import {decToInput, type LotForm} from "#lib/api/editMapping.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {formatDec, type Dec} from "#lib/domain/money.js";
    import {decodeHoldingsLots} from "#lib/api/lotsDecode.js";
    import {dayBefore, saleCandidates, type HeldLot} from "#lib/holdings/lots.js";
    import {DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import DateInput from "#ui/components/DateInput.svelte";
    import CommodityInput from "./CommodityInput.svelte";

    let {
        lot = $bindable(),
        at,
        account,
        commodity,
        sale,
        date,
        commodities,
        defaultCommodity,
        disabled = false,
        onSplit,
        onRemove,
    }: {
        lot: LotForm;
        /** The posting's row, 0-based. */
        at: number;
        account: string;
        commodity: string;
        /** The posting's amount is negative: offer the held lots to pick from. */
        sale: boolean;
        /** The entry's date, for the lots held before it. */
        date: string;
        commodities: readonly string[];
        defaultCommodity: string;
        disabled?: boolean;
        onSplit: () => void;
        onRemove: () => void;
    } = $props();

    let held = $state<HeldLot[] | null>(null);
    let heldError = $state<string | null>(null);
    let heldFor = "";

    /** The account's lots of this commodity on the day before the entry, fetched the first time the picker is opened. */
    async function loadHeld(): Promise<void> {
        const key = `${account}\u0000${commodity}\u0000${date}`;
        if (heldFor === key || settings.serverUrl === null || account.trim() === "" || !/^\d{4}-\d{2}-\d{2}$/.test(date)) return;
        heldFor = key;
        heldError = null;
        try {
            const lots = decodeHoldingsLots(await new LedgelineApi(settings.serverUrl).holdingsLots({asOf: dayBefore(date), accounts: account.trim()}));
            held = saleCandidates(lots.lots, account.trim(), commodity.trim());
        } catch (error) {
            heldFor = "";
            held = null;
            heldError = error instanceof Error ? error.message : String(error);
        }
    }

    const plain = (qty: Dec): string => formatDec(qty, {...DEFAULT_AMOUNT_STYLE, precision: Math.min(qty.p, 10)});
    const optionText = (lot: HeldLot): string =>
        `${lot.date}${lot.label === null ? "" : ` "${lot.label}"`} · ${plain(lot.units)} ${lot.commodity} @ ${lot.costCommodity}${plain(lot.unitCost)}`;

    function pick(event: Event): void {
        const value = (event.currentTarget as HTMLSelectElement).value;
        const chosen = value === "" ? undefined : held?.[Number(value)];
        if (chosen === undefined) return;
        lot = {date: chosen.date, label: chosen.label ?? "", cost: decToInput(chosen.unitCost), costCommodity: chosen.costCommodity, total: false};
        (event.currentTarget as HTMLSelectElement).value = "";
    }
</script>

<div class="mr-14 ml-8 flex flex-col gap-1" data-review-field="lot-{at}" data-testid="review-lot">
    <div class="flex flex-wrap items-center gap-1.5">
        <span class="w-8 shrink-0 font-mono text-xs text-muted" title="The lot this posting {sale ? 'sells from' : 'adds'}">lot</span>
        <DateInput
            bind:value={lot.date}
            size="xs"
            class="w-36"
            aria-label="Lot date for posting {at + 1}"
            title="When the lot was acquired. Blank: the entry's own date."
            data-review-focus
            {disabled}
        />
        <input
            type="text"
            class="input w-28 input-xs"
            bind:value={lot.label}
            placeholder="label"
            aria-label="Lot label for posting {at + 1}"
            autocomplete="off"
            {disabled}
        />
        <div class="input w-40 gap-1 font-mono tabular-nums input-xs">
            <CommodityInput
                bind:value={lot.costCommodity}
                {commodities}
                label="Lot cost commodity for posting {at + 1}"
                placeholder={defaultCommodity}
                {disabled}
            />
            <input
                type="text"
                inputmode="decimal"
                class="min-w-0 grow text-right"
                bind:value={lot.cost}
                placeholder={lot.total ? "total cost" : "cost each"}
                aria-label="Lot {lot.total ? 'total cost' : 'cost per unit'} for posting {at + 1}"
                autocomplete="off"
                {disabled}
            />
        </div>
        {#if sale}
            <select
                class="select w-44 select-xs"
                aria-label="Pick a held lot for posting {at + 1}"
                onfocus={() => void loadHeld()}
                onpointerdown={() => void loadHeld()}
                onchange={pick}
                {disabled}
                data-testid="review-lot-pick"
            >
                <option value="">{held === null ? "Pick a held lot…" : held.length === 0 ? "No lots held" : "Pick a held lot…"}</option>
                {#each held ?? [] as candidate, index (candidate.lotAccount)}
                    <option value={String(index)}>{optionText(candidate)}</option>
                {/each}
            </select>
        {/if}
        <button
            type="button"
            class="btn btn-ghost btn-xs"
            title="Another posting of {commodity || 'this holding'}, for a second lot"
            onclick={onSplit}
            {disabled}
        >
            Split
        </button>
        <button
            type="button"
            class="btn btn-ghost btn-xs"
            aria-label="Remove the lot on posting {at + 1}"
            title="Write no lot on this posting"
            onclick={onRemove}
            {disabled}
        >
            Remove
        </button>
    </div>
    {#if heldError !== null}
        <p class="text-xs text-error-text" role="alert">Couldn't list the held lots: {heldError}</p>
    {:else}
        <p class="text-[0.7rem] text-muted">
            {sale ? "Blank: the reduction method picks the lot." : "Blank date: the entry's date."} Ledgeline writes only what the lot needs.
        </p>
    {/if}
</div>
