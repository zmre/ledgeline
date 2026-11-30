<!-- "Downloading 3 files from iCloud…" (plan 51 V11): in the iOS app, the books
     open without the notes and templates a cloud provider hasn't downloaded
     yet, so a list can be short a customer or an invoice for a moment. This
     quiet line says which are on their way; it goes once a refresh has read
     them in (the layout re-reads `GET /api/books` on every change).
     Presentational. -->
<script lang="ts">
    import {downloadingText} from "#lib/downloads.js";

    interface Props {
        /** `GET /api/books` `downloading`: books-relative paths. */
        paths: readonly string[] | undefined;
        /** `downloadingFrom`: "iCloud", or null. */
        provider?: string | null;
    }

    let {paths, provider = null}: Props = $props();

    const text = $derived(downloadingText(paths, provider));
</script>

{#if text !== null}
    <p class="mb-3 flex items-center gap-2 text-sm text-base-content/70" role="status" data-testid="downloading-notice">
        <span class="loading loading-xs loading-spinner" aria-hidden="true"></span>
        <span>{text} They appear here as they arrive.</span>
    </p>
{/if}
