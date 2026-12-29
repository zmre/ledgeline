// Settings › Automatic postings' data: one read of `GET /api/auto-rules`,
// keyed on the journal's generation as well as the server, so a journal edit
// or an `--auto` toggle (both republish the snapshot) re-reads the list and
// its generated-posting counts, and on whether the journal on disk still reads,
// which editing depends on. And the editor's one write, `saveAutoRule`.

import {classify, type EditFailure} from "#lib/api/editFailure.js";
import {LedgelineApi} from "#lib/api/native.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {createResource} from "#lib/stores/resource.svelte.js";
import {decodeAutoRules} from "./decode";
import type {AutoRulesListing, SaveAutoRuleBody} from "./types";

export const autoRules = createResource<string, AutoRulesListing>(async (serverUrl) => decodeAutoRules(await new LedgelineApi(serverUrl).listAutoRules()));

let loadedKey: string | null = null;

/**
 * What a listing answers for. Whether the journal on disk still reads is part
 * of it: once it doesn't, the engine keeps serving what it last read, under
 * the same generation, but stops editing it.
 */
function keyOf(serverUrl: string, generation: string | null): string {
    return `${generation ?? ""}|${journal.reloadError === null ? "" : "unreadable"}|${serverUrl}`;
}

/** Load the listing for (server, generation), at most once per pair. */
export function ensureAutoRules(serverUrl: string, generation: string | null): void {
    if (keyOf(serverUrl, generation) !== loadedKey) void reloadAutoRules(serverUrl, generation);
}

/** Re-read unconditionally (Retry, and the app-wide Refresh). */
export async function reloadAutoRules(serverUrl: string, generation: string | null): Promise<void> {
    loadedKey = keyOf(serverUrl, generation);
    await autoRules.load(serverUrl, loadedKey);
}

export type SaveOutcome = {ok: true} | {ok: false; failure: EditFailure};

/**
 * Make one change to the journal's rules. On success the journal is
 * refreshed — every view now has different generated postings — and its new
 * generation re-reads the listing. A 409 re-reads it too, so the editor shows
 * the file as it now is.
 */
export async function saveAutoRule(serverUrl: string, body: SaveAutoRuleBody): Promise<SaveOutcome> {
    try {
        // Decoded only to prove the shape; the generation-keyed reload is what
        // the panel renders.
        decodeAutoRules(await new LedgelineApi(serverUrl).saveAutoRule(body));
        void journal.refresh({force: true});
        void reloadAutoRules(serverUrl, journal.generation);
        return {ok: true};
    } catch (error) {
        const failure = classify(error);
        if (failure.kind === "conflict") void reloadAutoRules(serverUrl, journal.generation);
        return {ok: false, failure};
    }
}
