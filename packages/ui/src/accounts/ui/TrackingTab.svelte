<!-- Tracking (plan 57 §6): the tracker kind, its unit and direction, its
     chips, the file entries go to, and the goal, read-only (goals are edited
     in Track, or Budget in Ledgeline). Ledgeline keeps these tags but does
     not use them; it shows this tab only when the account has them or looks
     like a tracker, and says so. -->
<script lang="ts">
    import {getTag, inheritedTag, setTag, specFor, TRACK_KINDS} from "../model";
    import {fieldId, problemFor, type SheetContext} from "./sheet";

    let {ctx, goalLink}: {ctx: SheetContext; goalLink: {readonly label: string; run(account: string): void} | null} = $props();

    const own = (key: string): string => getTag(ctx.form, key) ?? "";
    const set = (key: string, value: string): void => ctx.setForm(setTag(ctx.form, key, value));
    const kind = $derived(ctx.tracker?.kind ?? null);
    const kindSpec = $derived(TRACK_KINDS.find((k) => k.value === kind));
    const ownKind = $derived(own("track"));
    const fileIds = $derived(ctx.files.map((file) => file.journalId));
</script>

{#snippet freeField(key: string, placeholder: string, help = "")}
    {@const spec = specFor(key)}
    {@const from = inheritedTag(ctx.name, key, ctx.declared)}
    <div class="flex flex-col gap-1">
        <label class="flex items-center gap-2 text-xs" for={fieldId(ctx.name, key)}>
            <span class="font-medium">{spec?.label}</span><code class="text-muted">{key}:</code>
        </label>
        <input
            id={fieldId(ctx.name, key)}
            type="text"
            class="input-bordered input w-full font-mono input-sm"
            placeholder={from !== null ? from.value : placeholder}
            list={key === "file" ? `${fieldId(ctx.name, key)}-list` : undefined}
            value={own(key)}
            disabled={ctx.disabled}
            oninput={(event) => set(key, event.currentTarget.value)}
        />
        {#if key === "file"}
            <datalist id={`${fieldId(ctx.name, key)}-list`}>
                {#each fileIds as id (id)}<option value={id}></option>{/each}
            </datalist>
        {/if}
        <p class="text-xs text-muted">{help !== "" ? help : spec?.help}</p>
        {#if problemFor(ctx, key)}<p class="text-xs text-error-text">{problemFor(ctx, key)}</p>{/if}
    </div>
{/snippet}

<div class="flex flex-col gap-4" data-testid="accounts-tracking">
    {#if ctx.app === "ledgeline"}
        <p class="rounded-box bg-base-200 p-2 text-xs">Ledgeline keeps these tags but doesn't use them. Ledgeline Reporter shows this account in Track.</p>
    {/if}

    <div class="flex flex-col gap-1">
        <span class="flex items-center gap-2 text-xs"><span class="font-medium">Kind</span><code class="text-muted">track:</code></span>
        <div class="join flex-wrap" role="radiogroup" aria-label="Tracker kind">
            {#each TRACK_KINDS as option (option.value)}
                <button
                    type="button"
                    role="radio"
                    aria-checked={ownKind === option.value}
                    class="btn join-item btn-sm {ownKind === option.value
                        ? 'btn-primary'
                        : ownKind === '' && kind === option.value
                          ? 'border-dashed btn-outline'
                          : ''}"
                    disabled={ctx.disabled}
                    onclick={() => set("track", ownKind === option.value ? "" : option.value)}
                >
                    {option.label}
                </button>
            {/each}
        </div>
        {#if kindSpec !== undefined}
            <p class="text-xs text-muted">
                {kindSpec.help} An entry looks like <code>{kindSpec.example}</code>.
                {#if ctx.tracker?.source === "inferred"}<b>Inferred</b> from {ctx.tracker.evidence}.{/if}
                {#if ctx.tracker?.source === "inherited"}Inherited from <code>{ctx.tracker.evidence}</code>.{/if}
            </p>
        {:else}
            <p class="text-xs text-muted">Not a tracker. Pick a kind to show it in Track.</p>
        {/if}
    </div>

    {#if kind !== null}
        <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {#if kind !== "check" && kind !== "duration"}
                {@render freeField("unit", "mi, lb, pts…")}
                <div class="flex flex-col gap-1">
                    <span class="flex items-center gap-2 text-xs">
                        <span class="font-medium">Better when it goes</span><code class="text-muted">better:</code>
                    </span>
                    <div class="join" role="radiogroup" aria-label="Better when it goes">
                        {#each [["up", "Up"], ["down", "Down"], ["", "Either"]] as [value, label] (value)}
                            <button
                                type="button"
                                role="radio"
                                aria-checked={own("better") === value}
                                class="btn join-item btn-sm {own('better') === value ? 'btn-primary' : ''}"
                                disabled={ctx.disabled}
                                onclick={() => set("better", value)}
                            >
                                {label}
                            </button>
                        {/each}
                    </div>
                    <p class="text-xs text-muted">Colours a change green or red in charts and cards.</p>
                </div>
            {/if}
            {#if kind === "level"}{@render freeField("target", "")}{/if}
            {#if kind === "score"}{@render freeField("scale", "1-5")}{/if}
            {#if kind === "money"}{@render freeField("from", "assets:cash")}{/if}
            {#if kind !== "check"}{@render freeField("tags", "type route")}{/if}
            {@render freeField("file", "Automatic")}
        </div>

        {#if kind === "sum" || kind === "check"}
            <div class="flex flex-col gap-1 text-xs" data-testid="accounts-goal">
                <span class="font-medium">Goal</span>
                {#if ctx.info?.goal}
                    <code>{ctx.info.goal}</code>
                {:else}
                    <span class="text-muted">No goal yet.</span>
                {/if}
                <span class="text-muted">
                    Goals are hledger budget lines, edited in
                    {#if goalLink !== null}<button type="button" class="link" onclick={() => goalLink.run(ctx.name)}>{goalLink.label}</button>{:else}Track{/if}.
                </span>
            </div>
        {/if}
    {/if}
</div>
