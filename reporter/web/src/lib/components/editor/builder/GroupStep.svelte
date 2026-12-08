<!-- Step 4, Group by (plan 58 B): one row per account (as deep as asked),
     or pivoted by a tag or payee from the books' tag index. -->
<script lang="ts">
    import {groupingOf, withGrouping, type Grouping} from "#lib/editor/builder.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {SourceForm} from "#lib/editor/types.js";
    import {builderNav} from "./nav.svelte.js";

    let {form, apply, takes}: {form: SourceForm; apply: (form: SourceForm) => void; takes: (flag: string) => boolean} = $props();

    const uid = $props.id();
    const grouping = $derived(groupingOf(form));
    const fields = $derived([...new Set([...(editor.pivots?.fields ?? []), ...(builderNav.books?.tags ?? editor.pivots?.tags ?? [])])]);
    const offered = $derived<{id: Grouping; label: string}[]>([
        {id: "none", label: "Accounts, as deep as they go"},
        ...(takes("depth") ? [{id: "depth" as const, label: "Accounts, to a depth"}] : []),
        ...(takes("pivot") ? [{id: "pivot" as const, label: "A tag, the payee or another field"}] : []),
    ]);

    const inputValue = (event: Event): string => (event.currentTarget as HTMLInputElement | HTMLSelectElement).value;
</script>

<div class="flex flex-col gap-2">
    <div class="flex flex-col gap-1" role="radiogroup" aria-label="Group by">
        {#each offered as option (option.id)}
            <label class="flex items-center gap-2">
                <input
                    type="radio"
                    class="radio radio-sm"
                    name="{uid}-group"
                    checked={grouping === option.id}
                    data-testid="builder-groupby-{option.id}"
                    onchange={() => apply(withGrouping(form, option.id))}
                />
                {option.label}
            </label>
        {/each}
    </div>
    {#if grouping === "depth"}
        <label class="flex flex-col gap-1">
            <span>Depth</span>
            <input
                class="input w-24 input-sm"
                type="number"
                min="1"
                max="9"
                data-testid="builder-depth"
                value={form.depth ?? ""}
                onchange={(e) => apply(withGrouping(form, "depth", inputValue(e)))}
            />
        </label>
    {:else if grouping === "pivot"}
        <label class="flex flex-col gap-1">
            <span>Pivot by</span>
            <input
                class="input input-sm"
                list="{uid}-pivots"
                data-testid="builder-pivot"
                value={form.pivot ?? ""}
                onchange={(e) => apply(withGrouping(form, "pivot", inputValue(e)))}
            />
        </label>
        <datalist id="{uid}-pivots">
            {#each fields as p (p)}<option value={p}></option>{/each}
        </datalist>
    {/if}
</div>
