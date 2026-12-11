<!-- A safety net around one part of a page: an exception while rendering it
     (or in one of its effects) shows a message with "Try again" in its place,
     and the rest of the page — the tab strip, the header — keeps working.
     Without it the whole app falls through to SvelteKit's error page.

     The error goes to the console and to the engine's log
     (`reportClientError`). Errors in event handlers are not caught here; the
     window listeners report those.

     `resetKey` clears a failure when it changes: pass the route or the tab, so
     moving to another page or tab tries again instead of keeping the
     message. -->
<script lang="ts">
    import {untrack, type Snippet} from "svelte";
    import CopyDetailsButton from "./CopyDetailsButton.svelte";
    import {buildReport, currentRoute, detailsText, errorDetails, reportClientError} from "./report.js";

    let {
        label,
        testid = "error-boundary",
        resetKey,
        children,
    }: {
        /** What failed, as a noun phrase: "The Prices settings". */
        label: string;
        /** `data-testid` for the failure alert. */
        testid?: string;
        /** A failure is cleared when this changes (the route, the tab). */
        resetKey?: unknown;
        children: Snippet;
    } = $props();

    // The failed boundary's reset, held until `resetKey` moves. Plain, not
    // state: the effect below must re-run for the key only.
    let pendingReset: (() => void) | null = null;

    function onerror(error: unknown, reset: () => void): void {
        console.error(error);
        reportClientError(buildReport("boundary", error, currentRoute()));
        pendingReset = reset;
    }

    // Only a CHANGE of key resets: the first run sees the key a failure on
    // mount happened under, and resetting then would just fail again.
    let seenKey: unknown = untrack(() => resetKey);
    $effect(() => {
        const key = resetKey;
        if (Object.is(key, seenKey)) return;
        seenKey = key;
        const reset = pendingReset;
        if (reset === null) return;
        pendingReset = null;
        untrack(reset);
    });
</script>

<svelte:boundary {onerror}>
    {@render children()}

    {#snippet failed(error, reset)}
        {@const details = errorDetails(error)}
        <div class="alert flex flex-col items-start gap-2 rounded-box px-3 py-3 text-sm alert-error" role="alert" data-testid={testid}>
            <span><strong>{label} hit an error.</strong> {details.message}</span>
            <div class="flex flex-wrap gap-2">
                <button
                    type="button"
                    class="btn btn-sm"
                    onclick={() => {
                        pendingReset = null;
                        reset();
                    }}
                >
                    Try again
                </button>
                <CopyDetailsButton text={() => detailsText({message: details.message, route: currentRoute(), stack: details.stack})} />
            </div>
        </div>
    {/snippet}
</svelte:boundary>
