<!-- Erase leftover copies: books that are protected now may have been open
     unprotected before, and what Ledgeline kept about them then is still on
     this Mac. The engine can't tell whose it is, so it goes for every ledger,
     and the question says so first. -->
<script lang="ts">
    import {LedgelineApi} from "#lib/api/native.js";
    import {settings} from "#lib/stores/settings.svelte.js";

    let asking = $state(false);
    let busy = $state(false);
    /** Whether there was anything to erase; null before the first answer. */
    let erased = $state<boolean | null>(null);
    let failure = $state<string | null>(null);

    function ask(): void {
        erased = null;
        failure = null;
        asking = true;
    }

    async function erase(): Promise<void> {
        const url = settings.serverUrl;
        if (url === null || busy) return;
        busy = true;
        try {
            erased = await new LedgelineApi(url).booksEraseLeftovers();
        } catch (error) {
            failure = error instanceof Error ? error.message : String(error);
        } finally {
            busy = false;
            asking = false;
        }
    }
</script>

<section class="flex max-w-3xl flex-col gap-3" data-testid="erase-leftovers">
    <h2 class="text-base font-semibold">Leftover copies</h2>
    <p class="text-sm text-muted">
        If you used these books before they were in a protected file, Ledgeline may still have copies of parts of them on this Mac.
    </p>
    {#if asking}
        <div class="flex flex-wrap items-center gap-2 rounded border border-warning/40 px-3 py-2 text-sm" role="alert" data-testid="erase-leftovers-confirm">
            <span class="grow basis-64">
                Erase them for all your unprotected books? You won't be able to undo older assistant changes, and bank sync's list of recent results and its
                copies of downloaded files go too. Your journals, settings and saved reports stay.
            </span>
            <button type="button" class="btn btn-warning btn-xs" disabled={busy} onclick={() => void erase()} data-testid="erase-leftovers-go">
                {busy ? "Erasing…" : "Erase"}
            </button>
            <button type="button" class="btn btn-ghost btn-xs" disabled={busy} onclick={() => (asking = false)}>Cancel</button>
        </div>
    {:else}
        <div>
            <button type="button" class="btn btn-sm" onclick={ask} data-testid="erase-leftovers-ask">Erase leftover copies…</button>
        </div>
    {/if}
    {#if erased !== null}
        <p class="text-sm" role="status" data-testid="erase-leftovers-done">{erased ? "The leftover copies are erased." : "There were no leftover copies."}</p>
    {/if}
    {#if failure !== null}
        <p class="text-sm text-error-text" role="alert" data-testid="erase-leftovers-failure">{failure}</p>
    {/if}
</section>
