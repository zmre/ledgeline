<!-- Appearance (`mod+,`): the shared theme and text size. Reporter's own
     settings (`[reporter]`) come with later phases. -->
<script lang="ts">
    import AppearancePanel from "#ui/theme/AppearancePanel.svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";

    registerKeys({id: "settings", priority: PRIORITY.overlay, modal: true, bindings: []});
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Appearance"
    data-testid="settings"
    use:dismissible={{onDismiss: () => (app.settingsOpen = false), trap: true}}
>
    <div class="modal-box max-w-3xl">
        <div class="mb-3 flex items-center">
            <h3 class="mr-auto text-lg font-semibold">Appearance</h3>
            <button type="button" class="btn btn-sm" data-control onclick={() => (app.settingsOpen = false)}>Done</button>
        </div>
        <AppearancePanel theme={uiPrefs.theme} uiScale={uiPrefs.uiScale} onTheme={(id) => (uiPrefs.theme = id)} onScale={(s) => (uiPrefs.uiScale = s)} />
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (app.settingsOpen = false)}></button>
</div>
