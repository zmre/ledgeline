<script lang="ts">
    // The journal footer's Export menu: the filtered transactions as an Excel
    // workbook (QuickBooks-style journal) or as a plain hledger journal. Each
    // `run*` does the work; this shows a spinner while one runs and a
    // dismissible toast when one fails.
    //
    // A `<details>` dropdown for the reason ColumnMenu.svelte gives: on macOS
    // WebKit clicking a button does not focus it, so a focus-driven daisyUI
    // dropdown would never open by mouse.
    //
    // In the iOS app both formats are also the page's native menu actions
    // ("Export to Excel", "Export as hledger journal"); the files go to the
    // share sheet.
    import {registerNativeActions} from "#ui/native/bridge.svelte.js";

    let {runXlsx, runJournal}: {runXlsx: () => Promise<void>; runJournal: () => Promise<void>} = $props();

    let open = $state(false);
    let busy = $state(false);
    let error = $state<string | null>(null);
    let root = $state<HTMLDetailsElement | null>(null);

    async function run(job: () => Promise<void>): Promise<void> {
        if (busy) return;
        open = false;
        busy = true;
        error = null;
        try {
            await job();
        } catch (cause) {
            error = cause instanceof Error ? cause.message : String(cause);
        } finally {
            busy = false;
        }
    }

    registerNativeActions(
        () => [
            {id: "export", label: "Export to Excel", icon: "square.and.arrow.up", run: () => void run(runXlsx)},
            {id: "export-journal", label: "Export as hledger journal", icon: "doc.plaintext", run: () => void run(runJournal)},
        ],
        {order: 20}
    );

    // Dismissal, attached only while open so there is no idle document listener.
    $effect(() => {
        if (!open || root === null) return;
        const node = root;
        const onPointerDown = (event: PointerEvent): void => {
            if (!node.contains(event.target as Node)) open = false;
        };
        const onKeyDown = (event: KeyboardEvent): void => {
            if (event.key === "Escape") open = false;
        };
        document.addEventListener("pointerdown", onPointerDown, true);
        document.addEventListener("keydown", onKeyDown);
        return () => {
            document.removeEventListener("pointerdown", onPointerDown, true);
            document.removeEventListener("keydown", onKeyDown);
        };
    });
</script>

<details bind:this={root} bind:open class="dropdown dropdown-top">
    <summary class={["btn btn-sm btn-primary", busy && "btn-disabled"]} aria-label="Export the journal" data-testid="journal-export-menu">
        {#if busy}
            <span class="loading loading-xs loading-spinner"></span>
        {/if}
        Export ▾
    </summary>
    <ul class="dropdown-content menu z-20 w-64 rounded-box border border-base-300 bg-base-200 p-2 shadow-lg">
        <li>
            <button type="button" onclick={() => void run(runXlsx)} data-testid="journal-export-xlsx">
                Excel workbook <span class="text-muted">(.xlsx)</span>
            </button>
        </li>
        <li>
            <button type="button" onclick={() => void run(runJournal)} data-testid="journal-export-hledger">
                hledger journal <span class="text-muted">(.journal)</span>
            </button>
        </li>
    </ul>
</details>

{#if error !== null}
    <div class="toast toast-end z-30">
        <div class="alert alert-error">
            <span class="max-w-xs truncate" title={error}>Export failed: {error}</span>
            <button type="button" class="btn btn-sm" onclick={() => (error = null)}>Dismiss</button>
        </div>
    </div>
{/if}
