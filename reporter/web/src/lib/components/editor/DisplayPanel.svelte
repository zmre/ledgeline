<!-- The Display tab (plan 57 §7): a gallery of every display type drawn
     from this block's own data by reporter-core's renderer, then the
     block's displays (several stack) and an option form for the one picked,
     generated from the type's schema. -->
<script lang="ts">
    import KindIcon from "./KindIcon.svelte";
    import {optionValue, setOption} from "#lib/editor/body.js";
    import {editor, type BlockDraft} from "#lib/editor/editor.svelte.js";
    import type {OptionInfo} from "#lib/editor/types.js";

    let {draft}: {draft: BlockDraft} = $props();

    const schema = $derived(editor.schema);
    const current = $derived(draft.displays[draft.selected] ?? null);
    const kind = $derived(schema?.kinds.find((k) => k.name.toLowerCase() === current?.type.toLowerCase()) ?? null);
    const currentType = $derived(current?.type ?? "Table");
    const options = $derived<OptionInfo[]>([
        ...(kind?.options ?? []),
        ...(schema?.commonOptions ?? []).filter((o) => kind?.common == null || kind.common.includes(o.name)),
    ]);
    const known = $derived(new Set(options.map((o) => o.name)));
    const extra = $derived(current?.options.filter((o) => !known.has(o.key)) ?? []);

    function set(key: string, value: string): void {
        if (current === null) return;
        const displays = [...draft.displays];
        displays[draft.selected] = setOption(current, key, value);
        draft.setDisplays(displays);
    }
    function add(): void {
        draft.setDisplays([...draft.displays, {type: "Value", options: []}]);
        draft.selected = draft.displays.length - 1;
    }
    function remove(index: number): void {
        draft.setDisplays(draft.displays.filter((_, i) => i !== index));
    }
    const inputValue = (event: Event): string => (event.currentTarget as HTMLInputElement | HTMLSelectElement).value;
</script>

<div class="flex flex-col gap-3 text-sm" data-testid="display-panel">
    <section aria-label="Display types">
        {#if draft.thumbs === null}
            <p class="text-base-content/60">Drawing the types…</p>
        {:else if draft.thumbs.error !== null}
            <p class="text-error" role="alert">{draft.thumbs.error}</p>
        {/if}
        <div class="grid grid-cols-3 gap-2 sm:grid-cols-4" role="listbox" aria-label="Display type">
            {#each schema?.kinds.filter((k) => k.name !== "Template") ?? [] as k (k.name)}
                {@const thumb = draft.thumbs?.kinds.find((t) => t.kind === k.name)}
                <button
                    type="button"
                    role="option"
                    data-control
                    data-testid="type-{k.name}"
                    aria-selected={currentType.toLowerCase() === k.name.toLowerCase()}
                    class="flex h-28 flex-col gap-1 overflow-hidden rounded border p-1 text-left {currentType.toLowerCase() === k.name.toLowerCase()
                        ? 'border-primary bg-primary/10'
                        : 'border-base-300 hover:bg-base-200'}"
                    onclick={() => draft.pickType(k.name)}
                >
                    <span class="flex items-center gap-1 text-xs font-semibold"><KindIcon kind={k.name} />{k.name}</span>
                    <span class="lr-contained pointer-events-none min-h-0 flex-1 overflow-hidden [&_svg]:h-full [&_svg]:max-w-full [&_table]:text-[0.5rem]">
                        {#if thumb?.svg}
                            <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's SVG -->
                            {@html thumb.svg}
                        {:else if thumb?.html}
                            <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's sanitised table HTML -->
                            {@html thumb.html}
                        {/if}
                    </span>
                </button>
            {/each}
        </div>
    </section>

    <section class="flex flex-col gap-2" aria-label="This block's displays">
        <div class="flex flex-wrap items-center gap-1">
            {#each draft.displays as display, i (i)}
                <span class="join">
                    <button
                        type="button"
                        data-control
                        class="btn join-item btn-xs {i === draft.selected ? 'btn-primary' : ''}"
                        aria-pressed={i === draft.selected}
                        onclick={() => (draft.selected = i)}
                    >
                        {i + 1}. {display.type}
                    </button>
                    <button type="button" data-control class="btn join-item btn-xs" aria-label="Remove display {i + 1}" onclick={() => remove(i)}>×</button>
                </span>
            {:else}
                <span class="text-base-content/70">No display: the block shows its table.</span>
            {/each}
            <button type="button" data-control class="btn btn-ghost btn-xs" data-testid="add-display" onclick={add}>Add a display</button>
        </div>

        {#if current !== null}
            <fieldset class="grid grid-cols-1 gap-2 sm:grid-cols-2" data-testid="display-options">
                {#each options as option (option.name)}
                    {@const value = optionValue(current, option.name)}
                    <label class="flex flex-col gap-1">
                        <span>{option.name} <span class="text-xs text-base-content/60">{option.describe}</span></span>
                        {#if option.help}<span class="text-xs text-base-content/60" data-testid="option-help-{option.name}">{option.help}</span>{/if}
                        {#if option.kind === "bool" || option.kind === "choice" || option.kind === "bool-or"}
                            <select class="select select-sm" data-testid="option-{option.name}" {value} onchange={(e) => set(option.name, inputValue(e))}>
                                <option value="">Default</option>
                                {#if option.kind !== "choice"}<option value="yes">yes</option><option value="no">no</option>{/if}
                                {#each option.choices as choice (choice)}<option value={choice}>{choice}</option>{/each}
                            </select>
                        {:else}
                            <input
                                class="input input-sm"
                                data-testid="option-{option.name}"
                                inputmode={option.kind === "text" ? undefined : "decimal"}
                                {value}
                                onchange={(e) => set(option.name, inputValue(e))}
                            />
                        {/if}
                    </label>
                {/each}
            </fieldset>
            {#if extra.length > 0}
                <p class="text-base-content/70">
                    Also: {#each extra as o (o.key)}<code class="mr-2">{o.key}={o.value}</code>{/each}
                    {#if kind !== null && !kind.openOptions}<span class="text-warning">({current.type} doesn't use these)</span>{/if}
                </p>
            {/if}
        {/if}
    </section>
</div>
