<script lang="ts">
    import "../app.css";
    import {onMount, untrack} from "svelte";
    import {goto} from "$app/navigation";
    import {asset, resolve} from "$app/paths";
    import {page} from "$app/state";
    import ErrorBoundary from "#ui/errors/ErrorBoundary.svelte";
    import ChordIndicator from "#ui/keys/ChordIndicator.svelte";
    import KeyHelp from "#ui/keys/KeyHelp.svelte";
    import {keymap, registerKeys} from "#ui/keys/keymap.svelte.js";
    import {zoomBindings} from "#ui/keys/zoomBindings.js";
    import {listenForChanges} from "#ui/events/live.js";
    import {useAppearance} from "#ui/theme/appearance.svelte.js";
    import {listenForMenuZoom} from "#ui/theme/zoom.svelte.js";
    import {APP_NAME, app} from "#lib/app.svelte.js";
    import {ensureSession} from "#lib/api.js";
    import {postToFrame} from "#lib/frame.js";
    import {MENU_EVENT, REPORTER_KEY_GROUPS, menuAction, scopeLayer} from "#lib/keys/actions.js";
    import {handlerFor, provideActions, runAction} from "#lib/keys/registry.svelte.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";
    import {externalEditor} from "#lib/externalEditor.svelte.js";
    import Chooser from "#lib/components/Chooser.svelte";
    import ExpandSheet from "#lib/components/ExpandSheet.svelte";
    import Palette from "#lib/components/Palette.svelte";
    import SampleDialog from "#lib/components/SampleDialog.svelte"; // MERGE SEAM (samples)
    // MERGE SEAM (shell): the shell: top bar, drawers, tabs, problems.
    import BrowseDrawer from "#lib/components/BrowseDrawer.svelte";
    import ProblemsDrawer from "#lib/components/ProblemsDrawer.svelte";
    import TopBar from "#lib/components/TopBar.svelte";
    import Icon from "#lib/components/Icon.svelte";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {goSettings, goTab} from "#lib/nav.js";
    import {problems} from "#lib/problems.svelte.js";
    import {folderProblems} from "#lib/reportProblems.js";
    import {tabOf} from "#lib/shell.js";
    import {shell} from "#lib/shell.svelte.js";
    // MERGE SEAM (editor): the block editor's actions and overlays.
    import EditorOverlays from "#lib/components/editor/EditorOverlays.svelte";
    // MERGE SEAM (layout): the dashboard layout editor ("Layout…").
    import LayoutOverlay from "#lib/components/layout/LayoutOverlay.svelte";
    // MERGE SEAM (track): Track's keys and overlays, and its live reloads.
    import TrackGlobal from "#lib/track/TrackGlobal.svelte";
    import {track} from "#lib/track/store.svelte.js";
    // MERGE SEAM (assistant): the assistant's panel, key and results.
    import Assistant from "#lib/assistant/Assistant.svelte";
    import {assistantChat, assistantStatus} from "#lib/assistant/app.svelte.js";
    // MERGE SEAM (sync): the status follows the books' changes.
    import {syncStore} from "#lib/sync/store.svelte.js";

    let {children} = $props();

    useAppearance(uiPrefs);
    $effect(() => listenForMenuZoom());

    // The keymap: one layer per scope, built from the action registry, and
    // the zoom keys. `<svelte:window onkeydown>` below is its listener; keys
    // typed in a report frame arrive through the widget (onmessage).
    registerKeys(scopeLayer("global", handlerFor));
    registerKeys(scopeLayer("report", handlerFor));
    registerKeys(scopeLayer("track", handlerFor)); // MERGE SEAM (track)
    registerKeys({id: "zoom", bindings: zoomBindings("Global")});
    keymap.setGroupOrder(REPORTER_KEY_GROUPS);

    // The palette doesn't count: it lists these actions and closes before it
    // runs one, and while it is open its modal layer holds the keys anyway.
    const noOverlay = () => !app.chooserOpen && !app.settingsOpen && app.expand === null && !shell.drawerOpen;
    const folderOpen = (): boolean => app.folder?.open === true;
    // MERGE SEAM (shell): the tab shown, for `g r` (Browse when already there).
    const onReports = (): boolean =>
        !page.url.pathname.startsWith(resolve("/settings")) && tabOf(page.url.searchParams, folderOpen() ? app.reports.length : null) === "reports";
    provideActions({
        help: {run: () => keymap.toggleHelp()},
        "toggle-chrome": {run: () => (shell.chromeHidden = !shell.chromeHidden)},
        palette: {run: () => (app.paletteOpen = true), enabled: () => noOverlay() && !app.paletteOpen},
        chooser: {run: () => (app.chooserOpen = true), enabled: () => noOverlay() && folderOpen()},
        "open-folder": {run: () => void app.openFolder(), enabled: () => app.capabilities.dialogs},
        // MERGE SEAM (samples): Open sample….
        "open-sample": {run: () => (app.sampleOpen = true), enabled: noOverlay},
        // MERGE SEAM (shell): Settings is a page; Browse and Problems are drawers; the tabs.
        settings: {run: () => goSettings(), enabled: noOverlay},
        browse: {run: () => shell.openBrowse(), enabled: () => noOverlay() && folderOpen()},
        problems: {run: () => (shell.problemsOpen = !shell.problemsOpen), enabled: () => !app.chooserOpen && app.expand === null && shell.browse === null},
        "prev-report": {run: () => app.step(-1), enabled: () => app.reports.length > 0},
        "next-report": {run: () => app.step(1), enabled: () => app.reports.length > 0},
        "go-reports": {
            run: () => {
                if (onReports()) {
                    shell.openBrowse();
                    return;
                }
                const last = app.path ?? app.recents[0];
                goTab("reports", last === undefined ? {} : {report: last});
            },
            enabled: () => noOverlay() && folderOpen(),
        },
        "go-metrics": {run: () => goTab("metrics"), enabled: () => noOverlay() && folderOpen()},
        "go-accounts": {run: () => goSettings("accounts"), enabled: () => noOverlay() && folderOpen()},
    });

    // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
    app.setNavigator((path) => void goto(`${resolve("/")}?${path === null ? "tab=reports" : `report=${encodeURIComponent(path)}`}`));

    // MERGE SEAM (shell): what the Problems drawer lists from the shell's side:
    // the folder's own problems. The open report's are published
    // by EditorOverlays (lib/editor/reportProblems.ts); Track sets "trackers".
    $effect(() => {
        const texts = app.folder?.open === true ? app.folder.problems : [];
        untrack(() => problems.set("journals", folderProblems(texts)));
    });
    // Another folder opened: Track forgets the last one's trackers and error.
    $effect(() => {
        const root = app.folder?.open === true ? app.folder.root : null;
        untrack(() => track.useFolder(root));
    });

    // The frame follows the theme at once (its page picks it up on reload).
    $effect(() => {
        const theme = uiPrefs.theme;
        postToFrame(app.frame, {lr: 1, type: "theme", theme});
    });

    // A notice goes after a few seconds.
    $effect(() => {
        if (app.notice === null) return;
        const timer = setTimeout(() => (app.notice = null), 5000);
        return () => clearTimeout(timer);
    });

    // The desktop menus run registered actions by id (one registration for
    // the menu, its accelerator, the keys and the palette).
    $effect(() => {
        const onMenu = (event: Event): void => {
            const id = menuAction((event as CustomEvent<unknown>).detail);
            if (id !== null) runAction(id);
        };
        window.addEventListener(MENU_EVENT, onMenu);
        return () => window.removeEventListener(MENU_EVENT, onMenu);
    });

    let topBarHeight = $state(0);
    const assistantDocked = $derived(assistantStatus.enabled && assistantChat.panelOpen);

    onMount(() => {
        void uiPrefs.load();
        void externalEditor.refresh();
        void app.loadCapabilities();
        void app.loadFolder();
        ensureSession().catch((error: unknown) => console.warn("session:", error));
        const stop = listenForChanges({
            onChange: (paths) => {
                app.onChange(paths);
                track.onChange(paths); // MERGE SEAM (track)
                void syncStore.refresh(); // MERGE SEAM (sync)
            },
        });
        return stop;
    });
</script>

<svelte:head>
    <title>{app.detail?.title ? `${app.detail.title} — ${APP_NAME}` : APP_NAME}</title>
    <link rel="icon" type="image/svg+xml" href={asset("ledgeline-reporter-icon-small.svg")} />
</svelte:head>

<svelte:window onkeydown={keymap.handle} onblur={keymap.disarm} onmessage={(event) => app.onFrameMessage(event, keymap.handle)} />

<!-- MERGE SEAM (shell): the top bar over the page; no sidebar. -->
<div class="flex h-screen flex-col bg-base-100 text-base-content">
    <div bind:clientHeight={topBarHeight} class:hidden={shell.chromeHidden}><TopBar /></div>
    <!-- The assistant docks beside the page (md and up) instead of covering its options bar. -->
    <main class="flex min-h-0 min-w-0 flex-1 flex-col {assistantDocked ? 'md:pr-[28rem]' : ''}">
        <!-- A page that throws while rendering shows its message here, under a working top bar. -->
        <ErrorBoundary label="This page" testid="page-error" resetKey={page.url.pathname}>
            {@render children()}
        </ErrorBoundary>
    </main>
</div>

<!-- The bars hidden: one quiet way back, top right. -->
{#if shell.chromeHidden}
    <ActionButton
        action="toggle-chrome"
        class="btn fixed top-2 right-2 z-30 btn-square btn-ghost opacity-40 btn-xs hover:opacity-100 focus-visible:opacity-100 print:hidden"
    >
        <Icon name="chevron-down" />
        <span class="sr-only">Show the bars</span>
    </ActionButton>
{/if}

{#if app.chooserOpen}<Chooser />{/if}
{#if app.paletteOpen}<Palette />{/if}
{#if app.sampleOpen}<SampleDialog />{/if}
{#if shell.browse !== null}<BrowseDrawer />{/if}
{#if shell.problemsOpen}<ProblemsDrawer />{/if}
{#if app.expand !== null}<ExpandSheet />{/if}
<!-- MERGE SEAM (editor) -->
<EditorOverlays />
<LayoutOverlay /><!-- MERGE SEAM (layout) -->
<TrackGlobal /><!-- MERGE SEAM (track) -->
<!-- MERGE SEAM (assistant) -->
<Assistant top={topBarHeight} />

{#if app.notice !== null || app.busy !== null}
    <div class="toast toast-end" role="status" data-testid="notice">
        {#if app.busy !== null}<div class="alert">{app.busy}</div>{/if}
        {#if app.notice !== null}<div class="alert {app.notice.kind === 'error' ? 'alert-error' : 'alert-info'}">{app.notice.text}</div>{/if}
    </div>
{/if}

<KeyHelp note="Shortcuts are off while you're typing in a field, except zoom. In a report, the page passes its keys here." />
<ChordIndicator />
