<!-- Settings: two tabs, `?tab=books|appearance`.

     These books: one form over the books' settings file and the payment-
     matching settings shared with Ledgeline. Save and Discard changes sit top
     right, once each, sticky, and only while something is unsaved; ⌘/Ctrl+S
     saves. Save asks before creating a settings file, confirms each change
     that affects new bookings with what it does, and refuses (listing the
     deposits) a deposit-payments change that would count them twice.
     Leaving with unsaved changes asks Save / Discard / Cancel (the shared
     guard). A change on disk refetches; under unsaved edits it says so.

     Appearance: the theme and text size, shared with Ledgeline and applied at
     once (no Save), with "Use for these books only" where the books can keep
     them; Time tracker, whether the round timer button shows and what a
     running timer's figure counts (this computer's alone, so never kept for
     the books; saved at once too), and, in the macOS desktop app, "Open the
     menu bar timer" and whether the Invoicer opens it as it starts (saved
     at once); and
     Updates, the opt-in check for a newer release, also
     shared with Ledgeline, hidden where the engine can't check; and Editor,
     the external editor shared with Ledgeline and Reporter, hidden where the
     engine can't launch programs.

     Getting here: the sidebar's foot, `g ,` and ⌘/Ctrl+,. The tabs move with
     ←/→ (Home, End) once one has focus. -->
<script lang="ts">
    import {onMount, tick} from "svelte";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import RefreshFailed from "#ui/components/RefreshFailed.svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import AppearancePanel from "#ui/theme/AppearancePanel.svelte";
    import ErrorBoundary from "#ui/errors/ErrorBoundary.svelte";
    import {onFilesChanged} from "#lib/changes.svelte.js";
    import BooksSettings from "#lib/components/settings/BooksSettings.svelte";
    import ConfirmDialog from "#lib/components/ConfirmDialog.svelte";
    import ConflictNotice from "#lib/components/ConflictNotice.svelte";
    import SaveDiscardDialog from "#lib/components/SaveDiscardDialog.svelte";
    import {settingLabel, settingsMessage} from "#lib/labels.js";
    import {checkSettings, fetchSettings, saveSettings} from "#lib/settingsApi.js";
    import {SettingsEditor} from "#lib/settingsEditor.svelte.js";
    import {unsavedGuard} from "#lib/unsavedGuard.svelte.js";
    import {registerNativeActions} from "#ui/native/bridge.svelte.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";
    import {updates} from "#lib/update.svelte.js";
    import UpdateSettings from "#ui/update/UpdateSettings.svelte";
    import ExternalEditorSettings from "#ui/externalEditor/ExternalEditorSettings.svelte";
    import {externalEditor} from "#lib/externalEditor.svelte.js";
    import {RUNNING_SHOWS, type RunningShows} from "#lib/time/track/format.js";
    import {menuBarTimer} from "#lib/time/track/menuBar.svelte.js";

    /** What a running timer's figure counts, as Settings words each choice (shown in `RUNNING_SHOWS`' order). */
    const RUNNING_CHOICES: Readonly<Record<RunningShows, {label: string; hint: string | null}>> = {
        account: {label: "That account's time today", hint: "Stop or switch away, and it picks up where it left off when you come back."},
        day: {label: "All of today's time", hint: null},
        session: {label: "This stretch only", hint: "Since it last started."},
    };
    /** Why the last open from here didn't go through (the card's own failures stay in the card). */
    const menuBarError = $derived(menuBarTimer.errorAt("settings"));

    type Tab = "books" | "appearance";
    const TABS: readonly {id: Tab; label: string}[] = [
        {id: "books", label: "These books"},
        {id: "appearance", label: "Appearance"},
    ];

    const tab = $derived<Tab>(page.url.searchParams.get("tab") === "appearance" ? "appearance" : "books");

    const editor = new SettingsEditor({
        fetch: fetchSettings,
        check: checkSettings,
        save: saveSettings,
        matching: () => uiPrefs.matching,
        saveMatching: (values) => uiPrefs.saveMatching(values),
    });

    const guard = unsavedGuard({
        dirty: () => editor.dirty,
        save: () => editor.save(),
        discard: () => editor.discard(),
        saveError: () => editor.saveError,
        conflict: () => editor.conflict !== null,
        noun: "settings file",
    });

    const showSave = $derived(tab === "books" && editor.dirty && !editor.readOnly);

    /** Switch tab: the same page, so the form (and its edits) stay. */
    async function choose(next: Tab, focus = false): Promise<void> {
        if (next !== tab) {
            // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
            await goto(`${resolve("/settings")}?tab=${next}`, {replace: true, reset: false});
        }
        if (focus) {
            await tick();
            document.getElementById(`settings-tab-${next}`)?.focus();
        }
    }

    function onTabKey(event: KeyboardEvent): void {
        const at = TABS.findIndex((t) => t.id === tab);
        const to =
            event.key === "ArrowRight"
                ? (at + 1) % TABS.length
                : event.key === "ArrowLeft"
                  ? (at + TABS.length - 1) % TABS.length
                  : event.key === "Home"
                    ? 0
                    : event.key === "End"
                      ? TABS.length - 1
                      : null;
        if (to === null) return;
        event.preventDefault();
        void choose(TABS[to].id, true);
    }

    async function save(): Promise<void> {
        await editor.save();
    }

    registerKeys({
        id: "settings-page",
        bindings: [
            {
                keys: "mod+s",
                label: "Save the settings",
                group: "Settings",
                always: true,
                run: () => {
                    if (tab === "books" && editor.canSave && editor.question === null) void save();
                },
            },
            {keys: "1", label: "These books", group: "Settings", run: () => void choose("books")},
            {keys: "2", label: "Appearance", group: "Settings", run: () => void choose("appearance")},
        ],
    });

    onMount(() => {
        void editor.load();
        void externalEditor.refresh();
        // A failure from an earlier visit is old news.
        menuBarTimer.clearError("settings");
        void menuBarTimer.refresh();
    });

    // Live reload: the settings file. The shared prefs (a pin, another app's
    // save) the layout reads again itself, on every page.
    onFilesChanged(() => void editor.refresh());

    const question = $derived(editor.question);

    // The iOS app's menu: Save and Discard while the books' settings
    // have unsaved changes, as the sticky bar shows them (Save once it can).
    registerNativeActions(() =>
        !showSave || editor.saving
            ? []
            : [
                  ...(editor.canSave && question === null ? [{id: "save", label: "Save", icon: "square.and.arrow.down", run: () => void save()}] : []),
                  {id: "discard", label: "Discard changes", icon: "arrow.uturn.backward", run: () => editor.discard()},
              ]
    );
</script>

<svelte:head>
    <title>Settings · Ledgeline Invoicer</title>
</svelte:head>

<div class="mx-auto flex max-w-6xl flex-col gap-4" data-testid="settings-page">
    <header
        class="sticky -top-3 z-10 -mx-3 flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-base-300 bg-base-100 px-3 py-2 sm:-top-4 sm:-mx-4 sm:px-4 md:-top-6 md:-mx-6 md:px-6"
    >
        <h1 class="text-2xl font-semibold tracking-tight">Settings</h1>
        <div role="tablist" class="tabs-border tabs" aria-label="Settings" tabindex="-1" onkeydown={onTabKey}>
            {#each TABS as t (t.id)}
                <button
                    type="button"
                    role="tab"
                    id="settings-tab-{t.id}"
                    class={["tab", t.id === tab && "tab-active"]}
                    aria-selected={t.id === tab}
                    aria-controls="settings-panel-{t.id}"
                    tabindex={t.id === tab ? 0 : -1}
                    onclick={() => void choose(t.id)}
                    data-testid="settings-tab-{t.id}"
                >
                    {t.label}
                </button>
            {/each}
        </div>
        {#if showSave}
            <div class="ml-auto flex flex-wrap items-center gap-2" data-testid="settings-actions">
                <span class="text-sm text-base-content/70">Unsaved changes</span>
                <button type="button" class="btn btn-ghost btn-sm" disabled={editor.saving} onclick={() => editor.discard()} data-testid="settings-discard">
                    Discard changes
                </button>
                <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={!editor.canSave}
                    title={editor.canSave ? undefined : "Fix the marked settings first"}
                    onclick={() => void save()}
                    data-testid="settings-save"
                >
                    {editor.saving ? "Saving…" : "Save"}
                </button>
            </div>
        {/if}
    </header>

    <div role="tabpanel" id="settings-panel-{tab}" aria-labelledby="settings-tab-{tab}" tabindex="-1" class="flex flex-col gap-4">
        <!-- A panel that throws while rendering shows its message here; the tabs keep working. -->
        <ErrorBoundary label={tab === "appearance" ? "The Appearance settings" : "The Books settings"} testid="settings-panel-error" resetKey={tab}>
            {#if tab === "appearance"}
                <AppearancePanel
                    theme={uiPrefs.theme}
                    uiScale={uiPrefs.uiScale}
                    onTheme={(id) => (uiPrefs.theme = id)}
                    onScale={(percent) => (uiPrefs.uiScale = percent)}
                    canPin={uiPrefs.canPin}
                    isPinned={(key) => uiPrefs.isPinned(key)}
                    pin={(key, pinned) => uiPrefs.pin(key, pinned)}
                    pinLabel="Use for these books only"
                >
                    {#snippet intro()}
                        <p class="text-sm text-base-content/70" data-testid="appearance-shared">
                            Shared with Ledgeline: a change here changes it there too{uiPrefs.canPin ? ", unless you keep it for these books only" : ""}.
                            Changes apply at once.
                        </p>
                    {/snippet}
                    {#snippet themePinnedNote()}These books have their own theme.{/snippet}
                </AppearancePanel>
                {#if uiPrefs.failure !== null}
                    <div role="alert" class="alert alert-soft text-sm alert-error" data-testid="appearance-failure">{settingsMessage(uiPrefs.failure)}</div>
                {/if}
                <section class="flex max-w-3xl flex-col gap-3" aria-labelledby="settings-timer-title" data-testid="settings-timer">
                    <h2 id="settings-timer-title" class="text-base font-semibold">Time tracker</h2>
                    <p class="text-sm text-base-content/70">This computer only. The round button at the bottom right of every screen opens the time tracker.</p>
                    <label class="flex cursor-pointer items-center gap-3">
                        <input
                            type="checkbox"
                            class="toggle toggle-primary"
                            checked={uiPrefs.timerButton}
                            onchange={(e) => (uiPrefs.timerButton = e.currentTarget.checked)}
                            data-testid="settings-timer-button"
                        />
                        <span>Show the timer button</span>
                    </label>
                    <div class="flex flex-col gap-1.5" role="radiogroup" aria-labelledby="settings-running-shows-title" data-testid="settings-running-shows">
                        <span id="settings-running-shows-title" class="text-sm font-medium">The running time counts</span>
                        {#each RUNNING_SHOWS.map((id) => ({id, ...RUNNING_CHOICES[id]})) as choice (choice.id)}
                            <label class="flex cursor-pointer items-start gap-2 text-sm">
                                <input
                                    type="radio"
                                    class="radio mt-0.5 radio-sm"
                                    name="settings-running-shows"
                                    value={choice.id}
                                    checked={uiPrefs.runningShows === choice.id}
                                    onchange={() => (uiPrefs.runningShows = choice.id)}
                                    data-testid="settings-running-shows-{choice.id}"
                                />
                                <span>
                                    {choice.label}
                                    {#if choice.hint !== null}<span class="block text-xs text-base-content/70">{choice.hint}</span>{/if}
                                </span>
                            </label>
                        {/each}
                        <p class="text-xs text-base-content/70">In the light, on the timer button, in the window title and in the menu bar timer.</p>
                    </div>
                    {#if menuBarTimer.available || menuBarError !== null}
                        <div class="flex flex-col gap-2" data-testid="settings-menu-bar-timer">
                            <h3 class="text-sm font-medium">Menu bar timer</h3>
                            <p class="text-sm text-base-content/70">
                                Keeps the timer in the menu bar, running when the Invoicer is closed; while it runs, {menuBarTimer.hotkey} opens it from any app.
                                If you quit it, Open the menu bar timer brings it back. Its own settings, such as its keys and starting at login, are in the menu
                                bar timer.
                            </p>
                            {#if menuBarTimer.available}
                                <div class="flex flex-wrap items-center gap-2">
                                    <button
                                        type="button"
                                        class="btn btn-sm"
                                        disabled={menuBarTimer.busy}
                                        onclick={() => void menuBarTimer.open("settings")}
                                        data-testid="settings-menu-bar-timer-open"
                                    >
                                        Open the menu bar timer
                                    </button>
                                </div>
                                <label class="flex cursor-pointer items-center gap-2 text-sm">
                                    <input
                                        type="checkbox"
                                        class="checkbox checkbox-sm"
                                        checked={uiPrefs.menuBarTimer === "on"}
                                        onchange={(e) => (uiPrefs.menuBarTimer = e.currentTarget.checked ? "on" : "off")}
                                        data-testid="settings-menu-bar-timer-start"
                                    />
                                    <span>Open it when the Invoicer starts</span>
                                </label>
                            {/if}
                            {#if menuBarError !== null}
                                <p class="text-sm text-error" role="alert" data-testid="settings-menu-bar-timer-error">{menuBarError}</p>
                            {/if}
                        </div>
                    {/if}
                </section>
                {#if updates.available}
                    <section class="flex max-w-3xl flex-col gap-3" aria-labelledby="settings-updates-title" data-testid="settings-updates">
                        <h2 id="settings-updates-title" class="text-base font-semibold">Updates</h2>
                        <p class="text-sm text-base-content/70">Shared with Ledgeline and Reporter: one answer covers all three apps.</p>
                        <UpdateSettings checker={updates} />
                    </section>
                {/if}
                {#if externalEditor.supported}
                    <section class="flex max-w-3xl flex-col gap-3" aria-labelledby="settings-editor-title" data-testid="settings-editor">
                        <h2 id="settings-editor-title" class="text-base font-semibold">Editor</h2>
                        <p class="text-sm text-base-content/70">
                            Shared with Ledgeline and Reporter. Here, Shift+E opens the file behind the page or row you're on.
                        </p>
                        <ExternalEditorSettings
                            editor={externalEditor}
                            enabled={uiPrefs.externalEditor}
                            command={uiPrefs.externalEditorCommand}
                            setEnabled={(on) => uiPrefs.setExternalEditor(on)}
                            setCommand={(command) => uiPrefs.setExternalEditorCommand(command)}
                        />
                    </section>
                {/if}
            {:else}
                {#if editor.loadError !== null}
                    <div role="alert" class="alert alert-soft alert-error" data-testid="settings-load-error">
                        <span>{editor.loadError}</span>
                        <button type="button" class="btn btn-sm" onclick={() => void editor.load()}>Try again</button>
                    </div>
                {:else if editor.page === null}
                    <span class="loading loading-md loading-spinner" aria-label="Loading the settings"></span>
                {:else}
                    <RefreshFailed error={editor.refreshError} onRetry={() => void editor.refresh()} testid="settings-refresh-failed" />
                    {#if editor.conflict !== null}
                        <ConflictNotice
                            theirs={null}
                            what="settings file"
                            busy={editor.saving}
                            onReload={() => void editor.reloadTheirs()}
                            onKeepMine={() => void editor.keepMine()}
                        />
                    {/if}
                    {#if editor.saveError !== null}
                        <div role="alert" class="alert alert-soft alert-error" data-testid="settings-save-error">{settingsMessage(editor.saveError)}</div>
                    {/if}
                    {#if uiPrefs.failure !== null}
                        <div role="alert" class="alert alert-soft text-sm alert-error">{settingsMessage(uiPrefs.failure)}</div>
                    {/if}
                    {#if editor.savedNote !== null && !editor.dirty}
                        <div role="status" class="text-sm text-success" data-testid="settings-saved">{editor.savedNote}</div>
                    {/if}
                    <BooksSettings {editor} prefs={uiPrefs} />
                {/if}
            {/if}
        </ErrorBoundary>
    </div>
</div>

{#if question?.kind === "create"}
    <ConfirmDialog
        title="Create a settings file?"
        confirmLabel="Create it and save"
        busy={editor.saving}
        onConfirm={() => void editor.answer(true)}
        onCancel={() => void editor.answer(false)}
        testid="settings-create-file"
    >
        <p>These books have no settings file yet. Create it?</p>
        <p class="text-base-content/70">It goes beside your main journal, where Ledgeline keeps this books' own settings too.</p>
    </ConfirmDialog>
{:else if question?.kind === "confirm"}
    <ConfirmDialog
        title="Change how new bookings are made?"
        confirmLabel="Save these changes"
        tone="warning"
        busy={editor.saving}
        onConfirm={() => void editor.answer(true)}
        onCancel={() => void editor.answer(false)}
        testid="settings-confirm"
    >
        <ul class="flex list-disc flex-col gap-2 pl-5" data-testid="settings-effects">
            {#each question.effects as effect (effect.key)}
                <li><span class="font-medium">{settingLabel(effect.key)}:</span> {settingsMessage(effect.message)}</li>
            {/each}
        </ul>
    </ConfirmDialog>
{:else if question?.kind === "refused"}
    <ConfirmDialog
        title="This change can't be saved yet"
        confirmLabel="Undo this change"
        cancelLabel="Keep editing"
        onConfirm={() => {
            editor.revert(question.refusal.key);
            void editor.answer(false);
        }}
        onCancel={() => void editor.answer(false)}
        testid="settings-refused"
    >
        <p><span class="font-medium">{settingLabel(question.refusal.key)}:</span> {settingsMessage(question.refusal.message)}</p>
        <ul class="flex flex-col gap-1" data-testid="settings-refused-deposits">
            {#each question.refusal.deposits as d (d.number)}
                <li>Deposit invoice {d.number} for {d.customer}, {d.date}: {d.waiting} waiting</li>
            {/each}
        </ul>
    </ConfirmDialog>
{/if}

{#if guard.pending !== null}
    <SaveDiscardDialog
        message="Your settings have unsaved changes. Save them first?"
        saving={editor.saving}
        error={guard.error === null ? null : settingsMessage(guard.error)}
        onSave={() => void guard.save()}
        onDiscard={() => void guard.discard()}
        onCancel={() => void guard.cancel()}
    />
{/if}
