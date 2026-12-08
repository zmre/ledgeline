<!-- Step 2, Measure (plan 58 B): change, balance (-H), count (--count) or
     against goals (--budget); one at a time, only those the command takes.
     A radio group: ↑/↓ move and pick. -->
<script lang="ts">
    import {MEASURES, measureOf, withMeasure, type Measure} from "#lib/editor/builder.js";
    import type {SourceForm} from "#lib/editor/types.js";

    let {form, apply, takes}: {form: SourceForm; apply: (form: SourceForm) => void; takes: (flag: string) => boolean} = $props();

    const uid = $props.id();
    const offered = $derived(MEASURES.filter((m) => m.flag === null || takes(m.flag)));
    const current = $derived(measureOf(form));

    function pick(measure: Measure): void {
        if (measure !== current) apply(withMeasure(form, measure));
    }
</script>

{#if offered.length > 1}
    <div class="flex flex-col gap-1" role="radiogroup" aria-label="Measure">
        {#each offered as measure (measure.id)}
            <label class="flex items-start gap-2">
                <input
                    type="radio"
                    class="radio mt-0.5 radio-sm"
                    name="{uid}-measure"
                    value={measure.id}
                    checked={current === measure.id}
                    data-testid="builder-measure-{measure.id}"
                    onchange={() => pick(measure.id)}
                />
                <span>{measure.label} <span class="text-base-content/60">— {measure.describe}</span></span>
            </label>
        {/each}
    </div>
{:else}
    <p class="text-base-content/60">This command measures one way only.</p>
{/if}
