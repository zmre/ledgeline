<script lang="ts">
    // The Invoices page's word on Ledgeline Invoicer: what this page does,
    // what the separate Invoicer app does, and a button that opens the
    // Invoicer on these books where the host can (`/api/invoicer`). The
    // desktop posts and the shell starts it; the iOS app follows a link the
    // web view opens outside the app; a browser gets the docs link only.
    import {classify} from "#lib/api/editFailure.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {decodeInvoicerStatus, NO_INVOICER, type InvoicerStatus} from "../invoicer";

    /** The Invoicer's user docs, linked whether or not the button is offered. */
    const DOCS = "https://zmre.github.io/ledgeline/invoicer/";

    let status = $state<InvoicerStatus>(NO_INVOICER);
    let opening = $state(false);
    let failure = $state<string | null>(null);

    $effect(() => {
        const serverUrl = settings.serverUrl;
        status = NO_INVOICER;
        if (serverUrl === null) return;
        let current = true;
        new LedgelineApi(serverUrl)
            .invoicerStatus()
            .then(decodeInvoicerStatus)
            .then(
                (next) => {
                    if (current) status = next;
                },
                // An engine that predates the route, or can't answer: no button.
                () => undefined
            );
        return () => {
            current = false;
        };
    });

    async function open(): Promise<void> {
        const serverUrl = settings.serverUrl;
        if (serverUrl === null || opening) return;
        opening = true;
        failure = null;
        try {
            await new LedgelineApi(serverUrl).openInvoicer();
        } catch (cause) {
            failure = classify(cause).message;
        } finally {
            opening = false;
        }
    }
</script>

<div class="flex flex-col gap-2 text-sm" data-testid="invoicer-note">
    <p class="max-w-prose text-muted" data-testid="invoicer-explanation">
        This page matches the invoices and bills already in your journal to the payments that settle them, and shows what is still open. Ledgeline Invoicer is a
        separate app for writing invoices: customers, drafts, PDFs from your templates, and billing tracked time. On accrual books, each invoice you send from
        it is booked into this journal and shows up here to match.
    </p>
    <div class="flex flex-wrap items-center gap-3">
        {#if status.link !== null}
            <a class="btn btn-sm" href={status.link} rel="external" data-testid="invoicer-open">Open Ledgeline Invoicer</a>
        {:else if status.canOpen}
            <button type="button" class="btn btn-sm" disabled={opening} onclick={() => void open()} data-testid="invoicer-open">
                {opening ? "Opening…" : "Open Ledgeline Invoicer"}
            </button>
        {/if}
        <a class="link" href={DOCS} target="_blank" rel="noopener noreferrer" data-testid="invoicer-docs">About Ledgeline Invoicer</a>
    </div>
    {#if failure !== null}
        <p class="text-error-text" role="alert" data-testid="invoicer-failed">{failure}</p>
    {/if}
</div>
