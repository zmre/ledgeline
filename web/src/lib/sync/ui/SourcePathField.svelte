<!-- One books-relative path in the source form: a combobox over the files the
     engine finds for that kind (recipes, rules, CSVs, emails), with typed
     entry allowed. A watch field also offers each folder and its `*.ext` glob.
     The check beside it is the same one the form runs before saving. -->
<script lang="ts">
    import Combobox from "#ui/components/Combobox.svelte";
    import type {ComboOption} from "#ui/ui/comboMatch.js";
    import {checkBooksPath, watchSuggestions} from "../sourceModel";
    import {syncStore} from "../syncStore.svelte";
    import type {SourceFileKind} from "../types";

    let {
        value = $bindable(""),
        label,
        fileKind,
        watch = false,
        placeholder = "",
        help,
        error = null,
        disabled = false,
        testid,
    }: {
        value?: string;
        label: string;
        fileKind: SourceFileKind;
        /** A watch field: globs allowed, folders and globs suggested first. */
        watch?: boolean;
        placeholder?: string;
        help?: string;
        /** The form's own check, shown after a save was tried. */
        error?: string | null;
        disabled?: boolean;
        testid?: string;
    } = $props();

    let found = $state.raw<string[]>([]);
    let touched = $state(false);

    $effect(() => {
        const kind = fileKind;
        let stale = false;
        void syncStore.sourceFiles(kind).then((outcome) => {
            if (!stale) found = outcome.ok ? outcome.value : [];
        });
        return () => {
            stale = true;
        };
    });

    const options = $derived.by((): ComboOption[] => {
        const paths = watch ? watchSuggestions(found, fileKind) : found;
        return paths.map((p) => ({value: p, label: p}));
    });
    // Live once the field has been left with text in it; else only the form's check, after Save.
    const shown = $derived(error ?? (touched && value.trim() !== "" ? checkBooksPath(value, {glob: watch}) : null));
</script>

<div class="flex flex-col gap-1 text-xs">
    <span>{label}</span>
    <div class="font-mono">
        <Combobox bind:value {options} {label} {placeholder} {disabled} {testid} onCommit={() => (touched = true)} />
    </div>
    {#if shown !== null}
        <span class="text-error-text" role="alert">{shown}</span>
    {:else if help !== undefined}
        <span class="text-muted">{help}</span>
    {/if}
</div>
