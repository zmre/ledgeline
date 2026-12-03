<!-- The update checker's two dialogs, mounted once in each app's root layout
     (plan 53 WP4). Which one shows, if any, is `showConsent`/`showAvailable`;
     this adds only the one input that is read off the page rather than
     passed in: whether another modal is up. It is re-read once a second, and
     only while a dialog is waiting to show, so an idle app does no work. -->
<script lang="ts">
    import type {UpdateChecker} from "./checker.svelte.js";
    import {otherModalOpen, showAvailable, showConsent, type PromptContext} from "./update.js";
    import UpdateAvailableDialog from "./UpdateAvailableDialog.svelte";
    import UpdateConsentDialog from "./UpdateConsentDialog.svelte";

    let {
        checker,
        ledgerOpen,
        settingsPlace,
    }: {
        checker: UpdateChecker;
        /** A ledger or books open, and not a first-run flow (U11). */
        ledgerOpen: boolean;
        /** Where the setting lives, for the consent dialog's footnote. */
        settingsPlace: string;
    } = $props();

    /** How often a waiting dialog looks again for the modal holding it back. */
    const MODAL_RECHECK_MS = 1000;

    let otherModal = $state(false);
    let answering = $state(false);

    const context = (blocked: boolean): PromptContext => ({
        status: checker.status,
        pref: checker.pref,
        ledgerOpen,
        otherModal: blocked,
        dismissed: checker.dismissed,
    });
    // Would one show if nothing else were open? Then watch for the other modal.
    const waiting = $derived(showConsent(context(false)) || showAvailable(context(false)));
    $effect(() => {
        if (!waiting) return;
        otherModal = otherModalOpen();
        const timer = setInterval(() => (otherModal = otherModalOpen()), MODAL_RECHECK_MS);
        return () => clearInterval(timer);
    });

    // Held while the consent's answer is saved and its first check runs, so
    // the dialog doesn't vanish and come back as the pref changes under it.
    const consent = $derived(answering || showConsent(context(otherModal)));
    const available = $derived(!consent && showAvailable(context(otherModal)));

    async function answer(yes: boolean): Promise<void> {
        answering = true;
        try {
            await checker.answerConsent(yes);
        } finally {
            answering = false;
        }
    }

    // After the click, so the link's own navigation runs before it unmounts.
    const opened = (): void => void setTimeout(() => checker.dismiss(), 0);
</script>

{#if consent}
    <UpdateConsentDialog appName={checker.appName} {settingsPlace} busy={answering} onAnswer={(yes) => void answer(yes)} />
{:else if available && checker.status !== null && checker.status.latest !== null && checker.status.url !== null}
    <UpdateAvailableDialog
        appName={checker.appName}
        current={checker.status.current}
        latest={checker.status.latest}
        url={checker.status.url}
        cargo={checker.status.cargo}
        crate={checker.crate}
        onOpen={opened}
        onNotNow={() => checker.dismiss()}
        onSkip={() => void checker.skip()}
    />
{/if}
