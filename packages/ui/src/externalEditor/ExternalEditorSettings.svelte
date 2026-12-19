<!-- Settings' external editor controls, shared by every app's settings
     screen: the on/off toggle, the command with its placeholders, and what
     the engine found. Both settings are this computer's only (the global
     ui-prefs.toml). The host hides this when the engine can't launch programs
     at all (`editor.supported`), and hands in the two saved values and their
     setters; it refreshes the status itself after each save. -->
<script lang="ts">
    import {FILE_PLACEHOLDER, LINE_PLACEHOLDER} from "./externalEditor.js";
    import type {ExternalEditor} from "./store.svelte.js";

    let {
        editor,
        enabled,
        command,
        setEnabled,
        setCommand,
        keyHint = true,
    }: {
        editor: ExternalEditor;
        enabled: boolean;
        command: string | null;
        /** Resolve once the engine has the value. */
        setEnabled: (on: boolean) => Promise<void>;
        setCommand: (command: string | null) => Promise<void>;
        /** Mention the `E` key: off in an app that has no such key (the invoicer). */
        keyHint?: boolean;
    } = $props();

    // The field's text while it is being edited; saved on blur or Enter.
    let draft = $state<string | null>(null);
    const shown = $derived(draft ?? command ?? "");
    const status = $derived(editor.status);

    async function toggle(box: HTMLInputElement): Promise<void> {
        try {
            await setEnabled(box.checked);
            await editor.refresh();
        } finally {
            // A refused save leaves `enabled` as it was, so Svelte has nothing
            // to re-render: put the box back by hand.
            box.checked = enabled;
        }
    }

    async function save(): Promise<void> {
        if (draft === null) return;
        const next = draft.trim() === "" ? null : draft.trim();
        draft = null;
        if (next === command) return;
        await setCommand(next);
        await editor.refresh();
    }
</script>

<div class="flex flex-col gap-3" data-testid="external-editor-settings">
    <label class="flex cursor-pointer items-center gap-3">
        <input
            type="checkbox"
            class="toggle toggle-primary"
            checked={enabled}
            onchange={(e) => void toggle(e.currentTarget)}
            data-testid="external-editor-toggle"
        />
        <span>Edit files in my own editor</span>
    </label>
    <label class="flex flex-col gap-1">
        <span class="text-sm">Editor command</span>
        <input
            type="text"
            class="input w-full font-mono input-sm"
            placeholder="$VISUAL"
            spellcheck="false"
            autocomplete="off"
            autocapitalize="off"
            value={shown}
            oninput={(e) => (draft = e.currentTarget.value)}
            onblur={() => void save()}
            onkeydown={(e) => {
                if (e.key === "Enter") {
                    e.preventDefault();
                    void save();
                } else if (e.key === "Escape" && draft !== null) {
                    e.preventDefault();
                    e.stopPropagation();
                    draft = null;
                }
            }}
            data-testid="external-editor-command"
        />
    </label>
    <p class="text-sm text-muted">
        <code>{FILE_PLACEHOLDER}</code> is the file and <code>{LINE_PLACEHOLDER}</code> the line, for example
        <code>neovide {FILE_PLACEHOLDER} +{LINE_PLACEHOLDER}</code>. With no
        <code>{FILE_PLACEHOLDER}</code>, the file goes last. Leave it empty to use <code>$VISUAL</code>. Kept on this computer only.
    </p>
    {#if status !== null && status.enabled}
        <p class="text-sm" role="status" data-testid="external-editor-status">
            {#if status.available && status.program !== null}
                Opens with <code>{status.program}</code>.{#if keyHint}
                    Press <kbd class="kbd kbd-sm">E</kbd> to edit what's selected.{/if}
            {:else if status.problem !== null}
                <span class="text-error-text">{status.problem}</span>
            {/if}
        </p>
    {/if}
</div>
