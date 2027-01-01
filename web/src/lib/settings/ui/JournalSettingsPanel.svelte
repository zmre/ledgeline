<script lang="ts">
    // Settings → Journal: how the list lays out a transaction (`journalRows`,
    // `journalAmounts`), the automatic running balance (`journalAutoRunning`,
    // also in the list's View menu), and keeping journal files in date order
    // (`autoSortJournal`); whether finishing a reconciliation marks entries
    // cleared (`reconcileMarksCleared`); and whether imports write implied costs
    // out (`importExplicitCosts`). The `d` toggle (`journalDetail`) has no control
    // here: it is a reading mode, switched from the list.
    //
    // Date order:
    // `hledger import` appends, so a statement with back-dated rows leaves the
    // journal out of order, and `hledger check ordereddates` (a common
    // pre-commit check) fails. With this on, the engine re-sorts the file an
    // import, a bank sync, an assistant proposal or a date edit wrote, using the same
    // format-preserving sort as the import result's Re-sort by date. Off by
    // default: it moves transactions in the user's own files. Pinnable, since
    // date order is a rule of one set of books, not of every ledger.
    import PinToggle from "#ui/components/PinToggle.svelte";
    import type {JournalAmounts, JournalRows, PinnableUiPrefKey} from "#lib/settings/uiPrefs.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";

    let pinBusy = $state(false);
    async function pin(key: PinnableUiPrefKey, pinned: boolean): Promise<void> {
        pinBusy = true;
        try {
            await settings.pinToLedger(key, pinned);
        } finally {
            pinBusy = false;
        }
    }

    const ROW_CHOICES: readonly {value: JournalRows; label: string; hint: string}[] = [
        {value: "auto", label: "Auto", hint: "expand transactions with more than two accounts"},
        {value: "compact", label: "Compact", hint: "one line per transaction"},
    ];
    const AMOUNT_CHOICES: readonly {value: JournalAmounts; label: string; hint: string}[] = [
        {value: "signed", label: "Signed", hint: "one Amount column, credits negative"},
        {value: "debitCredit", label: "Debit and credit", hint: "two columns, every transaction expanded"},
    ];

    // Issue #157: a journal may `include` files outside its folder. Worth a
    // quiet mention (those files are part of the books, and are not in the
    // folder the user picked), never a warning: it is a normal hledger setup.
    const OUTSIDE_LISTED = 5;
    const outsideNotice = $derived.by(() => {
        const files = journal.outsideFiles;
        if (files.length === 0) return null;
        const count = files.length === 1 ? "1 file" : `${files.length} files`;
        const listed = files.slice(0, OUTSIDE_LISTED).join(", ");
        const more = files.length > OUTSIDE_LISTED ? ` and ${files.length - OUTSIDE_LISTED} more` : "";
        return `Reads ${count} outside this folder: ${listed}${more}`;
    });
</script>

{#snippet pinFor(key: PinnableUiPrefKey, testid: string)}
    {#if settings.canPinToLedger}
        <PinToggle pinned={settings.isPinned(key)} busy={pinBusy} onChange={(on) => void pin(key, on)} {testid} />
    {/if}
{/snippet}

<section class="flex max-w-3xl flex-col gap-6" data-testid="settings-journal">
    <section class="flex flex-col gap-3">
        <h2 class="text-base font-semibold">Transactions</h2>
        <div class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
            <fieldset class="flex flex-col gap-2">
                <legend class="mb-2 font-medium">Rows</legend>
                {#each ROW_CHOICES as choice (choice.value)}
                    <label class="flex cursor-pointer items-center gap-3">
                        <input
                            type="radio"
                            class="radio radio-sm radio-primary"
                            name="journal-rows"
                            value={choice.value}
                            checked={settings.journalRows === choice.value}
                            onchange={() => (settings.journalRows = choice.value)}
                            data-testid="journal-rows-{choice.value}"
                        />
                        <span>{choice.label} <span class="text-sm text-muted">({choice.hint})</span></span>
                    </label>
                {/each}
            </fieldset>
            {@render pinFor("journalRows", "journal-rows-pin")}
        </div>
        <div class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
            <fieldset class="flex flex-col gap-2">
                <legend class="mb-2 font-medium">Amounts</legend>
                {#each AMOUNT_CHOICES as choice (choice.value)}
                    <label class="flex cursor-pointer items-center gap-3">
                        <input
                            type="radio"
                            class="radio radio-sm radio-primary"
                            name="journal-amounts"
                            value={choice.value}
                            checked={settings.journalAmounts === choice.value}
                            onchange={() => (settings.journalAmounts = choice.value)}
                            data-testid="journal-amounts-{choice.value}"
                        />
                        <span>{choice.label} <span class="text-sm text-muted">({choice.hint})</span></span>
                    </label>
                {/each}
            </fieldset>
            {@render pinFor("journalAmounts", "journal-amounts-pin")}
        </div>
        <p class="text-sm text-muted">
            An expanded transaction is a header line plus a line per posting, with each posting's comment beside its account. Press <kbd class="kbd kbd-sm">
                d
            </kbd> in the journal to show every posting of every transaction, whichever you choose here. Debit and credit expands every transaction: debits are positive
            amounts, credits negative ones shown without the sign, and an amount with a price is shown at its cost.
        </p>
    </section>

    <section class="flex flex-col gap-3">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
            <h2 class="text-base font-semibold">Running balance</h2>
            {@render pinFor("journalAutoRunning", "journal-auto-running-pin")}
        </div>
        <label class="flex cursor-pointer items-center gap-3">
            <input
                type="checkbox"
                class="toggle toggle-primary"
                checked={settings.journalAutoRunning}
                onchange={(e) => (settings.journalAutoRunning = e.currentTarget.checked)}
                data-testid="journal-auto-running"
            />
            <span>Show the running balance when one account is selected</span>
        </label>
        <p class="text-sm text-muted">
            Filter the journal to one account and its Change and Balance columns appear, as though you had pinned it with <kbd class="kbd kbd-sm">b</kbd>. The
            chip says "(auto)". Its ✕ turns this off; choosing a commodity in it pins the account for real.
        </p>
    </section>

    <section class="flex flex-col gap-3">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
            <h2 class="text-base font-semibold">Date order</h2>
            {@render pinFor("autoSortJournal", "journal-pin")}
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
            With this on, Ledgeline re-sorts a journal file by date after an import, a bank sync, an assistant change or a change of date in the editor writes
            to it, so transactions land where they belong and <code>hledger check ordereddates</code> keeps passing. The assistant's proposals show the reorder in
            their diff before you approve.
        </p>
        <p class="text-sm text-muted">
            Only transactions move. Directives, includes and comments stay exactly where they are, and same-day transactions keep their order. A file with dates
            that have no year is left as it is.
        </p>
    </section>

    <section class="flex flex-col gap-3">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
            <h2 class="text-base font-semibold">Reconciling</h2>
            {@render pinFor("reconcileMarksCleared", "journal-reconcile-pin")}
        </div>
        <label class="flex cursor-pointer items-center gap-3">
            <input
                type="checkbox"
                class="toggle toggle-primary"
                checked={settings.reconcileMarksCleared}
                onchange={(e) => (settings.reconcileMarksCleared = e.currentTarget.checked)}
                data-testid="journal-reconcile-clears"
            />
            <span>When I finish reconciling, mark entries cleared (<code>*</code>)</span>
        </label>
        <p class="text-sm text-muted">
            Turn this off if <code>*</code> means something else in your journal. The statement's date and balance are recorded either way.
        </p>
    </section>

    <section class="flex flex-col gap-3">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
            <h2 class="text-base font-semibold">Imported costs</h2>
            {@render pinFor("importExplicitCosts", "journal-costs-pin")}
        </div>
        <label class="flex cursor-pointer items-center gap-3">
            <input
                type="checkbox"
                class="toggle toggle-primary"
                checked={settings.importExplicitCosts}
                onchange={(e) => (settings.importExplicitCosts = e.currentTarget.checked)}
                data-testid="journal-explicit-costs"
            />
            <span>Write the cost of a two-commodity entry</span>
        </label>
        <p class="text-sm text-muted">
            When a statement row moves one commodity against another (a purchase in a foreign currency, say), the entry balances only at a cost. With this on,
            imports write the cost hledger works out for it (<code>@@</code>, or <code>@</code> per unit), so the file says what hledger reads. Off, they write the
            two amounts alone, and hledger works the cost out each time it reads the journal.
        </p>
    </section>

    {#if outsideNotice !== null}
        <p class="text-sm text-muted" data-testid="journal-outside-files">{outsideNotice}</p>
    {/if}
</section>
