// Reporter's side of the shared accounts editor (`#ui/accounts`, plan 57
// §6.1): its listing and writes over Reporter's server, for one of the
// folder's journals (`?journal=`). Ledgeline's twin is
// `web/src/lib/accounts/accountsStore.svelte.ts`.

import type {AccountsApi, Outcome} from "#ui/accounts/api.js";
import {
    decodeAccountFileResponse,
    decodeAccountFilesResponse,
    decodeAccountListing,
    decodeCreatedAccountsFile,
    decodeRenamePreview,
} from "#ui/accounts/decode.js";
import type {AccountListing} from "#ui/accounts/types.js";
import {request, TrackRequestError} from "./api.js";

const withJournal = (path: string, journal: string | null): string => (journal === null ? path : `${path}?journal=${encodeURIComponent(journal)}`);

/** The journal the listing came from (Reporter adds it), else null. */
export function listingJournal(raw: unknown): string | null {
    return typeof raw === "object" && raw !== null && typeof (raw as {journal?: unknown}).journal === "string" ? (raw as {journal: string}).journal : null;
}

export async function fetchAccountListing(today: string, journal: string | null): Promise<{listing: AccountListing; journal: string | null}> {
    const path = `/api/accounts?today=${encodeURIComponent(today)}${journal === null ? "" : `&journal=${encodeURIComponent(journal)}`}`;
    const raw = await request<unknown>("GET", path);
    return {listing: decodeAccountListing(raw), journal: listingJournal(raw)};
}

async function outcome<T>(run: () => Promise<T>): Promise<Outcome<T>> {
    try {
        return {ok: true, value: await run()};
    } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        return {ok: false, failure: {message, conflict: error instanceof TrackRequestError && error.conflict}};
    }
}

/** The editor's writes for `journal()`'s books. The editor re-reads the listing itself (`config.reload`). */
export function accountsApi(journal: () => string | null): AccountsApi {
    return {
        saveFile: (journalId, body) =>
            outcome(async () =>
                decodeAccountFileResponse(
                    await request("PUT", withJournal(`/api/accounts/${journalId.split("/").map(encodeURIComponent).join("/")}`, journal()), body)
                )
            ),
        saveFiles: (body) => outcome(async () => decodeAccountFilesResponse(await request("PUT", withJournal("/api/accounts", journal()), body))),
        rename: (req) => outcome(async () => decodeRenamePreview(await request("POST", withJournal("/api/accounts/rename", journal()), req))),
        createFile: () => outcome(async () => decodeCreatedAccountsFile(await request("POST", withJournal("/api/accounts/file", journal()), {}))),
    };
}
