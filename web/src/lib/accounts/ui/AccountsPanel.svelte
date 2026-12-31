<!-- The Settings → Accounts tab: Ledgeline's host for the shared accounts
     editor (`#ui/accounts`). Everything the editor does is in
     packages/ui; this file supplies what is Ledgeline's own: the engine
     client, the bank-sync line, Budget as the place goals are edited, the
     dismissed suggestions kept in ui-prefs.toml per ledger, and the unsaved-
     edits hold that guards navigation. -->
<script lang="ts">
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import type {AccountsEditorConfig, BankLink} from "#ui/accounts/api.js";
    import AccountsEditor from "#ui/accounts/ui/AccountsEditor.svelte";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {dataView} from "#lib/stores/loadState.js";
    import {holdUnsavedEdits} from "#lib/stores/refreshAll.js";
    import {onServerReady} from "#lib/stores/serverWatch.svelte.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {syncStore} from "#lib/sync/syncStore.svelte.js";
    import {when} from "#lib/sync/format.js";
    import {accountListing, accountsApi, accountsStore} from "../accountsStore.svelte";

    let {accountNames}: {accountNames: string[]} = $props();

    onServerReady((url) => {
        void accountsStore.ensureListing(url, settings.serverNonce);
    });

    const listing = $derived(accountListing.value);
    const view = $derived(dataView(accountListing.status, listing !== null));

    function retry(): void {
        const url = settings.serverUrl;
        if (url !== null) void accountsStore.reload(url);
    }

    /** The bank link synced into `account`, read-only here: links live in ledgeline.toml's [sync]. */
    function bankLink(account: string): BankLink | null {
        const linked = syncStore.status?.accounts.find((link) => link.journalAccount === account);
        if (linked === undefined) return null;
        return {
            provider: "SimpleFIN",
            label: linked.org === null ? linked.label : `${linked.org} ${linked.label}`,
            last: linked.lastSuccess === null ? "" : when(linked.lastSuccess, Date.now() / 1000),
        };
    }

    const config: AccountsEditorConfig = {
        app: "ledgeline",
        keyGroup: "Accounts",
        get today() {
            return localToday();
        },
        get dismissed() {
            return settings.dismissedSuggestions;
        },
        onDismiss: (key) => settings.dismissSuggestion(key),
        bankLink,
        bankLinkWhere: "Imports → Accounts",
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- a resolved route; the filter is appended
        goalLink: {label: "Budget", run: () => void goto(reportFilter.linkTo(resolve("/budget")))},
        onDirtyChange: (dirty) => holdUnsavedEdits("accounts", dirty),
        reload: retry,
    };
</script>

<AsyncSection
    {view}
    value={listing}
    error={accountListing.error}
    testid="settings-accounts-error"
    label="your chart of accounts"
    loadingLabel="Reading your accounts"
    onRetry={retry}
>
    {#snippet children(loaded)}
        <div data-testid="settings-accounts">
            <AccountsEditor listing={loaded} api={accountsApi} {config} {accountNames} />
        </div>
    {/snippet}
</AsyncSection>
