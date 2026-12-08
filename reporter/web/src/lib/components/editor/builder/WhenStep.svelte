<!-- Step 3, When (plan 58 B): a preset (since N ago, or a named period),
     else from/to dates or a period expression; and the interval. -->
<script lang="ts">
    import {whenPresetOf, whenPresets, withWhen} from "#lib/editor/builder.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {SourceForm} from "#lib/editor/types.js";

    let {form, apply, change}: {form: SourceForm; apply: (form: SourceForm) => void; change: (patch: Partial<SourceForm>) => void} = $props();

    const uid = $props.id();
    const schema = $derived(editor.schema);
    const presets = $derived(whenPresets(schema?.periods ?? [], schema?.begins ?? []));
    const preset = $derived(whenPresetOf(form, presets));

    function pickPreset(id: string): void {
        const chosen = presets.find((p) => p.id === id);
        if (chosen !== undefined) apply(withWhen(form, chosen));
    }

    const inputValue = (event: Event): string => (event.currentTarget as HTMLInputElement | HTMLSelectElement).value;
    const text = (value: string): string | null => (value.trim() === "" ? null : value.trim());
</script>

<div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
    <label class="flex flex-col gap-1 sm:col-span-2">
        <span>Dates</span>
        <select class="select w-full select-sm" data-testid="builder-when" value={preset} onchange={(e) => pickPreset(inputValue(e))}>
            <option value="">{form.begin === null && form.end === null && form.period === null ? "All dates" : "Custom (below)"}</option>
            <optgroup label="Up to today">
                {#each presets.filter((p) => p.begin !== null) as p (p.id)}<option value={p.id}>{p.label}</option>{/each}
            </optgroup>
            <optgroup label="A period">
                {#each presets.filter((p) => p.period !== null) as p (p.id)}<option value={p.id}>{p.label}</option>{/each}
            </optgroup>
        </select>
    </label>
    <label class="flex flex-col gap-1">
        <span>Interval</span>
        <select class="select select-sm" data-testid="builder-interval" value={form.interval ?? ""} onchange={(e) => change({interval: text(inputValue(e))})}>
            <option value="">None (one total)</option>
            {#each schema?.intervals ?? [] as interval (interval)}<option value={interval}>{interval}</option>{/each}
        </select>
    </label>
    <label class="flex flex-col gap-1">
        <span>Period expression</span>
        <input
            class="input input-sm"
            list="{uid}-periods"
            placeholder="this quarter"
            data-testid="builder-period"
            value={form.period ?? ""}
            onchange={(e) => change({period: text(inputValue(e))})}
        />
    </label>
    <label class="flex flex-col gap-1">
        <span>From</span>
        <input
            class="input input-sm"
            list="{uid}-begins"
            placeholder="2026-01 or 6 months ago"
            data-testid="builder-begin"
            value={form.begin ?? ""}
            onchange={(e) => change({begin: text(inputValue(e))})}
        />
    </label>
    <label class="flex flex-col gap-1">
        <span>To (exclusive)</span>
        <input class="input input-sm" data-testid="builder-end" value={form.end ?? ""} onchange={(e) => change({end: text(inputValue(e))})} />
    </label>
    <datalist id="{uid}-periods">
        {#each schema?.periods ?? [] as p (p)}<option value={p}></option>{/each}
    </datalist>
    <datalist id="{uid}-begins">
        {#each schema?.begins ?? [] as p (p)}<option value={p}></option>{/each}
    </datalist>
</div>
