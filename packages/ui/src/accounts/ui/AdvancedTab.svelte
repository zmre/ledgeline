<!-- Advanced: every tag, own (editable), inherited (read-only, with
     Override) and removed (with Undo), each with what reads it; the directive
     text itself, editable; where a new declaration goes; and Remove
     declaration. -->
<script lang="ts">
    import {tick} from "svelte";
    import {addRow, directiveText, inheritedRows, parseDirective, readBy, removeRow, setRow, unknownValue} from "../model";
    import type {AccountFile, AccountTag} from "../types";
    import Kbd from "./Kbd.svelte";
    import type {SheetContext} from "./sheet";

    let {
        ctx,
        target = $bindable(),
        writableFiles,
        removalStaged,
        removalDisabled,
        onToggleRemoval,
        onOpenFile,
    }: {
        ctx: SheetContext;
        /** The file a new declaration goes into. */
        target: string;
        writableFiles: readonly AccountFile[];
        removalStaged: boolean;
        /** Nothing can be written now. Not `ctx.disabled`, which a staged removal turns on: this button takes one back. */
        removalDisabled: boolean;
        onToggleRemoval: () => void;
        onOpenFile: (() => void) | null;
    } = $props();

    /** Every tag the account inherits and doesn't set itself. */
    const inherited = $derived(inheritedRows(ctx.name, ctx.form.tags, ctx.declared));

    /** Tags the saved line has that the form dropped. */
    const removedRows = $derived((ctx.base?.tags ?? []).filter((tag) => !ctx.form.tags.some((own) => own.name.toLowerCase() === tag.name.toLowerCase())));

    // The directive text: what the form would write, until the user types in it.
    const line = $derived(directiveText(ctx.name, ctx.form.tags, ctx.form.note));
    let draft = $state<string | null>(null);
    let draftProblem = $state<string | null>(null);

    function onDirective(text: string): void {
        draft = text;
        const parsed = parseDirective(text, ctx.name);
        if (!parsed.ok) {
            draftProblem = parsed.message;
            return;
        }
        draftProblem = null;
        ctx.setForm({...ctx.form, tags: parsed.tags, note: parsed.note});
    }

    function addTag(tag?: AccountTag): void {
        ctx.setForm(addRow(ctx.form, tag));
        void tick().then(() => {
            const inputs = document.querySelectorAll<HTMLInputElement>("[data-testid='accounts-tag-name']");
            inputs[inputs.length - 1]?.focus();
        });
    }
</script>

<div class="flex flex-col gap-4" data-testid="accounts-advanced">
    <div class="overflow-x-auto">
        <table class="table table-xs">
            <thead>
                <tr><th>Tag</th><th>Value</th><th>Read by</th><th><span class="sr-only">Actions</span></th></tr>
            </thead>
            <tbody>
                {#each ctx.form.tags as tag, at (at)}
                    {@const warning = unknownValue(tag)}
                    <tr class={warning !== null ? "bg-warning/10" : ""} data-testid="accounts-tag-row">
                        <td>
                            <input
                                type="text"
                                class="input-bordered input w-32 font-mono input-xs"
                                placeholder="name"
                                value={tag.name}
                                disabled={ctx.disabled}
                                aria-label="Tag name"
                                oninput={(event) => ctx.setForm(setRow(ctx.form, at, {name: event.currentTarget.value}))}
                                data-testid="accounts-tag-name"
                            />
                        </td>
                        <td>
                            <input
                                type="text"
                                class="input-bordered input w-full min-w-24 font-mono input-xs"
                                placeholder="value"
                                value={tag.value}
                                disabled={ctx.disabled}
                                aria-label="Tag value"
                                oninput={(event) => ctx.setForm(setRow(ctx.form, at, {value: event.currentTarget.value}))}
                                data-testid="accounts-tag-value"
                            />
                        </td>
                        <td class="text-xs {warning !== null ? 'text-warning-content' : 'text-muted'}">
                            {warning ?? (tag.name.trim() === "" ? "" : readBy(tag.name))}
                        </td>
                        <td>
                            <button type="button" class="btn btn-ghost btn-xs" disabled={ctx.disabled} onclick={() => ctx.setForm(removeRow(ctx.form, at))}>
                                Remove
                            </button>
                        </td>
                    </tr>
                {/each}
                {#each inherited as tag (tag.name)}
                    <tr class="opacity-70" data-testid="accounts-tag-inherited">
                        <td class="font-mono">{tag.name}</td>
                        <td class="font-mono">{tag.value}</td>
                        <td class="text-xs text-muted">inherited from <code>{tag.from}</code></td>
                        <td>
                            <button
                                type="button"
                                class="btn btn-ghost btn-xs"
                                disabled={ctx.disabled}
                                onclick={() => addTag({name: tag.name, value: tag.value})}
                            >
                                Override
                            </button>
                        </td>
                    </tr>
                {/each}
                {#each removedRows as tag, i (i)}
                    <tr class="line-through opacity-60">
                        <td class="font-mono">{tag.name}</td>
                        <td class="font-mono">{tag.value}</td>
                        <td class="text-xs text-muted no-underline">removed on save</td>
                        <td><button type="button" class="btn btn-ghost btn-xs" onclick={() => ctx.setForm(addRow(ctx.form, tag))}>Undo</button></td>
                    </tr>
                {/each}
                {#if ctx.form.tags.length + inherited.length + removedRows.length === 0}
                    <tr><td colspan="4" class="text-muted">No tags yet.</td></tr>
                {/if}
            </tbody>
        </table>
    </div>
    <button type="button" class="btn w-fit btn-sm" disabled={ctx.disabled} onclick={() => addTag()} data-testid="accounts-add-tag">
        Add a tag <Kbd keys="t" />
    </button>

    <div class="flex flex-col gap-1">
        <label class="flex items-center gap-2 text-xs" for="accounts-directive-text">
            <span class="font-medium">Directive</span><span class="text-muted"><Kbd keys="E" /> to edit</span>
        </label>
        <textarea
            id="accounts-directive-text"
            class="textarea-bordered textarea w-full font-mono textarea-sm"
            rows="2"
            spellcheck="false"
            disabled={ctx.disabled}
            value={draft ?? line}
            oninput={(event) => onDirective(event.currentTarget.value)}
            onblur={() => {
                if (draftProblem === null) draft = null;
            }}
            data-testid="accounts-directive-text"></textarea>
        {#if draftProblem !== null}<p class="text-xs text-error-text" data-testid="accounts-directive-problem">{draftProblem}</p>{/if}
        <p class="text-xs text-muted">
            Edit the line itself; the fields follow it. Tags are separated by commas, so no value can hold one. Hand spacing inside the comment is normalised on
            save.
        </p>
    </div>

    <p class="text-xs">
        {#if ctx.base !== null}
            Declared in
            {#if onOpenFile !== null}<button type="button" class="link font-mono" onclick={onOpenFile}>{ctx.base.journalId}</button>{:else}<code>
                    {ctx.base.journalId}
                </code>{/if}, line {ctx.base.line}.
            {#if onOpenFile !== null}<Kbd keys="o" /> opens it in the Journal.{/if}
        {:else}
            <label class="flex flex-wrap items-center gap-2">
                Not declared yet. Saving adds the line to
                <select class="select-bordered select select-xs" bind:value={target} disabled={ctx.disabled} data-testid="accounts-target-file">
                    {#each writableFiles as file (file.journalId)}<option value={file.journalId}>{file.label}</option>{/each}
                </select>
            </label>
        {/if}
    </p>

    {#if ctx.base !== null}
        <div class="flex flex-wrap items-center gap-2 text-xs">
            <button
                type="button"
                class="btn btn-outline btn-sm {removalStaged ? '' : 'btn-error'}"
                disabled={removalDisabled}
                onclick={onToggleRemoval}
                data-testid="accounts-remove-toggle"
            >
                {removalStaged ? "Keep the declaration" : "Remove declaration"}
                <Kbd keys="mod+Backspace" />
            </button>
            <span class="text-muted">Deletes this line on save. Postings that use the account are untouched; it goes back to undeclared.</span>
        </div>
    {/if}
</div>
