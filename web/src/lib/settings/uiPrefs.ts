// The SPA's view state: types, defaults, bounds and the pure
// helpers the settings store uses to load, migrate and save it.
//
// These used to be persisted in localStorage under `ledgeline.settings.v1`. The
// desktop app's WebView origin carries a port that changes on every launch, so
// every relaunch forgot them; they now live server-side, in `ui-prefs.toml` in
// the config directory, overridden key by key by a hand-made `ledgeline.toml`
// beside the journal (`GET`/`PATCH /api/ui-prefs`,
// crates/ledgeline-core/src/ui_prefs.rs). Only
// `serverUrl`/`serverToken` stay in localStorage: they describe this client,
// not the ledger.
//
// Plain TypeScript (no runes), so nativeDecode.ts can name these types and
// node-only tests can exercise every helper.

import {chosenIn, cleanCommodityChoice, storedChoice, type CommodityChoice} from "#lib/components/commodityChoice.js";
import {LOOKUP_PREFS, PIE_DIMENSIONS, type LookupPref, type PieDimension} from "#lib/holdings/profileTypes.js";
import {COMMODITY_VIEWS, opensInMainMoney, unchosenChoices, type CommodityChoices, type CommodityView} from "#lib/reports/ui/params.js";
import {CHECK_PREF_DEFAULT, isCheckPref, type CheckPref} from "#ui/update/update.js";

/** Journal table column toggles (defaults: Date, Status, Description, Accounts, Amount). */
export interface ColumnConfig {
    date: boolean;
    status: boolean;
    description: boolean;
    accounts: boolean;
    amount: boolean;
}

export const COLUMN_KEYS: readonly (keyof ColumnConfig)[] = ["date", "status", "description", "accounts", "amount"];

/** The insights box's two views. Persisted, so the tab you left it on is the tab you come back to. */
export type InsightsTab = "activity" | "balances";

export const INSIGHTS_TABS: readonly InsightsTab[] = ["activity", "balances"];

/**
 * Theme ids. A family id (`github`) follows the OS light/dark
 * setting; a variant id (`github-dark`) pins one; dark-only families have one
 * id. The engine checks the same list (`THEMES` in ui_prefs.rs).
 */
export const THEME_IDS = [
    "default",
    "default-light",
    "default-dark",
    "github",
    "github-light",
    "github-dark",
    "catppuccin",
    "catppuccin-latte",
    "catppuccin-mocha",
    "gruvbox",
    "gruvbox-light",
    "gruvbox-dark",
    "tokyo-night",
    "tokyo-night-day",
    "tokyo-night-night",
    "solarized",
    "solarized-light",
    "solarized-dark",
    "one-dark-pro",
    "dracula",
    "monokai",
    "nord",
] as const;

export type ThemeId = (typeof THEME_IDS)[number];

export const THEME_DEFAULT: ThemeId = "default";

/** Interface scale, whole percent. The engine clamps hand edits to this range; the UI steps inside it. */
export const UI_SCALE_RANGE = [50, 300] as const;
export const UI_SCALE_DEFAULT = 100;

/** Automatic price updates: how many past weeks to backfill, 0 (the latest close only)–52. */
export const AUTO_PRICES_WEEKS_RANGE = [0, 52] as const;
export const AUTO_PRICES_WEEKS_DEFAULT = 6;

/** Bank sync: how often a background sync may run, 3–24 hours. Default 6. */
export const AUTO_SYNC_HOURS_RANGE = [3, 24] as const;
export const AUTO_SYNC_HOURS_DEFAULT = 6;
/** The folder fetched files are kept in, relative to the journal's. Default empty: they stay only in the cache, for 30 days. */
export const SYNC_SOURCE_DIR_DEFAULT = "";
/** How long a synced statement is kept, 0 (forever)–3650 days. Default 0: nothing is deleted unless asked. */
export const SYNC_KEEP_DAYS_RANGE = [0, 3650] as const;
export const SYNC_KEEP_DAYS_DEFAULT = 0;
/** Days without a new transaction before a manually imported account turns amber, 1–3650. Default 35. */
export const MANUAL_REMIND_DAYS_RANGE = [1, 3650] as const;
export const MANUAL_REMIND_DAYS_DEFAULT = 35;
/** How the journal shows posted recognition entries. */
export const RECOGNITION_ROWS = ["group", "hide", "show"] as const;
export type RecognitionRows = (typeof RECOGNITION_ROWS)[number];
export const RECOGNITION_ROWS_DEFAULT: RecognitionRows = "group";
/**
 * How the journal lays out a transaction when detail is off:
 * `compact` is one line each, `auto` gives every transaction that is not a
 * simple flow a header line plus a line per posting.
 */
export const JOURNAL_ROWS = ["compact", "auto"] as const;
export type JournalRows = (typeof JOURNAL_ROWS)[number];
export const JOURNAL_ROWS_DEFAULT: JournalRows = "auto";
/** Signed amounts, or Debit and Credit columns. */
export const JOURNAL_AMOUNTS = ["signed", "debitCredit"] as const;
export type JournalAmounts = (typeof JOURNAL_AMOUNTS)[number];
export const JOURNAL_AMOUNTS_DEFAULT: JournalAmounts = "signed";
/** How far back the invoice ↔ payment matcher looks, 0 (no limit)–3650 days. Default 180. */
export const SETTLEMENT_LOOKBACK_RANGE = [0, 3650] as const;
export const SETTLEMENT_LOOKBACK_DEFAULT = 180;
/** How far a payment may fall short of its invoice, in basis points of the invoice, 0–10000. Default 300 (3%). */
export const SETTLEMENT_TOLERANCE_RANGE = [0, 10_000] as const;
export const SETTLEMENT_TOLERANCE_DEFAULT = 300;
/** How many days a payment may come BEFORE its invoice and still be matched (a payroll draw, then its bill), 0–60. Default 4. */
export const SETTLEMENT_LEAD_RANGE = [0, 60] as const;
export const SETTLEMENT_LEAD_DEFAULT = 4;
/**
 * How a payment without a `match:` link is matched to invoices
 * (`RECEIVABLE_MATCHING` in ui_prefs.rs), shared with Ledgeline Invoicer and
 * Reporter: `links` settles by links alone, `invoice-tag` follows a link, else
 * the `invoice:` number it names, else the oldest open invoice, and `fifo`
 * always pays the oldest open invoice.
 */
export const RECEIVABLE_MATCHINGS = ["links", "invoice-tag", "fifo"] as const;
export type ReceivableMatching = (typeof RECEIVABLE_MATCHINGS)[number];
export const RECEIVABLE_MATCHING_DEFAULT: ReceivableMatching = "invoice-tag";

/**
 * A folder inside the journal's folder (`RelDir` in ui_prefs.rs): relative,
 * no `..` step, no leading slash or drive, not empty.
 */
/** Empty (no folder), or a folder inside the journal's folder ({@link isRelDir}). */
export const isOptionalRelDir = (value: unknown): value is string => value === "" || isRelDir(value);

export function isRelDir(value: unknown): value is string {
    if (typeof value !== "string") return false;
    const trimmed = value.trim();
    if (trimmed === "" || trimmed !== value || /^[/\\]/.test(value) || /^[A-Za-z]:/.test(value) || value.includes("\0")) return false;
    return value.split(/[/\\]/).every((step) => step !== "..");
}

/** The most dismissed suggestions kept, and the longest entry (`Kind::Names { max: 500 }` in ui_prefs/ledgeline.rs). */
export const DISMISSED_MAX = 500;
const DISMISSED_ENTRY_BYTES = 256;

/** `dismissedSuggestions` as the engine keeps it: non-blank, short, no control characters, deduplicated, at most {@link DISMISSED_MAX}. */
export function cleanDismissed(raw: unknown): string[] {
    if (!Array.isArray(raw)) return [];
    const kept: string[] = [];
    for (const item of raw) {
        if (typeof item !== "string") continue;
        const entry = item.trim();
        // eslint-disable-next-line no-control-regex -- the engine refuses control characters
        if (entry === "" || new TextEncoder().encode(entry).length > DISMISSED_ENTRY_BYTES || /[\u0000-\u001f\u007f]/.test(entry)) continue;
        if (!kept.includes(entry)) kept.push(entry);
    }
    return kept.slice(-DISMISSED_MAX);
}

/** The keys `POST /api/ui-prefs/pin` can keep for one ledger (`PINNABLE` in ui_prefs.rs). */
export const PINNABLE_UI_PREF_KEYS = [
    "theme",
    "uiScale",
    "autoPrices",
    "autoPricesWeeks",
    "exchangeRates",
    "autoSync",
    "autoSyncEveryHours",
    "syncSourceDir",
    "syncKeepSourceDays",
    "manualRemindDays",
    "autoRecognize",
    "settlementLookbackDays",
    "settlementToleranceBps",
    "settlementLeadDays",
    "receivableMatching",
    "returnIncomeAccounts",
    "autoSortJournal",
    "importExplicitCosts",
    "reconcileMarksCleared",
    "journalRows",
    "journalAmounts",
    "journalAutoRunning",
] as const;

export type PinnableUiPrefKey = (typeof PINNABLE_UI_PREF_KEYS)[number];

export const isThemeId = (value: unknown): value is ThemeId => (THEME_IDS as readonly unknown[]).includes(value);

/**
 * Every UI preference. The engine owns the same list, defaults and bounds
 * (`SPECS` in ui_prefs.rs); `the defaults are the SPA's` there pins them.
 */
export interface UiPrefs {
    columns: ColumnConfig;
    insightsOpen: boolean;
    /** Which view the insights box shows. "activity" (the period P&L) is the default; "balances" is the cash snapshot. */
    insightsTab: InsightsTab;
    /** Balances view: leave out accounts that currently hold nothing. On by default — a closed account is noise, not news. */
    hideZeroBalances: boolean;
    /** The P&L tab's two Sankey panels, one flag each. They collapse independently. */
    flowsInOpen: boolean;
    flowsOutOpen: boolean;
    /** The chart panels above the Net Worth and Cash Flow tables, one flag each, open by default. */
    netWorthChartOpen: boolean;
    cashFlowChartOpen: boolean;
    /**
     * The Budget tab's "not budgeted" section. Closed by default, and the flag
     * is what GATES ITS FETCH — a section nobody has opened costs no request.
     * One flag for both lists inside it (income and expenses).
     */
    budgetGapsOpen: boolean;
    /** Insights' "More metrics" list under the startup boxes. Closed by default. */
    startupMoreOpen: boolean;
    /** What the Holdings pie is divided by: one slice per holding (the default), or per asset class / sector / … */
    holdingsPieDimension: PieDimension;
    /**
     * May the pie's category views send held tickers to Yahoo Finance for the
     * classifications commodity tags leave open? `ask` until the user answers
     * the prompt the first category view shows. Global only: the engine never
     * reads it from ledgeline.toml, and refuses the lookup unless it is `on`.
     */
    holdingsLookups: LookupPref;
    /**
     * Holdings' "Intraday values" checkbox: on a 1W/1M view of today, ask
     * Yahoo Finance for a delayed quote on every held stock. Off by default;
     * global only, and the engine refuses the request while it is off.
     */
    intradayQuotes: boolean;
    /**
     * The Projections tab's last-loaded scenario FILE, by its relative id
     * (`plans/projection-series-a.journal`), reopened on the next mount. Null
     * when nothing has been loaded, which is the seed-from-the-journal case. A
     * stale id that no longer names a file is not an error state — the tab
     * falls back to seeding and clears it.
     */
    lastProjectionId: string | null;
    /** Which benchmark lines the Stocks value-over-time chart overlays, by catalog symbol. None by default. */
    benchmarks: string[];
    /** Check new entries' cap: how many unreviewed transactions one run takes. Default 50. */
    reviewRecentLimit: number;
    /** Both review queues' lookback window in days, and the journal's "unreviewed" stripe window. `0` means no limit. */
    reviewMaxDays: number;
    /** The journal's review stripes. On by default. */
    reviewMarkers: boolean;
    /** Find Matches: how many days apart two halves of a transfer may be. Default 10. */
    matchWindow: number;
    /** Find Matches: only clearing postings this many days back are proposed. `0` means no limit. Default 365. */
    matchLookback: number;
    /** The "In transit" finding's threshold. Default 10. */
    matchTransitDays: number;
    /** The colour theme: a family id follows the OS light/dark setting, a variant id pins one. */
    theme: ThemeId;
    /** Interface scale in whole percent, 50–300. Default 100. */
    uiScale: number;
    /**
     * The engine fetches missing stock prices in the background.
     * Off by default: it makes requests to Yahoo Finance on the user's behalf.
     */
    autoPrices: boolean;
    /** How many past Monday–Sunday weeks it backfills a missing weekly close for, 0–52. Default 6. */
    autoPricesWeeks: number;
    /**
     * The currencies, as the books write them (`€`), whose exchange rates
     * Update prices and the automatic updates also fetch. None by default.
     * Kept per ledger in ui-prefs.toml, or in the ledger's ledgeline.toml
     * when it sets the key. No consent on its own: nothing is fetched
     * without a press of Update prices or `autoPrices`.
     */
    exchangeRates: string[];
    /**
     * Bank sync in the background. Off by default: with it off,
     * Ledgeline only talks to SimpleFIN when Sync now is clicked.
     */
    autoSync: boolean;
    /** The most hours between background syncs, 3–24. Default 6. */
    autoSyncEveryHours: number;
    /** "Keep fetched files in (optional)": a folder relative to the journal's folder where sync also saves what it fetched. Default empty: the cache only. */
    syncSourceDir: string;
    /** Days a synced statement is kept, 0 (forever)–3650. Default 0. Not used at the moment: nothing in the keep folder is deleted. */
    syncKeepSourceDays: number;
    /** Days without a new transaction before a manually imported account turns amber, 1–3650. Default 35. */
    manualRemindDays: number;
    /**
     * Post due recognition entries in the background. Off by
     * default: it writes to the journal on the user's behalf.
     */
    autoRecognize: boolean;
    /** How the journal shows posted recognition entries. Default `group`. */
    recognitionRows: RecognitionRows;
    /** The invoice ↔ payment matcher's lookback, 0 (no limit)–3650 days. Default 180. */
    settlementLookbackDays: number;
    /** The matcher's shortfall tolerance in basis points, 0–10000. Default 300. */
    settlementToleranceBps: number;
    /** Days a payment may precede its invoice, 0–60. Default 4. */
    settlementLeadDays: number;
    /** How a payment without a link is matched to invoices. Default `invoice-tag`. */
    receivableMatching: ReceivableMatching;
    /**
     * Account-name fragments (any case) marking the income
     * accounts whose credits are RETURN on the holdings they buy — a
     * reinvested dividend, a staking reward. Income on any other account (an
     * RSU vest) is new money in. Default `dividend`, `staking`.
     */
    returnIncomeAccounts: string[];
    /**
     * Keep journal files in date order: re-sort the file an import, a bank
     * sync, an assistant proposal or a date edit writes to. Off by default: it moves
     * transactions in the user's files.
     */
    autoSortJournal: boolean;
    /**
     * Write the cost an imported entry's two commodities imply (`@@`)
     * rather than leaving it for hledger to infer. On by default. Not in
     * effect yet: imports write entries as the statement gives them.
     */
    importExplicitCosts: boolean;
    /**
     * Mark the entries ticked in a finished reconciliation cleared (`*`). On by
     * default; off for books where `*` means something else.
     */
    reconcileMarksCleared: boolean;
    /**
     * Check GitHub for a newer release on startup. "ask" until the
     * consent dialog is answered; app-wide (never in a ledger's file).
     */
    checkForUpdates: CheckPref;
    /** The release "Skip this version" was pressed on; it and older never prompt. Null when none. */
    skippedUpdateVersion: string | null;
    /**
     * `E` opens the selected entry in the user's own editor. Off by default;
     * global only, like the command: a ledger's file travels with the books.
     */
    externalEditor: boolean;
    /** The editor command (`neovide {filename} +{linenum}`); null means `$VISUAL`. Global only. */
    externalEditorCommand: string | null;
    /** Compact rows, or posting lines for transactions that are not a simple flow. */
    journalRows: JournalRows;
    /** The `d` toggle, every transaction with its postings. Not pinnable: a reading mode. */
    journalDetail: boolean;
    /** Signed amounts, or Debit and Credit columns. */
    journalAmounts: JournalAmounts;
    /**
     * Show the running balance whenever exactly one account is selected, as
     * though it were pinned (an "auto" pin, never written to the URL).
     */
    journalAutoRunning: boolean;
    /** The one-time "this book uses lots" notice was dismissed (once, for every book). */
    lotsNoticeSeen: boolean;
    /**
     * Suggestions put aside with "Not now" in Settings → Accounts,
     * one `RULE account` each. Kept per ledger in ui-prefs.toml (an account
     * name means nothing beside another journal), never in the journal.
     */
    dismissedSuggestions: string[];
    /**
     * Each view's Commodities choice (balance sheet, P&L, Accounts, …): what
     * it shows its amounts in and which commodities it keeps. Null on a view
     * that opens in the main money is nothing chosen. Per
     * ledger: a commodity means nothing beside another journal. A link's own
     * choice wins over this one.
     */
    reportCommodities: CommodityChoices;
}

export type UiPrefKey = keyof UiPrefs;

export const UI_PREF_KEYS: readonly UiPrefKey[] = [
    "columns",
    "insightsOpen",
    "insightsTab",
    "hideZeroBalances",
    "flowsInOpen",
    "flowsOutOpen",
    "netWorthChartOpen",
    "cashFlowChartOpen",
    "budgetGapsOpen",
    "startupMoreOpen",
    "holdingsPieDimension",
    "holdingsLookups",
    "intradayQuotes",
    "lastProjectionId",
    "benchmarks",
    "reviewRecentLimit",
    "reviewMaxDays",
    "reviewMarkers",
    "matchWindow",
    "matchLookback",
    "matchTransitDays",
    "theme",
    "uiScale",
    "autoPrices",
    "autoPricesWeeks",
    "exchangeRates",
    "autoSync",
    "autoSyncEveryHours",
    "syncSourceDir",
    "syncKeepSourceDays",
    "manualRemindDays",
    "autoRecognize",
    "recognitionRows",
    "settlementLookbackDays",
    "settlementToleranceBps",
    "settlementLeadDays",
    "receivableMatching",
    "returnIncomeAccounts",
    "autoSortJournal",
    "importExplicitCosts",
    "reconcileMarksCleared",
    "checkForUpdates",
    "skippedUpdateVersion",
    "externalEditor",
    "externalEditorCommand",
    "journalRows",
    "journalDetail",
    "journalAmounts",
    "journalAutoRunning",
    "lotsNoticeSeen",
    "dismissedSuggestions",
    "reportCommodities",
];

/** A partial update, as `PATCH /api/ui-prefs` takes it: `columns` may name only some members. */
export type UiPrefsPatch = Partial<Omit<UiPrefs, "columns" | "reportCommodities">> & {
    columns?: Partial<ColumnConfig>;
    reportCommodities?: Partial<CommodityChoices>;
};

/** `prefs` as the engine and localStorage hold them: a Commodities choice says when it is As recorded, and one nobody made isn't there. */
export function storedPrefs(prefs: UiPrefsPatch): Record<string, unknown> {
    if (prefs.reportCommodities === undefined) return {...prefs};
    const chosen = Object.entries(prefs.reportCommodities as Record<CommodityView, CommodityChoice | null>)
        .filter((entry): entry is [CommodityView, CommodityChoice] => entry[1] !== null)
        .map(([view, choice]) => [view, opensInMainMoney(view) ? storedChoice(choice) : choice]);
    return {...prefs, reportCommodities: Object.fromEntries(chosen)};
}

/**
 * Where the engine keeps this session's UI preferences.
 *  - `files`: the global `ui-prefs.toml`, with a ledger's hand-made
 *    `ledgeline.toml` overriding the keys it sets (the normal case).
 *  - `browser`: the engine leaves them to this client's localStorage (the e2e
 *    and contract harnesses, and any engine without the route).
 */
export type UiPrefsStorage = "files" | "browser";

export const UI_PREFS_STORAGES: readonly UiPrefsStorage[] = ["files", "browser"];

/** Something in a settings file the engine did not use as written. */
export interface UiPrefsIssue {
    readonly file: string;
    /** The key as spelled in that file (`ui.matchWindow`), or null for the whole file. */
    readonly key: string | null;
    readonly message: string;
}

/** The `GET`/`PATCH /api/ui-prefs` answer. */
export interface UiPrefsState {
    readonly prefs: UiPrefs;
    readonly storage: UiPrefsStorage;
    /**
     * The keys the open ledger's own `ledgeline.toml` sets, so a change to them
     * is saved there rather than globally; a column dotted (`columns.status`).
     */
    readonly localKeys: readonly string[];
    readonly issues: readonly UiPrefsIssue[];
}

/** Check new entries' default cap, and the queues' default window. */
export const REVIEW_RECENT_LIMIT = 50;
export const REVIEW_MAX_DAYS = 365;
/** Bounds the two review numbers are clamped to: a run of 1–1000, a window of 0 (no limit)–36500 days. */
export const REVIEW_LIMIT_RANGE = [1, 1000] as const;
export const REVIEW_DAYS_RANGE = [0, 36500] as const;

/** Find Matches' defaults and bounds: a window of 1–60 days, a lookback of 0 (no limit)–36500, in transit after 1–365. */
export const MATCH_WINDOW = 10;
export const MATCH_LOOKBACK = 365;
export const MATCH_TRANSIT_DAYS = 10;
export const MATCH_WINDOW_RANGE = [1, 60] as const;
export const MATCH_LOOKBACK_RANGE = [0, 36500] as const;
export const MATCH_TRANSIT_RANGE = [1, 365] as const;

/**
 * Ticked benchmark symbols as kept: ticker-shaped strings, deduplicated, in the
 * order they were ticked. Membership in the catalog is NOT checked here — the
 * catalog is the engine's and is not known at startup — so the chart restricts
 * these to the catalog before it asks (`catalogOrder`).
 */
const TICKER = /^[A-Z0-9.^=-]{1,12}$/;

/** A whole number inside `range`, or `fallback` for anything else (a stale blob, a hand edit). */
export function wholeIn(value: unknown, range: readonly [number, number], fallback: number): number {
    if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
    return Math.min(range[1], Math.max(range[0], Math.round(value)));
}

/** `returnIncomeAccounts`' default (`DEFAULT_RETURN_INCOME` in holdings/types.rs). */
export const RETURN_INCOME_DEFAULT: readonly string[] = ["dividend", "staking"];

/** The longest filter and the most filters the engine keeps (`Kind::Filters` in ui_prefs.rs). */
const MAX_FILTER_CHARS = 64;
const MAX_FILTERS = 32;

/** A filter list as the engine keeps one: trimmed, non-blank, short, deduplicated, at most 32. */
export function cleanFilters(value: unknown): string[] {
    const picked = Array.isArray(value)
        ? value
              .filter((v): v is string => typeof v === "string")
              .map((v) => v.trim())
              .filter((v) => v !== "" && [...v].length <= MAX_FILTER_CHARS && !/\p{Cc}/u.test(v))
        : [];
    return [...new Set(picked)].slice(0, MAX_FILTERS);
}

export function cleanBenchmarks(value: unknown): string[] {
    const picked = Array.isArray(value) ? value.filter((v): v is string => typeof v === "string" && TICKER.test(v)) : [];
    return [...new Set(picked)];
}

export const defaultColumns = (): ColumnConfig => ({date: true, status: true, description: true, accounts: true, amount: true});

export const defaultUiPrefs = (): UiPrefs => ({
    columns: defaultColumns(),
    insightsOpen: true,
    insightsTab: "activity",
    hideZeroBalances: true,
    flowsInOpen: true,
    flowsOutOpen: true,
    netWorthChartOpen: true,
    cashFlowChartOpen: true,
    budgetGapsOpen: false,
    startupMoreOpen: false,
    holdingsPieDimension: "holding",
    holdingsLookups: "ask",
    intradayQuotes: false,
    lastProjectionId: null,
    benchmarks: [],
    reviewRecentLimit: REVIEW_RECENT_LIMIT,
    reviewMaxDays: REVIEW_MAX_DAYS,
    reviewMarkers: true,
    matchWindow: MATCH_WINDOW,
    matchLookback: MATCH_LOOKBACK,
    matchTransitDays: MATCH_TRANSIT_DAYS,
    theme: THEME_DEFAULT,
    uiScale: UI_SCALE_DEFAULT,
    autoPrices: false,
    autoPricesWeeks: AUTO_PRICES_WEEKS_DEFAULT,
    exchangeRates: [],
    autoSync: false,
    autoSyncEveryHours: AUTO_SYNC_HOURS_DEFAULT,
    syncSourceDir: SYNC_SOURCE_DIR_DEFAULT,
    syncKeepSourceDays: SYNC_KEEP_DAYS_DEFAULT,
    manualRemindDays: MANUAL_REMIND_DAYS_DEFAULT,
    autoRecognize: false,
    recognitionRows: RECOGNITION_ROWS_DEFAULT,
    settlementLookbackDays: SETTLEMENT_LOOKBACK_DEFAULT,
    settlementToleranceBps: SETTLEMENT_TOLERANCE_DEFAULT,
    settlementLeadDays: SETTLEMENT_LEAD_DEFAULT,
    receivableMatching: RECEIVABLE_MATCHING_DEFAULT,
    returnIncomeAccounts: [...RETURN_INCOME_DEFAULT],
    autoSortJournal: false,
    importExplicitCosts: true,
    reconcileMarksCleared: true,
    checkForUpdates: CHECK_PREF_DEFAULT,
    skippedUpdateVersion: null,
    externalEditor: false,
    externalEditorCommand: null,
    journalRows: JOURNAL_ROWS_DEFAULT,
    journalDetail: false,
    journalAmounts: JOURNAL_AMOUNTS_DEFAULT,
    journalAutoRunning: false,
    lotsNoticeSeen: false,
    dismissedSuggestions: [],
    reportCommodities: unchosenChoices(),
});

const members = (raw: unknown): Record<string, unknown> =>
    typeof raw === "object" && raw !== null && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};

/** Every view's choice from whatever `raw` holds; a view missing or unusable reads as nothing chosen, or as recorded where that is the default. */
export function cleanReportCommodities(raw: unknown): CommodityChoices {
    const record = members(raw);
    const read = (view: CommodityView) => {
        const choice = cleanCommodityChoice(record[view]);
        return opensInMainMoney(view) ? chosenIn(choice, members(record[view]).asRecorded) : choice;
    };
    return Object.fromEntries(COMMODITY_VIEWS.map((view) => [view, read(view)])) as unknown as CommodityChoices;
}

const flag = (value: unknown, fallback: boolean): boolean => (typeof value === "boolean" ? value : fallback);

/**
 * Whatever `parsed` holds, read as UI preferences: each key checked and, where
 * it is absent or unusable, its default. What the localStorage blob has always
 * been read through, so a blob from any older version loads.
 */
export function cleanUiPrefs(parsed: Record<string, unknown>): UiPrefs {
    const base = defaultUiPrefs();
    const columns = typeof parsed.columns === "object" && parsed.columns !== null ? (parsed.columns as Record<string, unknown>) : {};
    return {
        columns: Object.fromEntries(COLUMN_KEYS.map((key) => [key, flag(columns[key], base.columns[key])])) as unknown as ColumnConfig,
        insightsOpen: flag(parsed.insightsOpen, base.insightsOpen),
        // Validated against the union rather than merely typechecked as a
        // string: a stale blob naming a tab that no longer exists would
        // otherwise render an empty box with no way back.
        insightsTab: INSIGHTS_TABS.includes(parsed.insightsTab as InsightsTab) ? (parsed.insightsTab as InsightsTab) : base.insightsTab,
        hideZeroBalances: flag(parsed.hideZeroBalances, base.hideZeroBalances),
        flowsInOpen: flag(parsed.flowsInOpen, base.flowsInOpen),
        flowsOutOpen: flag(parsed.flowsOutOpen, base.flowsOutOpen),
        netWorthChartOpen: flag(parsed.netWorthChartOpen, base.netWorthChartOpen),
        cashFlowChartOpen: flag(parsed.cashFlowChartOpen, base.cashFlowChartOpen),
        budgetGapsOpen: flag(parsed.budgetGapsOpen, base.budgetGapsOpen),
        startupMoreOpen: flag(parsed.startupMoreOpen, base.startupMoreOpen),
        // Validated against the union, like `insightsTab`: a dimension a later
        // version dropped must fall back rather than select nothing.
        holdingsPieDimension: PIE_DIMENSIONS.includes(parsed.holdingsPieDimension as PieDimension)
            ? (parsed.holdingsPieDimension as PieDimension)
            : base.holdingsPieDimension,
        holdingsLookups: LOOKUP_PREFS.includes(parsed.holdingsLookups as LookupPref) ? (parsed.holdingsLookups as LookupPref) : base.holdingsLookups,
        intradayQuotes: flag(parsed.intradayQuotes, base.intradayQuotes),
        // A file id has no closed set to validate against, and the engine
        // re-validates its shape on every request anyway.
        lastProjectionId: typeof parsed.lastProjectionId === "string" && parsed.lastProjectionId !== "" ? parsed.lastProjectionId : null,
        benchmarks: cleanBenchmarks(parsed.benchmarks),
        reviewRecentLimit: wholeIn(parsed.reviewRecentLimit, REVIEW_LIMIT_RANGE, REVIEW_RECENT_LIMIT),
        reviewMaxDays: wholeIn(parsed.reviewMaxDays, REVIEW_DAYS_RANGE, REVIEW_MAX_DAYS),
        reviewMarkers: flag(parsed.reviewMarkers, base.reviewMarkers),
        matchWindow: wholeIn(parsed.matchWindow, MATCH_WINDOW_RANGE, MATCH_WINDOW),
        matchLookback: wholeIn(parsed.matchLookback, MATCH_LOOKBACK_RANGE, MATCH_LOOKBACK),
        matchTransitDays: wholeIn(parsed.matchTransitDays, MATCH_TRANSIT_RANGE, MATCH_TRANSIT_DAYS),
        // Validated against the list: a theme a later version dropped must
        // fall back rather than leave the page unstyled.
        theme: isThemeId(parsed.theme) ? parsed.theme : base.theme,
        uiScale: wholeIn(parsed.uiScale, UI_SCALE_RANGE, UI_SCALE_DEFAULT),
        autoPrices: flag(parsed.autoPrices, base.autoPrices),
        autoPricesWeeks: wholeIn(parsed.autoPricesWeeks, AUTO_PRICES_WEEKS_RANGE, AUTO_PRICES_WEEKS_DEFAULT),
        exchangeRates: cleanFilters(parsed.exchangeRates),
        autoSync: flag(parsed.autoSync, base.autoSync),
        autoSyncEveryHours: wholeIn(parsed.autoSyncEveryHours, AUTO_SYNC_HOURS_RANGE, AUTO_SYNC_HOURS_DEFAULT),
        syncSourceDir: isOptionalRelDir(parsed.syncSourceDir) ? parsed.syncSourceDir : base.syncSourceDir,
        syncKeepSourceDays: wholeIn(parsed.syncKeepSourceDays, SYNC_KEEP_DAYS_RANGE, SYNC_KEEP_DAYS_DEFAULT),
        manualRemindDays: wholeIn(parsed.manualRemindDays, MANUAL_REMIND_DAYS_RANGE, MANUAL_REMIND_DAYS_DEFAULT),
        autoRecognize: flag(parsed.autoRecognize, base.autoRecognize),
        recognitionRows: RECOGNITION_ROWS.includes(parsed.recognitionRows as RecognitionRows)
            ? (parsed.recognitionRows as RecognitionRows)
            : base.recognitionRows,
        settlementLookbackDays: wholeIn(parsed.settlementLookbackDays, SETTLEMENT_LOOKBACK_RANGE, SETTLEMENT_LOOKBACK_DEFAULT),
        settlementToleranceBps: wholeIn(parsed.settlementToleranceBps, SETTLEMENT_TOLERANCE_RANGE, SETTLEMENT_TOLERANCE_DEFAULT),
        settlementLeadDays: wholeIn(parsed.settlementLeadDays, SETTLEMENT_LEAD_RANGE, SETTLEMENT_LEAD_DEFAULT),
        receivableMatching: RECEIVABLE_MATCHINGS.includes(parsed.receivableMatching as ReceivableMatching)
            ? (parsed.receivableMatching as ReceivableMatching)
            : base.receivableMatching,
        returnIncomeAccounts: Array.isArray(parsed.returnIncomeAccounts) ? cleanFilters(parsed.returnIncomeAccounts) : [...base.returnIncomeAccounts],
        autoSortJournal: flag(parsed.autoSortJournal, base.autoSortJournal),
        importExplicitCosts: flag(parsed.importExplicitCosts, base.importExplicitCosts),
        reconcileMarksCleared: flag(parsed.reconcileMarksCleared, base.reconcileMarksCleared),
        checkForUpdates: isCheckPref(parsed.checkForUpdates) ? parsed.checkForUpdates : base.checkForUpdates,
        // Checked by the engine, which compares it as a version; "" is none.
        skippedUpdateVersion: typeof parsed.skippedUpdateVersion === "string" && parsed.skippedUpdateVersion !== "" ? parsed.skippedUpdateVersion : null,
        externalEditor: flag(parsed.externalEditor, base.externalEditor),
        // The engine checks the command's shape; "" is none.
        externalEditorCommand: typeof parsed.externalEditorCommand === "string" && parsed.externalEditorCommand !== "" ? parsed.externalEditorCommand : null,
        journalRows: JOURNAL_ROWS.includes(parsed.journalRows as JournalRows) ? (parsed.journalRows as JournalRows) : base.journalRows,
        journalDetail: flag(parsed.journalDetail, base.journalDetail),
        journalAmounts: JOURNAL_AMOUNTS.includes(parsed.journalAmounts as JournalAmounts) ? (parsed.journalAmounts as JournalAmounts) : base.journalAmounts,
        journalAutoRunning: flag(parsed.journalAutoRunning, base.journalAutoRunning),
        lotsNoticeSeen: flag(parsed.lotsNoticeSeen, base.lotsNoticeSeen),
        dismissedSuggestions: cleanDismissed(parsed.dismissedSuggestions),
        reportCommodities: cleanReportCommodities(parsed.reportCommodities),
    };
}

/**
 * The UI preferences an old localStorage blob actually holds, cleaned, as a
 * patch — only the keys present (and, for `columns`, only the members
 * present), so the one-time migration writes what the user had and nothing
 * the defaults would give them anyway. Empty when the blob holds none.
 */
export function legacyUiPatch(parsed: Record<string, unknown>): UiPrefsPatch {
    const cleaned = cleanUiPrefs(parsed);
    const patch: Record<string, unknown> = {};
    for (const key of UI_PREF_KEYS) {
        if (!(key in parsed)) continue;
        if (key === "columns") {
            const stored = typeof parsed.columns === "object" && parsed.columns !== null ? (parsed.columns as Record<string, unknown>) : {};
            const members = Object.fromEntries(
                COLUMN_KEYS.filter((member) => typeof stored[member] === "boolean").map((member) => [member, cleaned.columns[member]])
            );
            if (Object.keys(members).length > 0) patch.columns = members;
        } else {
            patch[key] = cleaned[key];
        }
    }
    return patch as UiPrefsPatch;
}

/** `parsed` with every UI preference removed — what stays in localStorage once they live on the engine. */
export function withoutUiFields(parsed: Record<string, unknown>): Record<string, unknown> {
    return Object.fromEntries(Object.entries(parsed).filter(([key]) => !(UI_PREF_KEYS as readonly string[]).includes(key)));
}

/**
 * `patch` without the keys in `localKeys` (wire spelling, a column dotted):
 * what the one-time migration may move, since a value the ledger's own file
 * sets is one somebody chose for that ledger, and it wins anyway.
 */
export function withoutLocalKeys(patch: UiPrefsPatch, localKeys: readonly string[]): UiPrefsPatch {
    const kept: Record<string, unknown> = Object.fromEntries(Object.entries(patch).filter(([key]) => key !== "columns" && !localKeys.includes(key)));
    const columns = Object.fromEntries(Object.entries(patch.columns ?? {}).filter(([member]) => !localKeys.includes(`columns.${member}`)));
    if (Object.keys(columns).length > 0) kept.columns = columns;
    return kept as UiPrefsPatch;
}

/** `prefs` with `patch` applied, `columns` and `reportCommodities` member by member. */
export function applyPatch(prefs: UiPrefs, patch: UiPrefsPatch): UiPrefs {
    return {
        ...prefs,
        ...patch,
        columns: {...prefs.columns, ...patch.columns},
        reportCommodities: {...prefs.reportCommodities, ...patch.reportCommodities},
    } as UiPrefs;
}

/** Merge `patch` into `into` (a pending save), `columns` and `reportCommodities` member by member. */
export function mergePatch(into: UiPrefsPatch, patch: UiPrefsPatch): UiPrefsPatch {
    const merged: UiPrefsPatch = {...into, ...patch};
    if (into.columns !== undefined || patch.columns !== undefined) merged.columns = {...into.columns, ...patch.columns};
    if (into.reportCommodities !== undefined || patch.reportCommodities !== undefined)
        merged.reportCommodities = {...into.reportCommodities, ...patch.reportCommodities};
    return merged;
}
