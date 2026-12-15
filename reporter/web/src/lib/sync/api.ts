// Sync's client: `GET /api/sync/status` and `POST /api/sync/now`, through the
// app's request path (the token, the server's own sentence on a failure).
import {requestJson} from "#lib/api.js";
import {isSyncRun, isSyncStatus, type SyncRun, type SyncStatus} from "./model.js";

export interface SyncApi {
    status: () => Promise<SyncStatus>;
    now: () => Promise<SyncRun>;
}

export const httpSyncApi: SyncApi = {
    status: () => requestJson<SyncStatus>("GET", "/api/sync/status", isSyncStatus),
    now: () => requestJson<SyncRun>("POST", "/api/sync/now", isSyncRun),
};
