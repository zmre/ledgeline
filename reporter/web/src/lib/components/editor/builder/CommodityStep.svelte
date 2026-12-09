<!-- Step 5, Commodity (plan 58 B): every commodity as recorded, one of the
     books' commodities (a `cur:` filter), or all converted to one (-X), or
     another valuation. -->
<script lang="ts">
    import {commodityOf, convertOf, testIdPart, withCommodity, withConvert} from "#lib/editor/builder.js";
    import type {SourceForm} from "#lib/editor/types.js";
    import {builderNav} from "./nav.svelte.js";

    let {
        form,
        apply,
        change,
        takes,
    }: {form: SourceForm; apply: (form: SourceForm) => void; change: (patch: Partial<SourceForm>) => void; takes: (flag: string) => boolean} = $props();

    const uid = $props.id();
    const kept = $derived(commodityOf(form));
    const converted = $derived(convertOf(form));
    const commodities = $derived(builderNav.books?.commodities ?? []);
    /** Commodities offered: the books', and whatever the form already names. */
    const offered = $derived([...new Set([...commodities, ...(kept === null ? [] : [kept]), ...(converted === null ? [] : [converted])])]);

    const inputValue = (event: Event): string => (event.currentTarget as HTMLInputElement | HTMLSelectElement).value;
    const label = (c: string): string => (c === "" ? "plain numbers" : c);
</script>

<div class="flex flex-col gap-3">
    <fieldset class="flex flex-col gap-1" role="radiogroup" aria-label="Commodities shown">
        <legend class="mb-1">Show</legend>
        <label class="flex items-center gap-2">
            <input
                type="radio"
                class="radio radio-sm"
                name="{uid}-keep"
                checked={kept === null}
                data-testid="builder-commodity-all"
                onchange={() => apply(withCommodity(form, null))}
            />
            Every commodity
        </label>
        {#each offered as c (c)}
            <label class="flex items-center gap-2">
                <input
                    type="radio"
                    class="radio radio-sm"
                    name="{uid}-keep"
                    checked={kept === c}
                    data-testid="builder-commodity-{testIdPart(c)}"
                    onchange={() => apply(withCommodity(form, c))}
                />
                Only {label(c)}
            </label>
        {/each}
    </fieldset>

    {#if takes("cost")}
        <label class="flex flex-col gap-1">
            <span>Convert to</span>
            <select
                class="select select-sm"
                data-testid="builder-convert"
                value={converted ?? ""}
                onchange={(e) => apply(withConvert(form, inputValue(e) || null))}
            >
                <option value="">Don't convert</option>
                {#each offered.filter((c) => c !== "") as c (c)}<option value={c}>{c} (-X {c})</option>{/each}
            </select>
        </label>
        {#if converted === null}
            <label class="flex flex-col gap-1">
                <span>Valuation</span>
                <select
                    class="select select-sm"
                    data-testid="builder-valuation"
                    value={form.valuation ?? ""}
                    onchange={(e) => change({valuation: inputValue(e) || null, valuationArg: null})}
                >
                    <option value="">As recorded</option>
                    <option value="cost">At cost (-B)</option>
                    <option value="market">At market value (-V)</option>
                    <option value="value">--value=…</option>
                </select>
            </label>
            {#if form.valuation === "value"}
                <label class="flex flex-col gap-1">
                    <span>Value</span>
                    <input class="input input-sm" value={form.valuationArg ?? ""} onchange={(e) => change({valuationArg: inputValue(e).trim() || null})} />
                </label>
            {/if}
        {/if}
    {/if}
</div>
