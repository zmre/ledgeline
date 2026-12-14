<!-- Add a fetcher, Watch for files, or Edit a source: one modal form.

     A fetcher reads a `.largs` recipe; a watch reads a folder or glob of CSV
     files or Apple receipt emails. Both pair it with a rules file and a
     journal to write into. Every path is inside the books folder: the fields
     suggest what the engine finds there, and typing is fine too. For Apple
     receipts with no rules file yet, one button writes the bundled one.

     The app's `dismissible` modal: Escape or Cancel closes, focus is trapped
     and returns to the button that opened it. Enter in any field saves. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {importStore} from "#lib/imports/importStore.svelte.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {
        APPLE_RULES_DEFAULT,
        createBody,
        draftOf,
        emptyDraft,
        fileKindFor,
        hasErrors,
        isFetcher,
        patchBody,
        validateDraft,
        type DraftErrors,
    } from "../sourceModel";
    import {syncStore} from "../syncStore.svelte";
    import type {SourceKind, WireSourceStatus} from "../types";
    import SourcePathField from "./SourcePathField.svelte";

    let {
        mode,
        source = null,
        onClose,
    }: {
        /** "fetcher" for Add a fetcher, "watch" for Watch for files, "edit" with `source`. */
        mode: "fetcher" | "watch" | "edit";
        source?: WireSourceStatus | null;
        onClose: () => void;
    } = $props();

    const headingId = $props.id();
    const journals = $derived((importStore.capabilities?.journals ?? []).filter((j) => j.writable));
    const defaultTarget = untrack(() => importStore.capabilities?.journals.find((j) => j.isRoot)?.id ?? "");

    let draft = $state(
        untrack(() => (mode === "edit" && source !== null ? draftOf(source) : emptyDraft(mode === "fetcher" ? "fetcher" : "csv", defaultTarget)))
    );
    let errors = $state<DraftErrors>({});
    let busy = $state(false);
    let failure = $state<string | null>(null);
    let note = $state<string | null>(null);

    const heading = $derived(mode === "edit" ? `Edit ${source?.label ?? "source"}` : mode === "fetcher" ? "Add a fetcher" : "Watch for files");
    const fetcher = $derived(isFetcher(draft.kind));

    function setKind(kind: SourceKind): void {
        draft.kind = kind;
        errors = {};
    }

    async function createAppleRules(): Promise<void> {
        busy = true;
        failure = null;
        const outcome = await syncStore.appleRules(APPLE_RULES_DEFAULT);
        busy = false;
        if (!outcome.ok) {
            failure = outcome.failure.message;
            return;
        }
        draft.rules = outcome.value;
        note = `Created ${outcome.value}.`;
    }

    async function save(event: SubmitEvent): Promise<void> {
        event.preventDefault();
        if (busy) return;
        errors = validateDraft(draft);
        if (hasErrors(errors)) return;
        busy = true;
        failure = null;
        const outcome =
            mode === "edit" && source !== null
                ? await syncStore.patchSource(source.id, patchBody(source, draft))
                : await syncStore.createSource(createBody(draft));
        busy = false;
        if (outcome.ok) onClose();
        else failure = outcome.failure.message;
    }
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-labelledby={headingId}
    tabindex="-1"
    data-testid="sync-source-form"
    use:dismissible={{trap: true, onDismiss: onClose}}
>
    <form class="modal-box flex max-h-[90vh] w-full max-w-lg flex-col gap-3 overflow-y-auto" onsubmit={(e) => void save(e)} novalidate>
        <header class="flex items-start gap-2">
            <h2 id={headingId} class="text-base font-semibold">{heading}</h2>
            <button type="button" class="btn ml-auto btn-square btn-ghost btn-sm" aria-label="Close" onclick={onClose}>✕</button>
        </header>

        {#if mode === "fetcher"}
            <p class="text-sm text-muted">
                A fetcher downloads transactions from a service's API with a recipe (a .largs file), then imports them with a rules file.
            </p>
        {:else if mode === "watch"}
            <p class="text-sm text-muted">
                Ledgeline imports new files that show up in a folder inside your books folder. Files stay where they are; rows already imported are skipped.
            </p>
            <fieldset class="flex flex-wrap gap-x-4 gap-y-1 text-sm">
                <legend class="mb-1 text-xs">What lands there</legend>
                <label class="flex cursor-pointer items-center gap-2">
                    <input
                        type="radio"
                        class="radio radio-sm"
                        name="source-kind"
                        checked={draft.kind === "csv"}
                        disabled={busy}
                        onchange={() => setKind("csv")}
                    />
                    CSV files
                </label>
                <label class="flex cursor-pointer items-center gap-2">
                    <input
                        type="radio"
                        class="radio radio-sm"
                        name="source-kind"
                        checked={draft.kind === "apple-email"}
                        disabled={busy}
                        onchange={() => setKind("apple-email")}
                    />
                    Apple receipt emails (.eml)
                </label>
            </fieldset>
        {/if}

        <label class="flex flex-col gap-1 text-xs">
            <span>Name</span>
            <input
                type="text"
                class="input w-full input-sm"
                bind:value={draft.label}
                placeholder={fetcher ? "Stripe payouts" : draft.kind === "apple-email" ? "Apple receipts" : "Card statements"}
                disabled={busy}
                data-testid="sync-source-label"
            />
            {#if errors.label !== undefined}<span class="text-error-text" role="alert">{errors.label}</span>{/if}
        </label>

        {#if fetcher}
            <SourcePathField
                bind:value={draft.recipe}
                label="Recipe"
                fileKind="largs"
                placeholder="imports/fetch/service.largs"
                help="A .largs file in your books folder."
                error={errors.recipe ?? null}
                disabled={busy}
                testid="sync-source-recipe"
            />
        {:else}
            {#key draft.kind}
                <SourcePathField
                    bind:value={draft.watch}
                    label="Folder or pattern"
                    fileKind={fileKindFor(draft.kind, "watch")}
                    watch
                    placeholder={draft.kind === "apple-email" ? "inbox/apple/*.eml" : "downloads/card/*.csv"}
                    help="A folder, or a pattern like downloads/*.csv, inside your books folder."
                    error={errors.watch ?? null}
                    disabled={busy}
                    testid="sync-source-watch"
                />
            {/key}
        {/if}

        <SourcePathField
            bind:value={draft.rules}
            label="Rules file"
            fileKind="rules"
            placeholder="imports/rules/service.rules"
            help="The hledger rules file that turns its rows into transactions."
            error={errors.rules ?? null}
            disabled={busy}
            testid="sync-source-rules"
        />
        {#if draft.kind === "apple-email" && draft.rules.trim() === ""}
            <button type="button" class="btn self-start btn-xs" disabled={busy} onclick={() => void createAppleRules()} data-testid="sync-source-apple-rules">
                Create the Apple receipts rules file
            </button>
        {/if}
        {#if note !== null}<p class="text-xs text-muted" role="status">{note}</p>{/if}

        <label class="flex flex-col gap-1 text-xs">
            <span>Write into</span>
            {#if journals.length > 0}
                <select class="select w-full select-sm" bind:value={draft.target} disabled={busy} data-testid="sync-source-target">
                    {#if !journals.some((j) => j.id === draft.target)}<option value={draft.target}>{draft.target || "Choose a journal"}</option>{/if}
                    {#each journals as j (j.id)}<option value={j.id}>{j.label}</option>{/each}
                </select>
            {:else}
                <input
                    type="text"
                    class="input w-full font-mono input-sm"
                    bind:value={draft.target}
                    placeholder="2026.journal"
                    spellcheck="false"
                    disabled={busy}
                    data-testid="sync-source-target"
                />
            {/if}
            {#if errors.target !== undefined}<span class="text-error-text" role="alert">{errors.target}</span>{/if}
        </label>

        <label class="flex cursor-pointer items-center gap-2 text-sm">
            <input type="checkbox" class="toggle toggle-sm" bind:checked={draft.enabled} disabled={busy} />
            Run it with Sync now and auto-sync
        </label>

        {#if failure !== null}<p class="text-sm text-error-text" role="alert">{failure}</p>{/if}

        <div class="flex flex-wrap justify-end gap-2">
            <button type="button" class="btn btn-ghost btn-sm" disabled={busy} onclick={onClose}>Cancel</button>
            <button type="submit" class="btn btn-primary btn-sm" disabled={busy} data-testid="sync-source-save">
                {#if busy}<span class="loading loading-xs loading-spinner"></span>{/if}
                {mode === "edit" ? "Save" : "Add"}
            </button>
        </div>
    </form>
    <button type="button" class="modal-backdrop" aria-label="Close" onclick={onClose}></button>
</div>
