<script lang="ts">
    // Problems drawer: the drawer-side panel of the layout's daisyUI
    // drawer, listing problems grouped by rule. Clicking one closes the drawer,
    // widens the date filter if needed, navigates to the journal, and asks the
    // table (via problems.requestFocus) to scroll to and pulse the row. A
    // finding about an account or a file line has no row, so it is plain text.
    //
    // Transfer matching's findings carry a fix
    // beside the jump, on an editable journal: "in transit" offers Find match
    // (Find Matches focused on that transaction, over the journal), and
    // "broken match" offers Unlink (asks first; removes every broken `match:`
    // id the transaction carries, from every posting carrying it).
    //
    // Any warning or info on a transaction can be hidden with "Ignore…": this
    // check there, or every check on that entry, written as a `problems:` tag
    // on its header (merged server-side). Errors can't be hidden, and nor can a
    // finding about an account or a file line from here: it has no entry
    // header to carry the tag, and no date for the cutoff. Hidden
    // findings are counted in the footer ("N hidden · Show"), beside the
    // cutoff that hides everything dated through a day (ProblemsCutoff).
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import RefreshFailed from "#ui/components/RefreshFailed.svelte";
    import {anchorKey, maxSeverity, type Problem, type Severity} from "#lib/checks/engine.js";
    import {widenRange} from "#lib/journal/runningBalance.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {reconcileHref} from "#lib/reconcile/href.js";
    import {filters} from "#lib/stores/filters.svelte.js";
    import {matches} from "#lib/stores/matches.svelte.js";
    import {problems} from "#lib/stores/problems.svelte.js";
    import SyncProblemsGroup from "#lib/sync/ui/SyncProblemsGroup.svelte";
    import {syncStore} from "#lib/sync/syncStore.svelte.js";
    import {hledger1Warning} from "#lib/holdings/lots.js";
    import {lotsStatus} from "#lib/stores/lots.svelte.js";
    import LotsProblemsGroup from "./LotsProblemsGroup.svelte";
    import ProblemsCutoff from "./ProblemsCutoff.svelte";

    const RULE_LABELS: Record<string, string> = {
        unbalanced: "Unbalanced",
        assertion: "Balance assertion",
        // An `=` rule hledger --auto would refuse the journal over
        // (anchored to the transaction it breaks), and one posting to an
        // account nothing else names (anchored to that account, likely a typo).
        "auto-rule": "Automatic posting rule",
        "auto-account": "Unknown account in a rule",
        // What hledger 2 checks that 1.x did not. An `assert`
        // directive that failed (or that Ledgeline can't check), syntax
        // hledger 2 refuses, CSV data included into the journal that
        // Ledgeline doesn't convert, and lot tracking's own errors.
        "assert-rule": "Assert directive",
        "strict-syntax": "Syntax hledger 2 refuses",
        "csv-include": "Included CSV not read",
        // What a wildcard include matches that hledger reads and Ledgeline
        // won't: a link the guards refuse, a hidden folder.
        "include-skipped": "Wildcard include not read in full",
        lots: "Lot tracking",
        pending: "Pending",
        uncategorized: "Uncategorized",
        // Account-anchored like "account-tag" below: the running balance is at
        // fault, not any one entry. Mirrors the red rows in the journal tab's
        // Balances view — the engine computes both from one pass.
        "negative-cash": "Negative cash balance",
        "missing-description": "Missing description",
        "future-date": "Future date",
        // A posting dated after its account's `closed:` date.
        "posted-after-closed": "Posting to a closed account",
        // A reconciled period that no longer adds up to its statement
        // (anchored to its `Statement balance` entry).
        "reconciled-changed": "Reconciled period changed",
        // Engine-computed, and the only rule anchored to an ACCOUNT rather than
        // a transaction: an `account` directive whose type:/issection:/bsterm:/
        // holdings:/valuation: value is outside its closed vocabulary. The tag
        // is ignored and the report falls back, so this is a warning.
        "account-tag": "Unknown account tag value",
        // A `commodity` directive's `currency:` tag that names no currency
        // code, or disagrees with another declaration of it; the tag is ignored.
        "commodity-tag": "Unknown commodity tag value",
        // The same account declared by two `account` directives (legal in
        // hledger, merged as hledger merges them); account-anchored too.
        "duplicate-account-declaration": "Account declared more than once",
        // An untyped account with postings of its own whose declared
        // subaccounts agree on a type; reports leave those postings out.
        "untyped-parent": "Postings to an account with no type",
        // An untyped account whose name is a type's word in another
        // language (`Ingresos`); the accounts editor offers to declare it.
        "untyped-type-name": "An account named for its type, with no type",
        // Startup metrics. A declared `kpi:` on an account of the wrong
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
        // Transfer matching.
        "in-transit": "In transit",
        "broken-match": "Broken match",
        "unusual-clearing": "Unusual clearing posting",
        // Revenue and expense recognition (docs/journal/problems.md).
        "recognition-file-included": "Recognition file included",
        "recognition-duplicate": "Duplicate recognition entry",
        "recognition-sum": "Schedule total mismatch",
        "recognition-orphan": "Schedule without a rule or source",
        "recognition-closed-due": "Due in a closed period",
        "recognition-rule-account": "Undeclared account in a schedule",
    };

    /** The findings a click can fix, and how. */
    type Fix = "find" | "unlink" | "reconcile";
    const FIXES: Record<string, Fix> = {"in-transit": "find", "broken-match": "unlink", "reconciled-changed": "reconcile"};
    /** The broken-match finding whose Unlink is armed (by transaction), and the last fix that failed. */
    let armedUnlink = $state<number | null>(null);
    let fixFailure = $state<{txnIndex: number; message: string} | null>(null);

    /** The finding whose Ignore choices are open (by `problemKey`), and the last ignore that failed. */
    let ignoring = $state<string | null>(null);
    let ignoreFailure = $state<{key: string; message: string} | null>(null);
    let ignoreBusy = $state(false);

    /** Hideable here: a transaction's warning or info, not already hidden, on an editable journal. */
    const canIgnore = (problem: Problem): boolean =>
        editing.canEdit && problem.txnIndex !== null && problem.severity !== "error" && problem.hidden === undefined;

    /** Hide `rule` (or, with null, every rule) on the problem's transaction. */
    async function ignore(problem: Problem, rule: string | null): Promise<void> {
        const tindex = problem.txnIndex;
        const generation = problems.generation;
        if (tindex === null || generation === null || ignoreBusy) return;
        const key = problemKey(problem);
        ignoreBusy = true;
        ignoreFailure = null;
        const result = await editing.write((api) => api.ignoreProblem({tindex, rule, generation}));
        ignoreBusy = false;
        if (result.ok) ignoring = null;
        else ignoreFailure = {key, message: result.failure.message};
    }

    /** Escape closes the Ignore choices without closing the drawer. */
    function ignoreKeydown(event: KeyboardEvent): void {
        if (event.key !== "Escape") return;
        event.stopPropagation();
        ignoring = null;
    }

    const focus = (node: HTMLElement): void => node.focus();

    const HIDDEN_LABEL: Record<"tag" | "date", string> = {tag: "hidden by a problems: tag", date: "hidden by the cutoff date"};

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
     * an anchor, and Svelte throws on a duplicate key, so both halves are in it
     * (`anchorKey`, so a file finding's empty anchor matches no account's).
     *
     * `\u0000` as the separator, written as the ESCAPE and not as a literal NUL
     * byte: a raw one makes git treat the whole file as binary, which silently
     * costs every future reviewer the diff. It cannot occur in an account name
     * or a message, which is why it is the separator.
     */
    const problemKey = (problem: Problem): string => `${anchorKey(problem)}\u0000${problem.message}`;
</script>

<!-- Engine diagnostics are hledger-style: several lines whose numbers are
     column-aligned. `whitespace-pre` + mono keeps that alignment (a wrap would
     destroy it) and the narrow drawer scrolls sideways instead of truncating.
     Single-line messages keep the original wrapping treatment, and break inside
     a word only when one would overflow: a file finding starts with its path,
     which has no space to wrap at. -->
{#snippet messageBody(problem: Problem)}
    {#if problem.message.includes("\n")}
        <span class="block overflow-x-auto font-mono text-xs whitespace-pre text-muted">{problem.message}</span>
    {:else}
        <span class="block text-xs break-words text-muted">{problem.message}</span>
    {/if}
{/snippet}

{#snippet fix(problem: Problem, kind: Fix)}
    <div class="flex flex-wrap items-center gap-2 px-2 pb-2" data-testid="problem-fix">
        {#if kind === "find"}
            <button type="button" class="btn btn-xs" onclick={() => void findMatch(problem)} data-testid="problem-find-match">Find match</button>
        {:else if kind === "reconcile"}
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
            <a class="btn btn-xs" href={reconcileHref({changed: true})} onclick={() => (problems.drawerOpen = false)} data-testid="problem-reconcile">
                See what changed
            </a>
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

{#snippet ignoreAction(problem: Problem)}
    {@const key = problemKey(problem)}
    <div class="flex flex-wrap items-center gap-2 px-2 pb-2" data-testid="problem-ignore">
        {#if ignoring === key}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <div class="flex flex-wrap items-center gap-2" role="group" aria-label="Ignore this problem" onkeydown={ignoreKeydown}>
                <button
                    type="button"
                    class="btn btn-xs"
                    disabled={ignoreBusy}
                    onclick={() => void ignore(problem, problem.rule)}
                    {@attach focus}
                    data-testid="problem-ignore-rule"
                >
                    This check here
                </button>
                <button type="button" class="btn btn-xs" disabled={ignoreBusy} onclick={() => void ignore(problem, null)} data-testid="problem-ignore-all">
                    All checks on this entry
                </button>
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => (ignoring = null)}>Cancel</button>
            </div>
        {:else}
            <button
                type="button"
                class="btn btn-ghost btn-xs"
                aria-expanded="false"
                onclick={() => {
                    ignoreFailure = null;
                    ignoring = key;
                }}
                data-testid="problem-ignore-open"
            >
                Ignore…
            </button>
        {/if}
        {#if ignoreFailure !== null && ignoreFailure.key === key}
            <span class="text-xs text-error-text" role="alert">{ignoreFailure.message}</span>
        {/if}
    </div>
{/snippet}

{#snippet hiddenMark(problem: Problem)}
    {#if problem.hidden !== undefined}
        <span class="block text-xs text-muted italic" data-testid="problem-hidden">{HIDDEN_LABEL[problem.hidden]}</span>
    {/if}
{/snippet}

<!-- "N hidden · Show", then the cutoff. -->
{#snippet footer()}
    <footer class="flex flex-col gap-2 border-t border-base-300 pt-2" data-testid="problems-footer">
        {#if problems.hidden.count > 0 || problems.showHidden}
            <p class="flex items-center gap-1 text-xs text-muted">
                <span data-testid="problems-hidden-count">{problems.hidden.count} hidden</span>
                <span aria-hidden="true">·</span>
                <button
                    type="button"
                    class="link link-hover"
                    aria-pressed={problems.showHidden}
                    onclick={() => (problems.showHidden = !problems.showHidden)}
                    data-testid="problems-show-hidden"
                >
                    {problems.showHidden ? "Hide" : "Show"}
                </button>
            </p>
        {/if}
        <ProblemsCutoff />
    </footer>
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

            <!-- Bank sync: its own group, first — a broken connection is the most time-sensitive thing here. -->
            <SyncProblemsGroup />
            <!-- hledger 1.x on a book with lots. -->
            <LotsProblemsGroup />

            {#if problems.count === 0 && !(problems.showHidden && problems.all.length > 0) && (syncStore.problems.length > 0 || lotsWarnings > 0)}
                <!-- Only bank sync has something: no "all checks pass" under it. -->
            {:else if problems.count === 0 && !(problems.showHidden && problems.all.length > 0)}
                <p class="text-sm text-muted">
                    {problems.hidden.count > 0 ? "No problems to show." : "No problems found. All checks pass."}
                </p>
            {:else if problems.listError !== null && problems.all.length === 0}
                <div class="flex flex-col items-start gap-2 text-sm" role="alert" data-testid="problems-list-error">
                    <span class="text-error-text">Couldn't load the findings: {problems.listError}</span>
                    <button type="button" class="btn btn-xs" onclick={() => void problems.retry()} data-testid="problems-retry">Retry</button>
                </div>
            {:else if problems.listLoading && problems.all.length === 0}
                <p class="flex items-center gap-2 text-sm text-muted" role="status">
                    <span class="loading loading-xs loading-spinner"></span> Loading findings…
                </p>
            {:else}
                <RefreshFailed
                    error={problems.listError === null ? null : new Error(problems.listError)}
                    onRetry={() => void problems.retry()}
                    testid="problems-refresh-failed"
                />
                {#each groups as [rule, list] (rule)}
                    {@const worst = maxSeverity(list) ?? list[0].severity}
                    <!-- The badge shows the group's WORST severity, not its first: one rule
                         can be both (an `assert` directive that failed is an error, one
                         Ledgeline can't check a warning). -->
                    <section>
                        <h3 class="flex items-center gap-2 pb-1 text-sm font-medium">
                            <span class="badge badge-sm {SEVERITY_BADGE[worst]}" data-testid="problem-group-count">{list.length}</span>
                            {RULE_LABELS[rule] ?? rule}
                        </h3>
                        <ul class="flex flex-col gap-1">
                            {#each list as problem (problemKey(problem))}
                                <li>
                                    {#if problem.txnIndex === null}
                                        <!-- Unanchored: a finding about an `account` DIRECTIVE, or about a FILE
                                         LINE. Rendered as plain text, deliberately NOT a button — there is no
                                         transaction to scroll to, and a click target that did nothing (or
                                         jumped somewhere arbitrary) would be worse than none. The account
                                         name takes the slot the date/description occupies for a transaction
                                         finding, so the column still answers "what is this about?"; a file
                                         finding's message answers it itself, starting `file:line:`. -->
                                        <div class={["w-full rounded-lg p-2 text-left", problem.hidden !== undefined && "opacity-70"]}>
                                            {#if problem.account !== undefined}
                                                <span class="flex items-baseline gap-2">
                                                    <span class="truncate font-mono text-xs text-muted" title={problem.account}>{problem.account}</span>
                                                </span>
                                            {/if}
                                            {@render messageBody(problem)}
                                            {@render hiddenMark(problem)}
                                        </div>
                                    {:else}
                                        <button
                                            type="button"
                                            class={["w-full rounded-lg p-2 text-left hover:bg-base-300", problem.hidden !== undefined && "opacity-70"]}
                                            onclick={() => void jumpTo(problem)}
                                        >
                                            <span class="flex items-baseline gap-2">
                                                <span class="shrink-0 font-mono text-xs text-muted">{problem.date ?? "—"}</span>
                                                <span class="truncate text-sm" title={problem.description}>
                                                    {problem.description === undefined || problem.description === "" ? "(no description)" : problem.description}
                                                </span>
                                            </span>
                                            {@render messageBody(problem)}
                                            {@render hiddenMark(problem)}
                                        </button>
                                        {#if editing.canEdit && FIXES[problem.rule] !== undefined && problem.hidden === undefined}
                                            {@render fix(problem, FIXES[problem.rule])}
                                        {/if}
                                        {#if canIgnore(problem)}
                                            {@render ignoreAction(problem)}
                                        {/if}
                                    {/if}
                                </li>
                            {/each}
                        </ul>
                    </section>
                {/each}
            {/if}
            {#if problems.count > 0 || problems.hidden.count > 0 || problems.hidden.through !== null}
                {@render footer()}
            {/if}
        {/if}
    </aside>
</div>
