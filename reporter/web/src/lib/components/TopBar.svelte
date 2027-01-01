<!-- The top bar, Ledgeline's layout: the logo and name on the
     left, the Reports and Metrics tabs in the middle, and on the right the
     sync status and Sync now (only when the books have sync), the assistant
     (only while it is on), Problems with its count, Settings and the open
     folder. Every control is a registered action or a link, so each has a
     key (`g m`, `g r`, `mod+S`, `mod+j`, `g p`, `mod+,`, `mod+o`). -->
<script lang="ts">
    import {page} from "$app/state";
    import {asset, resolve} from "$app/paths";
    import {app} from "#lib/app.svelte.js";
    import {assistantChat, assistantStatus} from "#lib/assistant/app.svelte.js";
    import ActionButton from "./ActionButton.svelte";
    import Icon from "./Icon.svelte";
    import SyncButton from "./SyncButton.svelte";
    import LockButton from "#ui/lockedBooks/LockButton.svelte";
    import {lockedBooks} from "#lib/lockedBooks.js";
    import {tabHref} from "#lib/nav.js";
    import {problems} from "#lib/problems.svelte.js";
    import {TABS, tabOf, type Tab} from "#lib/shell.js";
    import {shell} from "#lib/shell.svelte.js";

    const onSettings = $derived(page.url.pathname.startsWith(resolve("/settings")));
    const active = $derived<Tab | null>(onSettings ? null : tabOf(page.url.searchParams, app.folder?.open === true ? app.reports.length : null));
    const reportsHref = $derived(tabHref("reports", app.path !== null ? {report: app.path} : app.recents[0] !== undefined ? {report: app.recents[0]} : {}));
    const href = (tab: Tab): string => (tab === "reports" ? reportsHref : tabHref("metrics"));
    const keys: Record<Tab, string> = {metrics: "g m", reports: "g r"};

    const badge = $derived(problems.errors > 0 ? "badge-error" : "badge-warning");
    const problemsLabel = $derived(problems.count === 1 ? "1 problem" : `${problems.count} problems`);
    const folderName = $derived(app.folder?.open === true ? app.folder.name : "No folder");
</script>

<!-- eslint-disable svelte/no-navigation-without-resolve -- the shell's hrefs come from nav.ts, which resolve()s the path; only the query is added -->
<header class="navbar min-h-12 shrink-0 gap-2 bg-base-200 px-2 shadow-sm" data-testid="top-bar">
    <div class="navbar-start min-w-0">
        <a href={href("reports")} class="btn gap-2 btn-ghost px-2 text-lg font-semibold tracking-tight" aria-label="Ledgeline Reporter">
            <!-- The logo, as Ledgeline's header shows its own (scripts/gen-icons.sh). -->
            <img src={asset("ledgeline-reporter-icon-small.svg")} alt="" class="h-7 w-7 rounded" />
            <span class="hidden sm:inline">Reporter</span>
        </a>
    </div>
    <nav class="navbar-center" aria-label="Areas">
        <ul class="menu menu-horizontal gap-1 px-1">
            {#each TABS as tab (tab.id)}
                <li>
                    <a
                        href={href(tab.id)}
                        class={active === tab.id ? "menu-active" : ""}
                        aria-current={active === tab.id ? "page" : undefined}
                        title="{tab.label} ({keys[tab.id]})"
                        data-testid="tab-{tab.id}"
                    >
                        {tab.label}
                    </a>
                </li>
            {/each}
        </ul>
    </nav>
    <div class="navbar-end min-w-0 gap-1">
        <!-- Sync now and its status, when the books have sync. -->
        <SyncButton />
        {#if assistantStatus.enabled}
            <ActionButton
                action="assistant"
                class="btn btn-circle btn-ghost btn-xs {assistantChat.panelOpen ? 'btn-active' : ''}"
                pressed={assistantChat.panelOpen}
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
                <span class="sr-only">Assistant</span>
            </ActionButton>
        {/if}
        <span class="indicator" data-testid="problems-button">
            {#if problems.count > 0}
                <span class="indicator-item badge badge-xs {badge} font-semibold" data-testid="problems-count">{problems.count}</span>
            {/if}
            <ActionButton action="problems" class="btn btn-circle btn-ghost btn-xs {shell.problemsOpen ? 'btn-active' : ''}" pressed={shell.problemsOpen}>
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
                        d="M12 9v4m0 4h.01M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0Z"
                    />
                </svg>
                <span class="sr-only">{problems.count === 0 ? "Problems: none" : problemsLabel}</span>
            </ActionButton>
        </span>
        <ActionButton action="settings" class="btn btn-circle btn-ghost btn-xs {onSettings ? 'btn-active' : ''}" pressed={onSettings}>
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" class="h-4 w-4" aria-hidden="true">
                <path
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    d="M10.325 4.317c.426-1.756 2.924-1.756 3.35 0a1.724 1.724 0 0 0 2.573 1.066c1.543-.94 3.31.826 2.37 2.37a1.724 1.724 0 0 0 1.065 2.572c1.756.426 1.756 2.924 0 3.35a1.724 1.724 0 0 0-1.066 2.573c.94 1.543-.826 3.31-2.37 2.37a1.724 1.724 0 0 0-2.572 1.065c-.426 1.756-2.924 1.756-3.35 0a1.724 1.724 0 0 0-2.573-1.066c-1.543.94-3.31-.826-2.37-2.37a1.724 1.724 0 0 0-1.065-2.572c-1.756-.426-1.756-2.924 0-3.35a1.724 1.724 0 0 0 1.066-2.573c-.94-1.543.826-3.31 2.37-2.37.996.608 2.296.07 2.572-1.065Z"
                />
                <path stroke-linecap="round" stroke-linejoin="round" d="M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z" />
            </svg>
            <span class="sr-only">Settings</span>
        </ActionButton>
        <ActionButton action="toggle-chrome" class="btn btn-circle btn-ghost btn-xs">
            <Icon name="chevron-up" />
            <span class="sr-only">Hide the bars</span>
        </ActionButton>
        <!-- The open folder: a button that opens another one on the desktop, a name elsewhere; hidden on a narrow window. -->
        {#if app.capabilities.dialogs}
            <ActionButton action="open-folder" class="btn hidden max-w-48 min-w-0 gap-1 btn-ghost font-normal btn-xs sm:inline-flex">
                <span class="truncate" data-testid="folder-name" title={app.folder?.open ? app.folder.root : undefined}>{folderName}</span>
            </ActionButton>
        {:else}
            <span
                class="hidden max-w-48 truncate px-1 text-sm text-base-content/70 sm:inline"
                data-testid="folder-name"
                title={app.folder?.open ? app.folder.root : undefined}
            >
                {folderName}
            </span>
        {/if}
        <LockButton store={lockedBooks} />
    </div>
</header>
<!-- eslint-enable svelte/no-navigation-without-resolve -->
