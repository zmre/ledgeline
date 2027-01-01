//! Ledgeline's own UI preferences: its [`SCHEMA`] for the engine in
//! [`super`], and the key lists its background workers wake on.
//!
//! The bounds and defaults are the SPA's (`web/src/lib/settings/`), which is
//! why this table, not the engine, is what changes when the SPA gains a view
//! setting.

use super::{
    CHECK_FOR_UPDATES, EXTERNAL_EDITOR, EXTERNAL_EDITOR_COMMAND, Kind, RECEIVABLE_MATCHING,
    SETTLEMENT_LEAD_DAYS, SETTLEMENT_LOOKBACK_DAYS, SETTLEMENT_TOLERANCE_BPS,
    SKIPPED_UPDATE_VERSION, Schema, Spec, THEME, UI_SCALE, flag, whole,
};

/// The insights box's two views (`InsightsTab` in `settings.svelte.ts`).
const INSIGHTS_TABS: &[&str] = &["activity", "balances"];

/// What the Holdings pie can be divided by (`PIE_DIMENSIONS` in
/// `web/src/lib/holdings/profileTypes.ts`).
const PIE_DIMENSIONS: &[&str] = &[
    "holding",
    "assetClass",
    "sector",
    "industry",
    "securityType",
    "category",
    "risk",
];

/// Whether the Holdings pie may send held tickers to Yahoo Finance to look up
/// the classifications their commodity tags leave open: `"ask"` until the
/// user answers the prompt the first category view shows. Global only, never
/// read from [`super::LEDGER_FILE`] (`FORBIDDEN_LEDGER_KEYS`): it consents to
/// sending what the user holds off the machine.
pub const HOLDINGS_LOOKUPS: Spec = Spec {
    key: "holdingsLookups",
    kind: Kind::Choice {
        allowed: &["ask", "on", "off"],
        default: "ask",
    },
};

/// Whether Holdings shows intraday values on its 1W/1M views, which asks Yahoo
/// Finance for a delayed quote on every held stock. Off until checked; global
/// only, as [`HOLDINGS_LOOKUPS`].
pub const INTRADAY_QUOTES: Spec = flag("intradayQuotes", false);

/// Which engine imports run on: `native` (Ledgeline's own CSV rules engine,
/// with hledger for what it doesn't run) or `hledger`. Hidden, global only.
pub const ENGINE: Spec = Spec {
    key: "engine",
    kind: Kind::Choice {
        allowed: &["native", "hledger"],
        default: "native",
    },
};

/// The keys [`super::pin`] may write into [`super::LEDGER_FILE`]: what a
/// person would want to tell one ledger from another by. The automatic price
/// update keys are here because "fetch prices for my real books, but
/// not for the sample ledger I demo with" is exactly a per-ledger choice.
///
/// The bank sync keys are here for the same reason: sync the real
/// books automatically, not the demo ledger.
///
/// The invoice matcher's three keys are here because
/// how far back to look and how early a payment may come differ by books:
/// Ledgeline Invoicer pins them too, and reads them
/// for its Apply payment. `receivableMatching` too: books imported without
/// links read by invoice number, books kept with links may want links only.
///
/// `autoSortJournal` is here because date order is a house rule of one set of
/// books (a pre-commit `hledger check ordereddates`), not of every ledger.
/// `importExplicitCosts` too: how conversions are written is a bookkeeping
/// practice of one set of books. So is what `*` means, for
/// `reconcileMarksCleared`.
///
/// `journalRows` and `journalAmounts` are here because business
/// books want posting lines and debit/credit columns where a household ledger
/// does not. `journalDetail` is not: it is a reading mode, not a property of
/// the books.
///
/// `journalAutoRunning` is here for the same reason as `journalRows`: a
/// business ledger read one account at a time (receivables by customer, a
/// bank account at reconciliation) wants its running balance without asking.
///
/// [`EXCHANGE_RATES`] is already kept per ledger ([`PER_LEDGER`]). Pinning
/// it only moves the list into the books' own file, so it travels with them.
pub const PINNABLE: &[&str] = &[
    "theme",
    "uiScale",
    "autoPrices",
    "autoPricesWeeks",
    EXCHANGE_RATES,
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
];

/// The automatic price keys, whose change wakes the price updater: ticking
/// a currency's exchange rate is a reason to look for it straight away.
pub const AUTO_PRICE_KEYS: &[&str] = &["autoPrices", "autoPricesWeeks", EXCHANGE_RATES];

/// The currencies whose exchange rates Update prices and the automatic
/// updates fetch, by the books' own commodity symbols (`€`, `$`). None by
/// default. Per ledger ([`PER_LEDGER`]): a symbol only means something beside
/// one journal. A ledger's `ledgeline.toml` may set it too, like
/// `autoPrices`: the list alone never makes a request, it only says which
/// rates a price update the user turned on also fetches.
pub const EXCHANGE_RATES: &str = "exchangeRates";

/// The sync keys, whose change wakes the sync scheduler.
pub const SYNC_KEYS: &[&str] = &[
    "autoSync",
    "autoSyncEveryHours",
    "syncSourceDir",
    "syncKeepSourceDays",
];

/// The background recognition switch, whose change wakes the
/// recognizer.
pub const AUTO_RECOGNIZE_KEYS: &[&str] = &["autoRecognize"];

/// `syncSourceDir`'s default: none. The setting is "Keep fetched files in
/// (optional)": a folder, relative to the journal's, each fetched CSV is
/// also copied to. Fetched CSVs always stay in the local cache for 30 days.
pub const DEFAULT_SYNC_SOURCE_DIR: &str = "";

/// Every preference, with the defaults `settings.svelte.ts` has always used.
/// The bounds are the SPA's (`REVIEW_LIMIT_RANGE` and friends).
const SPECS: &[Spec] = &[
    flag("columns.date", true),
    flag("columns.status", true),
    flag("columns.description", true),
    flag("columns.accounts", true),
    flag("columns.amount", true),
    flag("insightsOpen", true),
    Spec {
        key: "insightsTab",
        kind: Kind::Choice {
            allowed: INSIGHTS_TABS,
            default: "activity",
        },
    },
    flag("hideZeroBalances", true),
    flag("flowsInOpen", true),
    flag("flowsOutOpen", true),
    flag("netWorthChartOpen", true),
    flag("cashFlowChartOpen", true),
    flag("budgetGapsOpen", false),
    flag("startupMoreOpen", false),
    Spec {
        key: "holdingsPieDimension",
        kind: Kind::Choice {
            allowed: PIE_DIMENSIONS,
            default: "holding",
        },
    },
    HOLDINGS_LOOKUPS,
    INTRADAY_QUOTES,
    Spec {
        key: "lastProjectionId",
        kind: Kind::FileId,
    },
    Spec {
        key: "benchmarks",
        kind: Kind::Tickers,
    },
    whole("reviewRecentLimit", 1, 1000, 50),
    whole("reviewMaxDays", 0, 36500, 365),
    flag("reviewMarkers", true),
    whole("matchWindow", 1, 60, 10),
    whole("matchLookback", 0, 36500, 365),
    whole("matchTransitDays", 1, 365, 10),
    // The two common keys, in the place the wire has always listed them.
    THEME,
    UI_SCALE,
    // Which income accounts' credits are RETURN on the holdings
    // they buy (a reinvested dividend, a staking reward) rather than new
    // money in (an RSU vest). Account-name fragments, any case.
    Spec {
        key: "returnIncomeAccounts",
        kind: Kind::Filters {
            default: crate::holdings::DEFAULT_RETURN_INCOME,
        },
    },
    // The engine's background price updater (`auto_prices`). Off
    // until asked for — it makes network requests on the user's behalf.
    flag("autoPrices", false),
    // How many past Monday–Sunday weeks it backfills a missing weekly close
    // for. 0 = the latest close only. A year is plenty; every extra week only
    // makes the one request per symbol a little larger.
    whole("autoPricesWeeks", 0, 52, 6),
    // The currencies whose exchange rates the price updates also fetch, as
    // the books write them. None until ticked.
    Spec {
        key: EXCHANGE_RATES,
        kind: Kind::Filters { default: &[] },
    },
    // Bank sync in the background. Off until asked for — it fetches
    // from the bank feed and writes to the journal on the user's behalf.
    flag("autoSync", false),
    // The floor of 3 protects SimpleFIN's ~24-requests-a-day quota.
    whole("autoSyncEveryHours", 3, 24, 6),
    Spec {
        key: "syncSourceDir",
        kind: Kind::RelDir {
            default: DEFAULT_SYNC_SOURCE_DIR,
        },
    },
    // 0 = keep every fetched CSV forever, the default: nothing is deleted
    // unless the user asks for it.
    whole("syncKeepSourceDays", 0, 3650, 0),
    // Days without a new transaction before a manually imported account's
    // row turns amber on Imports → Accounts.
    whole("manualRemindDays", 1, 3650, 35),
    // Post due recognition entries in the background. Off until
    // asked for — it writes to the journal on the user's behalf.
    flag("autoRecognize", false),
    // How the journal shows posted recognition entries.
    Spec {
        key: "recognitionRows",
        kind: Kind::Choice {
            allowed: &["group", "hide", "show"],
            default: "group",
        },
    },
    // The invoice ↔ payment matcher, beside the match
    // settings; shared with Ledgeline Invoicer (see the specs).
    SETTLEMENT_LOOKBACK_DAYS,
    SETTLEMENT_TOLERANCE_BPS,
    SETTLEMENT_LEAD_DAYS,
    // How unlinked payments are matched to invoices; shared with Ledgeline
    // Invoicer and Reporter.
    RECEIVABLE_MATCHING,
    // Keep every journal file Ledgeline adds transactions to in date order:
    // re-sort the file an import, a bank sync, an assistant proposal or a
    // date edit wrote, with the same format-preserving sort as Re-sort by date. Off
    // until asked for — it moves transactions in the user's files.
    flag("autoSortJournal", false),
    // How an import writes an entry balanced by two commodities: with the
    // conversion cost hledger infers written out (`@@`), or implicit as the
    // rules made it.
    flag("importExplicitCosts", true),
    // Give each entry a reconciliation ticks a `*`. For people who use the
    // mark for something else; the dates and tags say it without.
    flag("reconcileMarksCleared", true),
    // Which engine reads statements through rules files: Ledgeline's own,
    // falling back to hledger for what it doesn't run, or hledger for
    // everything. Hidden (no setting shows it), for comparing the two by
    // hand. Global only.
    ENGINE,
    // The opt-in update check, shared with Ledgeline Invoicer. Global
    // only — never read from ledgeline.toml.
    CHECK_FOR_UPDATES,
    SKIPPED_UPDATE_VERSION,
    // The external editor `E` opens, shared with Ledgeline Invoicer and
    // Reporter. Global only, like the update check.
    EXTERNAL_EDITOR,
    EXTERNAL_EDITOR_COMMAND,
    // How the journal lays out a transaction. `compact` is one line
    // each; `auto` expands every transaction that is not a simple flow into a
    // header line plus a line per posting.
    Spec {
        key: "journalRows",
        kind: Kind::Choice {
            allowed: &["compact", "auto"],
            default: "auto",
        },
    },
    // The `d` toggle: every transaction shows its postings. Saved so it
    // survives a restart.
    flag("journalDetail", false),
    // Show the running balance whenever exactly one account is selected,
    // without pinning it. Never written to the URL: the auto pin is derived.
    flag("journalAutoRunning", false),
    // The one-time notice on a book with lots ("Ledgeline reads
    // them as hledger 2 does") was dismissed. Once, for every book.
    flag("lotsNoticeSeen", false),
    // Signed amounts, or Debit and Credit columns (which expand every
    // transaction).
    Spec {
        key: "journalAmounts",
        kind: Kind::Choice {
            allowed: &["signed", "debitCredit"],
            default: "signed",
        },
    },
    // The accounts editor's suggestions dismissed with "Not now",
    // one `RULE ACCOUNT` entry each (`S4 assets:receivable:alder-co`). Per
    // ledger: an account name means nothing beside another journal.
    Spec {
        key: "dismissedSuggestions",
        kind: Kind::Names { max: 500 },
    },
    // Sync connections and sources this computer was told to stop mentioning
    // ("Not on this computer — don't remind me"), one `connection:<id>` or
    // `source:<id>` entry each. Per ledger, and per computer: books shared
    // between people often hold credentials on one machine only, so this is
    // never read from the shared ledgeline.toml.
    Spec {
        key: SYNC_DISMISSED,
        kind: Kind::Names { max: 500 },
    },
    // Fetcher sources this computer allowed to run, one
    // `<source id>:<fingerprint>` entry each. The fingerprint covers the
    // recipe and every file it pulls in, so a recipe that changed (a
    // `git pull`, someone else's edit) asks again. Per ledger and per
    // computer: the shared ledgeline.toml must never approve itself.
    Spec {
        key: SYNC_APPROVED,
        kind: Kind::Names { max: 500 },
    },
    // Each view's Commodities choice: the commodity amounts are shown in,
    // at cost or not, and the commodities included. Per ledger: commodity
    // names only mean something beside one journal.
    Spec {
        key: REPORT_COMMODITIES[0],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[1],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[2],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[3],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[4],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[5],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[6],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[7],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[8],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[9],
        kind: Kind::CommodityView,
    },
    Spec {
        key: REPORT_COMMODITIES[10],
        kind: Kind::CommodityView,
    },
];

/// Each view's Commodities choice: the Reports tabs (Balance sheet, P&L,
/// Accounts, Net worth, Cash flow, Insights, Subscriptions), then Budget,
/// Projections, Holdings and the Home charts.
pub const REPORT_COMMODITIES: [&str; 11] = [
    "reportCommodities.bs",
    "reportCommodities.is",
    "reportCommodities.accounts",
    "reportCommodities.nw",
    "reportCommodities.cf",
    "reportCommodities.insights",
    "reportCommodities.subs",
    "reportCommodities.budget",
    "reportCommodities.projections",
    "reportCommodities.holdings",
    "reportCommodities.home",
];

/// The key of the sync rows this computer has dismissed.
pub const SYNC_DISMISSED: &str = "syncDismissed";

/// The key of the fetcher sources this computer allowed to run.
pub const SYNC_APPROVED: &str = "syncApproved";

/// The keys [`super::GLOBAL_FILE`] keeps per ledger
/// ([`Schema::per_ledger`]). `lastProjectionId` is a file id relative to the
/// journal's folder: kept at top level, the last scenario opened on ANY
/// ledger — another book, a fixture a development build had open — was
/// reopened on this one, where it does not exist. `dismissedSuggestions` names
/// accounts, which likewise only exist in one ledger; `syncDismissed` names
/// one ledger's connections and sources, and `syncApproved` its fetchers.
/// The [`REPORT_COMMODITIES`] choices name commodities, which likewise
/// belong to one ledger, and so does [`EXCHANGE_RATES`].
pub const PER_LEDGER: &[&str] = &[
    "lastProjectionId",
    "dismissedSuggestions",
    SYNC_DISMISSED,
    SYNC_APPROVED,
    EXCHANGE_RATES,
    REPORT_COMMODITIES[0],
    REPORT_COMMODITIES[1],
    REPORT_COMMODITIES[2],
    REPORT_COMMODITIES[3],
    REPORT_COMMODITIES[4],
    REPORT_COMMODITIES[5],
    REPORT_COMMODITIES[6],
    REPORT_COMMODITIES[7],
    REPORT_COMMODITIES[8],
    REPORT_COMMODITIES[9],
    REPORT_COMMODITIES[10],
];

/// Ledgeline's preferences.
pub const SCHEMA: Schema = Schema {
    specs: SPECS,
    pinnable: PINNABLE,
    per_ledger: PER_LEDGER,
    // The sync status reads them (rows dismissed, fetchers approved), so in
    // browser storage (the e2e and contract harnesses) a save is kept for the
    // server too.
    server_side: &[SYNC_DISMISSED, SYNC_APPROVED],
};

/// The top of a [`super::LEDGER_FILE`] that linking a bank account creates
/// ([`super::edit_ledger_text`]).
pub const LEDGER_SYNC_HEADER: &str = concat!(
    "# Ledgeline settings for this ledger. [sync] lists the bank accounts\n",
    "# Ledgeline syncs into it; credentials are never stored here. [ui] keys\n",
    "# override ui-prefs.toml while this ledger is open. Docs: \"Settings files\".\n",
    "\n",
);
