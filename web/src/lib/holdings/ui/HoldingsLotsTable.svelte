<!-- The holdings per-lot view (`L` toggles it, as in
     hledger-ui): one row per lot held on the scope's date, from
     `/api/holdings/lots`. Columns: Account, Symbol, Acquired (the lot's date
     and label), Units, Cost each, Cost, Value, Unrealized, and Realized (what
     disposals from the lot have made so far). Value and Unrealized are in the
     lot's own currency (its holding's, as the Stocks tab shows it); a lot
     bought in another currency shows its cost in that one under Cost, at the
     rate on its date. Below it, the gains realised per account and commodity. Same keys as the holdings table: j/k (arrows) move,
     Enter opens the journal on the lot's account, `T` tracks the cursor
     lot's commodity. Below `md` the account rides under the symbol. -->
<script lang="ts">
    import {formatAmount, toNumber, type Dec} from "#lib/domain/money.js";
    import {signClass} from "#lib/format/sign.js";
    import type {HeldLot, HoldingsLots} from "#lib/holdings/lots.js";
    import {sortedRealised} from "#lib/holdings/lots.js";
    import {openFromReport} from "#lib/journal/openJournal.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import type {AmountStyle} from "#lib/domain/types.js";
    import {EM_DASH, formatShares} from "./view";

    let {
        report,
        styleOf,
        onTrack,
    }: {
        report: HoldingsLots;
        /** A commodity's display style (the journal's report styles). */
        styleOf: (commodity: string) => AmountStyle;
        /** `T` on a lot: track (or re-method) its commodity. */
        onTrack?: (commodity: string) => void;
    } = $props();

    const money = (commodity: string, qty: Dec): string => formatAmount({commodity, qty, style: styleOf(commodity)});
    /** A per-unit cost, at its own places (a basis like $33.3333 is not rounded to cents). */
    const each = (commodity: string, qty: Dec): string =>
        formatAmount({commodity, qty, style: {...styleOf(commodity), precision: Math.max(styleOf(commodity).precision, qty.p)}}, 10);
    const key = (lot: HeldLot): string => lot.lotAccount;
    /** The cost the gain is measured from differs from the written one: bought in another currency. */
    const converted = (lot: HeldLot): boolean => lot.currency !== lot.costCommodity;

    const cursor = listCursor(
        () => report.lots,
        (lot) => key(lot)
    );

    function move(delta: number): void {
        cursor.move(delta);
        document.querySelector(`[data-lot-key="${CSS.escape(String(cursor.key ?? ""))}"]`)?.scrollIntoView({block: "nearest"});
    }

    registerKeys({
        id: "holdings-lots-table",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next lot", group: "Holdings", run: () => move(1)},
            {keys: "ArrowDown", label: "Next lot", group: "Holdings", run: () => move(1)},
            {keys: "k", label: "Previous lot", group: "Holdings", run: () => move(-1)},
            {keys: "ArrowUp", label: "Previous lot", group: "Holdings", run: () => move(-1)},
            {keys: "g g", label: "First lot", group: "Holdings", run: () => (cursor.first(), move(0))},
            {keys: "G", label: "Last lot", group: "Holdings", run: () => (cursor.last(), move(0))},
            {keys: "Escape", label: "Clear the cursor", group: "Holdings", run: () => cursor.clear()},
            {
                keys: "Enter",
                label: "Show this lot's account in the journal",
                group: "Holdings",
                run: () => {
                    const lot = cursor.item;
                    if (lot !== null) void openFromReport({accounts: [lot.account], preset: "all", pin: {account: lot.account, commodity: lot.commodity}});
                },
            },
            {
                keys: "T",
                label: "Track lots for this lot's commodity…",
                group: "Holdings",
                enabled: () => onTrack !== undefined && cursor.item !== null,
                run: () => {
                    const lot = cursor.item;
                    if (lot !== null) onTrack?.(lot.commodity);
                },
            },
        ],
    });

    const realised = $derived(sortedRealised(report.realised));
</script>

{#snippet signed(commodity: string, v: Dec | null)}
    {#if v === null}
        <span class="text-muted">{EM_DASH}</span>
    {:else}
        <span class={signClass(toNumber(v))}>{money(commodity, v)}</span>
    {/if}
{/snippet}

{#if report.lots.length === 0}
    <div class="card bg-base-200" data-testid="holdings-lots-empty">
        <div class="card-body items-center py-10 text-center">
            <h2 class="card-title">No lots held</h2>
            <p class="text-muted">
                Nothing in scope is tracked by lot as of {report.asOf}. Press <kbd class="kbd kbd-xs">T</kbd> on a holding to track its lots, or write lot
                details on a purchase (<kbd class="kbd kbd-xs">L</kbd> in the editor).
            </p>
        </div>
    </div>
{:else}
    <div class="ll-sticky-col overflow-x-auto rounded-box border border-base-content/10">
        <table class="table table-zebra table-sm" data-testid="holdings-lots-table">
            <thead>
                <tr>
                    <th scope="col">Symbol</th>
                    <th scope="col" class="hidden md:table-cell">Account</th>
                    <th scope="col">Acquired</th>
                    <th scope="col" class="text-right">Units</th>
                    <th scope="col" class="text-right">Cost each</th>
                    <th scope="col" class="text-right">Cost</th>
                    <th scope="col" class="text-right">Value</th>
                    <th scope="col" class="text-right">Unrealized</th>
                    <th scope="col" class="text-right">Realized</th>
                </tr>
            </thead>
            <tbody>
                {#each report.lots as lot (key(lot))}
                    <tr
                        data-lot-key={key(lot)}
                        data-testid="holdings-lot"
                        class={[cursor.key === key(lot) && "bg-primary/25"]}
                        aria-current={cursor.key === key(lot) ? "true" : undefined}
                        onclick={() => cursor.to(report.lots.indexOf(lot))}
                    >
                        <th class="font-medium whitespace-nowrap" title={lot.lotAccount}>
                            {lot.commodity}
                            <span class="block text-xs font-normal text-muted md:hidden">{lot.account}</span>
                        </th>
                        <td class="hidden max-w-64 truncate text-sm md:table-cell" title={lot.account}>{lot.account}</td>
                        <td class="font-mono text-xs whitespace-nowrap">
                            {lot.date}{#if lot.label !== null}<span class="ml-1 text-muted">"{lot.label}"</span>{/if}
                        </td>
                        <td class="text-right font-mono whitespace-nowrap tabular-nums">{formatShares(lot.units)}</td>
                        <td class="text-right font-mono whitespace-nowrap tabular-nums">{each(lot.costCommodity, lot.unitCost)}</td>
                        <td class="text-right font-mono whitespace-nowrap tabular-nums">
                            {money(lot.costCommodity, lot.cost)}
                            {#if converted(lot)}
                                <span
                                    class="block text-xs text-muted"
                                    data-testid="holdings-lot-basis"
                                    title={lot.basis === null ? `No ${lot.currency} rate on ${lot.date}` : `In ${lot.currency} at the rate on ${lot.date}`}
                                >
                                    {lot.basis === null ? EM_DASH : money(lot.currency, lot.basis)}
                                </span>
                            {/if}
                        </td>
                        <td class="text-right font-mono whitespace-nowrap tabular-nums">
                            {#if lot.value === null}<span class="text-muted">{EM_DASH}</span>{:else}{money(lot.currency, lot.value)}{/if}
                        </td>
                        <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render signed(lot.currency, lot.unrealised)}</td>
                        <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render signed(lot.costCommodity, lot.realised)}</td>
                    </tr>
                {/each}
            </tbody>
        </table>
    </div>
{/if}

{#if realised.length > 0}
    <section class="rounded-box border border-base-content/10 p-3" data-testid="holdings-realised">
        <h3 class="mb-1 text-sm font-semibold">Realized gains to {report.asOf}</h3>
        <ul class="flex flex-col gap-0.5 text-sm">
            {#each realised as gain (`${gain.account}\u0000${gain.commodity}\u0000${gain.gainCommodity}`)}
                <li class="flex flex-wrap items-baseline justify-between gap-x-3">
                    <span class="min-w-0 [overflow-wrap:anywhere]">
                        <span class="font-medium">{gain.commodity}</span> <span class="text-muted">in {gain.account}</span>
                    </span>
                    <span class="font-mono tabular-nums">{@render signed(gain.gainCommodity, gain.gain)}</span>
                </li>
            {/each}
        </ul>
    </section>
{/if}
