<script lang="ts">
    // Problems drawer (WP-08): the drawer-side panel of the layout's daisyUI
    // drawer, listing problems grouped by rule. Clicking one closes the drawer,
    // widens the date filter if needed, navigates to the journal, and asks the
    // table (via problems.requestFocus) to scroll to and pulse the row.
    //
    // Transfer matching's findings (plan 35 D10, Amendment A2) carry a fix
    // beside the jump, on an editable journal: "in transit" offers Find match
    // (Find Matches focused on that transaction, over the journal), and
    // "broken match" offers Unlink (asks first; removes every broken `match:`
    // id the transaction carries, from every posting carrying it).
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import type {Problem, Severity} from "#lib/checks/engine.js";
    import {widenRange} from "#lib/journal/runningBalance.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {filters} from "#lib/stores/filters.svelte.js";
    import {matches} from "#lib/stores/matches.svelte.js";
    import {problems} from "#lib/stores/problems.svelte.js";
    import SyncProblemsGroup from "#lib/sync/ui/SyncProblemsGroup.svelte";
    import {syncStore} from "#lib/sync/syncStore.svelte.js";
    import {hledger1Warning} from "#lib/holdings/lots.js";
    import {lotsStatus} from "#lib/stores/lots.svelte.js";
    import LotsProblemsGroup from "./LotsProblemsGroup.svelte";

    const RULE_LABELS: Record<string, string> = {
        unbalanced: "Unbalanced",
        assertion: "Balance assertion",
        // Plan 30: an `=` rule hledger --auto would refuse the journal over
        // (anchored to the transaction it breaks), and one posting to an
        // account nothing else names (anchored to that account, likely a typo).
        "auto-rule": "Automatic posting rule",
        "auto-account": "Unknown account in a rule",
        // Plan 55: what hledger 2 checks that 1.x did not. An `assert`
        // directive that failed (or that Ledgeline can't check), syntax
        // hledger 2 refuses, CSV data included into the journal that
        // Ledgeline doesn't convert, and lot tracking's own errors.
        "assert-rule": "Assert directive",
        "strict-syntax": "Syntax hledger 2 refuses",
        "csv-include": "Included CSV not read",
        lots: "Lot tracking",
        pending: "Pending",
        uncategorized: "Uncategorized",
        // Account-anchored like "account-tag" below: the running balance is at
        // fault, not any one entry. Mirrors the red rows in the journal tab's
        // Balances view — the engine computes both from one pass.
        "negative-cash": "Negative cash balance",
        "missing-description": "Missing description",
        "future-date": "Future date",
        // Plan 57 R5: a posting dated after its account's `closed:` date.
        "posted-after-closed": "Posting to a closed account",
        // Engine-computed, and the only rule anchored to an ACCOUNT rather than
        // a transaction: an `account` directive whose type:/issection:/bsterm:/
        // holdings:/valuation: value is outside its closed vocabulary. The tag
        // is ignored and the report falls back, so this is a warning.
        "account-tag": "Unknown account tag value",
        // Plan 37: startup metrics. A declared `kpi:` on an account of the wrong
        // type (account-anchored); recurring revenue booked as billings and
        // moved to deferred revenue (info, anchored to the first such entry);
        // customer names that differ only by case, punctuation or a legal suffix.
        "kpi-type-mismatch": "Startup metric role on the wrong type",
        "recurring-billing-clearing": "Recurring revenue moved to deferred",
        "customer-name-variants": "Customer name variants",
        // Engine-computed from the holdings engine (wire.rs `stock_rule_of`).
        "stock-missing-basis": "Stock with no cost basis",
        "stock-negative": "Negative share count",
        "stock-unpriced": "Stock with no price",
        // Plan 35 D10: transfer matching.
        "in-transit": "In transit",
        "broken-match": "Broken match",
        "unusual-clearing": "Unusual clearing posting",
        // Plan 45: revenue and expense recognition (docs/journal/problems.md).
        "recognition-file-included": "Recognition file included",
        "recognition-duplicate": "Duplicate recognition entry",
        "recognition-sum": "Schedule total mismatch",
        "recognition-orphan": "Schedule without a rule or source",
        "recognition-closed-due": "Due in a closed period",
        "recognition-rule-account": "Undeclared account in a schedule",
    };

    /** The findings a click can fix, and how (plan 35 A2). */
    const FIXES: Record<string, "find" | "unlink"> = {"in-transit": "find", "broken-match": "unlink"};
    /** The broken-match finding whose Unlink is armed (by transaction), and the last fix that failed. */
    let armedUnlink = $state<number | null>(null);
    let fixFailure = $state<{txnIndex: number; message: string} | null>(null);

    const lotsWarnings = $derived(hledger1Warning(lotsStatus.value) === null ? 0 : 1);
    const total = $derived(problems.count + syncStore.problems.length + lotsWarnings);

    const SEVERITY_BADGE: Record<Severity, string> = {error: "badge-error", warning: "badge-warning", info: "badge-info"};

    const groups = $derived.by(() => {
        // eslint-disable-next-line svelte/prefer-svelte-reactivity -- rebuilt wholesale inside $derived.by, never mutated afterwards
        const byRule = new Map<string, Problem[]>();
        for (const problem of problems.all) {
            const list = byRule.get(problem.rule);
            if (list === undefined) byRule.set(problem.rule, [problem]);
            else list.push(problem);
        }
        return [...byRule.entries()];
    });

    /** Widen the date filter just enough to include `date` (accounts/query filters are left alone). */
    function widenDateRange(date: string): void {
        const current = filters.value;
        const {from, to} = widenRange(current.from, current.to, date);
        if (from !== current.from || to !== current.to) filters.setRange(from, to);
    }

    /**
     * Jump to the transaction a problem flags.
     *
     * Only ever called for an ANCHORED problem — an unanchored one renders as
     * plain text with no click target, because an `account` directive has no row
     * to scroll to and faking a jump to some other row would be worse than not
     * offering one. The null guard is belt-and-braces for that contract.
     */
    async function jumpTo(problem: Problem): Promise<void> {
        if (problem.txnIndex === null) return;
        problems.drawerOpen = false;
        if (problem.date !== undefined) widenDateRange(problem.date);
        if (page.url.pathname !== resolve("/")) await goto(resolve("/"));
        problems.requestFocus(problem.txnIndex);
    }

    /** Find match: Find Matches focused on the transaction, over the journal (the row is cursored for after). */
    async function findMatch(problem: Problem): Promise<void> {
        if (problem.txnIndex === null) return;
        await jumpTo(problem);
        matches.openFor(problem.txnIndex);
    }

    /** Unlink a broken match: arm, then remove every broken `match:` id the transaction carries. */
    async function unlinkBroken(problem: Problem): Promise<void> {
        const index = problem.txnIndex;
        if (index === null || matches.busy) return;
        if (armedUnlink !== index) {
            armedUnlink = index;
            return;
        }
        armedUnlink = null;
        fixFailure = null;
        const outcome = await matches.unlinkFrom(index, null);
        if (!outcome.ok && outcome.failure.kind !== "conflict") fixFailure = {txnIndex: index, message: outcome.failure.message};
    }

    /**
     * Svelte `{#each}` key. Two findings can share a message only if they share
     * an anchor, and Svelte throws on a duplicate key, so both halves are in it.
     *
     * `\u0000` as the separator, written as the ESCAPE and not as a literal NUL
     * byte: a raw one makes git treat the whole file as binary, which silently
     * costs every future reviewer the diff. It cannot occur in an account name
     * or a message, which is why it is the separator.
     */
    const problemKey = (problem: Problem): string => `${problem.account ?? problem.txnIndex}\u0000${problem.message}`;
</script>

<!-- Engine diagnostics are hledger-style: several lines whose numbers are
     column-aligned. `whitespace-pre` + mono keeps that alignment (a wrap would
     destroy it) and the narrow drawer scrolls sideways instead of truncating.
     Single-line messages keep the original wrapping treatment. -->
{#snippet messageBody(problem: Problem)}
    {#if problem.message.includes("\n")}
        <span class="block overflow-x-auto font-mono text-xs whitespace-pre text-muted">{problem.message}</span>
    {:else}
        <span class="block text-xs text-muted">{problem.message}</span>
    {/if}
{/snippet}

{#snippet fix(problem: Problem, kind: "find" | "unlink")}
    <div class="flex flex-wrap items-center gap-2 px-2 pb-2" data-testid="problem-fix">
        {#if kind === "find"}
            <button type="button" class="btn btn-xs" onclick={() => void findMatch(problem)} data-testid="problem-find-match">Find match</button>
        {:else if armedUnlink === problem.txnIndex}
            <span class="text-xs text-muted">Remove the broken link's tags?</span>
            <button
                type="button"
                class="btn btn-warning btn-xs"
                disabled={matches.busy}
                onclick={() => void unlinkBroken(problem)}
                data-testid="problem-unlink-go"
            >
                Unlink
            </button>
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (armedUnlink = null)}>Keep</button>
        {:else}
            <button type="button" class="btn btn-xs" disabled={matches.busy} onclick={() => void unlinkBroken(problem)} data-testid="problem-unlink">
                Unlink
            </button>
        {/if}
        {#if fixFailure !== null && fixFailure.txnIndex === problem.txnIndex}
            <span class="text-xs text-error-text" role="alert">{fixFailure.message}</span>
        {/if}
    </div>
{/snippet}

<!-- The `{#if problems.drawerOpen}` is load-bearing, not tidiness. daisyUI hides a
     closed drawer with `visibility: hidden`, NOT `display: none`, and the panel
     sits under a permanent `will-change: transform` layer — so without the guard
     every finding is built, laid out and composited on every page of the app,
     for a panel nobody has opened. On a large journal that is ~10 DOM nodes per
     finding (21,429 findings ≈ 215,000 nodes), rebuilt on every journal state
     swap. The `<aside>` itself stays mounted unconditionally: it is the element
     daisyUI slides in, so keeping it is what preserves the open transition. -->
<div class="drawer-side z-40">
    <label for="problems-drawer" aria-label="Close problems drawer" class="drawer-overlay"></label>
    <aside class="flex min-h-full w-80 max-w-[85vw] flex-col gap-3 bg-base-200 p-4 text-base-content">
        {#if problems.drawerOpen}
            <header class="flex items-center justify-between">
                <h2 class="text-base font-semibold">Problems</h2>
                <span class="text-sm text-muted">{total === 1 ? "1 finding" : `${total} findings`}</span>
            </header>

            <!-- Bank sync (plan 43): its own group, first — a broken connection is the most time-sensitive thing here. -->
            <SyncProblemsGroup />
            <!-- Plan 55 D10: hledger 1.x on a book with lots. -->
            <LotsProblemsGroup />

            {#if problems.count === 0 && (syncStore.problems.length > 0 || lotsWarnings > 0)}
                <!-- Only bank sync has something: no "all checks pass" under it. -->
            {:else if problems.count === 0}
                <p class="text-sm text-muted">No problems found. All checks pass.</p>
            {:else if problems.listLoading && problems.all.length === 0}
                <p class="flex items-center gap-2 text-sm text-muted" role="status">
                    <span class="loading loading-xs loading-spinner"></span> Loading findings…
                </p>
            {:else}
                {#each groups as [rule, list] (rule)}
                    <section>
                        <h3 class="flex items-center gap-2 pb-1 text-sm font-medium">
                            <span class="badge badge-sm {SEVERITY_BADGE[list[0].severity]}">{list.length}</span>
                            {RULE_LABELS[rule] ?? rule}
                        </h3>
                        <ul class="flex flex-col gap-1">
                            {#each list as problem (problemKey(problem))}
                                <li>
                                    {#if problem.txnIndex === null}
                                        <!-- Unanchored: a finding about an `account` DIRECTIVE. Rendered as
                                         plain text, deliberately NOT a button — there is no transaction to
                                         scroll to, and a click target that did nothing (or jumped somewhere
                                         arbitrary) would be worse than none. The account name takes the slot
                                         the date/description occupies for a transaction finding, so the
                                         column still answers "what is this about?". -->
                                        <div class="w-full rounded-lg p-2 text-left">
                                            <span class="flex items-baseline gap-2">
                                                <span class="truncate font-mono text-xs text-muted" title={problem.account}>{problem.account ?? "—"}</span>
                                            </span>
                                            {@render messageBody(problem)}
                                        </div>
                                    {:else}
                                        <button type="button" class="w-full rounded-lg p-2 text-left hover:bg-base-300" onclick={() => void jumpTo(problem)}>
                                            <span class="flex items-baseline gap-2">
                                                <span class="shrink-0 font-mono text-xs text-muted">{problem.date ?? "—"}</span>
                                                <span class="truncate text-sm" title={problem.description}>
                                                    {problem.description === undefined || problem.description === "" ? "(no description)" : problem.description}
                                                </span>
                                            </span>
                                            {@render messageBody(problem)}
                                        </button>
                                        {#if editing.canEdit && FIXES[problem.rule] !== undefined}
                                            {@render fix(problem, FIXES[problem.rule])}
                                        {/if}
                                    {/if}
                                </li>
                            {/each}
                        </ul>
                    </section>
                {/each}
            {/if}
        {/if}
    </aside>
</div>
