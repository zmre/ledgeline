<!-- One account, opened in place under its table row (layout B): the summary
     and suggestions on the left, the four sections as tabs (1–4) on the
     right, and the directive preview with Save along the bottom.

     The sheet owns the form. It is seeded once per account and listing
     through PLAIN `let` latches, never `$state` ones: re-seeding must not
     depend on itself (the self-feeding effect that once froze the old
     panel). A new listing re-seeds a clean form; edits stay, and are saved
     against the files they began from, so the engine refuses them when the
     declaration has changed since. A save re-seeds from what the engine
     WROTE, because an index is a parse ordinal and a declare can hand the
     account a new one. -->
<script lang="ts">
    import {tick, untrack} from "svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import type {AccountsApi, AccountsEditorConfig} from "../api";
    import {
        deleteSaveRequest,
        directiveDiff,
        directiveText,
        effectiveType,
        getTag,
        inheritedTag,
        isDirty,
        sameDeclaration,
        setTag,
        targetFileFor,
        toForm,
        toSaveRequest,
        trackerKind,
        TRACK_KEYS,
        validateForm,
        addRow,
        combinedSave,
        declarations,
        declarationsOf,
        withEntry,
        type AccountForm,
        type AccountRow,
        type FormProblem,
    } from "../model";
    import {dismissKey, suggestionsFor, type Suggestion} from "../suggestions";
    import type {AccountEntry, AccountFile, AccountListing} from "../types";
    import AdvancedTab from "./AdvancedTab.svelte";
    import BasicsTab from "./BasicsTab.svelte";
    import DirectivePreview from "./DirectivePreview.svelte";
    import Kbd from "./Kbd.svelte";
    import MoneyTab from "./MoneyTab.svelte";
    import RenameDialog from "./RenameDialog.svelte";
    import {SHEET_TAB_LABELS, SHEET_TABS, type SheetContext, type SheetTab} from "./sheet";
    import SuggestionCards from "./SuggestionCards.svelte";
    import SummaryHeader from "./SummaryHeader.svelte";
    import TrackingTab from "./TrackingTab.svelte";

    let {
        row,
        listing,
        declared,
        childrenOf,
        api,
        config,
        onClose,
        onStep,
        onConflict,
        onRenamed,
        onDirty,
    }: {
        row: AccountRow;
        listing: AccountListing;
        declared: ReadonlyMap<string, AccountEntry>;
        childrenOf: (parent: string | null) => readonly AccountRow[];
        api: AccountsApi;
        config: AccountsEditorConfig;
        onClose: () => void;
        /** `[`/`]`: the previous or next account, sheet kept open. */
        onStep: (delta: number) => void;
        onConflict: () => void;
        onRenamed: (to: string) => void;
        /** Told when the sheet starts or stops holding unsaved edits. */
        onDirty: (dirty: boolean) => void;
    } = $props();

    let base = $state<AccountEntry | null>(null);
    let form = $state<AccountForm>({name: "", tags: [], note: ""});
    /** Edits a suggestion made to ANOTHER account (S4 writes to the parent), saved with this one. */
    let extra = $state<ReadonlyMap<string, AccountForm>>(new Map());
    let tab = $state<SheetTab>("basics");
    let removalStaged = $state(false);
    let problems = $state<FormProblem[]>([]);
    let serverError = $state<string | null>(null);
    let savedAt = $state<number | null>(null);
    let saving = $state(false);
    let renaming = $state(false);
    let copied = $state(false);
    /** Closing was asked for with unsaved edits; the next request discards them. */
    let confirmDiscard = $state(false);
    let target = $state("");
    let root = $state<HTMLElement | null>(null);

    /** The files the form was last in step with: what a save is checked against. */
    let files = $state.raw<readonly AccountFile[]>([]);
    const filesDeclared = $derived(declarations(files));

    // The latches: PLAIN `let`s, so seeding cannot depend on itself.
    let seededFor: string | null = null;
    let seenFiles: readonly AccountFile[] | null = null;
    $effect(() => {
        if (row.name === seededFor && listing.files === seenFiles) return;
        const sameAccount = row.name === seededFor;
        seededFor = row.name;
        seenFiles = listing.files;
        const inStep = untrack(
            () =>
                sameDeclaration(base, row.entry) &&
                [...extra.keys()].every((name) => sameDeclaration(filesDeclared.get(name) ?? null, declared.get(name) ?? null))
        );
        if (sameAccount && inStep) {
            // Nothing the form was read from has changed: follow the declaration to its new line.
            base = row.entry;
            files = listing.files;
            return;
        }
        // It has: edits stay on the files they began from.
        if (sameAccount && untrack(() => dirty)) return;
        files = listing.files;
        base = row.entry;
        form = toForm(row.name, row.entry);
        extra = new Map();
        removalStaged = false;
        problems = [];
        serverError = null;
        savedAt = null;
        confirmDiscard = false;
        target = targetFileFor(row.name, listing.files, declared)?.journalId ?? "";
    });

    const editable = $derived(listing.editable);
    const disabled = $derived(!editable || saving || removalStaged);
    const type = $derived(effectiveType(form, row.info, declared));
    const tracker = $derived(trackerKind(form, row.info, declared));
    const writableFiles = $derived(listing.files.filter((file) => file.writable));
    const dirty = $derived(removalStaged || extra.size > 0 || isDirty(base, form));
    const closed = $derived.by(() => {
        const own = getTag(form, "closed");
        if (own !== null && own !== "") return own;
        return row.info?.closed ?? inheritedTag(row.name, "closed", declared)?.value ?? null;
    });

    const suggestions = $derived(
        suggestionsFor({
            row,
            form,
            childrenOf,
            declared,
            app: config.app,
            bankLinked: config.bankLink?.(row.name) != null,
            dismissed: config.dismissed,
        }).filter((s) => !(s.target !== null && extra.has(s.target)))
    );

    const trackingShown = $derived(
        config.app === "reporter" ||
            tracker !== null ||
            form.tags.some((tag) => TRACK_KEYS.includes(tag.name.toLowerCase())) ||
            TRACK_KEYS.some((key) => inheritedTag(row.name, key, declared) !== null)
    );
    const tabs = $derived(SHEET_TABS.filter((t) => t !== "tracking" || trackingShown));

    const ctx: SheetContext = $derived({
        app: config.app,
        name: row.name,
        form,
        base,
        info: row.info,
        declared,
        files: listing.files,
        type,
        tracker,
        disabled,
        problems,
        bankLink: config.bankLink?.(row.name) ?? null,
        bankLinkWhere: config.bankLinkWhere ?? "bank sync",
        setForm: (next: AccountForm) => {
            form = next;
            savedAt = null;
            confirmDiscard = false;
            if (problems.length > 0) problems = validateForm(next);
        },
    });

    const pieces = $derived(directiveDiff(base?.tags ?? [], form.tags, form.note));
    const where = $derived(base !== null ? `${base.journalId}:${base.line}` : `new line in ${target || "the journal"}`);
    // An account declared more than once: where the others are. hledger reads
    // them as one account with every declaration's tags; edits go to the first.
    const otherDeclarations = $derived(declarationsOf(row.name, listing.files).slice(1));
    const extraLines = $derived([...extra].map(([name, next]) => ({name, pieces: directiveDiff(declared.get(name)?.tags ?? [], next.tags, next.note)})));

    $effect(() => {
        config.onDirtyChange?.(dirty);
        onDirty(dirty);
    });
    $effect(() => () => {
        config.onDirtyChange?.(false);
        onDirty(false);
    });

    function fileOf(journalId: string): AccountFile | null {
        return files.find((file) => file.journalId === journalId) ?? null;
    }

    function fail(message: string, conflict: boolean): void {
        serverError = message;
        if (conflict) onConflict();
    }

    async function save(): Promise<void> {
        if (!editable || saving) return;
        serverError = null;
        if (removalStaged) {
            const entry = base;
            const file = entry === null ? null : fileOf(entry.journalId);
            if (entry === null || file === null) return fail("No journal file is available to write to.", false);
            saving = true;
            const outcome = await api.saveFile(file.journalId, deleteSaveRequest(file.revision, entry.index));
            saving = false;
            if (!outcome.ok) return fail(outcome.failure.message, outcome.failure.conflict);
            config.reload();
            onClose();
            return;
        }
        problems = validateForm(form);
        const extraProblem = [...extra.values()].flatMap((other) => validateForm(other))[0];
        if (problems.length > 0 || extraProblem !== undefined) {
            if (extraProblem !== undefined && problems.length === 0) serverError = extraProblem.message;
            return;
        }
        const own = base === null ? fileOf(target) : fileOf(base.journalId);
        if (own === null) return fail("No journal file is available to write to.", false);
        saving = true;
        let written: readonly AccountFile[];
        if (extra.size === 0) {
            const outcome = await api.saveFile(own.journalId, toSaveRequest(own.revision, base, form));
            saving = false;
            if (!outcome.ok) return fail(outcome.failure.message, outcome.failure.conflict);
            written = [outcome.value];
        } else {
            const combined = combinedSave(form, base, own, extra, files, filesDeclared);
            if (!combined.ok) {
                saving = false;
                return fail(combined.message, false);
            }
            const outcome = await api.saveFiles(combined.body);
            saving = false;
            if (!outcome.ok) return fail(outcome.failure.message, outcome.failure.conflict);
            written = outcome.value;
        }
        const named = written.flatMap((file) => file.accounts).filter((entry) => entry.name === form.name);
        // The declaration just written: the same line when it still is one,
        // so an account declared twice in one file keeps its first.
        const after = named.find((entry) => base !== null && entry.journalId === base.journalId && entry.index === base.index) ?? named[0] ?? null;
        base = after;
        files = files.map((file) => written.find((next) => next.journalId === file.journalId) ?? file);
        form = toForm(form.name, after);
        extra = new Map();
        savedAt = Date.now();
        config.reload();
    }

    function revert(): void {
        form = toForm(row.name, base);
        extra = new Map();
        removalStaged = false;
        problems = [];
        serverError = null;
        confirmDiscard = false;
    }

    /** Close, asking first when there are edits to lose. */
    export function requestClose(): void {
        if (dirty && !confirmDiscard) {
            confirmDiscard = true;
            return;
        }
        onClose();
    }

    async function focusIn(selector: string): Promise<void> {
        await tick();
        root?.querySelector<HTMLElement>(selector)?.focus();
    }

    function apply(suggestion: Suggestion, choice?: string): void {
        if (suggestion.rule === "S2") {
            tab = "basics";
            void focusIn("[data-testid='accounts-type'] [tabindex='0']");
            return;
        }
        const value = choice ?? suggestion.value;
        if (suggestion.target === null) {
            ctx.setForm(setTag(form, suggestion.tag, value));
        } else {
            const current = extra.get(suggestion.target) ?? toForm(suggestion.target, declared.get(suggestion.target) ?? null);
            extra = withEntry(extra, suggestion.target, setTag(current, suggestion.tag, value));
        }
        // T1 is an explicit "Save as a tracker": it writes the tag now.
        if (suggestion.rule === "T1") void save();
    }

    function addTag(): void {
        tab = "advanced";
        ctx.setForm(addRow(form));
        void tick().then(() => {
            const names = root?.querySelectorAll<HTMLElement>("[data-testid='accounts-tag-name']");
            names?.[names.length - 1]?.focus();
        });
    }

    async function copy(): Promise<void> {
        const text = directiveText(form.name, form.tags, form.note);
        try {
            await (config.copy ?? ((t: string) => navigator.clipboard.writeText(t)))(text);
            copied = true;
            setTimeout(() => (copied = false), 1500);
        } catch {
            serverError = "Couldn't copy to the clipboard.";
        }
    }

    const openFile = $derived(config.openFile !== undefined && base !== null ? () => config.openFile?.(base?.journalId ?? "", base?.line ?? 0) : null);
    const firstApplicable = $derived(suggestions.find((s) => s.choices.length === 0 && !s.primary) ?? null);
    const asTracker = $derived(suggestions.find((s) => s.rule === "T1") ?? null);
    const group = untrack(() => config.keyGroup);

    registerKeys({
        id: "accounts-sheet",
        priority: PRIORITY.widget,
        bindings: [
            ...SHEET_TABS.map((id, at) => ({
                keys: String(at + 1),
                label: `Open ${SHEET_TAB_LABELS[id]}`,
                group,
                enabled: () => tabs.includes(id),
                run: () => (tab = id),
            })),
            {
                keys: "a",
                label: "Apply the first suggestion",
                group,
                enabled: () => editable && !saving && firstApplicable !== null,
                run: () => firstApplicable !== null && apply(firstApplicable),
            },
            {
                keys: "T",
                label: "Save as a tracker",
                group,
                enabled: () => editable && !saving && asTracker !== null,
                run: () => asTracker !== null && apply(asTracker),
            },
            {keys: "t", label: "Add a tag", group, enabled: () => editable && !saving && !removalStaged, run: addTag},
            {
                keys: "E",
                label: "Edit the directive text",
                group,
                enabled: () => editable,
                run: () => {
                    tab = "advanced";
                    void focusIn("[data-testid='accounts-directive-text']");
                },
            },
            {keys: "y", label: "Copy the directive", group, run: () => void copy()},
            {keys: "o", label: "Open the declaring file", group, enabled: () => openFile !== null, run: () => openFile?.()},
            {keys: "[", label: "Previous account, sheet kept open", group, run: () => onStep(-1)},
            {keys: "]", label: "Next account, sheet kept open", group, run: () => onStep(1)},
            {keys: "mod+s", label: "Save the account", group, fields: true, enabled: () => editable && dirty, run: () => void save()},
            {keys: "z", label: "Revert unsaved changes", group, enabled: () => dirty && !saving, run: revert},
            {
                keys: "mod+Backspace",
                label: "Remove the declaration (Save confirms)",
                group,
                enabled: () => editable && !saving && base !== null,
                run: () => (removalStaged = !removalStaged),
            },
            {keys: "r", label: "Rename the account", group, enabled: () => editable && !dirty, run: () => (renaming = true)},
            {keys: "Escape", label: "Close the account", group, run: requestClose},
        ],
    });

    /** Escape in a field leaves the field; the next one closes the sheet. */
    function onKeydown(event: KeyboardEvent): void {
        const field = event.target as HTMLElement | null;
        if (event.key === "Escape" && field !== null && field.matches("input, select, textarea")) field.blur();
    }
    $effect(() => {
        const el = root;
        if (el === null) return;
        el.addEventListener("keydown", onKeydown);
        return () => el.removeEventListener("keydown", onKeydown);
    });
</script>

<section
    bind:this={root}
    class="flex flex-col gap-3 rounded-box border border-base-content/15 bg-base-100 p-3"
    aria-label="Edit {row.name}"
    tabindex="-1"
    data-testid="accounts-sheet"
    data-account={row.name}
>
    <div class="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,22rem)_minmax(0,1fr)]">
        <div class="flex min-w-0 flex-col gap-3">
            <SummaryHeader name={row.name} display={getTag(form, "name") ?? ""} {type} {tracker} entry={base} info={row.info} {closed} onOpenFile={openFile} />
            <SuggestionCards {suggestions} disabled={!editable || saving} onApply={apply} onDismiss={(s) => config.onDismiss(dismissKey(s.rule, row.name))} />
        </div>
        <div class="flex min-w-0 flex-col gap-3">
            <div role="tablist" class="tabs-border tabs" aria-label="Sections">
                {#each tabs as id (id)}
                    <button
                        type="button"
                        role="tab"
                        class="tab gap-1 {tab === id ? 'tab-active' : ''}"
                        aria-selected={tab === id}
                        onclick={() => (tab = id)}
                        data-testid="accounts-tab-{id}"
                    >
                        {SHEET_TAB_LABELS[id]}
                        <Kbd keys={String(SHEET_TABS.indexOf(id) + 1)} />
                    </button>
                {/each}
            </div>
            {#if removalStaged}
                <div class="alert py-2 text-sm alert-warning" data-testid="accounts-removal-warning">
                    <span>Saving removes this declaration. Any transactions that still use "{row.name}" are untouched.</span>
                </div>
            {/if}
            <div role="tabpanel" class:opacity-50={removalStaged}>
                {#if tab === "basics"}
                    <BasicsTab {ctx} renameDisabled={!editable || dirty} onRename={() => (renaming = true)} />
                {:else if tab === "money"}
                    <MoneyTab {ctx} />
                {:else if tab === "tracking"}
                    <TrackingTab {ctx} goalLink={config.goalLink ?? null} />
                {:else}
                    <AdvancedTab
                        {ctx}
                        bind:target
                        {writableFiles}
                        {removalStaged}
                        removalDisabled={!editable || saving}
                        onToggleRemoval={() => (removalStaged = !removalStaged)}
                        onOpenFile={openFile}
                    />
                {/if}
            </div>
        </div>
    </div>

    <footer class="flex flex-col gap-2 border-t border-base-content/10 pt-2 sm:flex-row sm:items-end sm:justify-between">
        <div class="flex min-w-0 flex-col gap-1">
            <div class="flex flex-wrap items-center gap-2 text-xs text-muted">
                <span>{dirty ? "Will write" : "Directive"} · {where}</span>
                <button type="button" class="link" onclick={() => void copy()}>{copied ? "Copied" : "Copy"}</button>
                <Kbd keys="y" />
            </div>
            <DirectivePreview name={row.name} {pieces} removing={removalStaged} />
            {#if otherDeclarations.length > 0}
                <p class="text-xs text-muted" data-testid="accounts-repeated">
                    Also declared at {otherDeclarations.map((entry) => `${entry.journalId}:${entry.line}`).join(", ")}. hledger reads every declaration's tags,
                    so a tag set there still applies; edits here change only {where}. Delete the extra declarations to keep one.
                </p>
            {/if}
            {#each extraLines as line (line.name)}
                <div class="text-xs text-muted">and {line.name}:</div>
                <DirectivePreview name={line.name} pieces={line.pieces} />
            {/each}
        </div>
        <div class="flex shrink-0 flex-wrap items-center gap-2">
            {#if dirty}
                <span class="badge badge-sm badge-warning" data-testid="accounts-dirty">Unsaved</span>
            {:else if savedAt !== null}
                <span class="badge badge-sm badge-success" data-testid="accounts-saved">Saved</span>
            {:else}
                <span class="text-xs text-muted">No changes</span>
            {/if}
            <button type="button" class="btn btn-ghost btn-sm" disabled={!dirty || saving} onclick={revert} data-testid="accounts-revert">
                Revert <Kbd keys="z" />
            </button>
            <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={!editable || saving || !dirty}
                onclick={() => void save()}
                data-testid="accounts-save"
            >
                {#if saving}<span class="loading loading-xs loading-spinner"></span>{/if}
                Save <Kbd keys="mod+s" />
            </button>
        </div>
    </footer>

    {#if confirmDiscard && dirty}
        <div class="flex items-center gap-2 rounded-box bg-warning/15 px-3 py-2 text-sm" role="alert" data-testid="accounts-confirm-discard">
            <span class="mr-auto">Discard your changes? Escape again discards.</span>
            <button type="button" class="btn btn-warning btn-xs" onclick={requestClose}>Discard</button>
            <button type="button" class="btn btn-xs" onclick={() => (confirmDiscard = false)}>Keep editing</button>
        </div>
    {/if}
    {#if problems.length > 0}
        <ul class="alert list-inside list-disc rounded-box py-2 text-sm alert-error" data-testid="accounts-client-errors">
            {#each problems as problem, i (i)}<li>{problem.message}</li>{/each}
        </ul>
    {/if}
    {#if serverError !== null}
        <div class="alert items-start rounded-box py-2 text-sm alert-error" role="alert" data-testid="accounts-server-error"><span>{serverError}</span></div>
    {/if}
</section>

{#if renaming}
    <RenameDialog
        from={row.name}
        {api}
        keyGroup={group}
        onClose={() => (renaming = false)}
        {onConflict}
        onRenamed={(to) => {
            renaming = false;
            config.reload();
            onRenamed(to);
        }}
    />
{/if}
