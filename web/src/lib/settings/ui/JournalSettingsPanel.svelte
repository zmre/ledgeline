<script lang="ts">
    // Settings → Journal: keep journal files in date order (`autoSortJournal`).
    //
    // `hledger import` appends, so a statement with back-dated rows leaves the
    // journal out of order, and `hledger check ordereddates` (a common
    // pre-commit check) fails. With this on, the engine re-sorts the file an
    // import, a bank sync, an assistant proposal or a date edit wrote, using the same
    // format-preserving sort as the import result's Re-sort by date. Off by
    // default: it moves transactions in the user's own files. Pinnable, since
    // date order is a rule of one set of books, not of every ledger.
    import PinToggle from "#ui/components/PinToggle.svelte";
    import {settings} from "#lib/stores/settings.svelte.js";

    let pinBusy = $state(false);
    async function pin(pinned: boolean): Promise<void> {
        pinBusy = true;
        try {
            await settings.pinToLedger("autoSortJournal", pinned);
        } finally {
            pinBusy = false;
        }
    }
</script>

<section class="flex max-w-3xl flex-col gap-3" data-testid="settings-journal">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h2 class="text-base font-semibold">Date order</h2>
        {#if settings.canPinToLedger}
            <PinToggle pinned={settings.isPinned("autoSortJournal")} busy={pinBusy} onChange={(on) => void pin(on)} testid="journal-pin" />
        {/if}
    </div>
    <label class="flex cursor-pointer items-center gap-3">
        <input
            type="checkbox"
            class="toggle toggle-primary"
            checked={settings.autoSortJournal}
            onchange={(e) => (settings.autoSortJournal = e.currentTarget.checked)}
            data-testid="journal-auto-sort"
        />
        <span>Keep in date order</span>
    </label>
    <p class="text-sm text-muted">
        With this on, Ledgeline re-sorts a journal file by date after an import, a bank sync, an assistant change or a change of date in the editor writes to
        it, so transactions land where they belong and <code>hledger check ordereddates</code> keeps passing. The assistant's proposals show the reorder in their
        diff before you approve.
    </p>
    <p class="text-sm text-muted">
        Only transactions move. Directives, includes and comments stay exactly where they are, and same-day transactions keep their order. A file with dates
        that have no year is left as it is.
    </p>
</section>
