<!-- Settings → General's "Editor": the external editor, shared with
     Ledgeline and the invoicer through the global ui-prefs.toml. When it is
     on, "Edit markdown" and `E` open the report in it. Hidden where the
     engine can't launch programs. -->
<script lang="ts">
    import {onMount} from "svelte";
    import ExternalEditorSettings from "#ui/externalEditor/ExternalEditorSettings.svelte";
    import {app} from "#lib/app.svelte.js";
    import {externalEditor} from "#lib/externalEditor.svelte.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";

    onMount(() => {
        void externalEditor.refresh();
    });

    // The controls refresh the status after each save, so a failure is said here and not thrown.
    async function saving(save: Promise<void>): Promise<void> {
        try {
            await save;
        } catch (error) {
            app.say(`The setting wasn't saved: ${error instanceof Error ? error.message : String(error)}`, "error");
        }
    }
</script>

{#if externalEditor.supported}
    <section class="mt-6 flex flex-col gap-1" aria-label="Editor" data-testid="editor-settings-section">
        <h3 class="font-semibold">Editor</h3>
        <ExternalEditorSettings
            editor={externalEditor}
            enabled={uiPrefs.externalEditor}
            command={uiPrefs.externalEditorCommand}
            setEnabled={(on) => saving(uiPrefs.setExternalEditor(on))}
            setCommand={(command) => saving(uiPrefs.setExternalEditorCommand(command))}
        />
    </section>
{/if}
