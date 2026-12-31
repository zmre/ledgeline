// Settings store: Svelte 5 runes state.
//
// Two halves, kept in two places:
//
//  - The CONNECTION — `serverUrl`, `serverToken` — describes this client, so it
//    stays in localStorage under a versioned key. `setServerUrl` verifies
//    GET /version before persisting.
//  - The VIEW STATE — columns, open panels, review and matching numbers,
//    benchmarks, … (`UiPrefs`) — lives on the engine (`GET`/`PATCH
//    /api/ui-prefs`): the global `ui-prefs.toml`, overridden key by key by a
//    hand-made `ledgeline.toml` beside the journal, over the defaults. The
//    engine decides which file each save goes to. The desktop app's WebView
//    origin changes every launch, so localStorage forgot all of it.
//
// Until `loadUiPrefs` hears from the engine — and for good when the engine says
// it leaves them to the browser (`storage: "browser"`: the e2e harness, or an
// engine without the route) — the view state is read from and saved to the
// localStorage blob exactly as before the engine kept it ("local" mode). Once the engine
// keeps them ("server" mode), every change is PATCHed, debounced, naming only
// the keys that changed, and localStorage holds only the connection.

import {HledgerApi, SETTINGS_STORAGE_KEY} from "#lib/api/client.js";
import {LedgelineApi} from "#lib/api/native.js";
import {decodeUiPrefsState} from "#lib/api/nativeDecode.js";
import type {LookupPref, PieDimension} from "#lib/holdings/profileTypes.js";
import {cleanCommodityChoice, sameChoice, type CommodityChoice} from "#lib/components/commodityChoice.js";
import type {CommodityChoices, CommodityView} from "#lib/reports/ui/params.js";
import type {CheckPref} from "#ui/update/update.js";
import {
    applyPatch,
    cleanBenchmarks,
    cleanDismissed,
    cleanFilters,
    cleanUiPrefs,
    AUTO_PRICES_WEEKS_DEFAULT,
    AUTO_PRICES_WEEKS_RANGE,
    AUTO_SYNC_HOURS_DEFAULT,
    AUTO_SYNC_HOURS_RANGE,
    isOptionalRelDir,
    MANUAL_REMIND_DAYS_DEFAULT,
    MANUAL_REMIND_DAYS_RANGE,
    RECOGNITION_ROWS,
    RECEIVABLE_MATCHINGS,
    type ReceivableMatching,
    JOURNAL_AMOUNTS,
    JOURNAL_ROWS,
    type JournalAmounts,
    type JournalRows,
    SETTLEMENT_LOOKBACK_DEFAULT,
    SETTLEMENT_LOOKBACK_RANGE,
    SETTLEMENT_LEAD_DEFAULT,
    SETTLEMENT_LEAD_RANGE,
    SETTLEMENT_TOLERANCE_DEFAULT,
    SETTLEMENT_TOLERANCE_RANGE,
    type RecognitionRows,
    SYNC_KEEP_DAYS_DEFAULT,
    SYNC_KEEP_DAYS_RANGE,
    COLUMN_KEYS,
    defaultUiPrefs,
    legacyUiPatch,
    MATCH_LOOKBACK,
    MATCH_LOOKBACK_RANGE,
    MATCH_TRANSIT_DAYS,
    MATCH_TRANSIT_RANGE,
    MATCH_WINDOW,
    MATCH_WINDOW_RANGE,
    mergePatch,
    REVIEW_DAYS_RANGE,
    REVIEW_LIMIT_RANGE,
    REVIEW_MAX_DAYS,
    REVIEW_RECENT_LIMIT,
    isThemeId,
    UI_PREF_KEYS,
    UI_SCALE_DEFAULT,
    UI_SCALE_RANGE,
    wholeIn,
    withoutLocalKeys,
    withoutUiFields,
    storedPrefs,
    type ColumnConfig,
    type InsightsTab,
    type PinnableUiPrefKey,
    type ThemeId,
    type UiPrefs,
    type UiPrefsIssue,
    type UiPrefsPatch,
    type UiPrefsState,
} from "#lib/settings/uiPrefs.js";

export type {ColumnConfig, InsightsTab, PinnableUiPrefKey, ThemeId} from "#lib/settings/uiPrefs.js";
export {MATCH_LOOKBACK, MATCH_TRANSIT_DAYS, MATCH_WINDOW, REVIEW_MAX_DAYS, REVIEW_RECENT_LIMIT} from "#lib/settings/uiPrefs.js";

interface ConnectionSettings {
    serverUrl: string | null;
    /**
     * Access token for a CROSS-ORIGIN engine (vite dev, the e2e harness), which
     * the engine prints at startup and takes from $LEDGELINE_TOKEN. Embedded
     * (same-origin) pages ignore this: the GUI hands its WebView the token out
     * of band and a headless engine prints a `#token=` launch URL, and
     * `apiToken()` in api/client.ts prefers either of those. Null when no
     * token was entered.
     */
    serverToken: string | null;
}

type Settings = ConnectionSettings & UiPrefs;

/** How long a save waits for further changes before it is sent. */
export const UI_PREFS_SAVE_DELAY_MS = 500;

/**
 * How long the first `GET /api/ui-prefs` may take before the app gives up on
 * it and renders with what it has. The engine answers it from two small files.
 */
const UI_PREFS_LOAD_TIMEOUT_MS = 5_000;

/**
 * When the SPA is served in-process by the `ledgeline` binary, that binary
 * injects `window.__LEDGELINE_EMBEDDED__ = true` into the served index.html. In
 * that case the API lives at the SAME ORIGIN as the page, so we force the server
 * URL to the current origin — no setup modal, and immune to a stale/ephemeral
 * port left in localStorage from a previous run. Standalone dev (vite) has no
 * such marker and keeps the null-→-modal flow.
 */
function embeddedServerUrl(): string | null {
    if (typeof window === "undefined") return null;
    return (window as {__LEDGELINE_EMBEDDED__?: boolean}).__LEDGELINE_EMBEDDED__ === true ? window.location.origin : null;
}

/**
 * Why the persisted settings could not be read, when that happened.
 *
 * A corrupt blob throws out of `JSON.parse`, and the catch used to discard
 * everything in it — the verified server URL and every column preference —
 * without a word, so the app reappeared at the first-run setup modal as if it
 * had never been configured and the user had no idea why (FE-5g). Recording it
 * lets the layout say so; the settings themselves still fall back to defaults,
 * because there is genuinely nothing else to fall back to.
 */
let storageError: string | null = null;

/** The localStorage blob, parsed; `{}` when there is none or it cannot be read. */
function readBlob(): Record<string, unknown> {
    if (typeof localStorage === "undefined") return {};
    try {
        const raw = localStorage.getItem(SETTINGS_STORAGE_KEY);
        const parsed: unknown = raw === null ? {} : JSON.parse(raw);
        return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : {};
    } catch {
        return {};
    }
}

function load(): Settings {
    const embedded = embeddedServerUrl();
    if (typeof localStorage === "undefined") return {...defaultUiPrefs(), serverUrl: embedded ?? null, serverToken: null};
    try {
        const raw = localStorage.getItem(SETTINGS_STORAGE_KEY);
        const parsed = raw === null ? ({} as Record<string, unknown>) : (JSON.parse(raw) as Record<string, unknown>);
        return {
            // Embedded mode always wins over any persisted URL.
            serverUrl: embedded ?? (typeof parsed.serverUrl === "string" ? parsed.serverUrl : null),
            serverToken: typeof parsed.serverToken === "string" ? parsed.serverToken : null,
            // The blob's view state, for the first paint and for "local" mode.
            ...cleanUiPrefs(parsed),
        };
    } catch (cause) {
        storageError = `Saved settings couldn't be read (${cause instanceof Error ? cause.message : String(cause)}) — starting from defaults.`;
        console.warn(`[settings] ${storageError}`, cause);
        return {...defaultUiPrefs(), serverUrl: embedded ?? null, serverToken: null};
    }
}

const state = $state<Settings>(load());

/**
 * Bumped by every SUCCESSFUL `setServerUrl`, including one that verifies the
 * address already stored.
 *
 * The URL alone cannot express "the user just reconnected": the common recovery
 * is the engine restarting on the same port, which leaves it identical. Every
 * refetch guard keyed on the URL therefore sat still and the Reconnect button
 * did nothing (FE-5d).
 */
let serverNonce = $state(0);

/**
 * Where the view state is saved: "local" (the localStorage blob)
 * until the engine says it keeps it, then "server". See the file header.
 */
let uiMode: "local" | "server" = "local";
/** Numbers the `loadUiPrefs` calls: an answer from an engine since left is dropped. */
let uiLoads = 0;
/** True once the first `loadUiPrefs` has settled, either way. */
let uiReady = $state(false);
/** What the engine reported about its settings files, plus any failed save. */
let uiNotices = $state<readonly string[]>([]);
/** Why the Commodities choices made since the last load aren't kept in a file, or null when they are. */
let choicesNotKept = $state<string | null>(null);
/**
 * The keys the open ledger's own `ledgeline.toml` sets (the engine's
 * `localKeys`): which settings are kept for this ledger only. Empty in
 * "local" mode.
 */
let uiLocalKeys = $state<readonly string[]>([]);
/** Mirrors `uiMode === "server"`, reactively: whether a setting can be kept for one ledger (`pinToLedger`). */
let uiInFiles = $state(false);
/** Keys changed since the last save went out, and the engine to send them to. */
let pending: UiPrefsPatch = {};
let pendingTimer: ReturnType<typeof setTimeout> | null = null;
let uiServerUrl: string | null = null;

function writeBlob(blob: Record<string, unknown>): void {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(SETTINGS_STORAGE_KEY, JSON.stringify(blob));
}

/**
 * Persist to localStorage: the connection always; the view state too in
 * "local" mode. In "server" mode anything else in the blob is left as it is —
 * an old blob's view state is the one-time migration's to consume, and one it
 * could not move is kept for the next try.
 */
function persist(): void {
    if (typeof localStorage === "undefined") return;
    const connection = {serverUrl: state.serverUrl, serverToken: state.serverToken};
    if (uiMode === "server") {
        writeBlob({...readBlob(), ...connection});
        return;
    }
    writeBlob({
        ...connection,
        ...storedPrefs(Object.fromEntries(UI_PREF_KEYS.map((key) => [key, state[key]])) as UiPrefsPatch),
    });
}

/**
 * Record a change to the view state where this session keeps it.
 *
 * `now`: send at once instead of after the debounce. For one-off choices
 * (theme, text size) rather than streams of edits: the debounce would leave a
 * window in which quitting the desktop app loses the change, and a macOS Quit
 * gives the page no chance to send it.
 */
function save(patch: UiPrefsPatch, now = false): void {
    if (changedDuringPin !== null) changedDuringPin = mergePatch(changedDuringPin, patch);
    if (uiMode === "local") {
        persist();
        return;
    }
    pending = mergePatch(pending, patch);
    if (pendingTimer !== null) clearTimeout(pendingTimer);
    pendingTimer = null;
    if (now) void flushUiPrefs();
    else pendingTimer = setTimeout(() => void flushUiPrefs(), UI_PREFS_SAVE_DELAY_MS);
}

/**
 * Send whatever is pending as the page goes away (`pagehide`, or hidden),
 * with a `keepalive` request that outlives it. Nothing to send, or "local"
 * mode (which persisted already), does nothing.
 */
function flushUiPrefsOnUnload(): void {
    if (pendingTimer !== null) clearTimeout(pendingTimer);
    pendingTimer = null;
    const body = pending;
    if (uiServerUrl === null || Object.keys(body).length === 0) return;
    pending = {};
    new LedgelineApi(uiServerUrl).patchUiPrefsOnUnload(storedPrefs(body));
}

/** Listen for the page going away and send pending saves then (see `flushUiPrefsOnUnload`). Returns the teardown. */
function flushUiPrefsWhenLeaving(target: Window = window): () => void {
    const onHide = () => flushUiPrefsOnUnload();
    const onVisibility = () => {
        if (target.document.visibilityState === "hidden") flushUiPrefsOnUnload();
    };
    target.addEventListener("pagehide", onHide);
    target.document.addEventListener("visibilitychange", onVisibility);
    return () => {
        target.removeEventListener("pagehide", onHide);
        target.document.removeEventListener("visibilitychange", onVisibility);
    };
}

/** Human-readable lines for the engine's issues: `ledgeline.toml: ui.matchWindow must be a whole number`. */
function describeIssues(issues: readonly UiPrefsIssue[]): string[] {
    return issues.map((issue) => `${issue.file}: ${issue.key === null ? "" : `${issue.key} `}${issue.message}`);
}

/**
 * Every change made while a pin request is in flight, so its answer can't undo
 * them. `pending` alone isn't enough: theme and text size save at once, so by
 * the time the answer lands they have already left `pending`. Null when no pin
 * is in flight.
 */
let changedDuringPin: UiPrefsPatch | null = null;

/** The settings file every ledger shares, as the engine's issues name it. */
const GLOBAL_PREFS_FILE = "ui-prefs.toml";

/** `message` up to its first `;`: the reason, without what follows from it. */
const firstClause = (message: string): string => message.split(";", 1)[0]!;

/** Whether `patch` holds Commodities choices and nothing else. */
const onlyChoices = (patch: UiPrefsPatch): boolean => Object.keys(patch).join() === "reportCommodities";

/**
 * Saves go out one at a time, in order: each absolute value must land after
 * the one before it, or a burst of zoom presses could save an older scale.
 */
let saving: Promise<boolean> = Promise.resolve(true);

/**
 * Send the pending save now. Resolves once it has been answered — true, or
 * true with nothing to send — or has failed: false, reported in the notices,
 * never thrown.
 */
function flushUiPrefs(): Promise<boolean> {
    // A failure is reported inside `sendPending`; one that escaped it must not
    // wedge every later save behind a rejected promise.
    saving = saving.catch(() => false).then(sendPending);
    return saving;
}

async function sendPending(): Promise<boolean> {
    if (pendingTimer !== null) clearTimeout(pendingTimer);
    pendingTimer = null;
    const body = pending;
    pending = {};
    if (uiServerUrl === null || Object.keys(body).length === 0) return true;
    try {
        // The answer is NOT applied to the state: the user may have changed
        // more since this went out, and applying it would undo that.
        const answer = decodeUiPrefsState(await new LedgelineApi(uiServerUrl).patchUiPrefs(storedPrefs(body)));
        const unsaved = answer.issues.find((issue) => issue.file === GLOBAL_PREFS_FILE && issue.key === null);
        if (body.reportCommodities !== undefined) choicesNotKept = unsaved === undefined ? null : `${unsaved.file} ${firstClause(unsaved.message)}`;
        // The page says so beside the choice, so the notice needn't as well.
        uiNotices = describeIssues(onlyChoices(body) ? answer.issues.filter((issue) => issue !== unsaved) : answer.issues);
        uiLocalKeys = answer.localKeys;
        return true;
    } catch (cause) {
        const message = cause instanceof Error ? cause.message : String(cause);
        if (body.reportCommodities !== undefined) choicesNotKept = firstClause(message);
        if (onlyChoices(body)) {
            console.warn("[settings] saving a Commodities choice failed", cause);
            return false;
        }
        uiNotices = [...uiNotices.filter((n) => !n.startsWith("Couldn't save")), `Couldn't save view settings: ${message}`];
        console.warn("[settings] saving UI preferences failed", cause);
        return false;
    }
}

/**
 * Save a consent the ENGINE enforces, and show it only once the engine has it.
 * Showing it first would let whatever reacts to it (the pie's lookup, the
 * intraday refresh) ask the engine while it still reads the old value — and
 * be refused. A failed save shows nothing (the notice says why), and in
 * "local" mode there is no engine to tell, so nothing changes: the controls
 * are hidden there (`engineKeepsPrefs`).
 */
async function saveBeforeShowing(
    patch: Pick<UiPrefs, "holdingsLookups"> | Pick<UiPrefs, "intradayQuotes"> | Pick<UiPrefs, "externalEditor"> | Pick<UiPrefs, "externalEditorCommand">
): Promise<void> {
    if (uiMode === "local") return;
    save(patch);
    if (await flushUiPrefs()) Object.assign(state, patch);
}

function applyUiPrefs(prefs: UiPrefs): void {
    Object.assign(state, prefs);
}

function setUiMode(mode: "local" | "server"): void {
    uiMode = mode;
    uiInFiles = mode === "server";
    if (mode === "local") uiLocalKeys = [];
}

/**
 * Keep `key` for the open ledger only, or stop: `POST
 * /api/ui-prefs/pin`. Pinning writes the key's current value into the
 * ledger's `ledgeline.toml` (created if need be), so any pending save goes
 * out first; from then on the engine saves that key there. Unpinning removes
 * it, and the key falls back to the global value, which is applied here.
 *
 * Resolves `true` when the engine took it. A failure — "local" mode, no ledger
 * file open, a `ledgeline.toml` the engine will not write — is reported in
 * `uiPrefsNotices` and resolves `false`, never throws; `isPinned` is unchanged,
 * so a checkbox bound to it shows the truth either way.
 */
async function pinToLedger(key: PinnableUiPrefKey, pinned: boolean): Promise<boolean> {
    if (uiMode !== "server" || uiServerUrl === null) return false;
    changedDuringPin = {};
    await flushUiPrefs();
    let answer: UiPrefsState;
    try {
        answer = decodeUiPrefsState(await new LedgelineApi(uiServerUrl).pinUiPref(key, pinned));
    } catch (cause) {
        changedDuringPin = null;
        const message = cause instanceof Error ? cause.message : String(cause);
        uiNotices = [
            ...uiNotices.filter((n) => !n.startsWith("Couldn't keep")),
            `Couldn't keep this setting ${pinned ? "for this ledger" : "for every ledger"}: ${message}`,
        ];
        console.warn("[settings] pinning a UI preference failed", cause);
        return false;
    }
    // Changes made while this was in flight (sent or still pending) win over
    // the answer rather than letting it undo them.
    const changed = changedDuringPin ?? {};
    changedDuringPin = null;
    applyUiPrefs(applyPatch(answer.prefs, mergePatch(changed, pending)));
    uiNotices = describeIssues(answer.issues);
    uiLocalKeys = answer.localKeys;
    return true;
}

/**
 * Fetch the view state from the engine at `serverUrl` and switch to saving it
 * there; move an old localStorage blob's view state to the engine, once —
 * which file each key lands in is the engine's routing, so normally the global
 * one. Never throws: an engine that cannot answer leaves the session in
 * "local" mode.
 */
async function loadUiPrefs(serverUrl: string): Promise<void> {
    const mine = ++uiLoads;
    // A save still waiting for the previous engine goes there first.
    if (uiMode === "server") await flushUiPrefs();
    if (mine !== uiLoads) return;
    const api = new LedgelineApi(serverUrl, {timeoutMs: UI_PREFS_LOAD_TIMEOUT_MS});
    try {
        let answer = decodeUiPrefsState(await api.getUiPrefs());
        if (mine !== uiLoads) return;
        if (answer.storage === "browser") {
            setUiMode("local");
            return;
        }
        const legacy = legacyUiPatch(readBlob());
        // A key the ledger's own file sets is left out: somebody chose that
        // value for this ledger, and it wins over the global one anyway.
        const move = withoutLocalKeys(legacy, answer.localKeys);
        let migrated = Object.keys(legacy).length > 0 && Object.keys(move).length === 0;
        if (Object.keys(move).length > 0) {
            try {
                answer = decodeUiPrefsState(await api.patchUiPrefs(storedPrefs(move)));
                migrated = true;
            } catch (cause) {
                // Keep the blob for next time, and its values for this session.
                console.warn("[settings] could not move saved view settings to the engine; keeping them in this browser", cause);
                answer = {...answer, prefs: applyPatch(answer.prefs, move)};
            }
            if (mine !== uiLoads) return;
        }
        applyUiPrefs(answer.prefs);
        choicesNotKept = null;
        uiNotices = describeIssues(answer.issues);
        uiLocalKeys = answer.localKeys;
        uiServerUrl = serverUrl;
        setUiMode("server");
        if (migrated) writeBlob(withoutUiFields(readBlob()));
    } catch (cause) {
        if (mine !== uiLoads) return;
        // No route (hledger-web, an older engine) or no answer: the browser's
        // copy is all there is.
        console.warn("[settings] UI preferences unavailable from the engine; using this browser's", cause);
        setUiMode("local");
    } finally {
        if (mine === uiLoads) uiReady = true;
    }
}

/** The members of `next` that differ from `previous`. */
function changedColumns(previous: ColumnConfig, next: ColumnConfig): Partial<ColumnConfig> {
    return Object.fromEntries(COLUMN_KEYS.filter((key) => previous[key] !== next[key]).map((key) => [key, next[key]]));
}

export const settings = {
    /** null until a server URL has been verified — the layout shows the setup modal. */
    get serverUrl(): string | null {
        return state.serverUrl;
    },
    /** Increments on every successful `setServerUrl`; refetch guards key on it so a same-URL reconnect still fires. */
    get serverNonce(): number {
        return serverNonce;
    },
    /** Why the persisted settings were discarded at startup, or null when they loaded (set once, never changes). */
    get storageError(): string | null {
        return storageError;
    },
    /** Whether the first view-state load from the engine has settled (the layout holds the page until it has). */
    get uiPrefsReady(): boolean {
        return uiReady;
    },
    /** What the engine said about its settings files, and any save that failed; empty when all is well. */
    get uiPrefsNotices(): readonly string[] {
        return uiNotices;
    },
    /** Load the view state from the engine at `serverUrl` (see `loadUiPrefs`). */
    loadUiPrefs,
    /**
     * Whether the engine keeps the view state in its settings files, so a
     * setting can be kept for one ledger (`pinToLedger`). False in "local"
     * mode (browser storage, or no engine route): hide the per-ledger control.
     */
    get canPinToLedger(): boolean {
        return uiInFiles;
    },
    /**
     * Whether the engine keeps the view state, and so can be told the
     * holdings consents it enforces (`holdingsLookups`, `intradayQuotes`).
     * False in "local" mode, where those controls are hidden: the engine
     * never hears them and refuses the lookups regardless.
     */
    get engineKeepsPrefs(): boolean {
        return uiInFiles;
    },
    /** Whether the open ledger's own `ledgeline.toml` sets `key` — the per-ledger checkbox's state. Reactive. */
    isPinned(key: PinnableUiPrefKey): boolean {
        return uiLocalKeys.includes(key);
    },
    /** Keep `key` for this ledger only, or stop (see `pinToLedger`). */
    pinToLedger,
    /** Send any debounced view-state save now. */
    flushUiPrefs,
    /** Send pending view-state saves when the page is hidden or unloaded; returns the teardown. */
    flushUiPrefsWhenLeaving,
    get columns(): ColumnConfig {
        return state.columns;
    },
    set columns(columns: ColumnConfig) {
        const changed = changedColumns(state.columns, columns);
        state.columns = columns;
        save({columns: changed});
    },
    get insightsOpen(): boolean {
        return state.insightsOpen;
    },
    set insightsOpen(open: boolean) {
        state.insightsOpen = open;
        save({insightsOpen: open});
    },
    /** Which insights view is showing — see InsightsTab. */
    get insightsTab(): InsightsTab {
        return state.insightsTab;
    },
    set insightsTab(tab: InsightsTab) {
        state.insightsTab = tab;
        save({insightsTab: tab});
    },
    /** Balances view: hide accounts holding exactly nothing. */
    get hideZeroBalances(): boolean {
        return state.hideZeroBalances;
    },
    set hideZeroBalances(hide: boolean) {
        state.hideZeroBalances = hide;
        save({hideZeroBalances: hide});
    },
    /** Whether "Money in" is expanded. Also part of what decides the flows are worth fetching. */
    get flowsInOpen(): boolean {
        return state.flowsInOpen;
    },
    set flowsInOpen(open: boolean) {
        state.flowsInOpen = open;
        save({flowsInOpen: open});
    },
    /** Whether "Money out" is expanded. */
    get flowsOutOpen(): boolean {
        return state.flowsOutOpen;
    },
    set flowsOutOpen(open: boolean) {
        state.flowsOutOpen = open;
        save({flowsOutOpen: open});
    },
    /** Whether the Net Worth chart is expanded. */
    get netWorthChartOpen(): boolean {
        return state.netWorthChartOpen;
    },
    set netWorthChartOpen(open: boolean) {
        state.netWorthChartOpen = open;
        save({netWorthChartOpen: open});
    },
    /** Whether the Cash Flow chart is expanded. */
    get cashFlowChartOpen(): boolean {
        return state.cashFlowChartOpen;
    },
    set cashFlowChartOpen(open: boolean) {
        state.cashFlowChartOpen = open;
        save({cashFlowChartOpen: open});
    },
    /** Whether the Budget tab's "not budgeted" section is expanded — and thus whether it is fetched. */
    get budgetGapsOpen(): boolean {
        return state.budgetGapsOpen;
    },
    set budgetGapsOpen(open: boolean) {
        state.budgetGapsOpen = open;
        save({budgetGapsOpen: open});
    },
    /** Whether Insights' "More metrics" list is expanded. */
    get startupMoreOpen(): boolean {
        return state.startupMoreOpen;
    },
    set startupMoreOpen(open: boolean) {
        state.startupMoreOpen = open;
        save({startupMoreOpen: open});
    },
    /** What the Holdings pie is divided by — see the field. */
    get holdingsPieDimension(): PieDimension {
        return state.holdingsPieDimension;
    },
    set holdingsPieDimension(dimension: PieDimension) {
        state.holdingsPieDimension = dimension;
        save({holdingsPieDimension: dimension});
    },
    /** May the pie's category views look holdings up on Yahoo — see the field. */
    get holdingsLookups(): LookupPref {
        return state.holdingsLookups;
    },
    /** Takes effect once the engine has it: it refuses the lookup until it reads "on". */
    async setHoldingsLookups(pref: LookupPref): Promise<void> {
        await saveBeforeShowing({holdingsLookups: pref});
    },
    /** Holdings' "Intraday values" checkbox — see the field. */
    get intradayQuotes(): boolean {
        return state.intradayQuotes;
    },
    /** Takes effect once the engine has it: it refuses the refresh until it reads true. */
    async setIntradayQuotes(on: boolean): Promise<void> {
        await saveBeforeShowing({intradayQuotes: on});
    },
    /** The Projections tab's last-loaded scenario file id — see the field. */
    get lastProjectionId(): string | null {
        return state.lastProjectionId;
    },
    set lastProjectionId(id: string | null) {
        state.lastProjectionId = id === null || id === "" ? null : id;
        save({lastProjectionId: state.lastProjectionId});
    },
    /** The benchmark lines overlaid on the Stocks chart, in catalog order. */
    get benchmarks(): readonly string[] {
        return state.benchmarks;
    },
    /** Tick or untick one benchmark; unknown symbols are ignored. */
    toggleBenchmark(symbol: string, on: boolean): void {
        const others = state.benchmarks.filter((s) => s !== symbol);
        state.benchmarks = cleanBenchmarks(on ? [...others, symbol] : others);
        save({benchmarks: [...state.benchmarks]});
    },
    /** Check new entries' cap, 1–1000. */
    get reviewRecentLimit(): number {
        return state.reviewRecentLimit;
    },
    set reviewRecentLimit(limit: number) {
        state.reviewRecentLimit = wholeIn(limit, REVIEW_LIMIT_RANGE, REVIEW_RECENT_LIMIT);
        save({reviewRecentLimit: state.reviewRecentLimit});
    },
    /** The review window in days; 0 = no limit. */
    get reviewMaxDays(): number {
        return state.reviewMaxDays;
    },
    set reviewMaxDays(days: number) {
        state.reviewMaxDays = wholeIn(days, REVIEW_DAYS_RANGE, REVIEW_MAX_DAYS);
        save({reviewMaxDays: state.reviewMaxDays});
    },
    /** Whether the journal draws review stripes. */
    get reviewMarkers(): boolean {
        return state.reviewMarkers;
    },
    set reviewMarkers(on: boolean) {
        state.reviewMarkers = on;
        save({reviewMarkers: on});
    },
    /** Find Matches' window in days, 1–60. */
    get matchWindow(): number {
        return state.matchWindow;
    },
    set matchWindow(days: number) {
        state.matchWindow = wholeIn(days, MATCH_WINDOW_RANGE, MATCH_WINDOW);
        save({matchWindow: state.matchWindow});
    },
    /** Find Matches' lookback in days; 0 = no limit. */
    get matchLookback(): number {
        return state.matchLookback;
    },
    set matchLookback(days: number) {
        state.matchLookback = wholeIn(days, MATCH_LOOKBACK_RANGE, MATCH_LOOKBACK);
        save({matchLookback: state.matchLookback});
    },
    /** Days before an unmatched clearing posting reads as "in transit", 1–365. */
    get matchTransitDays(): number {
        return state.matchTransitDays;
    },
    set matchTransitDays(days: number) {
        state.matchTransitDays = wholeIn(days, MATCH_TRANSIT_RANGE, MATCH_TRANSIT_DAYS);
        save({matchTransitDays: state.matchTransitDays});
    },
    /** The colour theme id: a family follows the OS light/dark setting, a variant pins one. Unknown ids are ignored. */
    get theme(): ThemeId {
        return state.theme;
    },
    set theme(theme: ThemeId) {
        if (!isThemeId(theme)) return;
        state.theme = theme;
        save({theme}, true);
    },
    /** Interface scale in whole percent, clamped to 50–300; the UI steps inside that. */
    get uiScale(): number {
        return state.uiScale;
    },
    set uiScale(scale: number) {
        state.uiScale = wholeIn(scale, UI_SCALE_RANGE, UI_SCALE_DEFAULT);
        save({uiScale: state.uiScale}, true);
    },
    /**
     * Automatic price updates: the engine fetches missing stock
     * prices in the background. Saved at once, like the theme: the engine
     * wakes its updater on the save, so the first check follows the click.
     */
    get autoPrices(): boolean {
        return state.autoPrices;
    },
    set autoPrices(on: boolean) {
        state.autoPrices = on;
        save({autoPrices: on}, true);
    },
    /**
     * Which income accounts' credits are return on the holdings
     * they buy, as account-name fragments. An empty list is allowed: no
     * income is return, every income-funded buy is new money.
     */
    get returnIncomeAccounts(): readonly string[] {
        return state.returnIncomeAccounts;
    },
    set returnIncomeAccounts(filters: readonly string[]) {
        state.returnIncomeAccounts = cleanFilters(filters);
        save({returnIncomeAccounts: [...state.returnIncomeAccounts]});
    },
    /**
     * The currencies Update prices and the automatic updates fetch exchange
     * rates for, as the books write them (`€`). Kept per ledger.
     */
    get exchangeRates(): readonly string[] {
        return state.exchangeRates;
    },
    /**
     * Saved at once, and resolves once the engine has it: the engine reads
     * the list when it answers the prices status and when it fetches, so
     * Settings re-reads the status only after this.
     */
    async setExchangeRates(currencies: readonly string[]): Promise<void> {
        state.exchangeRates = cleanFilters(currencies);
        save({exchangeRates: [...state.exchangeRates]}, true);
        await flushUiPrefs();
    },
    /** How many past weeks the updater backfills, clamped to 0–52 (0 = the latest close only). */
    get autoPricesWeeks(): number {
        return state.autoPricesWeeks;
    },
    set autoPricesWeeks(weeks: number) {
        state.autoPricesWeeks = wholeIn(weeks, AUTO_PRICES_WEEKS_RANGE, AUTO_PRICES_WEEKS_DEFAULT);
        save({autoPricesWeeks: state.autoPricesWeeks});
    },
    /**
     * Bank sync in the background. Saved at once, like
     * `autoPrices`: the engine wakes its scheduler on the save.
     */
    get autoSync(): boolean {
        return state.autoSync;
    },
    set autoSync(on: boolean) {
        state.autoSync = on;
        save({autoSync: on}, true);
    },
    /** The most hours between background syncs, clamped to 3–24. */
    get autoSyncEveryHours(): number {
        return state.autoSyncEveryHours;
    },
    set autoSyncEveryHours(hours: number) {
        state.autoSyncEveryHours = wholeIn(hours, AUTO_SYNC_HOURS_RANGE, AUTO_SYNC_HOURS_DEFAULT);
        save({autoSyncEveryHours: state.autoSyncEveryHours});
    },
    /** The optional keep folder for fetched files, relative to the journal's folder; empty for none. A value that is not a folder inside it is ignored. */
    get syncSourceDir(): string {
        return state.syncSourceDir;
    },
    set syncSourceDir(dir: string) {
        if (!isOptionalRelDir(dir)) return;
        state.syncSourceDir = dir;
        save({syncSourceDir: dir});
    },
    /** Days a synced statement is kept, clamped to 0 (forever)–3650. */
    get syncKeepSourceDays(): number {
        return state.syncKeepSourceDays;
    },
    set syncKeepSourceDays(days: number) {
        state.syncKeepSourceDays = wholeIn(days, SYNC_KEEP_DAYS_RANGE, SYNC_KEEP_DAYS_DEFAULT);
        save({syncKeepSourceDays: state.syncKeepSourceDays});
    },
    /** Days without a new transaction before a manually imported account turns amber, clamped to 1–3650. */
    get manualRemindDays(): number {
        return state.manualRemindDays;
    },
    set manualRemindDays(days: number) {
        state.manualRemindDays = wholeIn(days, MANUAL_REMIND_DAYS_RANGE, MANUAL_REMIND_DAYS_DEFAULT);
        save({manualRemindDays: state.manualRemindDays});
    },
    /**
     * Post due recognition entries in the background. Saved at
     * once, like `autoSync`: the engine wakes its recognizer on the save.
     */
    get autoRecognize(): boolean {
        return state.autoRecognize;
    },
    set autoRecognize(on: boolean) {
        state.autoRecognize = on;
        save({autoRecognize: on}, true);
    },
    /**
     * Keep journal files in date order after imports, bank syncs and
     * assistant proposals. Saved at once: the next import reads it.
     */
    get autoSortJournal(): boolean {
        return state.autoSortJournal;
    },
    set autoSortJournal(on: boolean) {
        state.autoSortJournal = on;
        save({autoSortJournal: on}, true);
    },
    /** Mark the entries a finished reconciliation ticked cleared (`*`). */
    get reconcileMarksCleared(): boolean {
        return state.reconcileMarksCleared;
    },
    set reconcileMarksCleared(on: boolean) {
        state.reconcileMarksCleared = on;
        save({reconcileMarksCleared: on}, true);
    },
    get importExplicitCosts(): boolean {
        return state.importExplicitCosts;
    },
    set importExplicitCosts(on: boolean) {
        state.importExplicitCosts = on;
        save({importExplicitCosts: on}, true);
    },
    /**
     * Check for a newer release on startup — "ask" until the
     * consent dialog is answered. App-wide, never in a ledger's file.
     */
    get checkForUpdates(): CheckPref {
        return state.checkForUpdates;
    },
    /**
     * Saved at once, and resolves once the engine has it: it refuses an
     * unasked check while the pref isn't "on", so the consent's Yes waits for
     * this before its first check.
     */
    async setCheckForUpdates(pref: CheckPref): Promise<void> {
        state.checkForUpdates = pref;
        save({checkForUpdates: pref}, true);
        await flushUiPrefs();
    },
    /** The release "Skip this version" was pressed on, or null. */
    get skippedUpdateVersion(): string | null {
        return state.skippedUpdateVersion;
    },
    async setSkippedUpdateVersion(version: string): Promise<void> {
        state.skippedUpdateVersion = version;
        save({skippedUpdateVersion: version}, true);
        await flushUiPrefs();
    },
    /** `E` opens the selection in the user's own editor — see the field. */
    get externalEditor(): boolean {
        return state.externalEditor;
    },
    /** Resolves once the engine has it: it reads the pref itself when asked for its status or to launch. */
    async setExternalEditor(on: boolean): Promise<void> {
        await saveBeforeShowing({externalEditor: on});
    },
    /** The editor command, or null for `$VISUAL`. */
    get externalEditorCommand(): string | null {
        return state.externalEditorCommand;
    },
    async setExternalEditorCommand(command: string | null): Promise<void> {
        await saveBeforeShowing({externalEditorCommand: command === "" ? null : command});
    },
    /**
     * How the journal lays out a transaction when detail is off:
     * compact rows, or posting lines for every transaction that is not a
     * simple flow.
     */
    get journalRows(): JournalRows {
        return state.journalRows;
    },
    set journalRows(mode: JournalRows) {
        if (!JOURNAL_ROWS.includes(mode)) return;
        state.journalRows = mode;
        save({journalRows: mode});
    },
    /** The journal's `d` toggle: every transaction shows its postings. */
    get journalDetail(): boolean {
        return state.journalDetail;
    },
    set journalDetail(on: boolean) {
        state.journalDetail = on;
        save({journalDetail: on});
    },
    /** Show the running balance whenever exactly one account is selected (an auto pin). */
    get journalAutoRunning(): boolean {
        return state.journalAutoRunning;
    },
    set journalAutoRunning(on: boolean) {
        state.journalAutoRunning = on;
        save({journalAutoRunning: on});
    },
    /** The one-time lots notice was dismissed. */
    /** Suggestions put aside in Settings → Accounts, per ledger. */
    get dismissedSuggestions(): readonly string[] {
        return state.dismissedSuggestions;
    },
    /** Put one suggestion aside (`RULE account`). The oldest drop off past the cap. */
    dismissSuggestion(key: string): void {
        if (state.dismissedSuggestions.includes(key)) return;
        state.dismissedSuggestions = cleanDismissed([...state.dismissedSuggestions, key]);
        save({dismissedSuggestions: [...state.dismissedSuggestions]});
    },
    get lotsNoticeSeen(): boolean {
        return state.lotsNoticeSeen;
    },
    set lotsNoticeSeen(seen: boolean) {
        state.lotsNoticeSeen = seen;
        save({lotsNoticeSeen: seen});
    },
    /** Signed amounts, or Debit and Credit columns. */
    get journalAmounts(): JournalAmounts {
        return state.journalAmounts;
    },
    set journalAmounts(mode: JournalAmounts) {
        if (!JOURNAL_AMOUNTS.includes(mode)) return;
        state.journalAmounts = mode;
        save({journalAmounts: mode});
    },
    /** How the journal shows posted recognition entries: the chip. */
    get recognitionRows(): RecognitionRows {
        return state.recognitionRows;
    },
    set recognitionRows(mode: RecognitionRows) {
        if (!RECOGNITION_ROWS.includes(mode)) return;
        state.recognitionRows = mode;
        save({recognitionRows: mode});
    },
    /** Each view's Commodities choice, per ledger; null where none was made (`CommodityChoices`). A link's own choice wins over it. */
    get reportCommodities(): CommodityChoices {
        return state.reportCommodities;
    },
    /** Why this session's Commodities choices will be forgotten when Ledgeline closes, or null when they are saved. */
    get choicesNotKept(): string | null {
        return choicesNotKept;
    },
    /**
     * Remember one view's Commodities choice: that view's alone, so a file
     * holds only choices somebody made. Sent at once, not after the debounce:
     * quitting, or opening other books, within it would lose the choice, or
     * keep it for the other books.
     */
    setReportCommodities(tab: CommodityView, choice: CommodityChoice): void {
        const clean = cleanCommodityChoice(choice);
        if (sameChoice(state.reportCommodities[tab], clean)) return;
        state.reportCommodities = Object.freeze({...state.reportCommodities, [tab]: clean});
        save({reportCommodities: {[tab]: clean}}, true);
    },
    /** How far back the invoice ↔ payment matcher looks, clamped to 0 (no limit)–3650 days. */
    get settlementLookbackDays(): number {
        return state.settlementLookbackDays;
    },
    set settlementLookbackDays(days: number) {
        state.settlementLookbackDays = wholeIn(days, SETTLEMENT_LOOKBACK_RANGE, SETTLEMENT_LOOKBACK_DEFAULT);
        save({settlementLookbackDays: state.settlementLookbackDays});
    },
    /** How far a payment may fall short of its invoice, in basis points, clamped to 0–10000. */
    get settlementToleranceBps(): number {
        return state.settlementToleranceBps;
    },
    set settlementToleranceBps(bps: number) {
        state.settlementToleranceBps = wholeIn(bps, SETTLEMENT_TOLERANCE_RANGE, SETTLEMENT_TOLERANCE_DEFAULT);
        save({settlementToleranceBps: state.settlementToleranceBps});
    },
    /** How many days a payment may come before its invoice and still be matched, clamped to 0–60. */
    get settlementLeadDays(): number {
        return state.settlementLeadDays;
    },
    set settlementLeadDays(days: number) {
        state.settlementLeadDays = wholeIn(days, SETTLEMENT_LEAD_RANGE, SETTLEMENT_LEAD_DEFAULT);
        save({settlementLeadDays: state.settlementLeadDays});
    },
    /** How a payment without a `match:` link is matched to invoices; shared with the invoicer and Reporter. */
    get receivableMatching(): ReceivableMatching {
        return state.receivableMatching;
    },
    set receivableMatching(mode: ReceivableMatching) {
        if (!RECEIVABLE_MATCHINGS.includes(mode)) return;
        state.receivableMatching = mode;
        save({receivableMatching: mode});
    },
    /** The cross-origin engine token, if one was entered. Null in embedded mode. */
    get serverToken(): string | null {
        return state.serverToken;
    },
    /**
     * Verifies GET /version at `url`; persists only on success. Throws
     * ApiUnreachableError/ApiShapeError.
     *
     * `token` (omit to keep the current one) is the Ledgeline engine's access
     * token, needed only when the engine is at a DIFFERENT origin than this
     * page. It has to be persisted before the probe goes out, because
     * `apiToken()` reads the stored blob rather than this reactive state — so a
     * failed verification rolls it back.
     */
    async setServerUrl(url: string, token?: string): Promise<void> {
        const normalized = url.trim().replace(/\/+$/, "");
        const candidate = token === undefined || token.trim() === "" ? null : token.trim();
        // Verify with the candidate token passed explicitly, so an unreachable
        // server leaves storage completely untouched (a failed attempt must not
        // persist a half-configured server, and must not clobber a working one).
        await new HledgerApi(normalized, candidate ?? undefined).version();
        if (token !== undefined) state.serverToken = candidate;
        state.serverUrl = normalized;
        // AFTER the URL, so anything reacting to the nonce reads the new one.
        // Bumped even when `normalized` equals what was already stored: that is
        // exactly the reconnect-to-a-restarted-engine case, and it is the only
        // signal distinguishing it from no change at all.
        serverNonce += 1;
        persist();
    },
};
