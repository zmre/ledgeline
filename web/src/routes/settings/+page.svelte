<script lang="ts">
    // Settings route: an outer subnav, same shape as Imports and
    // Reports. The screens under it: "Accounts" (the chart-of-accounts
    // editor), "Account Aliases" (moved here from Imports; the panel and
    // its store are unchanged, only the tab that hosts it moved), "hledger
    // config" (the `hledger.conf` in force: --auto and report depths),
    // "Automatic postings" (the journal's `=` rules) and "Projections" (which
    // scenario the Projections tab opens by default), "Appearance"
    // (theme and text size), "Prices" (automatic stock price
    // updates), "Sync" (bank sync), "Journal" (keep
    // journal files in date order) and "General" (the opt-in update check). The tab
    // lives in the query string via the same three pieces the Imports route
    // uses — `searchToParams` after each navigation behind a `restored` latch,
    // a debounced `replaceState` mirror the other way.
    import {onMount} from "svelte";
    import {afterNavigate} from "$app/navigation";
    import ErrorToast from "#ui/components/ErrorToast.svelte";
    import AccountsPanel from "#lib/accounts/ui/AccountsPanel.svelte";
    import AccrualSettingsPanel from "#lib/accrual/settings/AccrualSettingsPanel.svelte";
    import AliasPanel from "#lib/imports/ui/AliasPanel.svelte";
    import AppearancePanel from "#lib/settings/ui/AppearancePanel.svelte";
    import HledgerConfPanel from "#lib/settings/ui/HledgerConfPanel.svelte";
    import PricesSettingsPanel from "#lib/settings/ui/PricesSettingsPanel.svelte";
    import AutoRulesPanel from "#lib/autoRules/ui/AutoRulesPanel.svelte";
    import ProjectionSettingsPanel from "#lib/projections/ui/ProjectionSettingsPanel.svelte";
    import {defaultSettingsParams, paramsToSearch, searchToParams, TAB_LABELS, type SettingsParams} from "#lib/settings/params.js";
    import ErrorBoundary from "#ui/errors/ErrorBoundary.svelte";
    import SettingsTabs from "#lib/settings/ui/SettingsTabs.svelte";
    import SyncSettingsPanel from "#lib/sync/ui/SyncSettingsPanel.svelte";
    import JournalSettingsPanel from "#lib/settings/ui/JournalSettingsPanel.svelte";
    import GeneralSettingsPanel from "#lib/settings/ui/GeneralSettingsPanel.svelte";
    import {assistantStatus} from "#lib/assistant/app.svelte.js";
    import AssistantSettingsPanel from "#ui/assistant/ui/AssistantSettingsPanel.svelte";
    import {isNative} from "#ui/native/detect.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {loadJournalWhenReady} from "#lib/stores/serverWatch.svelte.js";
    import {searchMirror} from "#lib/url/searchSync.js";

    // The account tree's autocomplete data — the same feed
    // `AccountInput`/`AccountTreeSelect` read — is the only thing the
    // Accounts tab wants from the journal. Loaded on the host, not the panel,
    // so switching tabs cannot turn into a refetch.
    loadJournalWhenReady();

    let params = $state<SettingsParams>(defaultSettingsParams());
    let restored = $state(false);

    // Read the tab from the address after EVERY navigation, not once on mount:
    // a link from one Settings tab to another (the Automatic postings notice
    // to hledger config, a generated posting's "open its rule") stays on this
    // route, so a mount-only read left the old tab showing under the new URL.
    // The mirror below writes with shallow `replaceState`, which is not a
    // navigation, so this never echoes our own writes back.
    //
    // ALSO read on mount: the layout holds every page until the view settings
    // load, so on a cold start this page can mount AFTER the
    // first navigation has finished, and `afterNavigate` never fires for it.
    // Restoring twice is harmless — it is the same parse of the same address.
    function restore(): void {
        // Replaced, not merged: an address that names no rule outlines none.
        params = searchToParams(window.location.search, defaultSettingsParams());
        restored = true;
    }
    afterNavigate(restore);
    onMount(() => {
        restore();
        return () => mirror.stop();
    });

    const mirror = searchMirror();
    $effect(() => {
        const search = paramsToSearch(params);
        if (!restored) return;
        mirror.write(search);
    });
</script>

<svelte:head><title>Ledgeline — Settings</title></svelte:head>

<div class="flex flex-col gap-3">
    <!-- Choosing a tab names no rule either. -->
    <SettingsTabs bind:tab={() => params.tab, (tab) => (params = {tab})} />

    <!-- One panel throwing must not take the tab strip with it: its message
         shows in its place, and another tab tries again. -->
    <ErrorBoundary label="The {TAB_LABELS[params.tab]} settings" testid="settings-panel-error" resetKey={params.tab}>
        {#if params.tab === "aliases"}
            <AliasPanel />
        {:else if params.tab === "hledgerConf"}
            <HledgerConfPanel />
        {:else if params.tab === "auto"}
            <!-- `rule` is the rule a generated posting linked to. -->
            <AutoRulesPanel focus={params.rule} />
        {:else if params.tab === "projections"}
            <ProjectionSettingsPanel />
        {:else if params.tab === "appearance"}
            <AppearancePanel />
        {:else if params.tab === "prices" && !isNative()}
            <PricesSettingsPanel />
        {:else if params.tab === "sync" && !isNative()}
            <SyncSettingsPanel />
        {:else if params.tab === "assistant"}
            <!-- Always here; says when the assistant is off and how to turn it on. -->
            <AssistantSettingsPanel status={assistantStatus} />
        {:else if params.tab === "journal"}
            <JournalSettingsPanel />
        {:else if params.tab === "general"}
            <GeneralSettingsPanel />
        {:else if params.tab === "books"}
            <!-- The panel itself says when the helpers are off (a restored ?tab=books). -->
            <AccrualSettingsPanel />
        {:else}
            <AccountsPanel accountNames={journal.accountNames} />
        {/if}
    </ErrorBoundary>
</div>

<ErrorToast message={journal.status === "error" ? journal.error : null} onRetry={() => void journal.refresh({force: true})} />
