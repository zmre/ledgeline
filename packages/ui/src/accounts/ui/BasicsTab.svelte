<!-- Basics: the Type (five main types plus a subtype checkbox), the Display
     name, the Note, and Rename. A guessed or inherited type shows dashed and
     is never written until you pick one yourself. -->
<script lang="ts">
    import {getTag, MAIN_OF, MAIN_TYPES, mainOf, ownType, setTag, SUBTYPE_OF, titleCase, TYPE_LABELS} from "../model";
    import type {MainType, TypeCode} from "../types";
    import Kbd from "./Kbd.svelte";
    import {fieldId, problemFor, type SheetContext} from "./sheet";

    let {ctx, onRename, renameDisabled}: {ctx: SheetContext; onRename: () => void; renameDisabled: boolean} = $props();

    const own = $derived(ownType(ctx.form));
    /** The main type shown selected: only the account's own. */
    const selected = $derived(own === null ? null : mainOf(own));
    /** The main type shown dashed: the guess or the parent's, when there is no own one. */
    const guess = $derived(own === null && ctx.type.code !== null ? mainOf(ctx.type.code) : null);
    const main = $derived(selected ?? guess);
    const subtype = $derived(main === null ? undefined : SUBTYPE_OF[main]);
    const subOn = $derived((own ?? ctx.type.code) !== null && MAIN_OF[(own ?? ctx.type.code) as TypeCode] !== undefined);

    const typeHelp = $derived.by(() => {
        if (ctx.tracker !== null && ctx.type.code === null) return "Leave it unset for a tracker. Without a type it stays out of the balance sheet and P&L.";
        if (own === null && ctx.type.source === "name")
            return `Guessed from the name “${ctx.name.split(":")[0]}”, shown dashed. Nothing is written until you pick one.`;
        if (own === null && ctx.type.source === "inherited") return `Inherited from ${ctx.type.from}. Pick one to override it for this account only.`;
        if (own === null && ctx.type.source === "children") return "Agreed by its subaccounts. Pick one to declare it.";
        return "What the account fundamentally is. Every report sorts by it.";
    });

    function pick(code: MainType): void {
        if (ctx.disabled) return;
        // Keep the subtype when the main type stays the same.
        const next: TypeCode = own !== null && mainOf(own) === code ? own : code;
        ctx.setForm(setTag(ctx.form, "type", next));
    }

    function toggleSubtype(): void {
        if (ctx.disabled || main === null || subtype === undefined) return;
        const current = own ?? ctx.type.code;
        ctx.setForm(setTag(ctx.form, "type", current === subtype.code ? main : subtype.code));
    }

    function unset(): void {
        ctx.setForm(setTag(ctx.form, "type", null));
    }

    /** A L E R X pick, C G V toggle the subtype, ← → move between types: while the Type control has focus. */
    function onTypeKey(event: KeyboardEvent): void {
        if (event.metaKey || event.ctrlKey || event.altKey) return;
        const key = event.key.toUpperCase();
        if ((MAIN_TYPES as readonly string[]).includes(key) && event.key.length === 1) {
            event.preventDefault();
            pick(key as MainType);
            return;
        }
        if (["C", "G", "V"].includes(key) && event.key.length === 1) {
            event.preventDefault();
            if (subtype?.code === key) toggleSubtype();
            return;
        }
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
            event.preventDefault();
            const buttons = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>("[role=radio]")];
            const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
            const next = buttons[(at + (event.key === "ArrowRight" ? 1 : buttons.length - 1)) % buttons.length];
            next?.focus();
        }
    }

    const nameValue = $derived(getTag(ctx.form, "name") ?? "");
</script>

<div class="flex flex-col gap-4">
    <div class="flex flex-col gap-1">
        <div class="flex items-center gap-2 text-xs">
            <span class="font-medium">Type</span><code class="text-muted">type:</code>
        </div>
        <div class="join flex-wrap" role="radiogroup" aria-label="Type" tabindex="-1" onkeydown={onTypeKey} data-testid="accounts-type">
            {#each MAIN_TYPES as code (code)}
                <button
                    type="button"
                    role="radio"
                    aria-checked={selected === code}
                    class="btn join-item btn-sm {selected === code ? 'btn-primary' : guess === code ? 'border-dashed btn-outline' : ''}"
                    disabled={ctx.disabled}
                    tabindex={selected === code || (selected === null && code === (guess ?? "A")) ? 0 : -1}
                    onclick={() => pick(code)}
                    data-type={code}
                >
                    {TYPE_LABELS[code]}
                    <span class="text-xs opacity-60">{code}</span>
                </button>
            {/each}
        </div>
        {#if subtype !== undefined}
            <label class="flex items-center gap-2 text-sm">
                <input
                    type="checkbox"
                    class="checkbox checkbox-sm"
                    checked={subOn}
                    disabled={ctx.disabled}
                    onchange={toggleSubtype}
                    data-testid="accounts-subtype"
                />
                <span><b>{subtype.label}</b> <kbd class="kbd kbd-xs">{subtype.code}</kbd> <span class="text-muted">{subtype.help}</span></span>
            </label>
        {/if}
        <p class="text-xs text-muted">
            {typeHelp}
            {#if own !== null}<button type="button" class="link" disabled={ctx.disabled} onclick={unset}>Unset</button>{/if}
        </p>
        {#if problemFor(ctx, "type")}<p class="text-xs text-error-text">{problemFor(ctx, "type")}</p>{/if}
    </div>

    <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div class="flex flex-col gap-1">
            <label class="flex items-center gap-2 text-xs" for={fieldId(ctx.name, "name")}>
                <span class="font-medium">Display name</span><code class="text-muted">name:</code>
            </label>
            <input
                id={fieldId(ctx.name, "name")}
                type="text"
                class="input-bordered input w-full input-sm"
                placeholder={titleCase(ctx.name)}
                value={nameValue}
                disabled={ctx.disabled}
                oninput={(event) => ctx.setForm(setTag(ctx.form, "name", event.currentTarget.value))}
            />
            <p class="text-xs text-muted">Shown in reports instead of the account name. Not passed down to subaccounts.</p>
            {#if problemFor(ctx, "name")}<p class="text-xs text-error-text">{problemFor(ctx, "name")}</p>{/if}
        </div>
        <div class="flex flex-col gap-1">
            <label class="text-xs font-medium" for={fieldId(ctx.name, "note")}>Note</label>
            <input
                id={fieldId(ctx.name, "note")}
                type="text"
                class="input-bordered input w-full input-sm"
                placeholder="Free text after the tags"
                value={ctx.form.note}
                disabled={ctx.disabled}
                oninput={(event) => ctx.setForm({...ctx.form, note: event.currentTarget.value})}
            />
            <p class="text-xs text-muted">Kept in the same comment. A colon in it would read back as a tag.</p>
            {#if problemFor(ctx, "note")}<p class="text-xs text-error-text" data-testid="accounts-note-problem">{problemFor(ctx, "note")}</p>{/if}
        </div>
    </div>

    <div class="flex flex-wrap items-center gap-2 text-xs">
        <button type="button" class="btn btn-sm" disabled={renameDisabled} onclick={onRename} data-testid="accounts-rename-open">
            Rename… <Kbd keys="r" />
        </button>
        <span class="text-muted">Renames it in every posting and its declaration, across files, after a preview.</span>
    </div>
</div>
