<script lang="ts">
    // Read the same file again after it was corrected. Every answer stays.
    //
    // The browser lets a page read a picked file only as it was when it was
    // picked. One that was saved since has to be chosen again, so the first
    // press tries, and asks for the file when that is refused.
    import {hint} from "#ui/keys/hint.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {importStore} from "../importStore.svelte";
    import {qbJournalStore} from "../qbJournalStore.svelte";

    let {stageId, filename, disabled}: {stageId: string; filename: string | null; disabled: boolean} = $props();

    let input = $state<HTMLInputElement | null>(null);
    /** The held file can't be read any more: it changed on disk. */
    let choose = $state(false);

    async function read(file: File): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        const outcome = await qbJournalStore.reread(url, stageId, file);
        choose = outcome === "changed";
        if (outcome === "read") importStore.replaceOfferedFile(file);
    }

    function press(): void {
        if (disabled || qbJournalStore.rereading) return;
        const held = importStore.offeredFile;
        if (held === null || choose) input?.click();
        else void read(held);
    }

    function picked(event: Event): void {
        const target = event.currentTarget as HTMLInputElement;
        const file = target.files?.[0];
        target.value = "";
        if (file !== undefined) void read(file);
    }

    registerKeys({
        id: "book-reread",
        priority: PRIORITY.widget,
        bindings: [{keys: "R", label: "Read the file again", group: "Imports", enabled: () => !disabled && !qbJournalStore.rereading, run: press}],
    });
</script>

<div class="flex max-w-prose flex-col items-start gap-1 @3xl:max-w-64 @3xl:items-end @3xl:text-right">
    <button
        type="button"
        class="btn btn-sm"
        disabled={disabled || qbJournalStore.rereading}
        title={hint("Read the file again", "R")}
        onclick={press}
        data-testid="book-reread"
    >
        {#if qbJournalStore.rereading}<span class="loading loading-xs loading-spinner"></span>{/if}
        {choose ? "Choose the file again" : "Read the file again"}
    </button>
    <input bind:this={input} type="file" class="hidden" onchange={picked} aria-label="The corrected file" data-testid="book-reread-input" />
    {#if choose}
        <p class="text-sm font-medium" role="status" data-testid="book-reread-choose">
            {filename ?? "The file"} has changed since you picked it, and a page may only read it once you pick it again. Your answers stay.
        </p>
    {:else if qbJournalStore.rereadError !== null}
        <p class="text-sm text-error-text" role="alert" data-testid="book-reread-error">{qbJournalStore.rereadError} What you had is still here.</p>
    {:else if qbJournalStore.rereadNote !== null}
        <p class="text-sm text-muted" role="status" data-testid="book-reread-note">{qbJournalStore.rereadNote}</p>
    {/if}
</div>
