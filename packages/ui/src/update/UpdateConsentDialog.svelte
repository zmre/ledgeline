<!-- Ask once whether to check for newer versions on startup (plan 53 U1, U13).
     Focus starts on Yes, so Enter says yes; Escape, the backdrop and No all
     save "off", the privacy-safe reading. The page beneath has no keys while
     it is up. `data-update-dialog` keeps it out of the "another modal is
     open" test that holds these dialogs back. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";

    let {
        appName,
        settingsPlace,
        busy = false,
        onAnswer,
    }: {
        /** "Ledgeline" or "Ledgeline Invoicer". */
        appName: string;
        /** Where the setting lives: "Settings → General". */
        settingsPlace: string;
        busy?: boolean;
        onAnswer: (yes: boolean) => void;
    } = $props();

    registerKeys({id: "update-consent", priority: PRIORITY.overlay, modal: true, bindings: []});

    const uid = $props.id();
    const no = (): void => {
        if (!busy) onAnswer(false);
    };
</script>

<div class="modal-open modal" role="presentation" data-update-dialog>
    <div
        class="modal-box flex max-w-md flex-col gap-3"
        role="dialog"
        aria-modal="true"
        aria-labelledby="{uid}-title"
        aria-describedby="{uid}-body"
        data-testid="update-consent"
        use:dismissible={{onDismiss: no, trap: true, initial: "[data-primary]"}}
    >
        <h2 id="{uid}-title" class="text-lg font-semibold">Check for newer versions on startup?</h2>
        <p id="{uid}-body" class="text-sm">{appName} asks GitHub for the latest version number. Nothing about you or your books is sent.</p>
        <div class="modal-action mt-0 flex-wrap">
            <button type="button" class="btn btn-ghost btn-sm" onclick={no} disabled={busy} data-testid="update-consent-no">No</button>
            <button type="button" class="btn btn-primary btn-sm" onclick={() => onAnswer(true)} disabled={busy} data-primary data-testid="update-consent-yes">
                {#if busy}<span class="loading loading-xs loading-spinner"></span>{/if}
                Yes, check
            </button>
        </div>
        <p class="text-xs text-muted">You can change this in {settingsPlace}.</p>
    </div>
    <button type="button" class="modal-backdrop" aria-label="No" onclick={no} tabindex="-1">close</button>
</div>
