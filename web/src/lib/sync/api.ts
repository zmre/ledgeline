// The bank sync routes as one typed interface:
// what the store calls, decoded. The live implementation wraps
// `LedgelineApi`; the dev-only mock (`devMock.ts`) and component tests hand
// in their own, so nothing above this line knows which it is talking to.

import {LedgelineApi} from "#lib/api/native.js";
import {
    decodeAppleRules,
    decodeConnectResult,
    decodeLinkPreviews,
    decodeManualAccounts,
    decodeRemoteAccounts,
    decodeSharePreview,
    decodeSource,
    decodeSourceFiles,
    decodeSyncRun,
    decodeSyncStatus,
} from "./decode";
import type {
    SourceFileKind,
    WireAccountPatch,
    WireConnectResult,
    WireDismiss,
    WireLinkPreview,
    WireLinkRequest,
    WireManualAccount,
    WireManualUpdate,
    WireRemoteAccount,
    WireSharePreview,
    WireSourceCreate,
    WireSourcePatch,
    WireSourceStatus,
    WireSyncRun,
    WireSyncStatus,
} from "./types";

export interface SyncApi {
    status(): Promise<WireSyncStatus>;
    connect(setupToken: string, name?: string): Promise<WireConnectResult>;
    replaceToken(connectionId: string, setupToken: string): Promise<WireConnectResult>;
    accounts(connectionId: string): Promise<WireRemoteAccount[]>;
    disconnect(connectionId: string): Promise<WireSyncStatus>;
    diagnostics(connectionId: string): Promise<string>;
    sharePreview(manualRulesId: string, journalAccount: string): Promise<WireSharePreview>;
    linkPreview(links: readonly WireLinkRequest[]): Promise<WireLinkPreview[]>;
    link(links: readonly WireLinkRequest[]): Promise<WireSyncRun>;
    now(target: {connectionId?: string; accountKey?: string}): Promise<WireSyncRun>;
    patchAccount(key: string, patch: WireAccountPatch): Promise<WireSyncStatus>;
    stopAccount(key: string): Promise<WireSyncStatus>;
    resolveHeld(key: string, heldId: string, action: "import" | "duplicate"): Promise<WireSyncStatus>;
    manual(): Promise<WireManualAccount[]>;
    putManual(body: WireManualUpdate): Promise<WireManualAccount[]>;
    createSource(body: WireSourceCreate): Promise<WireSourceStatus>;
    patchSource(id: string, patch: WireSourcePatch): Promise<WireSourceStatus>;
    deleteSource(id: string): Promise<void>;
    /** Run one source now; it may reach a remote API, so it waits as long as a sync. */
    runSource(id: string): Promise<WireSourceStatus>;
    sourceFiles(kind: SourceFileKind): Promise<string[]>;
    /** Write the bundled Apple receipts rules file; answers the books-relative path written. */
    appleRules(path: string): Promise<string>;
    /** Allow a fetcher on this device, as `fingerprint` (the one shown) describes it. 409 when the recipe changed since. */
    approveSource(id: string, fingerprint: string): Promise<WireSourceStatus>;
    /** Turn on the `dedup uid` line a fetcher's rules have commented out. 409 when the rules changed since `revision`. */
    useSourceIds(id: string, revision: string): Promise<WireSourceStatus>;
    /** Hide or bring back a "Not set up on this device" notice. The answer is not needed: the status is re-read. */
    dismiss(body: WireDismiss): Promise<void>;
}

/** Fetching a status or listing waits this long; a sync waits on the bank, through SimpleFIN, so it may take a while. */
const SYNC_TIMEOUT_MS = 180_000;

export function liveSyncApi(serverUrl: string): SyncApi {
    const api = new LedgelineApi(serverUrl);
    // Claims, fetches and syncs reach SimpleFIN (60 s per request on the server, several chunks on a first sync).
    const slow = new LedgelineApi(serverUrl, {timeoutMs: SYNC_TIMEOUT_MS});
    return {
        status: async () => decodeSyncStatus(await api.syncStatus()),
        connect: async (token, name) => decodeConnectResult(await slow.syncConnect(token, name)),
        replaceToken: async (id, token) => decodeConnectResult(await slow.syncReplaceToken(id, token)),
        accounts: async (id) => decodeRemoteAccounts(await slow.syncConnectionAccounts(id)),
        disconnect: async (id) => decodeSyncStatus(await api.syncDisconnect(id)),
        diagnostics: (id) => api.syncDiagnostics(id),
        sharePreview: async (manualId, account) => decodeSharePreview(await slow.syncSharePreview(manualId, account)),
        linkPreview: async (links) => decodeLinkPreviews(await slow.syncLinkPreview(links)),
        link: async (links) => decodeSyncRun(await slow.syncLink(links)),
        now: async (target) => decodeSyncRun(await slow.syncNow(target)),
        patchAccount: async (key, patch) => decodeSyncStatus(await api.syncPatchAccount(key, patch)),
        stopAccount: async (key) => decodeSyncStatus(await api.syncStopAccount(key)),
        resolveHeld: async (key, heldId, action) => decodeSyncStatus(await slow.syncResolveHeld(key, heldId, action)),
        manual: async () => decodeManualAccounts(await api.syncManual()),
        putManual: async (body) => decodeManualAccounts(await api.syncPutManual(body)),
        createSource: async (body) => decodeSource(await api.syncCreateSource(body)),
        patchSource: async (id, patch) => decodeSource(await api.syncPatchSource(id, patch)),
        deleteSource: async (id) => void (await api.syncDeleteSource(id)),
        runSource: async (id) => decodeSource(await slow.syncRunSource(id)),
        sourceFiles: async (kind) => decodeSourceFiles(await api.syncSourceFiles(kind)),
        appleRules: async (path) => decodeAppleRules(await api.syncAppleRules(path), path),
        approveSource: async (id, fingerprint) => decodeSource(await api.syncApproveSource(id, {fingerprint})),
        useSourceIds: async (id, revision) => decodeSource(await api.syncUseSourceIds(id, {revision})),
        dismiss: async (body) => void (await api.syncDismiss(body)),
    };
}
