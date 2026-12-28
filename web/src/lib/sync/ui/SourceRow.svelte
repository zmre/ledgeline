<!-- One source on the Accounts tab: a fetcher or a watched folder. Its name
     and kind, what it reads, its rules and journal, one line of how the last
     run went, and any problem. Run now, Edit, Remove (asked first) and the
     on/off toggle sit on the row, all plain buttons in tab order.

     "Not set up on this device" (the fetcher's sign-in lives on another
     device) is said quietly, with Set up here… and Dismiss: books are shared,
     and only one device may hold the secret. Dismissed, the notice goes and
     a small Set up here… stays on the row.

     "Added on another device — contacts api.example.com" (a fetcher this
     device hasn't allowed: its recipe came with the shared books) is said
     quietly too, with Allow on this device. Allow approves the recipe as
     shown: if it changed since, the server refuses and the row shows the new
     hosts.

     A fetcher whose rules go by date, with a `dedup uid` line commented out,
     is offered that line, with why. Go by id turns it on in the rules file;
     nothing changes without the click. -->
<script lang="ts">
    import {tick} from "svelte";
    import {storedChecked} from "#ui/components/storedChecked.js";
    import {approveText, elsewhereText, sourceNotice} from "../device";
    import {KIND_LABELS, sourceLine, sourceReads} from "../sourceModel";
    import {syncStore} from "../syncStore.svelte";
    import type {WireSourceStatus} from "../types";

    let {source, now, onEdit}: {source: WireSourceStatus; now: number; onEdit: (id: string) => void} = $props();

    const notice = $derived(sourceNotice(source));
    const notHere = $derived(notice.type === "notHere");
    const unapproved = $derived(notice.type === "approve");
    /** Another device is running it right now: said quietly, never a problem. */
    const heldElsewhere = $derived(elsewhereText(source.syncingElsewhere));
    const running = $derived(syncStore.sourceRunning(source.id));
    const warnings = $derived(source.lastResult?.warnings ?? []);

    let busy = $state(false);
    let error = $state<string | null>(null);
    let copied = $state<string | null>(null);
    let showSetup = $state(false);
    let confirmRemove = $state(false);
    let keepButton: HTMLButtonElement | undefined = $state();
    let nowById = $state(false);
    let byIdNote: HTMLElement | undefined = $state();

    async function act(run: () => Promise<{ok: boolean; failure?: {message: string}}>): Promise<void> {
        busy = true;
        error = null;
        const outcome = await run();
        busy = false;
        if (!outcome.ok) error = outcome.failure?.message ?? "That didn't work.";
    }

    const toggle = (enabled: boolean): Promise<void> => act(() => syncStore.patchSource(source.id, {enabled}));
    const runNow = (): Promise<void> => act(() => syncStore.runSource(source.id));
    const dismiss = (dismissed: boolean): Promise<void> => act(() => syncStore.dismiss("source", source.id, dismissed));
    const allow = (fingerprint: string): Promise<void> => act(() => syncStore.approveSource(source.id, fingerprint));
    const remove = (): Promise<void> => act(() => syncStore.removeSource(source.id));

    async function goById(revision: string): Promise<void> {
        await act(() => syncStore.useSourceIds(source.id, revision));
        if (error !== null) return;
        nowById = true;
        await tick();
        // The button is gone, so the keyboard would be left nowhere.
        byIdNote?.focus();
    }

    async function askRemove(): Promise<void> {
        confirmRemove = true;
        await tick();
        keepButton?.focus();
    }

    async function copy(command: string): Promise<void> {
        try {
            await navigator.clipboard.writeText(command);
            copied = "Copied. Run it in a terminal, then press Run now.";
        } catch {
            copied = "Couldn't copy to the clipboard.";
        }
    }
</script>

{#snippet signIn(command: string | null, hint: string | undefined)}
    {#if command !== null}
        <div class="flex flex-wrap items-center gap-2">
            <code class="rounded bg-base-200 px-1.5 py-0.5 font-mono text-xs break-all" data-testid="sync-source-command">{command}</code>
            <button type="button" class="btn btn-xs" onclick={() => void copy(command)}>Copy</button>
        </div>
        {#if hint !== undefined && hint.trim() !== command}<span class="text-xs">{hint}</span>{/if}
    {:else}
        <span class="text-xs">Sign in to this fetcher's profile with ledgeline-fetcher on this device, then press Run now.</span>
    {/if}
    {#if copied !== null}<span class="text-xs text-muted" role="status">{copied}</span>{/if}
{/snippet}

<li class="flex flex-col gap-1 border-b border-base-content/5 px-3 py-2 last:border-b-0" data-testid="sync-source-row" data-id={source.id}>
    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
        <span class="font-medium">{source.label}</span>
        <span class="badge badge-ghost badge-sm">{KIND_LABELS[source.kind]}</span>
        <span class="min-w-0 truncate font-mono text-xs text-muted" title={sourceReads(source)}>{sourceReads(source)}</span>
    </div>
    <span class="min-w-0 truncate font-mono text-xs text-muted" title="{source.rules} → {source.target}">{source.rules} → {source.target}</span>
    <span class="text-xs text-muted" data-testid="sync-source-line">
        {notHere ? "Not set up on this device" : unapproved ? "Not allowed on this device yet" : sourceLine(source, now)}
    </span>

    {#if heldElsewhere !== null}
        <span class="text-xs text-muted" role="status" data-testid="sync-source-elsewhere">{heldElsewhere}</span>
    {/if}
    {#if warnings.length > 0 && !notHere && !unapproved}
        <details class="text-xs">
            <summary class="cursor-pointer text-warning">Warnings from the last run</summary>
            <ul class="mt-1 list-disc pl-5 text-muted">
                {#each warnings as w, i (i)}<li class="break-all">{w}</li>{/each}
            </ul>
        </details>
    {/if}

    {#if notice.type === "notHere" && !notice.dismissed}
        <div class="flex flex-col gap-1 text-sm text-muted" data-testid="sync-source-not-here">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <p>Not set up on this device. Another device may run it; nothing here needs fixing.</p>
                <div class="flex gap-1">
                    <button type="button" class="btn btn-ghost btn-xs" aria-expanded={showSetup} onclick={() => (showSetup = !showSetup)}>Set up here…</button>
                    <button type="button" class="btn btn-ghost btn-xs" disabled={busy} onclick={() => void dismiss(true)}>Dismiss</button>
                </div>
            </div>
            {#if showSetup}{@render signIn(notice.command, notice.problem.hint)}{/if}
        </div>
    {:else if notice.type === "approve"}
        <div class="flex flex-wrap items-center justify-between gap-2 text-sm text-muted" data-testid="sync-source-approve">
            <p title={notice.problem.message}>{approveText(notice.hosts)}</p>
            {#if notice.fingerprint !== null}
                {@const fingerprint = notice.fingerprint}
                <button type="button" class="btn btn-ghost btn-xs" disabled={busy} onclick={() => void allow(fingerprint)}>Allow on this device</button>
            {/if}
        </div>
    {:else if notice.type === "notHere" && showSetup}
        <div class="flex flex-col gap-1 text-sm text-muted">{@render signIn(notice.command, notice.problem.hint)}</div>
    {:else if notice.type === "problem"}
        <div class="alert flex flex-col items-start gap-1 alert-soft text-sm alert-warning" data-testid="sync-source-problem" data-code={notice.problem.code}>
            <p>{notice.problem.message}</p>
            {#if notice.problem.code === "needsLogin"}{@render signIn(notice.command, notice.problem.hint)}{:else if notice.problem.hint !== undefined}<span
                    class="text-xs"
                >
                    {notice.problem.hint}
                </span>{/if}
        </div>
    {/if}

    {#if source.idOffer !== undefined}
        {@const offer = source.idOffer}
        <div class="flex flex-wrap items-center justify-between gap-2 text-sm text-muted" data-testid="sync-source-id-offer">
            <div class="flex min-w-0 flex-1 basis-80 flex-col gap-0.5">
                <p>New rows are found by date, so one that arrives late can be missed or imported twice. This source can go by each row's id instead.</p>
                <p class="text-xs">
                    Turns on <code class="font-mono">{offer.line}</code> in <code class="font-mono break-all">{source.rules}</code>. The hledger that comes with
                    Ledgeline reads that line; the released hledger 2.0 can't.
                </p>
            </div>
            <button type="button" class="btn btn-xs" disabled={busy || running || syncStore.running} onclick={() => void goById(offer.revision)}>
                Go by id
            </button>
        </div>
    {:else if nowById}
        <p class="text-xs text-muted" role="status" tabindex="-1" bind:this={byIdNote}>Rows are now told apart by id.</p>
    {/if}

    {#if confirmRemove}
        <div class="alert flex flex-col items-start gap-2 alert-soft text-sm alert-warning" role="alertdialog" aria-label="Remove {source.label}">
            <p>Remove this source? Its recipe or folder, its rules file and the transactions it imported all stay. Only the setting goes.</p>
            <div class="flex gap-2">
                <button type="button" class="btn btn-error btn-xs" disabled={busy} onclick={() => void remove()}>Remove</button>
                <button type="button" class="btn btn-ghost btn-xs" disabled={busy} bind:this={keepButton} onclick={() => (confirmRemove = false)}>
                    Keep it
                </button>
            </div>
        </div>
    {:else}
        <div class="flex flex-wrap items-center justify-end gap-2">
            <label class="mr-auto flex cursor-pointer items-center gap-2 text-xs">
                <input
                    type="checkbox"
                    class="toggle toggle-xs"
                    checked={source.enabled}
                    disabled={busy}
                    {@attach storedChecked(source.enabled, busy)}
                    onchange={(e) => void toggle(e.currentTarget.checked)}
                    aria-label="Run {source.label} with Sync now"
                />
                On
            </label>
            {#if notice.type === "notHere" && notice.dismissed}
                <button type="button" class="btn btn-ghost btn-xs" aria-expanded={showSetup} onclick={() => (showSetup = !showSetup)}>Set up here…</button>
            {/if}
            <button
                type="button"
                class="btn btn-xs"
                disabled={busy || running || syncStore.running || notHere || unapproved}
                title={notHere ? "Set it up on this device first" : unapproved ? "Allow it on this device first" : undefined}
                onclick={() => void runNow()}
            >
                {#if running}<span class="loading loading-xs loading-spinner"></span>{/if}
                Run now
            </button>
            <button type="button" class="btn btn-ghost btn-xs" disabled={busy} onclick={() => onEdit(source.id)}>Edit</button>
            <button type="button" class="btn btn-ghost btn-xs" disabled={busy} onclick={() => void askRemove()}>Remove…</button>
        </div>
    {/if}
    {#if error !== null}<span class="self-end text-xs text-error-text" role="alert">{error}</span>{/if}
</li>
