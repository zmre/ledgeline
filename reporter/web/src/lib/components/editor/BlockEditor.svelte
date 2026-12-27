<!-- The Edit drawer (`e`): a live preview over two tabs.
     Source is the structured builder, two-way synced with the raw source;
     Display is the type gallery and each display's options. mod+1/mod+2
     switch tabs, mod+s saves (Revision-checked: only this block and its
     snapshot are rewritten), Escape cancels and asks first when there are
     changes. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {keysText} from "#ui/keys/chord.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {onMount} from "svelte";
    import {isCommodityWarning} from "#lib/editor/builder.js";
    import {editor, type BlockDraft, type EditorTab} from "#lib/editor/editor.svelte.js";
    import {commitField} from "#lib/keys/commitField.js";
    import {builderNav} from "./builder/nav.svelte.js";
    import DisplayPanel from "./DisplayPanel.svelte";
    import SaveConflict from "./SaveConflict.svelte";
    import SourceBuilder from "./SourceBuilder.svelte";

    let {draft}: {draft: BlockDraft} = $props();

    onMount(() => builderNav.reset());

    function save(): void {
        commitField();
        void editor.saveDraft();
    }

    function close(): void {
        commitField();
        editor.requestCloseDraft();
    }

    function showTab(tab: EditorTab): void {
        commitField();
        draft.showTab(tab);
    }

    /** The builder's step `delta` away, from either tab. */
    function step(delta: number): void {
        showTab("source");
        if (delta > 0) builderNav.next();
        else builderNav.prev();
    }

    /** A commodity warning's button: the Commodity step. */
    function chooseCommodity(): void {
        draft.showTab("source");
        builderNav.open("commodity");
    }

    registerKeys({
        id: "block-editor",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [
            {keys: "mod+1", label: "Data tab", group: "Block", fields: true, run: () => showTab("source")},
            {keys: "mod+2", label: "Display tab", group: "Block", fields: true, run: () => showTab("display")},
            {keys: "mod+s", label: "Save the block", group: "Block", fields: true, run: save},
            {keys: "mod+]", label: "Next builder step", group: "Block", fields: true, run: () => step(1)},
            {keys: "mod+[", label: "Previous builder step", group: "Block", fields: true, run: () => step(-1)},
        ],
    });

    const result = $derived(draft.preview);
</script>

<div
    class="fixed inset-0 z-40 flex justify-end bg-black/20"
    role="dialog"
    aria-modal="true"
    aria-label={draft.id === null ? "New block" : "Edit block"}
    data-testid="block-editor"
    use:dismissible={{onDismiss: close, trap: true}}
>
    <div class="flex h-full w-full max-w-3xl flex-col border-l border-base-300 bg-base-100 shadow-xl">
        <header class="grid grid-cols-[1fr_auto_1fr] items-center gap-2 border-b border-base-300 px-3 py-2">
            <h3 class="font-semibold">{draft.id === null ? "New block" : "Edit block"}</h3>
            <div class="join" role="tablist" aria-label="Editor tabs">
                <button
                    type="button"
                    role="tab"
                    data-control
                    class="btn join-item btn-xs focus-visible:outline-none {draft.tab === 'source' ? 'btn-primary' : ''}"
                    aria-selected={draft.tab === "source"}
                    title={hint("Data: where the numbers come from", keysText("mod+1"))}
                    data-testid="tab-source"
                    onclick={() => draft.showTab("source")}
                >
                    Data
                </button>
                <button
                    type="button"
                    role="tab"
                    data-control
                    class="btn join-item btn-xs focus-visible:outline-none {draft.tab === 'display' ? 'btn-primary' : ''}"
                    aria-selected={draft.tab === "display"}
                    title={hint("Display", keysText("mod+2"))}
                    data-testid="tab-display"
                    onclick={() => draft.showTab("display")}
                >
                    Display
                </button>
            </div>
            <div class="flex justify-end gap-2">
                <button
                    type="button"
                    class="btn btn-primary btn-xs"
                    data-control
                    title={hint("Save", keysText("mod+s"))}
                    data-testid="editor-save"
                    disabled={draft.saving}
                    onclick={() => void editor.saveDraft()}
                >
                    Save
                </button>
                <button type="button" class="btn btn-xs" data-control title="Cancel (Escape)" onclick={() => editor.requestCloseDraft()}>Cancel</button>
            </div>
        </header>

        {#if draft.confirmDiscard}
            <div class="flex items-center gap-2 border-b border-base-300 bg-warning/15 px-3 py-2 text-sm" role="alert" data-testid="confirm-discard">
                <span class="mr-auto">Discard your changes? Escape again discards.</span>
                <button type="button" class="btn btn-warning btn-xs" data-control onclick={() => editor.requestCloseDraft()}>Discard</button>
                <button type="button" class="btn btn-xs" data-control onclick={() => (draft.confirmDiscard = false)}>Keep editing</button>
            </div>
        {/if}
        {#if draft.conflict !== null}
            <SaveConflict message={draft.conflict} testid="editor-conflict" onReload={() => void editor.reloadDraft()} onCopy={() => void editor.copyDraft()} />
        {/if}
        {#if draft.saveError !== null}
            <p class="border-b border-base-300 bg-error/10 px-3 py-2 text-sm text-error" role="alert" data-testid="editor-save-error">{draft.saveError}</p>
        {/if}

        <section class="max-h-[40%] min-h-24 overflow-auto border-b border-base-300 p-3" aria-label="Preview" data-testid="editor-preview">
            {#if draft.previewError !== null}
                <p class="text-sm text-error" role="alert">{draft.previewError}</p>
            {:else if result === null}
                <p class="text-sm text-base-content/60">Rendering…</p>
            {:else}
                {#if result.error !== null}
                    <p class="text-sm text-error" role="alert">{result.error}</p>
                {/if}
                <!-- Charts and a table both show, in the order the block lists them. -->
                <div class="flex gap-3 {result.htmlFirst === true ? 'flex-col-reverse' : 'flex-col'}">
                    {#if result.svg !== null}
                        <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's SVG: no script, handler or url(), journal text escaped -->
                        <div class="lr-editor-preview [&_svg]:h-auto [&_svg]:max-w-full">{@html result.svg}</div>
                    {/if}
                    {#if result.html !== null}
                        <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's sanitised table HTML -->
                        <div class="lr-contained overflow-x-auto text-sm">{@html result.html}</div>
                    {/if}
                </div>
                {#each result.notes ?? [] as note (note)}
                    <p class="text-xs text-base-content/70" data-testid="preview-note">{note}</p>
                {/each}
                {#each result.warnings as warning (warning)}
                    <p class="text-xs text-warning">
                        {warning}
                        {#if isCommodityWarning(warning)}
                            <button
                                type="button"
                                class="btn ml-1 btn-ghost btn-xs"
                                data-control
                                data-testid="preview-choose-commodity"
                                onclick={chooseCommodity}
                            >
                                Choose a commodity
                            </button>
                        {/if}
                    </p>
                {/each}
            {/if}
        </section>

        <div class="min-h-0 flex-1 overflow-y-auto p-3" role="tabpanel">
            {#if draft.tab === "source"}
                <SourceBuilder {draft} />
            {:else}
                <DisplayPanel {draft} />
            {/if}
        </div>
    </div>
</div>
