<script lang="ts">
    import "../app.css";
    import {untrack} from "svelte";
    import {afterNavigate, goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import {accrual} from "#lib/accrual/store.svelte.js";
    import {assistantChat, assistantStatus} from "#lib/assistant/app.svelte.js";
    import AssistantPanel from "#ui/assistant/ui/AssistantPanel.svelte";
    import ProblemsBadge from "#lib/checks/ProblemsBadge.svelte";
    import ProblemsDrawer from "#lib/checks/ProblemsDrawer.svelte";
    import LotsNotice from "#lib/holdings/ui/LotsNotice.svelte";
    import ChangeGuard from "#lib/reconcile/ui/ChangeGuard.svelte";
    import {lotsStatus} from "#lib/stores/lots.svelte.js";
    import {syncStore} from "#lib/sync/syncStore.svelte.js";
    import SyncStatusDot from "#lib/sync/ui/SyncStatusDot.svelte";
    import ServerSetupModal from "#lib/components/ServerSetupModal.svelte";
    import ReportFilterBar from "#lib/filters/ReportFilterBar.svelte";
    import {rulesStore} from "#lib/imports/rulesStore.svelte.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import ChordIndicator from "#ui/keys/ChordIndicator.svelte";
    import ErrorBoundary from "#ui/errors/ErrorBoundary.svelte";
    import {formatKeys} from "#ui/keys/chord.js";
    import KeyHelp from "#ui/keys/KeyHelp.svelte";
    import {keymap, registerKeys} from "#ui/keys/keymap.svelte.js";
    import {LEDGELINE_KEY_GROUPS} from "#lib/keys/groups.js";
    import {globalLayer, goToSettings} from "#lib/keys/navBindings.js";
    import {listenForMenuSettings} from "#lib/keys/settingsKeys.js";
    import {
        GLOBAL_ACTION_ORDER,
        installNativeBridge,
        noteNavigation,
        publishPage,
        registerNativeActions,
        registerNativeOverlay,
        SECTION_IDS,
        type NativeAction,
        type SectionId,
    } from "#ui/native/bridge.svelte.js";
    import {isNative} from "#ui/native/detect.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal, startPolling} from "#lib/stores/journal.svelte.js";
    import {problems} from "#lib/stores/problems.svelte.js";
    import {refreshEverything} from "#lib/stores/refreshAll.js";
    import {filterPlaceOf, followBooks, hasFilterField, reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {onServerReady} from "#lib/stores/serverWatch.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {updateCheckReachable, updates} from "#lib/update/store.svelte.js";
    import {editor} from "#lib/externalEditor/store.svelte.js";
    import {lockedBooks, UNLOCK_PAGE} from "#lib/lockedBooks.js";
    import LockButton from "#ui/lockedBooks/LockButton.svelte";
    import LockedBooksLayer from "#ui/lockedBooks/LockedBooksLayer.svelte";
    import ReloadErrorNotice from "#lib/journal/ReloadErrorNotice.svelte";
    import EditorNotice from "#lib/externalEditor/EditorNotice.svelte";
    import UpdatePrompts from "#ui/update/UpdatePrompts.svelte";
    import {useAppearance} from "#ui/theme/appearance.svelte.js";
    import {listenForMenuZoom} from "#ui/theme/zoom.svelte.js";
    import {connectionLabel, connectionTooltip, type ConnState} from "#ui/ui/connectionLabel.js";

    let {children} = $props();

    // The header stays pinned at the top so the ledger name and the section
    // tabs are always in view. Its height is the page's scroll padding, so
    // every `scrollIntoView` and anchor jump lands just below it rather than
    // underneath it — measured, not hard-coded, because it grows with the
    // interface scale.
    // In the iOS app the header is collapsed to nothing and the native bar's
    // height is the top safe-area inset, so that is added (0 everywhere else).
    let headerHeight = $state(0);
    /** The reports' filter sticks below the header while it is on. */
    let filterHeight = $state(0);
    $effect(() => {
        document.documentElement.style.scrollPaddingTop = `calc(${headerHeight + filterHeight}px + env(safe-area-inset-top, 0px))`;
        document.documentElement.style.setProperty("--ll-header-height", `${headerHeight}px`);
    });

    // The filter the Reports tabs, Holdings and Budget share. A filter in the
    // URL the app was opened with (a reload, a link) is taken before any page
    // can ask for figures, and those pages wait until the engine has read it.
    const filtersHere = $derived(hasFilterField(page.url.pathname));
    if (untrack(() => filtersHere)) reportFilter.restore(window.location.search);
    const filterPlace = $derived(filterPlaceOf(page.url.pathname));
    followBooks(() => filterPlace);
    let filterBar = $state<ReturnType<typeof ReportFilterBar> | null>(null);
    /** Half a filter, or one that can't be read: the figures are the last good ones, and look it. */
    const outdated = $derived(filtersHere && reportFilter.problem !== null);

    // Inside the iOS/iPadOS app. Set before any script runs and never
    // changes for the life of the document, so a constant.
    const native = isNative();

    // The Imports nav item is hidden on an engine that has no `/api/rules` route
    // at all (it 404s, which the client reports as `NativeApiUnavailableError`).
    // `available` starts TRUE, so the item does not blink out of existence
    // during every ordinary load — the same reasoning as `editing.probe`'s
    // refusal to read an unanswered probe as a "no" (FE-5g). The listing this
    // fetches is also the one the Imports page renders, and `ensureIndex`
    // dedupes on (server, reconnect), so this is a prefetch and not a second
    // directory walk.
    onServerReady((url) => void rulesStore.ensureIndex(url, settings.serverNonce));

    // Detect the native write endpoints so edit affordances only show against
    // the Ledgeline engine (not a plain, read-only hledger-web). Here, not on
    // the journal page: Holdings (Track lots) and the Problems
    // drawer gate on `editing.canEdit` as well, and a page opened directly
    // never visited the journal to probe.
    onServerReady(() => void editing.probe());

    // A probe that could not reach the server left `canEdit` a guess rather than
    // a fact (FE-5g). Re-ask on the next round that DID reach it, so a transient
    // blip costs the edit affordances one refresh, not the session. Keyed on
    // `fetchedAt` so it fires once per successful round; `probeError` is read
    // untracked so re-probing cannot re-trigger this effect.
    let lastProbedAt: number | null = null;
    $effect(() => {
        const at = journal.fetchedAt;
        if (at === null || at === lastProbedAt) return;
        lastProbedAt = at;
        if (untrack(() => editing.probeError) !== null) void editing.probe();
    });

    // The assistant: whether it exists at all comes from the engine,
    // once per connection (Settings re-reads it after every change). Off means
    // absent: no header button, no shortcut, no panel. Turned off while
    // open, the panel closes and the chat is dropped.
    onServerReady((url) => void assistantStatus.connect(url));
    const ASSISTANT_KEY = formatKeys("mod+j")
        .map((t) => t.text)
        .join(" ");
    const onAssistant = $derived(page.url.pathname === resolve("/assistant"));
    const assistantPanelShown = $derived(assistantStatus.enabled && assistantChat.panelOpen && !onAssistant);
    $effect(() => {
        // `untrack`: shutting down reads and clears the chat, which must not re-trigger this.
        if (assistantStatus.status !== null && !assistantStatus.enabled) untrack(() => assistantChat.shutDown());
    });
    // The full view has the chat already: an open panel would be a second copy.
    $effect(() => {
        if (onAssistant) assistantChat.closePanel();
    });

    // The app's global keymap. `<svelte:window onkeydown>` below is the only
    // key listener in the app that is always attached; everything else registers
    // a layer for as long as its component is mounted. See keymap.svelte.ts for
    // why bubble phase (and not a capture-phase document listener) is what keeps
    // the four pre-existing element handlers working untouched.
    registerKeys(globalLayer());
    keymap.setGroupOrder(LEDGELINE_KEY_GROUPS);

    // Theme and interface scale: applied from the saved prefs and the
    // OS colour scheme, with the zoom shortcuts stepping the saved scale. The
    // keyboard half of zoom is in `globalLayer()` above; this is the desktop
    // View menu's half, which arrives as a `ledgeline:zoom` event on `window`.
    useAppearance(settings);
    // Saves still waiting on their debounce go out as the page is hidden or
    // unloaded (a reload, a closed tab), with a request that outlives it.
    $effect(() => settings.flushUiPrefsWhenLeaving());
    $effect(() => listenForMenuZoom());
    // The desktop menu's Settings… (Cmd/Ctrl+,); the keyboard half is in
    // `globalLayer()`. A client-side navigation, not a page load, so the
    // loaded journal and the stores survive it.
    $effect(() => listenForMenuSettings(goToSettings));

    // Connection status dot fed by journal.status (green ready / yellow
    // loading / red error), with a reconnect affordance back to the setup modal.
    const conn = $derived<ConnState>(settings.serverUrl === null ? "none" : journal.status);
    const dotClass = $derived(
        conn === "ready" ? "status-success" : conn === "loading" ? "status-warning" : conn === "idle" ? "status-neutral" : "status-error"
    );
    // The label names the JOURNAL, not the server — see connectionLabel.ts for
    // the fallback chain and why the URL is now only its last rung.
    const connLabel = $derived(connectionLabel(conn, journal.title));
    const connTitle = $derived(connectionTooltip(conn, journal.file, settings.serverUrl, journal.error));

    // The section tabs, drawn as the header's tab row on a wide window and as
    // its menu on a narrow one. Imports hides on an engine with no rules route,
    // and in the iOS app, which cannot run imports at all.
    const sections = $derived.by(() => {
        const path = page.url.pathname;
        const all = [
            {id: "journal", href: resolve("/"), label: "Journal", active: path === "/" || path.startsWith("/reconcile")},
            {id: "reports", href: reportFilter.linkTo(resolve("reports")), label: "Reports", active: path.startsWith("/reports")},
            {id: "holdings", href: reportFilter.linkTo(resolve("holdings")), label: "Holdings", active: path.startsWith("/holdings")},
            {id: "imports", href: resolve("imports"), label: "Imports", active: path.startsWith("/imports")},
            {id: "budget", href: reportFilter.linkTo(resolve("budget")), label: "Budget", active: path.startsWith("/budget")},
            {id: "projections", href: resolve("projections"), label: "Projections", active: path.startsWith("/projections")},
            // Invoice matching: only when the ledger has accrual accounts.
            {id: "invoices", href: resolve("settlements"), label: "Invoices", active: path.startsWith("/settlements")},
        ] as const;
        return all.filter((s) => (s.id !== "imports" || (rulesStore.available && !native)) && (s.id !== "invoices" || accrual.enabled));
    });
    const onSettings = $derived(page.url.pathname.startsWith("/settings"));
    const currentSection = $derived(sections.find((s) => s.active)?.label ?? (onSettings ? "Settings" : onAssistant ? "Assistant" : "Menu"));

    let reconnectOpen = $state(false);
    let storageNoticeDismissed = $state(false);
    let uiNoticeDismissed = $state(false);

    // The view state (columns, open panels, review numbers, …) lives on the
    // engine: global, with per-ledger overrides. Loaded once per engine connection —
    // keyed on the nonce, like the journal refresh below, so a reconnect to a
    // restarted engine reloads it. The page waits for the FIRST load (it
    // settles within a few seconds even when the engine cannot answer), so no
    // screen paints, or fetches for, a panel the ledger has closed.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        void settings.serverNonce;
        if (serverUrl === null) return;
        void settings.loadUiPrefs(serverUrl);
    });
    // …and again when other books open under the page: the per-ledger half is
    // theirs. The file's name is all there is to tell books apart by, so the
    // New-ledger wizard, whose books can have the old ones' name, reloads them
    // itself (`handOffToImport`).
    let prefsFor: string | null = null;
    $effect(() => {
        const file = journal.file;
        if (file === null) return;
        const before = prefsFor;
        prefsFor = file;
        const serverUrl = untrack(() => settings.serverUrl);
        if (before !== null && before !== file && serverUrl !== null) void settings.loadUiPrefs(serverUrl);
    });
    let lastVerified = settings.serverNonce;
    // Every SUCCESSFUL verification refetches — keyed on settings.serverNonce,
    // not on the URL. Reconnecting to the same address (the overwhelmingly
    // common case: the engine restarted on the same port) left the URL
    // unchanged, so this effect never fired and neither did the pages' own
    // `url !== attemptedUrl` guards — the Reconnect button did nothing at all.
    // `force` because the round it needs to replace is the hung one (FE-5d).
    $effect(() => {
        const nonce = settings.serverNonce;
        if (nonce === lastVerified) return;
        lastVerified = nonce;
        reconnectOpen = false;
        if (settings.serverUrl !== null) void journal.refresh({force: true});
    });

    // Live updates on EVERY screen. This used to run on the journal page
    // only, so a report, holdings or budget screen never heard that the file
    // had changed on disk and kept showing the old figures until you left and
    // came back. A round is one small `/api/journal` request the engine answers
    // from its snapshot; a changed generation is what makes each screen refetch
    // (`journal.changes`). startPolling pauses while the window is hidden; the
    // returned stop fn is the effect cleanup (runs if the server URL changes).
    $effect(() => {
        if (settings.serverUrl === null) return;
        return startPolling();
    });

    // The problems badge is always on screen, so its list is fetched HERE, once
    // per journal generation: the engine runs every check, as of
    // the browser's local date. `problems.load` dedupes on (server, generation,
    // today), so this re-running on unrelated changes costs nothing.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        if (serverUrl === null || generation === null) return;
        void problems.load(serverUrl, generation, localToday());
    });

    // Lots: whether the book uses them and how the configured
    // hledger reads them, once per journal generation, for the one-time
    // notice and the Problems badge's hledger 1.x warning.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        if (serverUrl === null || generation === null) return;
        if (lotsStatus.query?.generation === generation) return;
        void lotsStatus.load(serverUrl, {generation});
    });

    // The accrual helpers' gate and badge counts, once per journal
    // generation, on every page: the nav's Invoices item, the journal's
    // Recognition button and the editor's Accrual section all ask
    // `accrual.enabled`. `accrual.sync` dedupes on (server, generation, day).
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        if (serverUrl === null || generation === null) return;
        void accrual.sync(serverUrl, generation);
    });

    // ---- The iOS app's native chrome — all of it inert elsewhere. ----
    //
    // Imports and the new-ledger wizard need a desktop host (an hledger
    // subprocess, a folder to create a ledger in), so in the app they are not
    // routes at all: nothing renders there and the URL moves to the journal.
    // Bank sync's status: polled for the header dot and the Problems
    // badge, once per (server, reconnect). Not in the iOS app, which runs no
    // sync engine. An engine without the route answers 404 and the store goes
    // quiet; nothing here needs to know.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        void settings.serverNonce;
        if (serverUrl === null || native) return;
        return syncStore.start(serverUrl);
    });

    const nativeBlocked = $derived(native && (page.url.pathname.startsWith("/imports") || page.url.pathname.startsWith("/new")));

    // The opt-in update checker: its status is asked for once the
    // view settings have loaded (they hold the pref and say whether this is
    // Ledgeline's own engine), then again while the startup check runs. The
    // GET never goes to the network. Its dialogs wait for a ledger to be open,
    // never over the New-ledger wizard (U11), and never in the iOS app.
    $effect(() => {
        void settings.serverNonce;
        if (settings.serverUrl === null || !settings.uiPrefsReady || !updateCheckReachable()) return;
        return updates.start();
    });
    // A protected file's unlock page covers everything but the wizard, which
    // needs no books.
    const onUnlockPage = $derived(page.url.pathname === UNLOCK_PAGE);
    const onWizard = $derived(page.url.pathname.startsWith("/new"));
    const ledgerOpen = $derived(journal.generation !== null && !onWizard && !lockedBooks.covers(onUnlockPage));
    // The external editor's status, which gates `E` on every tab: asked once a
    // ledger is open (and again on a reconnect). Settings → General asks again
    // after each change to its two settings.
    $effect(() => {
        void settings.serverNonce;
        if (settings.serverUrl === null || !settings.uiPrefsReady || !ledgerOpen || !updateCheckReachable()) return;
        void untrack(() => editor.refresh());
    });
    $effect(() => {
        if (nativeBlocked) void goto(resolve("/"), {replace: true});
    });

    const sectionHrefs: Record<SectionId, string> = {
        journal: resolve("/"),
        holdings: resolve("holdings"),
        budget: resolve("budget"),
        projections: resolve("projections"),
        reports: resolve("reports"),
        assistant: resolve("/assistant"),
        settings: resolve("settings"),
    };
    $effect(() =>
        installNativeBridge({
            sections: SECTION_IDS,
            navigate: (id) => {
                // eslint-disable-next-line svelte/no-navigation-without-resolve -- every value in sectionHrefs IS a resolve() of its route
                if (page.url.pathname !== sectionHrefs[id]) void goto(reportFilter.linkTo(sectionHrefs[id]));
            },
            // The app's one Refresh re-reads the files itself, then asks for this.
            refresh: () => void refreshEverything(),
        })
    );
    afterNavigate((navigation) => {
        if (native) noteNavigation(navigation.type, "delta" in navigation ? navigation.delta : undefined);
    });

    // What the header's right-hand icons did, as menu actions after the page's own.
    registerNativeActions(
        () => {
            const actions: NativeAction[] = [];
            if (filtersHere) actions.push({id: "filter", label: "Filter", icon: "line.3.horizontal.decrease.circle", run: () => filterBar?.focus()});
            // In the app, Refresh is the native menu's own item (it re-reads the files first).
            if (conn !== "none" && !native)
                actions.push({id: "refresh", label: "Refresh everything", icon: "arrow.clockwise", run: () => void refreshEverything()});
            actions.push({
                id: "problems",
                label: problems.count > 0 ? `Problems (${problems.count})` : "Problems",
                icon: "exclamationmark.triangle",
                run: () => (problems.drawerOpen = true),
            });
            return actions;
        },
        {order: GLOBAL_ACTION_ORDER}
    );
    registerNativeOverlay(
        () => problems.drawerOpen,
        () => (problems.drawerOpen = false)
    );

    // The page's state for the native bar: re-posted (deduped) whenever the
    // section, an action, an open overlay or the history depth changes.
    $effect(() => {
        if (!native) return;
        publishPage({
            title: currentSection === "Menu" ? "Ledgeline" : currentSection,
            sections: [
                ...sections.flatMap(({id, label, active}) => (id === "imports" || id === "invoices" ? [] : [{id, label, active}])),
                // The header's assistant button, as a section: off means absent.
                ...(assistantStatus.enabled ? [{id: "assistant" as const, label: "Assistant", active: onAssistant}] : []),
                {id: "settings" as const, label: "Settings", active: onSettings},
            ],
        });
    });
</script>

{#snippet sectionLinks(inMenu: boolean)}
    {#each sections as section (section.label)}
        <li>
            <!-- A menu link blurs itself: the dropdown is open while focus is inside it. -->
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- resolve() of a route in `sections`, with the filter's query string -->
            <a href={section.href} class={section.active ? "menu-active" : ""} onclick={inMenu ? (e) => e.currentTarget.blur() : undefined}>{section.label}</a>
        </li>
    {/each}
{/snippet}

<svelte:head><link rel="icon" type="image/svg+xml" href="/ledgeline-icon-small.svg" /></svelte:head>

<!-- `onblur` disarms a half-typed chord on Cmd-Tab, so returning to the window
     does not find `g` still armed from minutes ago. -->
<svelte:window onkeydown={keymap.handle} onblur={keymap.disarm} />

<div class="drawer drawer-end">
    <input id="problems-drawer" type="checkbox" class="drawer-toggle" bind:checked={problems.drawerOpen} />
    <div class="drawer-content">
        <div class="flex min-h-screen flex-col bg-base-100 text-base-content">
            <header class="app-header navbar sticky top-0 z-30 min-h-12 bg-base-200 shadow-sm" bind:clientHeight={headerHeight} data-testid="app-header">
                <div class="navbar-start">
                    <a href={resolve("/")} class="btn gap-2 btn-ghost px-2 text-lg font-semibold tracking-tight" aria-label="Ledgeline">
                        <img src="/ledgeline-icon-small.svg" alt="" class="h-7 w-7 rounded" />
                        <span class="hidden md:inline">Ledgeline</span>
                    </a>
                    <!-- Below `md` (48rem — in rem, so a big interface scale gets
                         here on a wide window too) the six tabs no longer fit
                         beside the logo and the icons, so they fold into one
                         menu named for the current section. -->
                    <div class="dropdown md:hidden" data-testid="nav-menu">
                        <div tabindex="0" role="button" class="btn gap-1 btn-ghost px-2 btn-sm" aria-label="Sections: {currentSection}">
                            {currentSection}
                            <svg
                                xmlns="http://www.w3.org/2000/svg"
                                viewBox="0 0 24 24"
                                fill="none"
                                stroke="currentColor"
                                stroke-width="2"
                                class="h-4 w-4"
                                aria-hidden="true"
                            >
                                <path stroke-linecap="round" stroke-linejoin="round" d="m6 9 6 6 6-6" />
                            </svg>
                        </div>
                        <ul tabindex="-1" class="dropdown-content menu z-40 mt-2 w-max rounded-box bg-base-200 p-2 shadow-lg">
                            {@render sectionLinks(true)}
                        </ul>
                    </div>
                </div>
                <nav class="navbar-center hidden md:flex">
                    <ul class="menu menu-horizontal gap-1 px-1">
                        {@render sectionLinks(false)}
                    </ul>
                </nav>
                <div class="navbar-end gap-1 pr-2">
                    {#if filtersHere}
                        <!-- On a phone the empty filter is folded away; this opens it. -->
                        <button
                            type="button"
                            class={["btn btn-circle btn-ghost btn-xs sm:hidden", reportFilter.applied !== "" && "text-primary"]}
                            title="Filter"
                            aria-label="Filter"
                            onclick={() => filterBar?.focus()}
                            data-testid="report-filter-open"
                        >
                            <svg
                                xmlns="http://www.w3.org/2000/svg"
                                viewBox="0 0 24 24"
                                fill="none"
                                stroke="currentColor"
                                stroke-width="2"
                                class="h-4 w-4"
                                aria-hidden="true"
                            >
                                <circle cx="11" cy="11" r="7" />
                                <path d="m21 21-4.3-4.3" stroke-linecap="round" />
                            </svg>
                        </button>
                    {/if}
                    <a
                        href={resolve("settings")}
                        class="btn btn-circle btn-ghost btn-xs {page.url.pathname.startsWith('/settings') ? 'btn-active' : ''}"
                        title="Settings"
                        aria-label="Settings"
                    >
                        <svg
                            xmlns="http://www.w3.org/2000/svg"
                            viewBox="0 0 24 24"
                            fill="none"
                            stroke="currentColor"
                            stroke-width="2"
                            class="h-4 w-4"
                            aria-hidden="true"
                        >
                            <path
                                stroke-linecap="round"
                                stroke-linejoin="round"
                                d="M10.325 4.317c.426-1.756 2.924-1.756 3.35 0a1.724 1.724 0 0 0 2.573 1.066c1.543-.94 3.31.826 2.37 2.37a1.724 1.724 0 0 0 1.065 2.572c1.756.426 1.756 2.924 0 3.35a1.724 1.724 0 0 0-1.066 2.573c.94 1.543-.826 3.31-2.37 2.37a1.724 1.724 0 0 0-2.572 1.065c-.426 1.756-2.924 1.756-3.35 0a1.724 1.724 0 0 0-2.573-1.066c-1.543.94-3.31-.826-2.37-2.37a1.724 1.724 0 0 0-1.065-2.572c-1.756-.426-1.756-2.924 0-3.35a1.724 1.724 0 0 0 1.066-2.573c-.94-1.543.826-3.31 2.37-2.37.996.608 2.296.07 2.572-1.065Z"
                            />
                            <path stroke-linecap="round" stroke-linejoin="round" d="M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z" />
                        </svg>
                    </a>
                    {#if assistantStatus.enabled}
                        <button
                            type="button"
                            class="btn btn-circle btn-ghost btn-xs {assistantPanelShown || onAssistant ? 'btn-active' : ''}"
                            title="Assistant ({ASSISTANT_KEY})"
                            aria-label="Assistant"
                            aria-pressed={assistantPanelShown}
                            onclick={() => (onAssistant ? assistantChat.requestFocus() : assistantChat.togglePanel())}
                            data-testid="assistant-button"
                        >
                            <svg
                                xmlns="http://www.w3.org/2000/svg"
                                viewBox="0 0 24 24"
                                fill="none"
                                stroke="currentColor"
                                stroke-width="2"
                                class="h-4 w-4"
                                aria-hidden="true"
                            >
                                <path
                                    stroke-linecap="round"
                                    stroke-linejoin="round"
                                    d="M8 10h.01M12 10h.01M16 10h.01M21 12c0 4.418-4.03 8-9 8a9.86 9.86 0 0 1-4.255-.949L3 20l1.395-3.72C3.512 15.042 3 13.574 3 12c0-4.418 4.03-8 9-8s9 3.582 9 8Z"
                                />
                            </svg>
                        </button>
                    {/if}
                    {#if !native}<SyncStatusDot />{/if}
                    <ProblemsBadge />
                    {#if conn !== "none"}
                        <!-- Every resource on screen, not just the journal —
                             `refreshAll.ts` says what "every" means and why the
                             journal alone was the wrong promise for this icon.
                             The spinner still hangs off `journal.status`: it is
                             the long one, and the other four are a round trip
                             each. -->
                        <button
                            type="button"
                            class="btn btn-circle btn-ghost btn-xs"
                            title="Refresh everything on screen now"
                            aria-label="Refresh everything on screen now"
                            disabled={conn === "loading"}
                            onclick={() => void refreshEverything()}
                        >
                            <svg
                                class="h-4 w-4 {conn === 'loading' ? 'animate-spin' : ''}"
                                xmlns="http://www.w3.org/2000/svg"
                                viewBox="0 0 24 24"
                                fill="none"
                                stroke="currentColor"
                                stroke-width="2"
                                aria-hidden="true"
                            >
                                <path d="M21 12a9 9 0 1 1-2.64-6.36M21 3v6h-6" stroke-linecap="round" stroke-linejoin="round" />
                            </svg>
                        </button>
                    {/if}
                    <span id="connection-status" class="flex items-center gap-2 text-sm" title={connTitle}>
                        <span class="status {dotClass}" aria-hidden="true"></span>
                        <!-- Rendered only when there is a ledger to name: an
                             engine that cannot say leaves the dot alone rather
                             than an empty span holding a `gap-2` open. Capped
                             and ellipsised because a title runs to 60 characters
                             and an uncapped one squeezes the centre nav. -->
                        {#if connLabel !== ""}
                            <span class="hidden max-w-64 truncate text-muted sm:inline">{connLabel}</span>
                        {/if}
                    </span>
                    <LockButton store={lockedBooks} />
                    {#if conn === "error"}
                        <button type="button" class="btn btn-outline btn-error btn-xs" onclick={() => (reconnectOpen = true)}>Reconnect</button>
                    {/if}
                </div>
            </header>

            <!-- 100rem: 25% wider than Tailwind's max-w-7xl (80rem), for the calendar and wide tables on big screens. -->
            <!-- An open assistant panel sits beside the page on a wide window, over it on a narrow one. -->
            <main class="mx-auto w-full max-w-[100rem] grow p-4 {assistantPanelShown ? 'xl:pr-[29rem]' : ''}">
                {#if (settings.serverUrl === null || settings.uiPrefsReady) && !nativeBlocked}
                    <!-- A page that throws while rendering shows its message here,
                         under a working header, instead of taking the app down. -->
                    {#if filtersHere}
                        <ReportFilterBar bind:this={filterBar} bind:height={filterHeight} place={filterPlace} />
                    {:else if reportFilter.applied !== "" && page.url.pathname.startsWith(resolve("projections"))}
                        <p class="mb-3 text-sm text-muted" data-testid="projections-unfiltered">
                            Projections use all your books, not just <code>{reportFilter.applied}</code>.
                        </p>
                    {/if}
                    {#if !(filtersHere && reportFilter.waiting)}
                        <div class={outdated ? "opacity-50" : "contents"} data-testid={outdated ? "outdated-figures" : undefined}>
                            <ErrorBoundary label="This page" testid="page-error" resetKey={page.url.pathname}>
                                {@render children()}
                            </ErrorBoundary>
                        </div>
                    {/if}
                {/if}
            </main>
        </div>
    </div>
    <ProblemsDrawer />
</div>

{#if assistantPanelShown}
    <AssistantPanel
        chat={assistantChat}
        profile={assistantStatus.profile}
        profiles={assistantStatus.profiles}
        top={headerHeight}
        onOpenFullView={() => void goto(resolve("/assistant"))}
    />
{/if}

<KeyHelp />
<ChordIndicator />
<LockedBooksLayer store={lockedBooks} {onUnlockPage} apart={onWizard} />

<!-- Corrupt localStorage used to drop the saved server URL and every column
     preference in silence, so the app just reappeared at first-run setup. -->
{#if settings.storageError !== null && !storageNoticeDismissed}
    <div class="toast toast-start z-40">
        <div class="alert max-w-md alert-warning" data-testid="settings-storage-error">
            <span class="grow break-words">{settings.storageError}</span>
            <button type="button" class="btn shrink-0 btn-sm" onclick={() => (storageNoticeDismissed = true)}>Dismiss</button>
        </div>
    </div>
{/if}

<!-- Settings-file values the engine could not use (a hand edit, a cloned
     ledgeline.toml), changes it could only keep for the session (a symlinked
     ui-prefs.toml), or a view-settings save that failed. -->
{#if settings.uiPrefsNotices.length > 0 && !uiNoticeDismissed}
    <div class="toast toast-start z-40">
        <div class="alert max-w-md alert-warning" data-testid="ui-prefs-notices">
            <div class="grow break-words">
                <p>About your view settings:</p>
                <ul class="list-disc pl-5 text-sm">
                    {#each settings.uiPrefsNotices.slice(0, 5) as notice (notice)}
                        <li>{notice}</li>
                    {/each}
                </ul>
            </div>
            <button type="button" class="btn shrink-0 btn-sm" onclick={() => (uiNoticeDismissed = true)}>Dismiss</button>
        </div>
    </div>
{/if}

<ReloadErrorNotice />
<LotsNotice />
<ChangeGuard />
<EditorNotice />

{#if !native}
    <UpdatePrompts checker={updates} {ledgerOpen} settingsPlace="Settings → General" />
{/if}

{#if settings.serverUrl === null || reconnectOpen}
    <ServerSetupModal />
    {#if reconnectOpen}
        <!-- The first-run modal has no dismiss (a URL is required); when reopened
             as a reconnect affordance the user must be able to bail out. -->
        <button
            type="button"
            class="btn fixed top-4 right-4 z-[1000] btn-circle btn-sm"
            aria-label="Close server setup"
            onclick={() => (reconnectOpen = false)}
        >
            ✕
        </button>
    {/if}
{/if}
