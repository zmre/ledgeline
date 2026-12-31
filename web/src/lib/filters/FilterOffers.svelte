<!-- What to use instead of a filter that finds nothing or can't be read:
     "Match either" for an attempt at "or", the payee for a name no account
     has. One press writes it properly in the field. Draws nothing when there
     is nothing better to offer, or no answer. -->
<script lang="ts">
    import {decodeFilterOffers} from "#lib/api/filterDecode.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {counted} from "./suggestions";
    import type {FilterOffer, FilterPlace} from "./types";

    let {text, place, onUse}: {text: string; place: FilterPlace; onUse: (text: string) => void} = $props();

    let offers = $state.raw<readonly FilterOffer[]>([]);

    $effect(() => {
        const serverUrl = settings.serverUrl;
        const wanted = text.trim();
        offers = [];
        if (serverUrl === null || wanted === "") return;
        let current = true;
        new LedgelineApi(serverUrl)
            .filterInstead(place, wanted)
            .then((raw) => {
                if (current) offers = decodeFilterOffers(raw);
            })
            .catch(() => undefined);
        return () => {
            current = false;
        };
    });
</script>

{#if offers.length > 0}
    <span class="inline-flex flex-wrap items-center gap-x-3 gap-y-1" data-testid="filter-offers">
        {#each offers as offer, at (offer.text)}
            {#if offer.reason !== null && offer.reason !== offers[at - 1]?.reason}<span>{offer.reason}</span>{/if}
            <span class="inline-flex items-center gap-1">
                <button type="button" class={["btn btn-xs", at === 0 && "btn-primary"]} title={offer.text} onclick={() => onUse(offer.text)}>
                    {offer.label}
                </button>
                <span class="text-xs text-muted">{counted(offer.transactions, "transaction")}</span>
            </span>
        {/each}
    </span>
{/if}
