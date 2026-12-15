<!-- A proposal card in the transcript. The one screen
     that writes to the books for the assistant, so it states plainly what
     would be written and lets the user approve only what the engine says may
     be approved:

     - Approve exists only while the proposal is pending AND the engine says
       it is approvable. A failed check means no Approve button at all and no
       override: the card says so and offers Send back and Discard.
     - With several edits, the user may pick a subset; a different subset is
       checked again by the engine before anything is written.
     - "The books changed since this was checked" is shown above the
       refreshed card; the user reviews and approves again.
     - A proposal that adds or removes an `include` (issue #157) changes which
       files the books are read from, possibly from outside the folder. It gets
       a loud warning, and Approve stays disabled until the user ticks that
       they reviewed it.
     - Applied: green, with Undo. Superseded: collapsed, linking to the
       proposal that replaced it. Discarded and sent back: muted.

     Every button is a plain button in reading order, so the whole card works
     from the keyboard with Tab. -->
<script lang="ts">
    import type {AssistantChat} from "../chatStore.svelte";
    import {proposalAnchor, type ProposalItem} from "../transcript";
    import type {ProposalCheck, ProposalKind} from "../types";
    import DiffView from "./DiffView.svelte";

    let {item, chat}: {item: ProposalItem; chat: AssistantChat} = $props();

    const proposals = $derived(chat.proposals);
    $effect(() => void proposals.load(item.sessionId, item.proposalId, item.revision));

    const details = $derived(proposals.detailsOf(item.sessionId, item.proposalId));
    const data = $derived(details?.status === "ready" ? details.data : null);
    const busy = $derived(proposals.busyOf(item.sessionId, item.proposalId));
    const error = $derived(proposals.errorOf(item.sessionId, item.proposalId));
    const notice = $derived(proposals.noticeOf(item.sessionId, item.proposalId));

    // The engine's latest answer wins; the transcript's state is the fallback while it loads.
    const status = $derived(data?.state ?? item.state);
    const pending = $derived(status.state === "pending");
    /** Approvable only when pending and the engine says so, in both its event and its body. */
    const canApprove = $derived(data !== null && pending && item.state.state === "pending" && data.approvable && item.approvable);
    const blocked = $derived(data !== null && pending && !canApprove);

    // The edits to write: the staged selection, until the user changes it.
    let selected = $state<number[]>([]);
    $effect(() => {
        if (data !== null) selected = [...data.selection];
    });
    const sameAsStaged = $derived(data !== null && selected.length === data.selection.length && selected.every((i) => data.selection.includes(i)));
    // Issue #157: ticked by the user per staged proposal; a new body (restaged,
    // re-read) asks again.
    let includeAck = $state(false);
    $effect(() => {
        if (data !== null) includeAck = false;
    });
    const includeGate = $derived(data !== null && data.includeChanges.length > 0 && !includeAck);
    const choosing = $derived(data !== null && data.edits.length > 1 && canApprove);

    function toggle(index: number, on: boolean): void {
        selected = on ? [...new Set([...selected, index])].sort((a, b) => a - b) : selected.filter((i) => i !== index);
    }

    let sendingBack = $state(false);
    let comment = $state("");

    const builtIn = $derived((data?.checks ?? []).filter((c) => !c.declared));
    const promised = $derived((data?.checks ?? []).filter((c) => c.declared));

    const changeset = $derived(status.state === "applied" ? status.changeset : null);
    const undone = $derived(changeset !== null && proposals.isUndone(changeset));
    const undoError = $derived(changeset === null ? null : (proposals.undoErrors[changeset] ?? null));

    function approve(): void {
        if (!canApprove || includeGate || selected.length === 0 || chat.busy) return;
        void proposals.approve(item.sessionId, item.proposalId, sameAsStaged ? undefined : selected);
    }

    async function sendBack(): Promise<void> {
        if (await proposals.sendBack(item.sessionId, item.proposalId, comment)) {
            sendingBack = false;
            comment = "";
        }
    }

    function scrollTo(proposalId: string): void {
        const target = document.getElementById(proposalAnchor(item.sessionId, proposalId));
        target?.scrollIntoView({behavior: "smooth", block: "start"});
        target?.focus({preventScroll: true});
    }

    /** A host file proposal's own heading; an ordinary change keeps "Proposed change". */
    const KIND_LABEL: Record<ProposalKind, string> = {
        block: "Proposed report block",
        report: "Proposed report",
        entries: "Proposed tracker entries",
        files: "Proposed new files",
    };
    const kindLabel = $derived(data?.kind === undefined ? "Proposed change" : KIND_LABEL[data.kind]);
    /** The report an applied block or report proposal wrote, when the host can open it. */
    const openable = $derived(
        (data?.kind === "block" || data?.kind === "report") && typeof data.report === "string" && chat.onOpenReport !== null ? data.report : null
    );

    const CHECK_LABEL = (check: ProposalCheck): string => (check.ok === true ? "pass" : check.ok === false ? "FAIL" : check.note ? "note" : "not run");
    const CHECK_BADGE = (check: ProposalCheck): string =>
        check.ok === true ? "badge-success" : check.ok === false ? "badge-error" : check.note ? "badge-warning" : "badge-ghost";
</script>

{#snippet checkList(heading: string, checks: ProposalCheck[])}
    {#if checks.length > 0}
        <div class="flex flex-col gap-1">
            <h4 class="text-xs font-medium tracking-wide text-muted uppercase">{heading}</h4>
            <ul class="flex flex-col gap-1">
                {#each checks as check, i (i)}
                    <li class="flex flex-col gap-1" data-testid="proposal-check" data-ok={String(check.ok)}>
                        <span class="flex items-center gap-2 text-sm">
                            <span class="badge w-14 badge-sm {CHECK_BADGE(check)}">{CHECK_LABEL(check)}</span>
                            <span>{check.name}</span>
                        </span>
                        {#if check.ok === false && check.detail !== ""}
                            <pre
                                class="ml-16 max-h-48 overflow-auto rounded-box bg-base-200 p-2 text-xs whitespace-pre-wrap text-error-text">{check.detail}</pre>
                        {:else if check.detail !== "" && check.ok === null}
                            <span class="ml-16 text-xs text-muted">{check.detail}</span>
                        {/if}
                    </li>
                {/each}
            </ul>
        </div>
    {/if}
{/snippet}

<article
    id={proposalAnchor(item.sessionId, item.proposalId)}
    tabindex="-1"
    class="flex flex-col gap-3 rounded-box border p-3 {status.state === 'applied' && !undone
        ? 'border-success/60'
        : status.state === 'pending'
          ? 'border-base-content/20'
          : 'border-base-content/10 text-muted'}"
    aria-label="Proposed change: {item.title}"
    data-testid="proposal-card"
    data-state={status.state}
    data-kind={data?.kind}
>
    <header class="flex flex-wrap items-center gap-2">
        <span class="text-xs tracking-wide text-muted uppercase">{kindLabel}</span>
        <h3 class="font-semibold">{data?.title ?? item.title}</h3>
        <span class="ml-auto text-xs text-muted">{item.proposalId}</span>
    </header>

    {#if status.state === "superseded"}
        {@const by = status.by}
        <p class="text-sm" data-testid="proposal-superseded">
            Replaced by
            <button type="button" class="link" onclick={() => scrollTo(by)}>{by}</button>.
        </p>
    {:else if details === null || details.status === "loading"}
        <div class="flex justify-center py-4" aria-label="Loading the proposal"><span class="loading loading-spinner"></span></div>
    {:else if details.status !== "ready"}
        <p class="text-sm {details.status === 'error' ? 'text-error-text' : 'text-muted'}" data-testid="proposal-unavailable">{details.message}</p>
    {:else if data !== null}
        {#if data.rationale.trim() !== ""}
            <p class="text-sm whitespace-pre-wrap">{data.rationale}</p>
        {/if}

        {#if notice !== null && pending}
            <div class="alert alert-warning" role="alert" data-testid="proposal-restaged">{notice}</div>
        {/if}

        <section class="flex flex-col gap-1">
            <h4 class="text-xs font-medium tracking-wide text-muted uppercase">{data.edits.length === 1 ? "Edit" : `Edits (${data.edits.length})`}</h4>
            <ul class="flex flex-col gap-1 text-sm">
                {#each data.edits as edit, i (i)}
                    <li>
                        {#if choosing}
                            <label class="flex items-start gap-2">
                                <input
                                    type="checkbox"
                                    class="checkbox mt-0.5 checkbox-sm"
                                    checked={selected.includes(i)}
                                    onchange={(e) => toggle(i, e.currentTarget.checked)}
                                    disabled={busy !== null}
                                    data-testid="proposal-edit-choice"
                                />
                                <span>{edit}</span>
                            </label>
                        {:else}
                            <span class={data.selection.includes(i) ? "" : "text-muted line-through"}>{edit}</span>
                        {/if}
                    </li>
                {/each}
            </ul>
            {#if choosing && !sameAsStaged}
                <p class="text-xs text-muted" data-testid="proposal-recheck-note">The selected edits will be checked again before they're written.</p>
            {/if}
        </section>

        <section class="flex flex-col gap-2" aria-label="Checks">
            {@render checkList("Checks", builtIn)}
            {@render checkList("Promised by the assistant", promised)}
        </section>

        {#if data.files.length > 0}
            <section class="flex flex-col gap-1" aria-label="What changes">
                {#each data.files as file, i (file.id)}
                    <!-- New files are reviewed in full: every one starts open. -->
                    <DiffView {file} open={(i === 0 || data.kind === "files") && pending} />
                {/each}
            </section>
        {/if}

        {#if pending && data.includeChanges.length > 0}
            <div class="alert flex flex-col items-start alert-error" role="alert" data-testid="proposal-include-warning">
                <p class="font-semibold">This change alters which files your books are read from.</p>
                <ul class="flex flex-col gap-1">
                    {#each data.includeChanges as change, i (i)}
                        <li data-testid="proposal-include-change" data-change={change.change}>
                            {#if change.change === "added"}
                                Adds <code>{change.line}</code> to {change.file}: Ledgeline (and hledger) will read that file as part of your books, even if it
                                is outside this folder.
                            {:else}
                                Removes <code>{change.line}</code> from {change.file}: that file will no longer be read.
                            {/if}
                        </li>
                    {/each}
                </ul>
                <p>Review it carefully before approving.</p>
                {#if canApprove}
                    <label class="flex cursor-pointer items-center gap-2">
                        <input type="checkbox" class="checkbox checkbox-sm" bind:checked={includeAck} data-testid="proposal-include-ack" />
                        <span>I've reviewed the include change</span>
                    </label>
                {/if}
            </div>
        {/if}

        {#if canApprove}
            <div class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onclick={approve}
                    disabled={busy !== null || chat.busy || selected.length === 0 || includeGate}
                    data-testid="proposal-approve"
                >
                    {#if busy === "approve"}<span class="loading loading-xs loading-spinner"></span>{/if}
                    {sameAsStaged ? "Approve" : `Approve ${selected.length} of ${data.edits.length}`}
                </button>
                <button
                    type="button"
                    class="btn btn-sm"
                    onclick={() => (sendingBack = !sendingBack)}
                    disabled={busy !== null || chat.busy}
                    data-testid="proposal-send-back-open"
                >
                    Send back…
                </button>
                <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onclick={() => void proposals.discard(item.sessionId, item.proposalId)}
                    disabled={busy !== null}
                    data-testid="proposal-discard"
                >
                    Discard
                </button>
                {#if chat.busy}<span class="text-xs text-muted">Wait for the assistant to finish answering.</span>{/if}
            </div>
        {:else if blocked}
            <p class="text-sm font-medium text-error-text" data-testid="proposal-blocked">A check failed, so this can't be approved.</p>
            <div class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class="btn btn-sm"
                    onclick={() => (sendingBack = !sendingBack)}
                    disabled={busy !== null || chat.busy}
                    data-testid="proposal-send-back-open"
                >
                    Send back…
                </button>
                <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onclick={() => void proposals.discard(item.sessionId, item.proposalId)}
                    disabled={busy !== null}
                    data-testid="proposal-discard"
                >
                    Discard
                </button>
            </div>
        {:else if status.state === "applied"}
            <div class="flex flex-wrap items-center gap-2">
                {#if undone}
                    <span class="badge badge-ghost" data-testid="proposal-undone">Undone</span>
                {:else}
                    <span class="badge badge-success" data-testid="proposal-applied">Applied</span>
                    <button
                        type="button"
                        class="btn btn-sm"
                        onclick={() => changeset !== null && void proposals.undo(changeset)}
                        disabled={changeset === null || proposals.undoing[changeset] === true}
                        data-testid="proposal-undo"
                    >
                        Undo
                    </button>
                    {#if openable !== null}
                        <button type="button" class="btn btn-ghost btn-sm" onclick={() => chat.onOpenReport?.(openable)} data-testid="proposal-open-report">
                            Open report
                        </button>
                    {/if}
                {/if}
            </div>
            {#if undoError !== null}
                <p class="text-sm whitespace-pre-wrap text-error-text" role="alert" data-testid="proposal-undo-error">{undoError}</p>
            {/if}
        {:else if status.state === "discarded"}
            <p class="text-sm" data-testid="proposal-discarded">Discarded.</p>
        {:else if status.state === "sentBack"}
            <p class="text-sm" data-testid="proposal-sent-back">Sent back to the assistant.</p>
        {/if}

        {#if sendingBack && pending}
            <form
                class="flex flex-col gap-2"
                onsubmit={(e) => {
                    e.preventDefault();
                    void sendBack();
                }}
                data-testid="proposal-send-back"
            >
                <label class="flex flex-col gap-1">
                    <span class="text-sm">What should change? (optional)</span>
                    <textarea class="textarea textarea-sm" rows="2" bind:value={comment} data-testid="proposal-comment"></textarea>
                </label>
                <span class="flex gap-2">
                    <button type="submit" class="btn btn-sm" disabled={busy !== null || chat.busy} data-testid="proposal-send-back-submit">Send back</button>
                    <button type="button" class="btn btn-ghost btn-sm" onclick={() => (sendingBack = false)}>Cancel</button>
                </span>
            </form>
        {/if}

        {#if error !== null}
            <p class="text-sm text-error-text" role="alert" data-testid="proposal-error">{error}</p>
        {/if}
    {/if}
</article>
