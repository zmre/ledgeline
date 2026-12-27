// Ledgeline's side of the shared accounts editor (`#ui/accounts`):
// the listing resource, and the write routes as the editor's
// `AccountsApi`, over Ledgeline's engine client.
//
// Same two shapes `aliasStore.svelte.ts` uses: `createResource` for the
// read, and a call per write. A write refetches the listing, as an alias save
// does: an account declaration lives IN the journal, so writing one changes a
// file the engine has parsed.

import type {AccountsApi, Outcome} from "#ui/accounts/api.js";
import type {AccountListing} from "#ui/accounts/types.js";
import {classify} from "#lib/api/editFailure.js";
import {LedgelineApi, NativeApiUnavailableError} from "#lib/api/native.js";
import {
    decodeAccountFileResponse,
    decodeAccountFilesResponse,
    decodeAccountListing,
    decodeCreatedAccountsFile,
    decodeRenamePreview,
} from "#lib/api/nativeDecode.js";
import {createResource} from "#lib/stores/resource.svelte.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";

export const accountListing = createResource<string, AccountListing>(async (serverUrl) =>
    decodeAccountListing(await new LedgelineApi(serverUrl).listAccounts(localToday()))
);

let available = $state(true);
/** The last load key, so a page visit after a prefetch does not re-read the tree. */
let listingKey: string | null = null;

/** Run one write against the configured engine, as an `Outcome`. The editor asks for the reload (`AccountsEditorConfig.reload`). */
async function write<T>(run: (api: LedgelineApi) => Promise<T>): Promise<Outcome<T>> {
    const url = settings.serverUrl;
    if (url === null) return {ok: false, failure: {message: "No server is configured.", conflict: false}};
    try {
        const value = await run(new LedgelineApi(url));
        return {ok: true, value};
    } catch (error) {
        const failure = classify(error);
        return {ok: false, failure: {message: failure.message, conflict: failure.kind === "conflict"}};
    }
}

/** The editor's writes, over Ledgeline's engine client. */
export const accountsApi: AccountsApi = {
    saveFile: (journalId, body) => write(async (api) => decodeAccountFileResponse(await api.saveAccounts(journalId, body))),
    saveFiles: (body) => write(async (api) => decodeAccountFilesResponse(await api.saveAccountsMany(body))),
    rename: (request) => write(async (api) => decodeRenamePreview(await api.renameAccount(request))),
    createFile: () => write(async (api) => decodeCreatedAccountsFile(await api.createAccountsFile())),
};

export const accountsStore = {
    /** False once the engine has answered 404 for `/api/accounts`: an older engine. */
    get available(): boolean {
        return available;
    },

    /** Load the listing once per (server, reconnect), and never twice for the same one. */
    async ensureListing(serverUrl: string, nonce: number): Promise<void> {
        const key = `${nonce}|${serverUrl}`;
        if (key === listingKey) return;
        listingKey = key;
        await this.reload(serverUrl);
    },

    /** Re-read the listing unconditionally (after a save, a create, a rename, or a Retry). */
    async reload(serverUrl: string): Promise<void> {
        await accountListing.load(serverUrl, serverUrl);
        available = !(accountListing.error instanceof NativeApiUnavailableError);
    },
};
