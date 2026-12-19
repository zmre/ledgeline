<script lang="ts">
    // Settings → General: app-wide options. The opt-in update check (the
    // startup toggle, Check now and what the check sends), and the external
    // editor `E` opens. Both are this computer's only, never pinnable (a
    // ledger's own file can't turn either on). Each section shows only where
    // the engine offers it, and the tab only where one of them does; a
    // `?tab=general` left over from elsewhere says so instead of showing an
    // empty page.
    import UpdateSettings from "#ui/update/UpdateSettings.svelte";
    import ExternalEditorSettings from "#ui/externalEditor/ExternalEditorSettings.svelte";
    import {editor} from "#lib/externalEditor/store.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {updates} from "#lib/update/store.svelte.js";
</script>

<section class="flex max-w-3xl flex-col gap-6" data-testid="settings-general">
    {#if updates.available}
        <section class="flex flex-col gap-3">
            <h2 class="text-base font-semibold">Updates</h2>
            <UpdateSettings checker={updates} />
        </section>
    {/if}
    {#if editor.supported}
        <section class="flex flex-col gap-3">
            <h2 class="text-base font-semibold">External editor</h2>
            <ExternalEditorSettings
                {editor}
                enabled={settings.externalEditor}
                command={settings.externalEditorCommand}
                setEnabled={(on) => settings.setExternalEditor(on)}
                setCommand={(command) => settings.setExternalEditorCommand(command)}
            />
        </section>
    {/if}
    {#if !updates.available && !editor.supported}
        <p class="text-sm text-muted">This copy of Ledgeline doesn't check for updates. Its version is managed by the way it was installed.</p>
    {/if}
</section>
