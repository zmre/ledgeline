<!-- Quick log (`l` / `mod+l`, plan 57 §6): one line, `3.1 run type:trail
     yesterday ; hill loop`, read back as you type and logged on `Enter`.
     `Tab` completes a tracker's name. A word after the number that isn't the
     tracker's unit is refused, and a note goes after `;`. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {quickLog} from "../api.js";
    import {complete, completions} from "../format.js";
    import {track} from "../store.svelte.js";
    import type {QuickPreview} from "../types.js";

    registerKeys({id: "quick-log", priority: PRIORITY.overlay, modal: true, bindings: []});

    const PREVIEW_MS = 150;

    let line = $state("");
    let preview = $state<QuickPreview | null>(null);
    let problem = $state<string | null>(null);
    let busy = $state(false);
    let timer: ReturnType<typeof setTimeout> | undefined;
    let asked = 0;

    const names = $derived(track.trackers.map((t) => ({account: t.account, leaf: t.leaf})));
    const suggestions = $derived(completions(line, names));

    function close(): void {
        clearTimeout(timer);
        track.quickOpen = false;
    }

    // Read the line back a moment after typing stops.
    $effect(() => {
        const text = line;
        clearTimeout(timer);
        if (text.trim() === "") {
            preview = null;
            problem = null;
            return;
        }
        timer = setTimeout(() => void read(text), PREVIEW_MS);
        return () => clearTimeout(timer);
    });

    async function read(text: string): Promise<void> {
        const mine = ++asked;
        try {
            const answer = await quickLog(text, track.today(), false);
            if (mine !== asked) return;
            preview = answer.preview;
            problem = null;
        } catch (e) {
            if (mine !== asked) return;
            preview = null;
            problem = e instanceof Error ? e.message : String(e);
        }
    }

    async function submit(): Promise<void> {
        if (line.trim() === "" || busy) return;
        busy = true;
        asked += 1;
        try {
            const answer = await quickLog(line, track.today(), true);
            if (answer.logged !== undefined) track.afterLog(answer.preview.journal, answer.logged, answer.preview.value);
            line = "";
            close();
            await track.load();
        } catch (e) {
            problem = e instanceof Error ? e.message : String(e);
        } finally {
            busy = false;
        }
    }

    function onkeydown(event: KeyboardEvent): void {
        if (event.key === "Enter") {
            event.preventDefault();
            void submit();
        } else if (event.key === "Tab" && !event.shiftKey && suggestions.length > 0) {
            event.preventDefault();
            line = complete(line, suggestions[0]);
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[15vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Quick log"
    data-testid="quick-log"
    use:dismissible={{onDismiss: close, trap: true}}
>
    <div class="modal-box flex max-w-xl flex-col gap-2">
        <label class="input w-full">
            <span class="text-base-content/60">Log</span>
            <!-- svelte-ignore a11y_autofocus -->
            <input
                class="grow"
                placeholder="3.1 run type:trail yesterday ; hill loop"
                autocomplete="off"
                spellcheck="false"
                bind:value={line}
                {onkeydown}
                autofocus
                aria-describedby="quick-log-status"
                data-testid="quick-log-input"
            />
        </label>
        {#if suggestions.length > 0}
            <p class="text-xs text-base-content/60">
                <kbd class="kbd kbd-xs">Tab</kbd>
                {suggestions.join(" · ")}
            </p>
        {/if}
        <div id="quick-log-status" aria-live="polite" class="min-h-6 text-sm">
            {#if problem !== null}
                <p class="text-error" data-testid="quick-log-error">{problem}</p>
            {:else if preview !== null}
                <p data-testid="quick-log-preview">
                    <strong>{preview.tracker}</strong>
                    {preview.value} on {preview.date}{#each preview.tags as tag (tag.name)}&ensp;<code>
                            {tag.name}:{tag.value}
                        </code>{/each}{#if preview.note !== ""}&ensp;“{preview.note}”{/if}
                    <span class="text-base-content/60">— <kbd class="kbd kbd-xs">Enter</kbd> logs it</span>
                </p>
            {:else}
                <p class="text-base-content/60">A tracker, a value, then tags (<code>name:value</code>), a date and <code>; a note</code>, in any order.</p>
            {/if}
        </div>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={close}></button>
</div>
