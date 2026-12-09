// Reporter's live `AssistantApi` (plan 57 phase 8): the shared assistant's
// `/api/ai/*` routes, served by `ledgeline-reporter` on the SPA's own origin.
//
// The assistant's routes answer errors in plain text (unlike the rest of
// Reporter's API, which answers JSON), so this client maps statuses to the
// shared error classes the stores expect, as Ledgeline's client does:
// 400 → `ValidationError`, 404 → `NotFoundError` (a build without the
// assistant answers 404 on `/api/ai/status`: `NativeApiUnavailableError`, which
// the status store reads as "not built"), 409 → `ConflictError`, anything else
// → `ApiUnreachableError` carrying the server's sentence.

import {
    ApiUnreachableError,
    ConflictError,
    NativeApiUnavailableError,
    NotFoundError,
    REQUEST_TIMEOUT_MS,
    ValidationError,
    authHeaders,
    withDeadline,
} from "#ui/api/client.js";
import {EVENTS_WAIT_MS, type AssistantApi} from "#ui/assistant/api.js";
import {
    decodeAiConfig,
    decodeAiStatus,
    decodeApprove,
    decodeAttachment,
    decodeCancelled,
    decodeChangesets,
    decodeDataset,
    decodeDiscovery,
    decodeEvents,
    decodeProposal,
    decodeRecipe,
    decodeRecipeRun,
    decodeRecipes,
    decodeSession,
    decodeTurn,
    decodeUndo,
} from "#ui/assistant/decode.js";

/** The poll's own deadline: the wait plus room for the answer. */
const EVENTS_TIMEOUT_MS = EVENTS_WAIT_MS + 15_000;
/** Opening a session, checking a profile, approving or running a report may take a while (hledger, the model server). */
const SLOW_TIMEOUT_MS = 45_000;
/** An attachment can be up to 20 MB (the engine's limit). */
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;
/** Longer error bodies are not a sentence (a proxy's page): the status line is shown instead. */
const MAX_ERROR_BODY_CHARS = 2_000;

const NOT_BUILT = "This build of Ledgeline Reporter has no assistant.";

interface RequestOptions {
    body?: unknown;
    /** A raw body (an attachment's bytes), sent as `application/octet-stream`. */
    raw?: BodyInit;
    timeoutMs?: number;
    signal?: AbortSignal;
    /** What a 404 means on this route; `NotFoundError` with the engine's sentence by default. */
    notFound?: (message: string) => Error;
}

/** The engine's own sentence, or "" for a body that isn't one (empty, HTML, a page). */
export function usableErrorBody(text: string): string {
    const trimmed = text.trim();
    return trimmed === "" || trimmed.length > MAX_ERROR_BODY_CHARS || trimmed.startsWith("<") ? "" : trimmed;
}

/** One request to `${base}${path}`: JSON back on 200, else the shared error for its status. */
export async function aiRequest(base: string, method: string, path: string, options: RequestOptions = {}): Promise<unknown> {
    const url = `${base}${path}`;
    const what = `${method} ${path}`;
    const headers: Record<string, string> = {Accept: "application/json"};
    let body: BodyInit | undefined;
    if (options.raw !== undefined) {
        headers["Content-Type"] = "application/octet-stream";
        body = options.raw;
    } else if (options.body !== undefined) {
        headers["Content-Type"] = "application/json";
        body = JSON.stringify(options.body);
    }
    return withDeadline(what, options.timeoutMs ?? REQUEST_TIMEOUT_MS, options.signal, async (signal) => {
        let response: Response;
        try {
            response = await fetch(url, {method, headers: authHeaders(headers, url), body, cache: "no-store", signal});
        } catch (cause) {
            throw new ApiUnreachableError(`${what}: Ledgeline Reporter can't be reached`, {cause});
        }
        const text = await response.text();
        if (response.ok) {
            try {
                return JSON.parse(text) as unknown;
            } catch (cause) {
                throw new NativeApiUnavailableError(NOT_BUILT, {cause});
            }
        }
        const message = usableErrorBody(text);
        switch (response.status) {
            case 400:
            case 413:
                throw new ValidationError(message || `${what}: the request was refused`);
            case 404:
                throw (options.notFound ?? ((m: string) => new NotFoundError(m || `${what}: not found`)))(message);
            case 409:
                throw new ConflictError(message || `${what}: something changed; try again`);
            default:
                throw new ApiUnreachableError(message || `${what} responded ${response.status} ${response.statusText}`);
        }
    });
}

const seg = encodeURIComponent;
const proposalRoute = (sessionId: string, proposalId: string): string => `/api/ai/sessions/${seg(sessionId)}/proposals/${seg(proposalId)}`;

/** The assistant on the Reporter server at `base` ("" for the SPA's own origin). */
export function reporterAssistantApi(base = ""): AssistantApi {
    const req = (method: string, path: string, options?: RequestOptions) => aiRequest(base, method, path, options);
    const slow = (method: string, path: string, body?: unknown) => aiRequest(base, method, path, {body, timeoutMs: SLOW_TIMEOUT_MS});
    return {
        status: async () => decodeAiStatus(await req("GET", "/api/ai/status", {notFound: () => new NativeApiUnavailableError(NOT_BUILT)})),
        config: async () => decodeAiConfig(await req("GET", "/api/ai/config")),
        putProfile: async (id, profile, ack) =>
            decodeAiConfig(await req("PUT", `/api/ai/profiles/${seg(id)}`, {body: ack === undefined ? {profile} : {profile, acknowledgeAccess: ack}})),
        deleteProfile: async (id) => decodeAiConfig(await req("DELETE", `/api/ai/profiles/${seg(id)}`)),
        putKey: async (id, key) => decodeAiConfig(await req("PUT", `/api/ai/profiles/${seg(id)}/key`, {body: {key}})),
        deleteKey: async (id) => decodeAiConfig(await req("DELETE", `/api/ai/profiles/${seg(id)}/key`)),
        check: async (id) => decodeDiscovery(await slow("POST", `/api/ai/profiles/${seg(id)}/check`)),
        discover: async (input) => decodeDiscovery(await slow("POST", "/api/ai/discover", input)),
        setDefault: async (id) => decodeAiConfig(await req("PUT", "/api/ai/default", {body: {id}})),
        openSession: async (profile) => decodeSession(await slow("POST", "/api/ai/sessions", profile === undefined ? undefined : {profile})),
        send: async (sessionId, text, attachments = []) =>
            decodeTurn(await req("POST", `/api/ai/sessions/${seg(sessionId)}/messages`, {body: attachments.length === 0 ? {text} : {text, attachments}})),
        attach: async (sessionId, name, bytes) => {
            const size = bytes instanceof Blob ? bytes.size : bytes.byteLength;
            if (size > MAX_ATTACHMENT_BYTES)
                throw new ValidationError(`That file is ${Math.round(size / (1024 * 1024))} MB; an attachment can be up to 20 MB.`);
            return decodeAttachment(
                await aiRequest(base, "POST", `/api/ai/sessions/${seg(sessionId)}/attachments?name=${seg(name)}`, {raw: bytes, timeoutMs: SLOW_TIMEOUT_MS})
            );
        },
        events: async (sessionId, after, signal) =>
            decodeEvents(
                await req("GET", `/api/ai/sessions/${seg(sessionId)}/events?after=${after}&wait=${EVENTS_WAIT_MS}`, {
                    timeoutMs: EVENTS_TIMEOUT_MS,
                    signal,
                    notFound: (m) => new NotFoundError(m || "That conversation has ended."),
                })
            ),
        cancel: async (sessionId) => decodeCancelled(await req("POST", `/api/ai/sessions/${seg(sessionId)}/cancel`)),
        dataset: async (sessionId, datasetId, offset, limit) =>
            decodeDataset(
                await req("GET", `/api/ai/sessions/${seg(sessionId)}/datasets/${seg(datasetId)}?offset=${offset}&limit=${limit}`, {
                    notFound: (m) => new NotFoundError(m || "That dataset is no longer kept."),
                })
            ),
        proposal: async (sessionId, proposalId) =>
            decodeProposal(
                await req("GET", proposalRoute(sessionId, proposalId), {notFound: (m) => new NotFoundError(m || "That proposal is no longer kept.")})
            ),
        // Approving writes files: the slow deadline, like a sync.
        approve: async (sessionId, proposalId, edits) =>
            decodeApprove(await slow("POST", `${proposalRoute(sessionId, proposalId)}/approve`, edits === undefined ? {} : {edits})),
        discard: async (sessionId, proposalId) => decodeProposal(await req("POST", `${proposalRoute(sessionId, proposalId)}/discard`)),
        sendBack: async (sessionId, proposalId, comment) =>
            decodeTurn(await req("POST", `${proposalRoute(sessionId, proposalId)}/send-back`, {body: comment === undefined ? {} : {comment}})),
        changesets: async () => decodeChangesets(await req("GET", "/api/ai/changesets")),
        undo: async (changesetId) => decodeUndo(await slow("POST", `/api/ai/changesets/${seg(changesetId)}/undo`)),
        close: async (sessionId) => {
            await req("DELETE", `/api/ai/sessions/${seg(sessionId)}`);
        },
        recipes: async () => decodeRecipes(await req("GET", "/api/ai/recipes")),
        saveRecipe: async (session, dataset, name, view) => decodeRecipe(await req("POST", "/api/ai/recipes", {body: {session, dataset, name, view}})),
        renameRecipe: async (id, name) => decodeRecipes(await req("PATCH", `/api/ai/recipes/${seg(id)}`, {body: {name}})),
        deleteRecipe: async (id) => decodeRecipes(await req("DELETE", `/api/ai/recipes/${seg(id)}`)),
        runRecipe: async (id) => decodeRecipeRun(await slow("POST", `/api/ai/recipes/${seg(id)}/run`)),
    };
}
