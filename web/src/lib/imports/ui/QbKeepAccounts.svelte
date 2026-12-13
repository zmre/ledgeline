<script lang="ts">
    // Keep mode's account table: every account the import will write under
    // its QuickBooks name (made safe where it had to be), the type it will be
    // declared with, where that suggestion came from, and the tags and note
    // the declaration carries. Every type is the person's to confirm: a row
    // with no suggestion has an empty picker, and Declare accounts (so also
    // Import) waits until each row has one.
    //
    // Declaring goes through `POST /api/import/qb-journal/declare`, the
    // engine's own writer; nothing here writes text.
    import type {QbKeepPlan} from "../importTypes";
    import {ACCOUNT_TYPE_CHOICES, canDeclareKept, keptTagsFor, keptTypeFor, tagsText, typeSourceLabel, untypedAccounts} from "../qbJournalModel";

    let {
        plan,
        picks,
        onType,
        declaring,
        error,
        onDeclare,
    }: {
        plan: QbKeepPlan;
        /** The types picked so far, by export name. */
        picks: Readonly<Record<string, string>>;
        onType: (source: string, letter: string) => void;
        declaring: boolean;
        error: string | null;
        onDeclare: () => void;
    } = $props();

    const untyped = $derived(untypedAccounts(plan.accounts, picks).length);
    const canDeclare = $derived(canDeclareKept(plan, picks));
    const listedDeclared = $derived(plan.declared);
</script>

<section class="flex flex-col gap-3 rounded-box border border-warning/40 p-3" aria-label="QuickBooks accounts to declare" data-testid="qb-keep">
    <h2 class="text-sm font-semibold tracking-tight">Declare QuickBooks accounts</h2>
    <p class="text-xs text-muted">
        These accounts are written with their QuickBooks names. Each is declared once with a type, so reports know what it is: check each suggestion and change
        any that is wrong. A sub-account inherits its parent's type and tags.
    </p>

    {#if plan.sanitized.length > 0}
        <div class="text-xs" data-testid="qb-keep-sanitized">
            <p class="font-semibold">Some names had to change to be written:</p>
            <ul class="list-inside list-disc font-mono">
                {#each plan.sanitized as pair (pair.from)}
                    <li>{pair.from} → {pair.to}</li>
                {/each}
            </ul>
        </div>
    {/if}

    {#if plan.accounts.length > 0}
        <div class="overflow-x-auto">
            <table class="table table-xs" data-testid="qb-keep-table">
                <thead>
                    <tr>
                        <th>Account</th>
                        <th>Type</th>
                        <th>From</th>
                        <th>QuickBooks type</th>
                        <th>Tags</th>
                        <th>Note</th>
                    </tr>
                </thead>
                <tbody>
                    {#each plan.accounts as account (account.source)}
                        {@const type = keptTypeFor(account, picks)}
                        <tr data-testid="qb-keep-row">
                            <td class="font-mono">
                                {account.name}
                                {#if account.parentOnly}<span class="text-muted">(parent)</span>{/if}
                            </td>
                            <td>
                                <select
                                    class="select-bordered select select-xs"
                                    class:select-warning={type === null}
                                    aria-label={`Type of ${account.name}`}
                                    value={type ?? ""}
                                    disabled={declaring}
                                    onchange={(event) => onType(account.source, (event.currentTarget as HTMLSelectElement).value)}
                                    data-testid="qb-keep-type"
                                >
                                    {#if type === null}<option value="" disabled>Pick a type</option>{/if}
                                    {#each ACCOUNT_TYPE_CHOICES as choice (choice.letter)}
                                        <option value={choice.letter}>{choice.label}</option>
                                    {/each}
                                </select>
                            </td>
                            <td class="text-muted">
                                {picks[account.source] !== undefined && picks[account.source] !== account.type ? "you" : typeSourceLabel(account.typeSource)}
                            </td>
                            <td>{[account.qbType, account.detailType].filter((part) => part !== null).join(" · ")}</td>
                            <td class="font-mono">{tagsText(keptTagsFor(account, picks))}</td>
                            <td>{account.note}</td>
                        </tr>
                    {/each}
                </tbody>
            </table>
        </div>
    {/if}

    {#if listedDeclared.length > 0}
        <div class="text-xs" data-testid="qb-keep-declared">
            <p class="font-semibold">Already declared:</p>
            <ul class="list-inside list-disc">
                {#each listedDeclared as account (account.name)}
                    <li>
                        <span class="font-mono">{account.name}</span>
                        {#if account.differs !== null}
                            — left as written: {account.differs}
                        {:else}
                            — adds <span class="font-mono">{tagsText(account.addTags)}</span>
                        {/if}
                    </li>
                {/each}
            </ul>
        </div>
    {/if}

    <div class="flex flex-wrap items-center gap-2">
        <button type="button" class="btn btn-primary btn-sm" disabled={declaring || !canDeclare} onclick={onDeclare} data-testid="qb-declare">
            {#if declaring}<span class="loading loading-xs loading-spinner"></span>{/if}
            Declare accounts
        </button>
        {#if untyped > 0}
            <span class="text-sm text-warning" role="status" data-testid="qb-keep-untyped">{untyped} account{untyped === 1 ? "" : "s"} still need a type.</span>
        {/if}
        {#if error !== null}
            <span class="text-sm text-error-text" role="alert" data-testid="qb-declare-error">{error}</span>
        {/if}
    </div>
</section>
