<!-- The unlock page: what stands between the user and books in a protected
     file. It covers the whole window, whatever page is under it, and has the
     keys to itself.

     The answer is usually a password, so its field has the focus and Enter
     unlocks. The other things it can ask or say: which journal is the main
     one, that there is none, that the file can't be opened here, that another
     program is using it, and that the drive the last books are on isn't there. Escape goes to "Open other
     books…" (or back to the books behind the question): there is nothing to
     close. -->
<script lang="ts">
    import {tick} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {HELP_URL} from "./lockedBooks.js";
    import PadlockIcon from "./PadlockIcon.svelte";
    import type {LockedBooks} from "./store.svelte.js";

    let {
        store,
        back = null,
    }: {
        store: LockedBooks;
        /** The way back, where the file isn't unlocked to open the books in it (a new ledger goes there). */
        back?: {readonly label: string; readonly go: () => void} | null;
    } = $props();

    registerKeys({id: "unlock-books", priority: PRIORITY.overlay, modal: true, bindings: []});

    const uid = $props.id();
    const status = $derived(store.status);
    const asksPassword = $derived(status?.state === "locked" && status.hasPassword);

    let password = $state("");
    let field = $state<HTMLInputElement | null>(null);
    let card = $state<HTMLElement | null>(null);
    let forgot = $state(false);
    let choice = $state(0);

    async function unlock(event: SubmitEvent): Promise<void> {
        event.preventDefault();
        if (store.working || store.waiting) return;
        if (asksPassword && password === "") {
            field?.focus();
            return;
        }
        const wrong = await store.unlock(asksPassword ? password : null);
        if (wrong === null) return;
        await tick();
        field?.focus();
        field?.select();
    }

    function elsewhere(): void {
        card?.querySelector<HTMLElement>("[data-elsewhere]")?.focus();
    }

    // What was typed is gone once it was right, or the page asks something else.
    $effect(() => {
        if (status?.state !== "locked" && !store.waiting) password = "";
    });
</script>

{#snippet problem()}
    <p class="min-h-5 text-sm text-error" role="alert" data-testid="unlock-problem">{store.problem ?? ""}</p>
    {#if store.detail !== null}
        <p class="text-xs break-words text-muted" data-testid="unlock-detail">{store.detail}</p>
    {/if}
{/snippet}

{#snippet busyButton(label: string, doing: string)}
    <button type="submit" class="btn btn-primary" aria-disabled={store.working} data-testid="unlock-submit">
        {#if store.working}
            <span class="loading loading-xs loading-spinner" aria-hidden="true"></span>
            {doing}
        {:else}
            {label}
        {/if}
    </button>
{/snippet}

{#snippet tryAgain()}
    <form onsubmit={(event) => void unlock(event)}>
        <button type="submit" class="btn btn-primary" aria-disabled={store.working} data-primary data-testid="unlock-retry">Try again</button>
    </form>
    {@render problem()}
{/snippet}

{#snippet help(label: string)}
    <a class="link text-sm" href={HELP_URL} target="_blank" rel="noopener noreferrer external">{label} ↗</a>
{/snippet}

<div class="fixed inset-0 z-[2000] flex overflow-y-auto bg-base-200 p-3 text-base-content sm:p-6 print:hidden" data-testid="unlock-page">
    {#if status !== null && status.state !== "none" && status.state !== "open" && !store.leaving}
        {#key status.state}
            <div
                class="card m-auto w-full border border-base-300 bg-base-100 shadow-lg sm:max-w-md"
                role="dialog"
                aria-modal="true"
                aria-labelledby="{uid}-title"
                bind:this={card}
                use:dismissible={{onDismiss: elsewhere, trap: true, initial: "[data-primary]"}}
            >
                <div class="card-body gap-4">
                    <div class="flex items-center gap-3">
                        <span class="flex size-10 shrink-0 items-center justify-center rounded-full bg-base-200"><PadlockIcon class="h-5 w-5" /></span>
                        <h1 id="{uid}-title" class="min-w-0 text-lg break-words">
                            {#if status.state === "locked" && status.hasPassword}
                                <strong>{status.name}</strong> is locked
                            {:else if status.state === "locked"}
                                <strong>{status.name}</strong> is closed
                            {:else if status.state === "chooseMain"}
                                Which file is the main one?
                            {:else if status.state === "empty"}
                                There are no books in <strong>{status.name}</strong> yet
                            {:else if status.state === "inUse"}
                                <strong>{status.name}</strong> is in use
                            {:else}
                                <strong>{status.name}</strong> can’t be opened
                            {/if}
                        </h1>
                    </div>

                    {#if status.state === "locked"}
                        {#if status.gone}
                            <p class="text-sm" data-testid="unlock-gone">
                                It was ejected or its drive was disconnected while you had it open. {status.hasPassword ? "Unlock" : "Open"} it to go on where you
                                were.
                            </p>
                        {/if}
                        <form class="flex flex-col gap-2" onsubmit={(event) => void unlock(event)}>
                            {#if status.hasPassword}
                                <div class="flex flex-col gap-2 sm:flex-row">
                                    <input
                                        type="password"
                                        class="input w-full sm:flex-1"
                                        placeholder="Password"
                                        aria-label="Password for {status.name}"
                                        aria-invalid={store.problem !== null}
                                        autocomplete="off"
                                        autocapitalize="off"
                                        spellcheck="false"
                                        readonly={store.working || store.waiting}
                                        bind:value={password}
                                        bind:this={field}
                                        data-primary
                                        data-testid="unlock-password"
                                    />
                                    {@render busyButton("Unlock", "Unlocking…")}
                                </div>
                            {:else}
                                {@render busyButton("Open", "Opening…")}
                            {/if}
                            {@render problem()}
                        </form>
                        {#if status.downloading || store.waiting}
                            <p class="flex items-center gap-2 text-sm" role="status" data-testid="unlock-downloading">
                                <span class="loading loading-xs loading-spinner" aria-hidden="true"></span>
                                Downloading from {status.cloud ?? "the cloud"}…
                            </p>
                        {:else if status.justLocked && status.cloud !== null}
                            <p class="text-sm text-muted" data-testid="unlock-cloud">Wait for {status.cloud} to finish before opening these on another Mac.</p>
                        {/if}
                        {#if status.hasPassword}
                            <div>
                                <button
                                    type="button"
                                    class="link text-sm"
                                    aria-expanded={forgot}
                                    aria-controls="{uid}-forgot"
                                    onclick={() => (forgot = !forgot)}
                                    data-testid="unlock-forgot"
                                >
                                    Forgot it?
                                </button>
                                <div id="{uid}-forgot" class="mt-2 flex flex-col gap-2 text-sm" hidden={!forgot}>
                                    <p>Nobody can reset this password, and there is no way in without it. That includes us and Apple.</p>
                                    <ul class="list-disc space-y-1 pl-5">
                                        <li>Try passwords you used before, and look in the Passwords app.</li>
                                        <li>Time Machine or another backup may have an older copy of the books, from before they were in this file.</li>
                                    </ul>
                                </div>
                            </div>
                        {/if}
                    {:else if status.state === "chooseMain"}
                        <form
                            class="flex flex-col gap-3"
                            onsubmit={(event) => {
                                event.preventDefault();
                                void store.choose(choice);
                            }}
                        >
                            <p class="text-sm" id="{uid}-which">It is usually the one that includes the others.</p>
                            <ul class="max-h-72 overflow-y-auto" role="radiogroup" aria-describedby="{uid}-which" aria-labelledby="{uid}-title">
                                {#each status.candidates as candidate, at (candidate)}
                                    <li>
                                        <label class="flex cursor-pointer items-center gap-3 rounded-field px-2 py-1.5 hover:bg-base-200">
                                            <input
                                                type="radio"
                                                class="radio radio-sm"
                                                name="{uid}-main"
                                                value={at}
                                                bind:group={choice}
                                                data-primary={at === 0 ? true : undefined}
                                            />
                                            <span class="min-w-0 break-words">{candidate}</span>
                                        </label>
                                    </li>
                                {/each}
                            </ul>
                            {@render problem()}
                            {@render busyButton("Open", "Opening…")}
                        </form>
                    {:else if status.state === "empty"}
                        <p class="text-sm">Copy your books into it, then open it again.</p>
                        <div class="flex flex-wrap items-center gap-3">
                            <button type="button" class="btn btn-primary" onclick={() => void store.showFolder()} data-primary>Show in Finder</button>
                            {@render help("How to put your books in it")}
                        </div>
                        {@render problem()}
                    {:else if status.state === "unsupported"}
                        <p class="text-sm">
                            Ledgeline can’t open this kind of protected file on this Mac. It may need a newer version of macOS. If Finder can open it, unlock it
                            there, then {back === null ? "choose File > Open" : "choose its disk here"}.
                        </p>
                        {@render problem()}
                    {:else if status.state === "away"}
                        <p class="text-sm">These books may be in a locked drive. Unlock it, then try again.</p>
                        {@render tryAgain()}
                    {:else if status.state === "inUse"}
                        <p class="text-sm">
                            Another program is using this file, so it can’t be opened yet. A cloud drive or a backup may be copying it. Wait a moment, then try
                            again.
                        </p>
                        <p class="text-sm">If you unlocked it in Finder and then renamed or moved it, eject it in Finder first.</p>
                        {@render tryAgain()}
                    {/if}

                    {#if back !== null}
                        <div class="border-t border-base-300 pt-3">
                            <button type="button" class="btn btn-ghost btn-sm" onclick={back.go} data-elsewhere data-testid="unlock-back">{back.label}</button>
                        </div>
                    {:else if status.canGoBack || status.canOpenOther}
                        <div class="flex flex-wrap gap-2 border-t border-base-300 pt-3">
                            {#if status.canGoBack}
                                <button type="button" class="btn btn-ghost btn-sm" onclick={() => void store.goBack()} data-elsewhere data-testid="unlock-back">
                                    Back to the open books
                                </button>
                            {/if}
                            {#if status.canOpenOther}
                                <button
                                    type="button"
                                    class="btn btn-ghost btn-sm"
                                    onclick={() => void store.openOther()}
                                    data-elsewhere
                                    data-testid="unlock-other"
                                >
                                    Open other books…
                                </button>
                            {/if}
                        </div>
                    {/if}
                </div>
            </div>
        {/key}
    {/if}
</div>
