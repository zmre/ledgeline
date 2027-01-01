<script lang="ts">
    import "../app.css";
    import {asset} from "$app/paths";
    import {onMount, untrack} from "svelte";
    import {afterNavigate, goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import ErrorBoundary from "#ui/errors/ErrorBoundary.svelte";
    import ChordIndicator from "#ui/keys/ChordIndicator.svelte";
    import KeyHelp from "#ui/keys/KeyHelp.svelte";
    import {keymap, registerKeys} from "#ui/keys/keymap.svelte.js";
    import {useAppearance} from "#ui/theme/appearance.svelte.js";
    import {listenForMenuZoom} from "#ui/theme/zoom.svelte.js";
    import {GLOBAL_ACTION_ORDER, installNativeBridge, noteNavigation, publishPage, registerNativeActions} from "#ui/native/bridge.svelte.js";
    import {isNative} from "#ui/native/detect.js";
    import {APP_NAME} from "#lib/app.js";
    import {ensureSession, fetchBooks} from "#lib/api.js";
    import {changes, noteChange} from "#lib/changes.svelte.js";
    import {SETTINGS_FILE} from "#lib/settingsApi.js";
    import {listenForChanges} from "#ui/events/live.js";
    import type {BooksInfo} from "#lib/invoices.js";
    import {appLayer} from "#lib/keys/appKeys.js";
    import {radioStep} from "#lib/keys/upDown.js";
    import {INVOICER_KEY_GROUPS} from "#lib/keys/groups.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";
    import {updates} from "#lib/update.svelte.js";
    import {lockedBooks, UNLOCK_PAGE} from "#lib/lockedBooks.js";
    import LockButton from "#ui/lockedBooks/LockButton.svelte";
    import LockedBooksLayer from "#ui/lockedBooks/LockedBooksLayer.svelte";
    import UpdatePrompts from "#ui/update/UpdatePrompts.svelte";
    import DownloadingNotice from "#lib/components/DownloadingNotice.svelte";
    import EditorNotice from "#lib/components/EditorNotice.svelte";
    import {externalEditor} from "#lib/externalEditor.svelte.js";
    import type {NewChoice} from "#lib/components/NewMenu.svelte";
    import Sidebar from "#lib/components/Sidebar.svelte";
    import {libraryGroup, sectionLinks, type NavHrefs, type NavInput, type SidebarLink} from "#lib/nav.js";
    import {INVOICER_SECTION_IDS, NEW_ACTION_ORDER, RUNNING_TIMER_ORDER, nativeSections, nativeTitle, newMenuActions, trackerAction} from "#lib/native/menu.js";
    import {fetchUnbilled} from "#lib/time/api/billing.js";
    import {timeAppLayer} from "#lib/time/keys.js";
    import GuardDialog from "#lib/time/track/GuardDialog.svelte";
    import {menuBarTimer} from "#lib/time/track/menuBar.svelte.js";
    import TimeLamp from "#lib/time/track/TimeLamp.svelte";
    import TimerButton from "#lib/time/track/TimerButton.svelte";
    import {TrackerPanel} from "#lib/time/track/panel.svelte.js";
    import {TitlePrefix} from "#lib/time/track/titlePrefix.js";
    import {tracker} from "#lib/time/track/tracker.svelte.js";

    let {children} = $props();

    // The shared theme and UI scale, applied the way Ledgeline applies them:
    // defaults until the saved prefs (ui-prefs.toml and the books' pin) load.
    // The zoom keys (in `appLayer`) and the desktop View menu's Zoom items
    // (a `ledgeline:zoom` event) step the saved scale, which is saved; a save
    // still waiting goes out as the page hides.
    useAppearance(uiPrefs);
    $effect(() => listenForMenuZoom());
    $effect(() => uiPrefs.flushWhenLeaving());

    // The keymap: packages/ui's engine, Ledgeline's, with the
    // invoicer's own layers. `<svelte:window onkeydown>` below is its one
    // listener; pages and widgets register layers while they are mounted.
    registerKeys(appLayer());
    // Time tracking's app-wide keys: ⌥⌘digit / Ctrl+Shift+digit
    // toggle a slot from any screen; an empty one, or 0, opens Track's picker.
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
    registerKeys(timeAppLayer(tracker, {pick: (key) => void goto(`${resolve("/time/track")}?pick=${key}`)}));
    keymap.setGroupOrder(INVOICER_KEY_GROUPS);
    /** The lamp's panel found a slot empty: Track, its picker open for it. */
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
    const pickOnTrack = (key: number): void => void goto(`${resolve("/time/track")}?pick=${key}`);

    // The tracker's panel opens at the sidebar's lamp or at the round timer
    // button, one at a time. The button is on by default (Settings →
    // Appearance turns it off, `timerButton` in ui-prefs.toml), and waits for
    // the saved prefs so a button turned off never flashes in.
    const trackerPanel = new TrackerPanel();
    const timerButton = $derived(uiPrefs.uiPrefsReady && uiPrefs.timerButton);
    // What a running timer's figure counts follows Settings (`time.running-shows`),
    // once the saved prefs are read: until then the figure waits, rather than
    // count by the default and jump.
    $effect(() => {
        tracker.runningShows = uiPrefs.uiPrefsReady ? uiPrefs.runningShows : null;
    });

    let books = $state<BooksInfo | null>(null);
    /** Customers with unbilled time: To bill's count; null before time is set up. */
    let unbilledCustomers = $state<number | null>(null);

    // The sections (lib/nav.ts): Home, Invoices, To bill, Time, Customers,
    // then the Library, collapsible, its open state kept in ui-prefs.toml
    // (`sidebarLibraryOpen`).
    const navHrefs: NavHrefs = {
        home: resolve("/"),
        invoices: resolve("/invoices"),
        toBill: resolve("/to-bill"),
        time: resolve("/time"),
        timeAccounts: resolve("/time/accounts"),
        customers: resolve("/customers"),
        catalog: resolve("/catalog"),
        snippets: resolve("/snippets"),
        templates: resolve("/templates"),
    };
    const nav = $derived<NavInput>({path: page.url.pathname, hrefs: navHrefs, books, unbilledCustomers});
    const links = $derived(sectionLinks(nav));
    const library = $derived(libraryGroup(nav, uiPrefs.libraryOpen, (open) => (uiPrefs.libraryOpen = open)));

    // At the sidebar's foot.
    const settingsLink = $derived<SidebarLink>({
        id: "settings",
        href: resolve("/settings"),
        label: "Settings",
        active: page.url.pathname.startsWith(resolve("/settings")),
    });

    /** Track with its account search (`?pick=0`): Start timer… where no panel can open. */
    const startTimerHref = `${resolve("/time/track")}?pick=0`;

    /**
     * New → Start timer…: the tracker's panel on the account search, at the
     * lamp, or in the iOS app (no sidebar, so no lamp) at the timer button;
     * with that turned off too, Track's own search.
     */
    function startTimer(): void {
        if (!native) trackerPanel.open("lamp", {search: true});
        else if (timerButton) trackerPanel.open("button", {search: true});
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
        else void goto(startTimerHref);
    }

    // The New button's choices (ARCHITECTURE §6.3): invoices and deposit
    // invoices only among the document types, since the app creates nothing
    // else yet (estimates and credit notes are DocType "later"). `?new=1` asks
    // the page to start one; `/new?deposit=1` starts a deposit invoice. Once
    // time tracking is set up, the time choices, together: Start timer…
    // opens the tracker on its account search (`startTimer`), Log time…
    // opens Entries on its Add form (`?add=1`), and Bill time… opens To bill
    // on Bill all… (`?bill=all`).
    const newChoices = $derived<NewChoice[]>([
        {id: "invoice", label: "New invoice", href: resolve("/new")},
        {id: "deposit-invoice", label: "New deposit invoice", href: `${resolve("/new")}?deposit=1`},
        {id: "customer", label: "New customer", href: resolve("/customers/new")},
        {id: "catalog-item", label: "New catalog item", href: `${resolve("/catalog")}?new=1`},
        {id: "snippet", label: "New snippet", href: `${resolve("/snippets")}?new=1`},
        {id: "template", label: "New template", href: `${resolve("/templates")}?new=1`},
        ...(tracker.configured === true
            ? [
                  {id: "start-timer", label: "Start timer…", href: startTimerHref, run: startTimer},
                  {id: "log-time", label: "Log time…", href: `${resolve("/time/entries")}?add=1`},
                  {id: "bill-time", label: "Bill time…", href: `${resolve("/to-bill")}?bill=all`},
              ]
            : []),
    ]);

    // ---- The iOS app's native chrome (as Ledgeline's) — inert elsewhere. ----
    //
    // In the app (`html.ll-native`, set before any script runs, so a
    // constant) the sidebar is not drawn (below; app.css fits the page
    // between the bar and the home indicator) and the native bar's
    // hamburger holds what it did: the sections (the sidebar's own links),
    // the New menu's choices and the tracker's lamp (lib/native/menu.ts),
    // then the page's own actions, which each page registers.
    const native = isNative();
    const menuSections = $derived(nativeSections(links, [library], settingsLink));
    /** The title for a page no sidebar link is current on. */
    const pageName = $derived(
        page.route.id === "/new"
            ? "New invoice"
            : page.route.id === "/customers/new"
              ? "New customer"
              : page.route.id?.startsWith("/notes")
                ? "Note"
                : "Invoicer"
    );
    $effect(() =>
        installNativeBridge({
            sections: INVOICER_SECTION_IDS,
            navigate: (id) => {
                const href = untrack(() => menuSections).find((s) => s.id === id)?.href;
                // eslint-disable-next-line svelte/no-navigation-without-resolve -- every section's href is the sidebar's, resolve()d above
                if (href !== undefined && page.url.pathname !== href) void goto(href);
            },
            // The app's Refresh has re-read the files: every page re-fetches,
            // as for a change on disk (the tracker too, through `changes`).
            refresh: () => noteChange([]),
        })
    );
    afterNavigate((navigation) => {
        if (native) noteNavigation(navigation.type, "delta" in navigation ? navigation.delta : undefined);
    });
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- every New choice's href is resolve()d above; only a query is added
    registerNativeActions(() => newMenuActions(newChoices, (href) => void goto(href)), {order: NEW_ACTION_ORDER});
    // The lamp: a running timer heads the menu, otherwise it is the last thing
    // in it. Two providers, since a provider's order is fixed when it registers.
    const lamp = $derived(trackerAction(tracker.state, () => void goto(resolve("/time/track"))));
    const lampRunning = $derived((tracker.state?.running ?? null) !== null);
    registerNativeActions(() => (lamp !== null && lampRunning ? [lamp] : []), {order: RUNNING_TIMER_ORDER});
    registerNativeActions(() => (lamp !== null && !lampRunning ? [lamp] : []), {order: GLOBAL_ACTION_ORDER});
    // Re-posted (deduped) whenever the section, an action, an open overlay or the history depth changes.
    $effect(() => {
        if (!native) return;
        publishPage({title: nativeTitle(links, [library], settingsLink, pageName), sections: menuSections.map(({id, label, active}) => ({id, label, active}))});
    });

    onMount(() => {
        void uiPrefs.load();
        // Whether the menu bar timer can be opened here (the macOS desktop
        // app only), for the tracker's first-use card.
        void menuBarTimer.refresh();
        // The cookie MBR's pages need before any is shown in a frame.
        ensureSession().catch((error: unknown) => console.warn("session:", error));
        // The tracker's state (the lamp), its clock, and a re-read when the
        // window comes back (a timer left running overnight: the guard).
        void tracker.refresh();
        const stopClock = tracker.startClock();
        const onVisible = (): void => {
            if (document.visibilityState === "visible") void tracker.refresh();
        };
        document.addEventListener("visibilitychange", onVisible);
        // Live reload: the pages re-fetch when a file changes on disk, and the
        // prefs (with the tracker's pins and slot 0) are read again when this
        // computer's ui-prefs.toml does (Ledgeline Timer, Ledgeline, or this
        // app's own save coming back: the store keeps an edit still saving).
        const stopListening = listenForChanges({onChange: noteChange, onPrefs: prefsChanged});
        return () => {
            stopClock();
            document.removeEventListener("visibilitychange", onVisible);
            stopListening();
        };
    });

    /** `ui-prefs.toml` changed on disk: the prefs, and the tracker's pins and slot 0, again. */
    function prefsChanged(): void {
        void uiPrefs.load();
        void tracker.refresh();
    }

    // The time files are watched too: every change re-reads the tracker. A
    // change to the books' ledgeline.toml (a pin), or to anything (`[]`: a
    // reconnect, the iOS app's Refresh), re-reads the prefs too.
    $effect(() => {
        if (changes.seq === 0) return;
        const paths = changes.paths;
        untrack(() => {
            void tracker.refresh();
            if (paths.length === 0 || paths.includes(SETTINGS_FILE)) void uiPrefs.load();
        });
    });

    // The window title shows the running timer's figure.
    const titlePrefix = new TitlePrefix();
    $effect(() => {
        const running = tracker.state?.running ?? null;
        titlePrefix.set(running === null ? null : tracker.runningText);
    });
    $effect(() => () => titlePrefix.stop());

    // The long-running guard, on whichever screen is open.
    let guardBusy = $state(false);
    function answerGuard(options: {at?: string; discard?: boolean}): void {
        guardBusy = true;
        void tracker.stop(options).finally(() => (guardBusy = false));
    }

    // To bill's count, once time tracking is set up, again after every change.
    $effect(() => {
        void changes.seq;
        if (tracker.state?.configured !== true) {
            unbilledCustomers = null;
            return;
        }
        fetchUnbilled()
            .then((u) => (unbilledCustomers = u.customers.length))
            .catch((error: unknown) => console.warn("unbilled:", error));
    });

    // The opt-in update checker, shared with Ledgeline: its
    // status is asked for once the prefs (which hold the answer) have loaded,
    // then again while the startup check runs. The GET never goes to the
    // network. Its dialogs wait for the books to be open.
    $effect(() => {
        if (native || !uiPrefs.uiPrefsReady) return;
        return updates.start();
    });

    // The books at the foot of the sidebar, again after every change.
    $effect(() => {
        void changes.seq;
        fetchBooks()
            .then((info) => (books = info))
            .catch((error: unknown) => console.warn("books:", error));
    });

    // The external editor's status (`E` on every page), asked once books
    // are open and again when other books open; Settings asks after a save.
    // The iOS app never asks (the instance has no engine there).
    const openJournal = $derived(books === null ? null : (books.journal ?? ""));
    $effect(() => {
        if (openJournal === null) return;
        untrack(() => void externalEditor.refresh());
    });
</script>

<svelte:head>
    <title>{APP_NAME}</title>
    <link rel="icon" type="image/svg+xml" href={asset("ledgeline-invoicer-icon-small.svg")} />
</svelte:head>

<!-- Every key goes through the keymap. A radio group's j/k go first, in the
     capture phase: they choose the next or previous choice, as ↓/↑ do. -->
<svelte:window onkeydowncapture={radioStep} onkeydown={keymap.handle} onblur={keymap.disarm} />

<!-- `app-shell` and `app-main` are native mode's hooks in app.css. In the
     iOS app the sidebar (and the narrow top bar it becomes) is not drawn at
     all: the native bar's menu has its sections, New choices and lamp. Not
     merely collapsed, as Ledgeline's header is: nothing else is anchored in
     it, and its own keys (N for the New menu, T for the lamp's panel) would
     open a menu or panel nobody could see from an iPad's keyboard. -->
<div class="app-shell flex h-screen flex-col bg-base-100 text-base-content md:flex-row">
    {#if !native}
        <Sidebar {links} {books} {newChoices} settings={settingsLink} groups={[library]}>
            {#snippet lamp()}<TimeLamp
                    {tracker}
                    trackHref={resolve("/time/track")}
                    onPick={pickOnTrack}
                    panel={trackerPanel}
                    menuBar={menuBarTimer}
                />{/snippet}
            {#snippet lock()}<LockButton store={lockedBooks} />{/snippet}
        </Sidebar>
    {/if}
    <main class="app-main min-h-0 min-w-0 flex-1 overflow-y-auto p-3 sm:p-4 md:p-6">
        <DownloadingNotice paths={books?.downloading} provider={books?.downloadingFrom} />
        <!-- A page that throws while rendering shows its message here, beside a working sidebar. -->
        <ErrorBoundary label="This page" testid="page-error" resetKey={page.url.pathname}>
            {@render children()}
        </ErrorBoundary>
    </main>
</div>

<!-- The round timer button, on every screen, the iOS app's too. -->
{#if timerButton}
    <TimerButton {tracker} trackHref={resolve("/time/track")} onPick={pickOnTrack} panel={trackerPanel} menuBar={menuBarTimer} />
{/if}

{#if tracker.guard !== null && tracker.state?.running}
    <GuardDialog
        guard={tracker.guard}
        running={tracker.state.running}
        busy={guardBusy}
        onKeep={() => tracker.keepRunning()}
        onStopAt={(at) => answerGuard({at})}
        onDiscard={() => answerGuard({discard: true})}
    />
{/if}

{#if !native}
    <UpdatePrompts checker={updates} ledgerOpen={books !== null} settingsPlace="Settings → Appearance" />
{/if}

<KeyHelp
    note="Shortcuts are off while you're typing in a field, except Save (⌘/Ctrl+S), Settings (⌘/Ctrl+,), zoom and the bill table's Alt keys; Esc leaves the field."
/>
<ChordIndicator />
<LockedBooksLayer store={lockedBooks} onUnlockPage={page.url.pathname === UNLOCK_PAGE} />
<EditorNotice />
