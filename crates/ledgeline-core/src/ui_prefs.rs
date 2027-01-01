//! UI preferences, kept in files (save routing reworked 2026-11-12).
//!
//! The SPA's view state — which columns show, which panels are open, the
//! Review and Find Matches numbers, the benchmark lines — used to live in the
//! browser's `localStorage`. The desktop app's WebView origin includes a port
//! that changes on every launch, so every relaunch forgot all of it. It now
//! lives in two TOML files the engine reads, merged per key:
//!
//! 1. `ledgeline.toml` in the MAIN JOURNAL'S DIRECTORY, keys under `[ui]`. A
//!    person writes this file by hand to give one ledger its own values. The
//!    app creates it in one case only: the user asks to keep a pinnable
//!    key ([`Schema::pinnable`]) for this ledger ([`pin`]).
//! 2. `ui-prefs.toml` in the app's config directory ([`Context::global_file`]), the
//!    same keys at top level. The app's own file: it creates it on the first
//!    save and edits it after. The schema's [`Schema::per_ledger`] keys,
//!    whose values only mean something beside one journal, sit under
//!    `[ledgers."<ledger>"]` instead, keyed by [`Context::ledger_id`].
//! 3. The built-in defaults (the app's [`Schema`]).
//!
//! For each key the first layer that holds a USABLE value wins. A value that is
//! present but unusable is reported as an [`Issue`] and the key falls through
//! to the next layer, so one bad line never costs the user the rest.
//!
//! # Where a save goes
//!
//! Per key, and per leaf for a group (`columns.status`): a changed key is
//! written to `ledgeline.toml` only when that file already exists and its
//! `[ui]` table already sets that key to a value; everything else goes to
//! `ui-prefs.toml`. So a ledger overrides exactly the keys someone put in its
//! file by hand (or pinned, see [`pin`]), those keys keep being saved there,
//! and opening or using the app never makes a file appear in somebody's
//! repository unless they asked for it. Reading never writes anything.
//!
//! # `ledgeline.toml` is untrusted
//!
//! It sits beside the journal, so it travels with a cloned or shared repository
//! and may have been written by someone else. It may therefore hold UI
//! preferences ONLY, and nothing read from it is ever executed or
//! security-relevant:
//!
//! - It is never consulted for `hledgerPath` (that is `prefs.toml`'s, in the
//!   user's own config directory) or for the server URL or token (the
//!   browser's). Those keys are reported as ignored when present.
//! - Every value is validated on load: numbers are clamped to their range,
//!   choices are checked against their closed set, strings are length-capped
//!   and refused with control characters, ticker lists are filtered.
//! - The file is capped at [`MAX_FILE_BYTES`] and read without following a
//!   symlink (`Vault::read_pinned`, `O_NOFOLLOW` on the desktop). A symlinked,
//!   oversized or unparseable file is ignored on read and never written: it
//!   sets no key, so every save goes to the global file.
//! - Unknown keys are ignored, and kept on write.
//!
//! # Writes
//!
//! Both files are written through the pinned primitives
//! ([`crate::pinned`], through the journal's vault for the ledger
//! file): `replace` against the revision just read, and for the global file
//! `create_new_pinned` (exclusive, `O_NOFOLLOW`, owner-only) the first time. A
//! write that loses a race re-reads and re-applies — a patch is a set of key
//! assignments, so applying it again to newer bytes is exactly right — up to
//! [`WRITE_ATTEMPTS`] times. The edit goes through `toml_edit`'s document
//! model, so comments, key order and unknown keys survive. A file that exists
//! but cannot be parsed is never replaced.
//!
//! `ui-prefs.toml` is READ through a symlink, because dotfile managers
//! (home-manager, stow) deliver it as one. It is never WRITTEN through one:
//! home-manager links into the read-only Nix store, and replacing the link
//! would quietly take the file out of the manager's hands. A save meant for a
//! symlinked global file — or for a host with no config directory, or a disk
//! that won't take the write — is kept
//! in memory for the life of the process, over the global file, and reported
//! as an [`Issue`].
//!
//! # Where the preferences live, per session ([`Storage`])
//!
//! - `files`: the two files above — the normal case, with or without a
//!   journal file (with none, there is no `ledgeline.toml` to read).
//! - `browser`: the headless server was started with
//!   `$LEDGELINE_UI_PREFS_IN_BROWSER` set. Built-in defaults only, nothing is
//!   read or written, and the SPA keeps its view state in `localStorage` as it
//!   used to. The one exception is a key the server acts on itself
//!   ([`Schema::server_side`]): a save of it is kept in the process's memory,
//!   so the server's own routes see it. For the e2e and live-contract harnesses, which run against
//!   committed fixtures and rely on each browser context starting from its own
//!   clean state.
//!
//! # One engine, one table per app
//!
//! This module is the data model only: the specs, the checks, the merge order,
//! where a save goes and the theme pin. It knows nothing about a running
//! server. Each app registers its own [`Schema`] — Ledgeline's is
//! [`ledgeline::SCHEMA`] — and builds a [`Context`] per operation from its own
//! state: which schema, the session, where its `ui-prefs.toml` lives and where
//! the open ledger's `ledgeline.toml` is. [`THEME`] and [`UI_SCALE`] are common
//! to every schema, so a books folder pinned to a theme opens in that theme
//! whichever app opens it ([`BootAppearance`]).
//!
//! The files are shared, not partitioned: an app reads only the keys its schema
//! names and keeps every other key on write, so two apps saving to one
//! `ui-prefs.toml` never lose each other's settings.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use serde_json::{Map, Value as Json};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike};

use crate::accrual::settle;
use crate::ledger_file::{self, LedgerEditError, LedgerFile};
use crate::vault::{Vault, VaultError, VaultPath, plain_path_text};

pub mod ledgeline;

/// The per-ledger override file, beside the main journal. Hand-made, or
/// created by an explicit [`pin`].
pub const LEDGER_FILE: &str = ledger_file::LEDGER_FILE;

/// The global file, in the config directory: where saves normally go.
pub const GLOBAL_FILE: &str = "ui-prefs.toml";

/// The top of a [`GLOBAL_FILE`] the app creates.
const GLOBAL_HEADER: &str = concat!(
    "# Ledgeline's view settings for every ledger. Ledgeline saves the keys you\n",
    "# change here. A ledger's own ledgeline.toml overrides any key its [ui] table\n",
    "# sets. Comments and keys Ledgeline does not know are kept. Docs: \"Settings files\".\n",
    "\n",
);

/// Why a save was kept in memory rather than written to [`GLOBAL_FILE`].
const KEPT_SYMLINK: &str = "is a symbolic link, so it is managed outside Ledgeline; view settings you change are kept until Ledgeline quits";
const KEPT_NO_CONFIG_DIR: &str =
    "has no config folder to live in; view settings you change are kept until Ledgeline quits";
const KEPT_UNWRITABLE: &str =
    "can't be written; view settings you change are kept until Ledgeline quits";

/// The table in [`LEDGER_FILE`] the UI keys live under, leaving the rest of
/// the file for later per-ledger settings.
const UI_TABLE: &str = "ui";

/// The [`GLOBAL_FILE`] table holding one sub-table per ledger
/// ([`Schema::per_ledger`]).
const LEDGERS_TABLE: &str = "ledgers";

/// How an issue names a per-ledger key. Never the journal's path: no path is
/// echoed back to the client.
const LEDGER_KEY_PREFIX: &str = "ledgers.<this ledger>.";

/// The largest settings file read. Real ones are a few hundred bytes.
pub const MAX_FILE_BYTES: u64 = ledger_file::MAX_FILE_BYTES;

/// The most benchmark lines kept. The catalog is a handful of symbols.
const MAX_BENCHMARKS: usize = 32;

/// The longest scenario file id kept (a relative path).
const MAX_FILE_ID_BYTES: usize = 1024;

/// Tries at a write that keeps losing a race with another writer.
const WRITE_ATTEMPTS: usize = 3;

/// Keys that must never be honoured from [`LEDGER_FILE`], named so a file that
/// tries is told so rather than silently ignored. The update-check keys
/// and Ledgeline's two holdings-lookup consents are schema keys too: they are
/// read from [`GLOBAL_FILE`] only, so a cloned repository's file can't turn a
/// network request on.
const FORBIDDEN_LEDGER_KEYS: &[&str] = &[
    "hledgerPath",
    "serverUrl",
    "serverToken",
    CHECK_FOR_UPDATES.key,
    SKIPPED_UPDATE_VERSION.key,
    // A command to run must never come from a file that travels with the
    // books: a cloned repository could name any program.
    EXTERNAL_EDITOR.key,
    EXTERNAL_EDITOR_COMMAND.key,
    // Which sync rows THIS computer hides: a shared file would hide them on
    // every computer, including the one that holds the credentials.
    ledgeline::SYNC_DISMISSED,
    // Which fetchers THIS computer allowed to run: books that approve their
    // own fetchers would approve nothing.
    ledgeline::SYNC_APPROVED,
    ledgeline::HOLDINGS_LOOKUPS.key,
    ledgeline::INTRADAY_QUOTES.key,
    // Which engine imports run on: a cloned repository's file must not
    // choose to run hledger.
    ledgeline::ENGINE.key,
    // Ledgeline Invoicer's menu bar timer, THIS computer's: whether it was
    // offered, and Ledgeline Timer's own books, keys and toast. Books that
    // travel can't choose which books another computer's Timer opens.
    "menuBarTimer",
    "timer.books",
    "timer.hotkey",
    "timer.direct-keys",
    "timer.toast",
    // How the running time is counted, and whether the round timer button
    // shows: THIS computer's, as the Invoicer's settings page says.
    "timerButton",
    TIME_RUNNING_SHOWS.key,
];

/// Theme ids. A family id (`github`) follows the OS light/dark
/// setting; a variant id (`github-dark`) pins one; dark-only families have one
/// id. The SPA's `THEME_IDS` (`web/src/lib/settings/uiPrefs.ts`) is the same
/// list.
pub const THEMES: &[&str] = &[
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
];

/// The longest [`Kind::RelDir`] value kept (Ledgeline's `syncSourceDir`).
const MAX_REL_DIR_BYTES: usize = 255;

/// What a key holds, how a value for it is checked, and its built-in default.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// `true`/`false`.
    Flag(bool),
    /// One string out of a closed set.
    Choice {
        allowed: &'static [&'static str],
        default: &'static str,
    },
    /// A whole number in `min..=max`.
    Whole { min: i64, max: i64, default: i64 },
    /// A scenario file's relative id, or none (`""` in a file, `null` on the
    /// wire). The routes that open it re-validate it as a path; this only
    /// bounds it. Also any other optional short text whose user checks it
    /// again (the time tracker's person and slot-0 account).
    FileId,
    /// A list of up to `max` short names, in order, `""` for an empty place
    /// (the time tracker's pinned accounts). Each is bounded and
    /// free of control characters; the user checks them again.
    Names { max: usize },
    /// Benchmark ticker symbols, deduplicated, in order.
    Tickers,
    /// A folder relative to the journal's own (`syncSourceDir`), or `""` for
    /// none: no `..`, no leading `/`, no `\\`, no control characters, no
    /// empty or `.` part. The value is untrusted (it may come from
    /// `ledgeline.toml`), so the sync engine resolves it inside the journal's
    /// folder again before writing.
    RelDir { default: &'static str },
    /// A list of short text filters (`returnIncomeAccounts`: account-name
    /// fragments), deduplicated, in order. An empty list is a value: "none".
    /// Also any other short list of names the user checks again
    /// (`exchangeRates`: commodity symbols).
    Filters { default: &'static [&'static str] },
    /// Up to `max` quick-log favourites, in order (Reporter's pinned
    /// trackers and money pairs, and entry templates): each an account, an
    /// optional commodity and an optional `from`
    /// account, or a template by name. Written as an array of inline tables
    /// (`{account = "expenses:coffee", from = "assets:cash", commodity =
    /// "$"}`, `{template = "Lift"}`), absent members left out. Deduplicated;
    /// each name bounded and free of control characters; the user checks
    /// them against the journal again.
    Favourites { max: usize },
    /// How a report shows its commodities ([`CommodityView`]): the one to
    /// convert to, or none (as recorded); whether to value at cost first;
    /// and which commodities are included. Written as an inline table,
    /// `{showIn = "₹", atCost = true, except = ["POINTS"]}`, `showIn` left
    /// out for none. Each name bounded and free of control characters; the
    /// report checks them against the journal again.
    CommodityView,
}

/// One preference. `key` is the wire name; a dotted key (`columns.date`) is a
/// member of a group, nested on the wire and as a sub-table in the files.
#[derive(Debug)]
pub struct Spec {
    pub key: &'static str,
    pub kind: Kind,
}

/// An app's preferences: every key it reads and writes, in the order the wire
/// lists them, and which of them [`pin`] may keep for one ledger.
///
/// Every schema includes [`THEME`] and [`UI_SCALE`] — the keys the desktop
/// shell paints its first frame with ([`BootAppearance`]) — wherever it likes
/// in its order. A schema's keys are its own: a key another app's schema names
/// is neither read nor written by this one, and survives its saves.
#[derive(Debug)]
pub struct Schema {
    pub specs: &'static [Spec],
    /// Undotted keys of [`specs`](Self::specs) a person may want to tell one
    /// ledger from another by.
    pub pinnable: &'static [&'static str],
    /// Keys of [`specs`](Self::specs) (a group's members dotted) whose value only means
    /// something beside one journal (a file id relative to its folder).
    /// [`GLOBAL_FILE`] keeps them per ledger, under `[ledgers."<ledger>"]`
    /// ([`Context::ledger_id`]), never at top level: a top-level spelling is
    /// ignored on read, and the first per-ledger save removes it.
    pub per_ledger: &'static [&'static str],
    /// Keys the server itself acts on, rather than view state the SPA shows
    /// (the invoicer's time tracker: its person, pins, step). In
    /// [`Storage::Browser`] the browser can't hold these for the server, so a
    /// save of one is kept in this process's memory (per ledger when
    /// [`per_ledger`](Self::per_ledger)) and read back by [`current`]; every
    /// other key stays at its built-in default there, as before.
    pub server_side: &'static [&'static str],
}

impl Schema {
    /// The spec named `key`, if any.
    #[must_use]
    pub fn spec(&self, key: &str) -> Option<&'static Spec> {
        self.specs.iter().find(|spec| spec.key == key)
    }

    /// Whether [`GLOBAL_FILE`] keeps `key` per ledger ([`Self::per_ledger`]).
    #[must_use]
    pub fn is_per_ledger(&self, key: &str) -> bool {
        self.per_ledger.contains(&key)
    }

    /// Whether the server acts on `key` itself ([`Self::server_side`]).
    #[must_use]
    pub fn is_server_side(&self, key: &str) -> bool {
        self.server_side.contains(&key)
    }

    /// Whether `key` is one of this schema's.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.spec(key).is_some()
    }
}

/// The theme: a family that follows the OS, or one variant. Common
/// to every app's [`Schema`].
pub const THEME: Spec = Spec {
    key: "theme",
    kind: Kind::Choice {
        allowed: THEMES,
        default: "default",
    },
};

/// The interface scale, in whole percent. The SPA steps 70–200; the wider
/// range is for hand edits. Common to every app's [`Schema`].
pub const UI_SCALE: Spec = whole("uiScale", 50, 300, 100);

/// The invoice ↔ payment matcher's lookback, in days;
/// 0 is no limit. Ledgeline's and Ledgeline Invoicer's ([`settle_settings`]),
/// and pinnable in both, so one books folder can look further back than
/// another.
pub const SETTLEMENT_LOOKBACK_DAYS: Spec = whole(
    "settlementLookbackDays",
    0,
    3650,
    settle::DEFAULT_LOOKBACK_DAYS as i64,
);

/// The matcher's tolerance for a short payment, in basis points of the
/// invoice (300 = 3%). Shared as [`SETTLEMENT_LOOKBACK_DAYS`].
pub const SETTLEMENT_TOLERANCE_BPS: Spec = whole(
    "settlementToleranceBps",
    0,
    10_000,
    settle::DEFAULT_TOLERANCE_BPS as i64,
);

/// How many days a payment may come BEFORE its invoice (a payroll draw, then
/// its bill): 0–60. Shared as [`SETTLEMENT_LOOKBACK_DAYS`].
pub const SETTLEMENT_LEAD_DAYS: Spec = whole(
    "settlementLeadDays",
    0,
    60,
    settle::DEFAULT_LEAD_DAYS as i64,
);

/// How payments are matched to invoices when the books don't link them:
/// `links` (`match:` links only), `invoice-tag` (a link, then the invoice
/// number a payment names, then the customer's oldest open invoice) or
/// `fifo` (oldest first only). One setting for Ledgeline, Ledgeline Invoicer
/// and Reporter (whose `[reporter] aging-match` overrides it), pinnable per
/// ledger, so the books read the same in every app.
pub const RECEIVABLE_MATCHING: Spec = Spec {
    key: "receivableMatching",
    kind: Kind::Choice {
        allowed: &["links", "invoice-tag", "fifo"],
        default: "invoice-tag",
    },
};

/// Whether to check GitHub for a newer release on startup:
/// `"ask"` until the user answers the consent dialog. Common to every app,
/// which share [`GLOBAL_FILE`], so one answer covers them all.
/// Never read from [`LEDGER_FILE`] ([`FORBIDDEN_LEDGER_KEYS`]).
pub const CHECK_FOR_UPDATES: Spec = Spec {
    key: "checkForUpdates",
    kind: Kind::Choice {
        allowed: &["ask", "on", "off"],
        default: "ask",
    },
};

/// The release the user chose to skip, or none: that version and
/// older never prompt. Optional short text, re-parsed as semver by its user,
/// which is what [`Kind::FileId`] bounds. Shared and forbidden as
/// [`CHECK_FOR_UPDATES`].
pub const SKIPPED_UPDATE_VERSION: Spec = Spec {
    key: "skippedUpdateVersion",
    kind: Kind::FileId,
};

/// Whether `E` (Reporter's "Edit markdown") opens the user's own text editor
/// instead of the built-in view. Off until asked for. Common to every app
/// through [`GLOBAL_FILE`]; never read from [`LEDGER_FILE`]
/// ([`FORBIDDEN_LEDGER_KEYS`]).
pub const EXTERNAL_EDITOR: Spec = flag("externalEditor", false);

/// The external editor's command line, `neovide {filename} +{linenum}`, or
/// none for `$VISUAL`. Split shell-style and run without a shell by
/// `ledgeline_shell::external_editor`; [`Kind::FileId`] bounds it to short
/// text without control characters. Shared and forbidden as
/// [`EXTERNAL_EDITOR`].
pub const EXTERNAL_EDITOR_COMMAND: Spec = Spec {
    key: "externalEditorCommand",
    kind: Kind::FileId,
};

/// The time tracker's person: the short name written as
/// `person:` and into the tracker file's path; none is a valid answer.
/// Ledgeline Invoicer's, per user.
pub const TIME_PERSON: Spec = Spec {
    key: "time.person",
    kind: Kind::FileId,
};

/// The tracker's pinned slots 1–5, in order, `""` for an empty pin.
/// Account names mean something in one ledger only, so the invoicer's
/// schema keeps them per ledger ([`Schema::per_ledger`]).
pub const TIME_PINNED: Spec = Spec {
    key: "time.pinned",
    kind: Kind::Names { max: 5 },
};

/// Slot 0: the account last chosen through *Other…*. Per ledger, as
/// [`TIME_PINNED`].
pub const TIME_OTHER: Spec = Spec {
    key: "time.other",
    kind: Kind::FileId,
};

/// The tracker's `+`/`−` step, in minutes (default 5).
pub const TIME_STEP: Spec = whole("time.step", 1, 120, 5);

/// How long a timer may run before the long-running guard asks, in minutes
/// (default 4 h). 0 turns the guard off.
pub const TIME_LONG_RUNNING: Spec = whole("time.long-running", 0, 24 * 60, 240);

/// The week strip's target, in hours; 0 is none.
pub const TIME_WEEKLY_TARGET: Spec = whole("time.weekly-target", 0, 168, 0);

/// What a running timer's figure counts, wherever it shows (the Invoicer's
/// lamp and window title, Ledgeline Timer's menu bar): `account`, the running
/// account's time today, so a timer stopped or switched away from picks up
/// where it left off; `day`, everything tracked today; `session`, only the
/// stretch since this start.
pub const TIME_RUNNING_SHOWS: Spec = Spec {
    key: "time.running-shows",
    kind: Kind::Choice {
        allowed: &["account", "day", "session"],
        default: "account",
    },
};

/// The matcher's settings from effective preferences ([`WireUiPrefs::prefs`]):
/// the ledger's pinned value, else the global one, else the default, as
/// [`current`] merged them. A schema without the keys gets the defaults.
#[must_use]
pub fn settle_settings(prefs: &Json) -> settle::SettleSettings {
    let read = |spec: &Spec, default: u32| {
        prefs
            .get(spec.key)
            .and_then(Json::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(default)
    };
    settle::SettleSettings {
        lookback_days: read(&SETTLEMENT_LOOKBACK_DAYS, settle::DEFAULT_LOOKBACK_DAYS),
        tolerance_bps: read(&SETTLEMENT_TOLERANCE_BPS, settle::DEFAULT_TOLERANCE_BPS),
        lead_days: read(&SETTLEMENT_LEAD_DAYS, settle::DEFAULT_LEAD_DAYS),
    }
}

/// [`RECEIVABLE_MATCHING`] from effective preferences ([`WireUiPrefs::prefs`]),
/// as [`settle_settings`] reads its keys: the default for a schema without
/// it, or an unknown value.
#[must_use]
pub fn receivable_matching(prefs: &Json) -> crate::accrual::receivables::Matching {
    prefs
        .get(RECEIVABLE_MATCHING.key)
        .and_then(Json::as_str)
        .and_then(crate::accrual::receivables::Matching::of_name)
        .unwrap_or_default()
}

/// A `true`/`false` key.
#[must_use]
pub const fn flag(key: &'static str, default: bool) -> Spec {
    Spec {
        key,
        kind: Kind::Flag(default),
    }
}

/// A whole-number key in `min..=max`.
#[must_use]
pub const fn whole(key: &'static str, min: i64, max: i64, default: i64) -> Spec {
    Spec {
        key,
        kind: Kind::Whole { min, max, default },
    }
}

/// A checked preference value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefValue {
    Flag(bool),
    Text(String),
    Whole(i64),
    FileId(Option<String>),
    Tickers(Vec<String>),
    Filters(Vec<String>),
    Names(Vec<String>),
    Favourites(Vec<Favourite>),
    CommodityView(CommodityView),
}

/// One [`Kind::Favourites`] entry: a tracker or money pair by account, or
/// an entry template by name ([`Favourite::template`]; its account is
/// empty).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Favourite {
    /// The account: a tracker's, or the one a money entry goes to; empty for
    /// a template.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// The commodity a bare number is in, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commodity: Option<String>,
    /// For a money pair, the account paying.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// An entry template's name: the `template:` tag's value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The journal it is in, relative to the folder: the same account may be
    /// in several. One saved before there was this has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal: Option<String>,
}

/// The longest [`Favourite::commodity`] kept.
const MAX_COMMODITY_BYTES: usize = 64;

impl Favourite {
    /// A favourite from its parts, checked: a non-empty account, a short
    /// commodity, every part trimmed and free of control characters; an
    /// empty commodity or `from` is none.
    ///
    /// # Errors
    /// Why a part is refused.
    pub fn new(
        account: &str,
        commodity: Option<&str>,
        from: Option<&str>,
    ) -> Result<Self, &'static str> {
        let account = check_name(account)?;
        if account.is_empty() {
            return Err("has an entry with no account");
        }
        let optional = |text: Option<&str>| -> Result<Option<String>, &'static str> {
            Ok(match text.map(check_name).transpose()? {
                Some(t) if t.is_empty() => None,
                other => other,
            })
        };
        let commodity = optional(commodity)?;
        if commodity
            .as_ref()
            .is_some_and(|c| c.len() > MAX_COMMODITY_BYTES)
        {
            return Err("has a commodity that is too long");
        }
        Ok(Self {
            account,
            commodity,
            from: optional(from)?,
            template: None,
            journal: None,
        })
    }

    /// The same favourite in `journal`: trimmed, free of control characters;
    /// an empty one is none.
    ///
    /// # Errors
    /// Why the journal is refused.
    pub fn in_journal(self, journal: Option<&str>) -> Result<Self, &'static str> {
        let journal = given(journal).map(check_name).transpose()?;
        Ok(Self { journal, ..self })
    }

    /// An entry template's favourite, by name: trimmed, non-empty, free of
    /// control characters, bounded.
    ///
    /// # Errors
    /// Why the name is refused.
    pub fn template(name: &str) -> Result<Self, &'static str> {
        let name = check_name(name)?;
        if name.is_empty() {
            return Err("has a template with no name");
        }
        Ok(Self {
            account: String::new(),
            commodity: None,
            from: None,
            template: Some(name),
            journal: None,
        })
    }

    /// A favourite from a file's or a patch's members: a template when
    /// `template` is given (and nothing else is), else an account's.
    fn from_parts(
        account: Option<&str>,
        commodity: Option<&str>,
        from: Option<&str>,
        template: Option<&str>,
        journal: Option<&str>,
    ) -> Result<Self, &'static str> {
        // An empty member is no member (a client may send `account: ""`).
        match (
            given(template),
            given(account),
            given(commodity).or(given(from)).or(given(journal)),
        ) {
            (Some(name), None, None) => Self::template(name),
            (Some(_), ..) => Err("has a template entry with other members"),
            (None, Some(account), _) => Self::new(account, commodity, from)?.in_journal(journal),
            (None, None, ..) => Err("has an entry with no account"),
        }
    }

    fn to_json(&self) -> Json {
        serde_json::to_value(self).unwrap_or(Json::Null)
    }

    fn to_toml(&self) -> toml_edit::Value {
        let mut table = InlineTable::new();
        if let Some(template) = &self.template {
            table.insert("template", template.as_str().into());
            return toml_edit::Value::InlineTable(table);
        }
        table.insert("account", self.account.as_str().into());
        if let Some(from) = &self.from {
            table.insert("from", from.as_str().into());
        }
        if let Some(commodity) = &self.commodity {
            table.insert("commodity", commodity.as_str().into());
        }
        if let Some(journal) = &self.journal {
            table.insert("journal", journal.as_str().into());
        }
        toml_edit::Value::InlineTable(table)
    }
}

/// `text` unless it is empty or blank: an empty member is no member.
fn given(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.trim().is_empty())
}

/// `favourites` once each, in first-seen order.
fn dedupe_favourites(favourites: Vec<Favourite>) -> Vec<Favourite> {
    favourites.into_iter().fold(Vec::new(), |mut kept, f| {
        if !kept.contains(&f) {
            kept.push(f);
        }
        kept
    })
}

/// One [`Kind::CommodityView`] value. The default shows every commodity as
/// recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommodityView {
    /// The commodity amounts are converted to; none shows them as recorded.
    pub show_in: Option<String>,
    /// As recorded because the user said so. Without it, a view with no
    /// `show_in` and nothing else set is one nobody chose for, which some
    /// views open in the books' main money. Never set beside a `show_in`.
    pub as_recorded: bool,
    /// Value amounts at their cost before any conversion.
    pub at_cost: bool,
    /// The commodities included.
    pub include: CommodityFilter,
}

/// The commodities a [`CommodityView`] includes: only those named, or all
/// but those named. `""` names the bare-number commodity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommodityFilter {
    Only(Vec<String>),
    Except(Vec<String>),
}

impl Default for CommodityFilter {
    fn default() -> Self {
        Self::Except(Vec::new())
    }
}

impl CommodityFilter {
    /// The member's wire and file name, and its list.
    fn parts(&self) -> (&'static str, &[String]) {
        match self {
            Self::Only(names) => ("only", names),
            Self::Except(names) => ("except", names),
        }
    }
}

/// The most commodities a [`CommodityView`] list keeps.
const MAX_VIEW_COMMODITIES: usize = 64;

/// What a malformed [`CommodityView`] is told.
const BAD_COMMODITY_VIEW: &str =
    "must be a table of showIn (or asRecorded), atCost and only or except";

/// A commodity name as a [`CommodityView`] keeps it: as written (`""` is the
/// bare-number commodity), short, with no control characters.
fn check_commodity(name: &str) -> Result<String, &'static str> {
    if name.len() > MAX_COMMODITY_BYTES {
        return Err("has a commodity that is too long");
    }
    if name.chars().any(char::is_control) {
        return Err("has a commodity with control characters");
    }
    Ok(name.to_string())
}

/// A [`CommodityView::show_in`]: any commodity, `""` (bare numbers) too. A
/// price can take amounts into bare numbers (`P $ 1.35`), so the reports
/// offer it; only `null` (no key in a file) converts nothing.
fn check_show_in(name: &str) -> Result<Option<String>, &'static str> {
    check_commodity(name).map(Some)
}

/// The view from its parts: `only` when it names something, else `except`,
/// and a `show_in` over `as_recorded`.
fn commodity_view(
    show_in: Option<String>,
    as_recorded: bool,
    at_cost: bool,
    only: Vec<String>,
    except: Vec<String>,
) -> CommodityView {
    let include = if only.is_empty() {
        CommodityFilter::Except(except)
    } else {
        CommodityFilter::Only(only)
    };
    CommodityView {
        as_recorded: as_recorded && show_in.is_none(),
        show_in,
        at_cost,
        include,
    }
}

/// A [`CommodityView`] from a hand-edited file: unusable names are dropped,
/// a list past the cap is cut, and `only` wins over `except`, each with a
/// note. A wrong type for a member makes the whole value unusable.
fn commodity_view_toml(
    table: &InlineTable,
) -> Result<(PrefValue, Option<&'static str>), &'static str> {
    let show_in = match table.get("showIn") {
        None => None,
        Some(value) => check_show_in(value.as_str().ok_or(BAD_COMMODITY_VIEW)?)?,
    };
    let flag = |key: &str| match table.get(key) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or(BAD_COMMODITY_VIEW),
    };
    let (at_cost, as_recorded) = (flag("atCost")?, flag("asRecorded")?);
    let mut note = None;
    let mut list = |key: &str| -> Result<Vec<String>, &'static str> {
        let Some(value) = table.get(key) else {
            return Ok(Vec::new());
        };
        let entries = value.as_array().ok_or(BAD_COMMODITY_VIEW)?;
        let names: Vec<String> = entries
            .iter()
            .filter_map(|entry| entry.as_str().and_then(|name| check_commodity(name).ok()))
            .collect();
        let kept = dedupe(names.iter().map(String::as_str));
        if kept.len() > MAX_VIEW_COMMODITIES {
            note = Some("has too many commodities; only the first 64 are used");
        } else if names.len() < entries.len() {
            note = Some("has commodities that are not names; they are ignored");
        }
        Ok(kept.into_iter().take(MAX_VIEW_COMMODITIES).collect())
    };
    let (only, except) = (list("only")?, list("except")?);
    if !only.is_empty() && !except.is_empty() {
        note = Some("has both only and except; only is used");
    }
    Ok((
        PrefValue::CommodityView(commodity_view(show_in, as_recorded, at_cost, only, except)),
        note,
    ))
}

/// A [`CommodityView`] from a patch: `{"showIn": …, "atCost": …, "only": […]}`
/// or the same with `except`, nothing else. `showIn` may be `null`, and then
/// `asRecorded` may be `true`; `only` must name something.
fn commodity_view_json(value: &Json) -> Result<CommodityView, &'static str> {
    let object = value.as_object().ok_or(BAD_COMMODITY_VIEW)?;
    if object.keys().any(|k| {
        !matches!(
            k.as_str(),
            "showIn" | "asRecorded" | "atCost" | "only" | "except"
        )
    }) {
        return Err(BAD_COMMODITY_VIEW);
    }
    let show_in = match object.get("showIn") {
        None | Some(Json::Null) => None,
        Some(Json::String(name)) => check_show_in(name)?,
        Some(_) => return Err(BAD_COMMODITY_VIEW),
    };
    let as_recorded = match object.get("asRecorded") {
        None => false,
        Some(Json::Bool(said)) if show_in.is_none() || !said => *said,
        Some(_) => return Err(BAD_COMMODITY_VIEW),
    };
    let at_cost = object
        .get("atCost")
        .and_then(Json::as_bool)
        .ok_or(BAD_COMMODITY_VIEW)?;
    let list = |key: &str| -> Result<Option<Vec<String>>, &'static str> {
        object
            .get(key)
            .map(|entries| {
                let names = entries
                    .as_array()
                    .ok_or(BAD_COMMODITY_VIEW)?
                    .iter()
                    .map(|entry| {
                        entry
                            .as_str()
                            .ok_or(BAD_COMMODITY_VIEW)
                            .and_then(check_commodity)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let kept = dedupe(names.iter().map(String::as_str));
                if kept.len() > MAX_VIEW_COMMODITIES {
                    return Err("has too many commodities");
                }
                Ok(kept)
            })
            .transpose()
    };
    let include = match (list("only")?, list("except")?) {
        (Some(only), None) if !only.is_empty() => CommodityFilter::Only(only),
        (Some(_), None) => return Err("must name at least one commodity in only"),
        (None, Some(except)) => CommodityFilter::Except(except),
        _ => return Err("must have exactly one of only and except"),
    };
    Ok(CommodityView {
        show_in,
        as_recorded,
        at_cost,
        include,
    })
}

impl CommodityView {
    fn to_json(&self) -> Json {
        let (key, names) = self.include.parts();
        let mut object = Map::new();
        object.insert(
            "showIn".to_string(),
            self.show_in.clone().map_or(Json::Null, Json::String),
        );
        if self.as_recorded {
            object.insert("asRecorded".to_string(), Json::Bool(true));
        }
        object.insert("atCost".to_string(), Json::Bool(self.at_cost));
        object.insert(key.to_string(), Json::from(names.to_vec()));
        Json::Object(object)
    }

    fn to_toml(&self) -> toml_edit::Value {
        let (key, names) = self.include.parts();
        let mut table = InlineTable::new();
        if let Some(show_in) = &self.show_in {
            table.insert("showIn", show_in.as_str().into());
        }
        if self.as_recorded {
            table.insert("asRecorded", true.into());
        }
        table.insert("atCost", self.at_cost.into());
        table.insert(
            key,
            toml_edit::Value::Array(names.iter().map(String::as_str).collect()),
        );
        toml_edit::Value::InlineTable(table)
    }
}

/// The most entries a [`Kind::Filters`] list keeps, and the longest entry.
const MAX_FILTERS: usize = 32;
const MAX_FILTER_CHARS: usize = 64;

/// A filter as [`Kind::Filters`] keeps it: trimmed, non-empty, short, with no
/// control characters.
fn clean_filter(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    (!trimmed.is_empty()
        && trimmed.chars().count() <= MAX_FILTER_CHARS
        && !trimmed.chars().any(char::is_control))
    .then_some(trimmed)
}

/// A complete or partial set of values, by [`Spec::key`].
pub type Values = BTreeMap<&'static str, PrefValue>;

impl Kind {
    fn default_value(self) -> PrefValue {
        match self {
            Self::Flag(default) => PrefValue::Flag(default),
            Self::Choice { default, .. } => PrefValue::Text(default.to_string()),
            Self::Whole { default, .. } => PrefValue::Whole(default),
            Self::FileId => PrefValue::FileId(None),
            Self::RelDir { default } => PrefValue::Text(default.to_string()),
            Self::Tickers => PrefValue::Tickers(Vec::new()),
            Self::Filters { default } => {
                PrefValue::Filters(default.iter().map(ToString::to_string).collect())
            }
            Self::Names { .. } => PrefValue::Names(Vec::new()),
            Self::Favourites { .. } => PrefValue::Favourites(Vec::new()),
            Self::CommodityView => PrefValue::CommodityView(CommodityView::default()),
        }
    }

    /// A value read from a FILE: lenient where leniency loses nothing (a
    /// number is clamped, a bad ticker dropped), with a note saying so. `Err`
    /// is why the whole key is unusable.
    fn check_toml(self, item: &Item) -> Result<(PrefValue, Option<&'static str>), &'static str> {
        let value = item
            .as_value()
            .ok_or("must be a single value, not a table")?;
        match self {
            Self::Flag(_) => value
                .as_bool()
                .map(|flag| (PrefValue::Flag(flag), None))
                .ok_or("must be true or false"),
            Self::Choice { allowed, .. } => value
                .as_str()
                .filter(|choice| allowed.contains(choice))
                .map(|choice| (PrefValue::Text(choice.to_string()), None))
                .ok_or("is not one of the accepted values"),
            Self::Whole { min, max, .. } => {
                let number = value
                    .as_integer()
                    .or_else(|| value.as_float().and_then(round_finite))
                    .ok_or("must be a whole number")?;
                let clamped = number.clamp(min, max);
                let note = (clamped != number).then_some("was out of range and has been clamped");
                Ok((PrefValue::Whole(clamped), note))
            }
            Self::FileId => {
                let text = value.as_str().ok_or("must be a string")?;
                check_file_id(text).map(|id| (PrefValue::FileId(id), None))
            }
            Self::RelDir { .. } => {
                let text = value.as_str().ok_or("must be a string")?;
                check_optional_rel_dir(text).map(|dir| (PrefValue::Text(dir), None))
            }
            Self::Tickers => {
                let entries = value.as_array().ok_or("must be a list of ticker symbols")?;
                let tickers = entries
                    .iter()
                    .filter_map(toml_edit::Value::as_str)
                    .filter(|symbol| is_ticker(symbol));
                let kept = dedupe(tickers);
                let note = if kept.len() > MAX_BENCHMARKS {
                    Some("has too many entries; only the first 32 are used")
                } else if kept.len() < entries.len() {
                    Some("has entries that are not ticker symbols; they are ignored")
                } else {
                    None
                };
                let kept = kept.into_iter().take(MAX_BENCHMARKS).collect();
                Ok((PrefValue::Tickers(kept), note))
            }
            Self::Filters { .. } => {
                let entries = value.as_array().ok_or("must be a list of names")?;
                let kept = dedupe(
                    entries
                        .iter()
                        .filter_map(toml_edit::Value::as_str)
                        .filter_map(clean_filter),
                );
                let note = if kept.len() > MAX_FILTERS {
                    Some("has too many entries; only the first 32 are used")
                } else if kept.len() < entries.len() {
                    Some("has entries that are blank, too long or repeated; they are ignored")
                } else {
                    None
                };
                Ok((
                    PrefValue::Filters(kept.into_iter().take(MAX_FILTERS).collect()),
                    note,
                ))
            }
            Self::Names { max } => {
                let entries = value.as_array().ok_or("must be a list of names")?;
                let names: Vec<String> = entries
                    .iter()
                    .filter_map(toml_edit::Value::as_str)
                    .map(|name| check_name(name).unwrap_or_default())
                    .collect();
                let note = if names.len() > max {
                    Some("has too many entries; only the first ones are used")
                } else if names.len() < entries.len() {
                    Some("has entries that are not names; they are ignored")
                } else {
                    None
                };
                Ok((
                    PrefValue::Names(names.into_iter().take(max).collect()),
                    note,
                ))
            }
            Self::Favourites { max } => {
                let entries = value.as_array().ok_or("must be a list of favourites")?;
                let read: Vec<Favourite> = entries
                    .iter()
                    .filter_map(|entry| {
                        let table = entry.as_inline_table()?;
                        let text = |key: &str| table.get(key).and_then(toml_edit::Value::as_str);
                        Favourite::from_parts(
                            text("account"),
                            text("commodity"),
                            text("from"),
                            text("template"),
                            text("journal"),
                        )
                        .ok()
                    })
                    .collect();
                let kept = dedupe_favourites(read);
                let note = if kept.len() > max {
                    Some("has too many entries; only the first ones are used")
                } else if kept.len() < entries.len() {
                    Some("has entries that are not favourites; they are ignored")
                } else {
                    None
                };
                Ok((
                    PrefValue::Favourites(kept.into_iter().take(max).collect()),
                    note,
                ))
            }
            Self::CommodityView => {
                commodity_view_toml(value.as_inline_table().ok_or(BAD_COMMODITY_VIEW)?)
            }
        }
    }

    /// A value from a PATCH body: strict, because it comes from our own client
    /// and a value it should never send is a bug worth a `400`.
    fn check_json(self, value: &Json) -> Result<PrefValue, &'static str> {
        match self {
            Self::Flag(_) => value
                .as_bool()
                .map(PrefValue::Flag)
                .ok_or("must be true or false"),
            Self::Choice { allowed, .. } => value
                .as_str()
                .filter(|choice| allowed.contains(choice))
                .map(|choice| PrefValue::Text(choice.to_string()))
                .ok_or("is not one of the accepted values"),
            Self::Whole { min, max, .. } => value
                .as_i64()
                .filter(|number| (min..=max).contains(number))
                .map(PrefValue::Whole)
                .ok_or("must be a whole number within its range"),
            Self::RelDir { .. } => value
                .as_str()
                .ok_or("must be a folder inside the journal's folder")
                .and_then(check_optional_rel_dir)
                .map(PrefValue::Text),
            Self::FileId => match value {
                Json::Null => Ok(PrefValue::FileId(None)),
                Json::String(text) => check_file_id(text).map(PrefValue::FileId),
                _ => Err("must be a string or null"),
            },
            Self::Tickers => {
                let entries = value.as_array().ok_or("must be a list of ticker symbols")?;
                let symbols = entries
                    .iter()
                    .map(|entry| entry.as_str().filter(|symbol| is_ticker(symbol)))
                    .collect::<Option<Vec<&str>>>()
                    .ok_or("must be a list of ticker symbols")?;
                let kept = dedupe(symbols.into_iter());
                if kept.len() > MAX_BENCHMARKS {
                    return Err("has too many entries");
                }
                Ok(PrefValue::Tickers(kept))
            }
            Self::Filters { .. } => {
                let entries = value.as_array().ok_or("must be a list of names")?;
                let names = entries
                    .iter()
                    .map(|entry| entry.as_str().and_then(clean_filter))
                    .collect::<Option<Vec<&str>>>()
                    .ok_or("must be a list of short, non-blank names")?;
                let kept = dedupe(names.into_iter());
                if kept.len() > MAX_FILTERS {
                    return Err("has too many entries");
                }
                Ok(PrefValue::Filters(kept))
            }
            Self::Names { max } => {
                let entries = value.as_array().ok_or("must be a list of names")?;
                if entries.len() > max {
                    return Err("has too many entries");
                }
                entries
                    .iter()
                    .map(|entry| entry.as_str().ok_or("must be a list of names"))
                    .map(|name| name.and_then(check_name))
                    .collect::<Result<Vec<_>, _>>()
                    .map(PrefValue::Names)
            }
            Self::Favourites { max } => {
                let entries = value.as_array().ok_or("must be a list of favourites")?;
                let read = entries
                    .iter()
                    .map(favourite_json)
                    .collect::<Result<Vec<_>, _>>()?;
                let kept = dedupe_favourites(read);
                if kept.len() > max {
                    return Err("has too many entries");
                }
                Ok(PrefValue::Favourites(kept))
            }
            Self::CommodityView => commodity_view_json(value).map(PrefValue::CommodityView),
        }
    }
}

/// One favourite from a patch: `{"account": …, "commodity"?: …, "from"?: …,
/// "journal"?: …}` or `{"template": …}` (a member may be `null`), nothing else.
fn favourite_json(value: &Json) -> Result<Favourite, &'static str> {
    const BAD: &str = "must be a list of {account, commodity, from, journal} or {template} objects";
    let object = value.as_object().ok_or(BAD)?;
    const MEMBERS: [&str; 5] = ["account", "commodity", "from", "template", "journal"];
    if object.keys().any(|k| !MEMBERS.contains(&k.as_str())) {
        return Err(BAD);
    }
    let text = |key: &str| -> Result<Option<&str>, &'static str> {
        match object.get(key) {
            None | Some(Json::Null) => Ok(None),
            Some(Json::String(text)) => Ok(Some(text)),
            Some(_) => Err(BAD),
        }
    };
    Favourite::from_parts(
        text("account")?,
        text("commodity")?,
        text("from")?,
        text("template")?,
        text("journal")?,
    )
    .map_err(|why| {
        if why == "has an entry with no account" {
            BAD
        } else {
            why
        }
    })
}

/// `value` rounded to a whole number, when it is a finite float in range.
fn round_finite(value: f64) -> Option<i64> {
    // `as` saturates, and the clamp that follows bounds it anyway; the
    // `is_finite` check is what keeps NaN from saturating to 0.
    #[allow(clippy::cast_possible_truncation)]
    value.is_finite().then(|| value.round() as i64)
}

/// A scenario file id as kept: `""` is none; anything long or carrying a
/// control character is refused.
fn check_file_id(text: &str) -> Result<Option<String>, &'static str> {
    if text.len() > MAX_FILE_ID_BYTES {
        return Err("is too long");
    }
    if text.chars().any(char::is_control) {
        return Err("contains control characters");
    }
    Ok((!text.is_empty()).then(|| text.to_string()))
}

/// The longest [`Kind::Names`] entry kept.
const MAX_NAME_BYTES: usize = 256;

/// One [`Kind::Names`] entry, trimmed (`""` is an empty place).
fn check_name(text: &str) -> Result<String, &'static str> {
    let trimmed = text.trim();
    if trimmed.len() > MAX_NAME_BYTES {
        return Err("has an entry that is too long");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("has an entry with control characters");
    }
    Ok(trimmed.to_string())
}

/// [`check_rel_dir`], or `""` (blank) for "no folder": an optional
/// [`Kind::RelDir`].
///
/// # Errors
/// Why `text` is neither blank nor a folder inside the journal's folder.
pub fn check_optional_rel_dir(text: &str) -> Result<String, &'static str> {
    if text.trim().is_empty() {
        Ok(String::new())
    } else {
        check_rel_dir(text)
    }
}

/// A folder relative to the journal's folder, as [`Kind::RelDir`] accepts
/// it, with a trailing `/` dropped.
///
/// # Errors
/// Why `text` is not such a folder.
pub fn check_rel_dir(text: &str) -> Result<String, &'static str> {
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > MAX_REL_DIR_BYTES {
        return Err("must be a folder inside the journal's folder");
    }
    if trimmed.starts_with('/') || trimmed.contains('\\') || trimmed.contains(':') {
        return Err("must be relative to the journal's folder");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("contains control characters");
    }
    if trimmed
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err("may not contain empty, `.` or `..` parts");
    }
    Ok(trimmed.to_string())
}

/// A benchmark symbol as `settings.svelte.ts`'s `TICKER` accepts it:
/// `^[A-Z0-9.^=-]{1,12}$`.
fn is_ticker(symbol: &str) -> bool {
    (1..=12).contains(&symbol.len())
        && symbol
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || ".^=-".contains(c))
}

/// `symbols` once each, in first-seen order.
fn dedupe<'a>(symbols: impl Iterator<Item = &'a str>) -> Vec<String> {
    symbols.fold(Vec::new(), |mut kept, symbol| {
        if !kept.iter().any(|seen| seen == symbol) {
            kept.push(symbol.to_string());
        }
        kept
    })
}

impl PrefValue {
    fn to_json(&self) -> Json {
        match self {
            Self::Flag(flag) => Json::Bool(*flag),
            Self::Text(text) => Json::String(text.clone()),
            Self::Whole(number) => Json::from(*number),
            Self::FileId(id) => id.clone().map_or(Json::Null, Json::String),
            Self::Tickers(symbols) | Self::Filters(symbols) | Self::Names(symbols) => {
                Json::from(symbols.clone())
            }
            Self::Favourites(favourites) => {
                Json::Array(favourites.iter().map(Favourite::to_json).collect())
            }
            Self::CommodityView(view) => view.to_json(),
        }
    }

    fn to_toml(&self) -> toml_edit::Value {
        match self {
            Self::Flag(flag) => toml_edit::Value::from(*flag),
            Self::Text(text) => toml_edit::Value::from(text.as_str()),
            Self::Whole(number) => toml_edit::Value::from(*number),
            // TOML has no null: none is the empty string, which reads back as
            // none ([`check_file_id`]) and still overrides a global value.
            Self::FileId(id) => toml_edit::Value::from(id.as_deref().unwrap_or_default()),
            Self::Tickers(symbols) | Self::Filters(symbols) | Self::Names(symbols) => {
                toml_edit::Value::Array(symbols.iter().map(String::as_str).collect())
            }
            Self::Favourites(favourites) => {
                toml_edit::Value::Array(favourites.iter().map(Favourite::to_toml).collect())
            }
            Self::CommodityView(view) => view.to_toml(),
        }
    }
}

// ---------------------------------------------------------------------------
// Layers
// ---------------------------------------------------------------------------

/// Something in a settings file that was not used as written. Fixed phrases
/// only: no value from the file and no path is echoed back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// [`LEDGER_FILE`] or [`GLOBAL_FILE`].
    pub file: &'static str,
    /// The key as written in that file (`ui.matchWindow`), or `None` for the
    /// whole file.
    pub key: Option<String>,
    pub message: &'static str,
}

impl Issue {
    fn file(file: &'static str, message: &'static str) -> Self {
        Self {
            file,
            key: None,
            message,
        }
    }

    fn key(file: &'static str, key: String, message: &'static str) -> Self {
        Self {
            file,
            key: Some(key),
            message,
        }
    }
}

/// The usable values one file holds, and what it held that was not usable.
#[derive(Debug, Default)]
struct Layer {
    values: Values,
    issues: Vec<Issue>,
}

/// The item at a (possibly dotted) spec key in `table`.
fn lookup<'a>(table: &'a dyn TableLike, key: &str) -> Option<&'a Item> {
    match key.split_once('.') {
        Some((group, leaf)) => table.get(group)?.as_table_like()?.get(leaf),
        None => table.get(key),
    }
}

/// Every spec'd key in `table`, checked. `prefix` is how the file spells the
/// table's path (`"ui."` in [`LEDGER_FILE`]), for the issues.
fn read_layer(schema: &Schema, table: &dyn TableLike, file: &'static str, prefix: &str) -> Layer {
    let mut layer = Layer::default();
    // A group spelled as a scalar (`columns = true`) has no members to read;
    // say so once, rather than once per member.
    let mut groups: Vec<&str> = schema
        .specs
        .iter()
        .filter_map(|spec| spec.key.split_once('.').map(|(group, _)| group))
        .collect();
    groups.dedup();
    for group in groups {
        if table
            .get(group)
            .is_some_and(|item| item.as_table_like().is_none())
        {
            layer.issues.push(Issue::key(
                file,
                format!("{prefix}{group}"),
                "must be a table",
            ));
        }
    }
    for spec in schema.specs {
        let Some(item) = lookup(table, spec.key) else {
            continue;
        };
        match spec.kind.check_toml(item) {
            Ok((value, note)) => {
                layer.values.insert(spec.key, value);
                if let Some(note) = note {
                    layer
                        .issues
                        .push(Issue::key(file, format!("{prefix}{}", spec.key), note));
                }
            }
            Err(reason) => {
                layer
                    .issues
                    .push(Issue::key(file, format!("{prefix}{}", spec.key), reason))
            }
        }
    }
    layer
}

/// The `[ledgers."<ledger>"]` sub-tables of a global document, the one to
/// believe first: `ledger`'s own, then any an earlier version kept under
/// another spelling ([`is_ledger_key`]). Those are read and never written, so
/// an older app beside this one still finds its settings.
pub fn ledger_tables<'a>(
    document: &'a DocumentMut,
    ledger: &'a str,
) -> impl Iterator<Item = &'a dyn TableLike> {
    let ledgers = document.get(LEDGERS_TABLE).and_then(Item::as_table_like);
    let own = ledgers.and_then(|all| all.get(ledger));
    let earlier = ledgers
        .into_iter()
        .flat_map(|all| all.iter())
        .filter(move |(key, _)| *key != ledger && is_ledger_key(key, ledger))
        .map(|(_, item)| item);
    own.into_iter()
        .chain(earlier)
        .filter_map(Item::as_table_like)
}

/// A parsed [`GLOBAL_FILE`]'s values for `ledger`: the shared keys from the
/// top level, and the [`Schema::per_ledger`] keys from that ledger's sub-tables
/// only. With no ledger open, no per-ledger key has a value.
fn global_values(schema: &Schema, document: &DocumentMut, ledger: Option<&str>) -> Layer {
    let per_ledger = |key: &str| schema.is_per_ledger(key);
    let mut layer = read_layer(schema, document.as_table(), GLOBAL_FILE, "");
    layer.values.retain(|key, _| !per_ledger(key));
    layer
        .issues
        .retain(|issue| issue.key.as_deref().is_none_or(|key| !per_ledger(key)));
    for table in ledger
        .into_iter()
        .flat_map(|ledger| ledger_tables(document, ledger))
    {
        // Only the per-ledger keys count here; anything else a person wrote
        // in the sub-table is ignored quietly, like any unknown key.
        let mine = read_layer(schema, table, GLOBAL_FILE, LEDGER_KEY_PREFIX);
        for (key, value) in mine.values.into_iter().filter(|(key, _)| per_ledger(key)) {
            layer.values.entry(key).or_insert(value);
        }
        layer.issues.extend(mine.issues.into_iter().filter(|issue| {
            issue
                .key
                .as_deref()
                .and_then(|key| key.strip_prefix(LEDGER_KEY_PREFIX))
                .is_some_and(per_ledger)
        }));
    }
    layer
}

/// `ui-prefs.toml` from the config directory, or an empty layer; `ledger`
/// selects the [`Schema::per_ledger`] values ([`global_values`]).
///
/// Read with the ordinary, symlink-following open: it is the user's own
/// config, and dotfile managers (home-manager, stow) deliver it as a symlink.
fn global_layer(schema: &Schema, path: Option<&Path>, ledger: Option<&str>) -> Layer {
    let Some(path) = path else {
        return Layer::default();
    };
    match read_global(path) {
        Ok(None) => Layer::default(),
        Ok(Some(text)) => match text.parse::<DocumentMut>() {
            Ok(document) => global_values(schema, &document, ledger),
            Err(_) => Layer {
                values: Values::new(),
                issues: vec![Issue::file(
                    GLOBAL_FILE,
                    "is not valid TOML and was ignored",
                )],
            },
        },
        Err(reason) => Layer {
            values: Values::new(),
            issues: vec![Issue::file(GLOBAL_FILE, reason)],
        },
    }
}

/// The text of the global file, `None` when there is none.
fn read_global(path: &Path) -> Result<Option<String>, &'static str> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("could not be read and was ignored"),
    };
    // Checked before opening: a FIFO would block the open.
    if !meta.is_file() {
        return Err("is not a regular file and was ignored");
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text))
        .map_err(|_| "could not be read as UTF-8 text and was ignored")?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err("is larger than 64 KiB and was ignored");
    }
    Ok(Some(text))
}

/// Read [`LEDGER_FILE`] the way an untrusted file is read: capped, and never
/// through a symlink ([`ledger_file::read`], shared with the `[books]` table).
fn read_ledger(vault: &dyn Vault, path: &VaultPath) -> LedgerFile {
    ledger_file::read(vault, path)
}

/// The `[ui]` values of a parsed ledger file.
fn ledger_layer(schema: &Schema, document: &DocumentMut) -> Layer {
    let mut layer = match document.get(UI_TABLE) {
        None => Layer::default(),
        Some(item) => match item.as_table_like() {
            Some(table) => read_layer(schema, table, LEDGER_FILE, "ui."),
            None => Layer {
                values: Values::new(),
                issues: vec![Issue::key(
                    LEDGER_FILE,
                    UI_TABLE.to_string(),
                    "must be a table",
                )],
            },
        },
    };
    // A forbidden key the schema also names is read like any other; drop it
    // (and any complaint about its value) so the issue below is the only word.
    layer
        .values
        .retain(|key, _| !FORBIDDEN_LEDGER_KEYS.contains(key));
    layer.issues.retain(|issue| {
        issue
            .key
            .as_deref()
            .and_then(|key| key.strip_prefix("ui."))
            .is_none_or(|key| !FORBIDDEN_LEDGER_KEYS.contains(&key))
    });
    let ui = document.get(UI_TABLE).and_then(Item::as_table_like);
    for key in FORBIDDEN_LEDGER_KEYS {
        // `lookup`, so a group member (`timer.books`) is found under its
        // group's table as well.
        let (at_root, in_ui) = (
            lookup(document.as_table(), key).is_some(),
            ui.is_some_and(|table| lookup(table, key).is_some()),
        );
        let spellings = [(at_root, (*key).to_string()), (in_ui, format!("ui.{key}"))];
        for (present, spelled) in spellings {
            if present {
                layer.issues.push(Issue::key(
                    LEDGER_FILE,
                    spelled,
                    "is never read from ledgeline.toml, which travels with the ledger; it was ignored",
                ));
            }
        }
    }
    layer
}

/// Whether a ledger file's `[ui]` table sets `key` (a spec key, dotted for a
/// group member) to a value — the test that routes a save of `key` to that
/// file. A value counts even when it is unusable: the person put the key
/// there, so a save replaces it with a good one. A table where a value belongs
/// does not count, so the save goes to the global file and nothing a person
/// wrote is overwritten.
fn ledger_sets(document: &DocumentMut, key: &str) -> bool {
    !FORBIDDEN_LEDGER_KEYS.contains(&key)
        && document
            .get(UI_TABLE)
            .and_then(Item::as_table_like)
            .and_then(|ui| lookup(ui, key))
            .is_some_and(Item::is_value)
}

/// The spec keys a ledger file's `[ui]` table sets ([`ledger_sets`]), in spec
/// order.
fn local_keys(schema: &Schema, document: &DocumentMut) -> Vec<&'static str> {
    schema
        .specs
        .iter()
        .map(|spec| spec.key)
        .filter(|key| ledger_sets(document, key))
        .collect()
}

/// Every key's value from the first layer that has one, else its default.
fn merge(schema: &Schema, layers: &[&Values]) -> Values {
    schema
        .specs
        .iter()
        .map(|spec| {
            let value = layers
                .iter()
                .find_map(|layer| layer.get(spec.key))
                .cloned()
                .unwrap_or_else(|| spec.kind.default_value());
            (spec.key, value)
        })
        .collect()
}

/// `values` as the wire's `prefs` object, groups nested.
fn prefs_json(values: &Values) -> Json {
    let mut root = Map::new();
    for (key, value) in values {
        match key.split_once('.') {
            Some((group, leaf)) => {
                if let Json::Object(members) = root
                    .entry(group)
                    .or_insert_with(|| Json::Object(Map::new()))
                {
                    members.insert(leaf.to_string(), value.to_json());
                }
            }
            None => {
                root.insert((*key).to_string(), value.to_json());
            }
        }
    }
    Json::Object(root)
}

// ---------------------------------------------------------------------------
// Patches
// ---------------------------------------------------------------------------

/// A partial update: the keys a `PATCH /api/ui-prefs` body names, checked.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Patch {
    values: Values,
}

impl Patch {
    /// Check a `PATCH` body against `schema`: an object of wire keys
    /// (`columns` an object of its members), every key known and every value
    /// valid.
    ///
    /// # Errors
    /// [`UiPrefsError::BadRequest`] naming the first unknown key or bad value.
    pub fn from_json(schema: &Schema, body: &Json) -> Result<Self, UiPrefsError> {
        let object = body.as_object().ok_or_else(|| {
            UiPrefsError::BadRequest("a UI preferences patch must be a JSON object".to_string())
        })?;
        let mut values = Values::new();
        for (key, value) in object {
            let is_group = schema.specs.iter().any(|spec| {
                spec.key
                    .split_once('.')
                    .is_some_and(|(group, _)| group == key)
            });
            if is_group {
                let members = value.as_object().ok_or_else(|| {
                    UiPrefsError::BadRequest(format!("UI preference {key} must be an object"))
                })?;
                for (leaf, member) in members {
                    let spec = schema
                        .spec(&format!("{key}.{leaf}"))
                        .ok_or_else(|| unknown_key(leaf))?;
                    values.insert(spec.key, checked(spec, member)?);
                }
            } else {
                let spec = schema
                    .spec(key)
                    .filter(|spec| !spec.key.contains('.'))
                    .ok_or_else(|| unknown_key(key))?;
                values.insert(spec.key, checked(spec, value)?);
            }
        }
        Ok(Self { values })
    }
}

fn checked(spec: &Spec, value: &Json) -> Result<PrefValue, UiPrefsError> {
    spec.kind
        .check_json(value)
        .map_err(|reason| UiPrefsError::BadRequest(format!("UI preference {} {reason}", spec.key)))
}

/// The `400` for a key no spec names. The key is echoed only when it is short
/// and plainly a key, since it is client-supplied text.
fn unknown_key(key: &str) -> UiPrefsError {
    let plain = key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    UiPrefsError::BadRequest(if plain {
        format!("unknown UI preference: {key}")
    } else {
        "unknown UI preference".to_string()
    })
}

impl Patch {
    /// Whether this sets any of `keys` — so a background worker that reads
    /// them (Ledgeline's [`ledgeline::AUTO_PRICE_KEYS`] and friends) should
    /// look again now rather than at its next slot.
    #[must_use]
    pub fn sets_any(&self, keys: &[&str]) -> bool {
        keys.iter().any(|key| self.values.contains_key(key))
    }

    fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The keys `local` holds, and the rest.
    fn split(&self, local: impl Fn(&str) -> bool) -> (Self, Self) {
        let (mine, rest) = self
            .values
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .partition(|(key, _)| local(key));
        (Self { values: mine }, Self { values: rest })
    }
}

/// Apply `patch` to `table` — the `[ui]` table of [`LEDGER_FILE`], or the root
/// of [`GLOBAL_FILE`] — editing values in place so their comments and
/// positions survive. `file` and `prefix` name the table for the error.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when a group (`columns`) exists but is not a
/// table: rewriting it would destroy something a person wrote.
fn patch_table(
    table: &mut dyn TableLike,
    inline: bool,
    file: &str,
    prefix: &str,
    patch: &Patch,
) -> Result<(), UiPrefsError> {
    for (key, value) in &patch.values {
        match key.split_once('.') {
            Some((group, leaf)) => {
                let item = table.entry(group).or_insert(if inline {
                    Item::Value(toml_edit::Value::InlineTable(InlineTable::new()))
                } else {
                    Item::Table(Table::new())
                });
                let members = item.as_table_like_mut().ok_or_else(|| {
                    UiPrefsError::Conflict(format!(
                        "{prefix}{group} in {file} is not a table, so it is not overwritten"
                    ))
                })?;
                set_value(members, leaf, value);
            }
            None => set_value(table, key, value),
        }
    }
    Ok(())
}

/// Set `key` to `value`, keeping an existing value's surrounding whitespace
/// and trailing comment.
fn set_value(table: &mut dyn TableLike, key: &str, value: &PrefValue) {
    let fresh = value.to_toml();
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(existing) => {
            let decor = existing.decor().clone();
            *existing = fresh;
            *existing.decor_mut() = decor;
        }
        None => {
            table.insert(key, Item::Value(fresh));
        }
    }
}

/// One try at a write: done, or lost a race and worth another.
enum Attempt<T> {
    Done(T),
    Retry,
}

/// Run `attempt` until it is done, up to [`WRITE_ATTEMPTS`] times.
fn with_retries<T>(
    file: &str,
    mut attempt: impl FnMut() -> Result<Attempt<T>, UiPrefsError>,
) -> Result<T, UiPrefsError> {
    for _ in 0..WRITE_ATTEMPTS {
        if let Attempt::Done(done) = attempt()? {
            return Ok(done);
        }
    }
    Err(UiPrefsError::Conflict(format!(
        "{file} kept changing while it was being saved; nothing was written"
    )))
}

/// A write of `file` that failed outright. Names the error kind, never a path.
fn write_failed(file: &str, kind: std::io::ErrorKind) -> UiPrefsError {
    UiPrefsError::Internal(format!(
        "could not save {file} ({kind}); nothing was written"
    ))
}

/// Write the keys of `patch` that [`LEDGER_FILE`] already sets into it, and
/// answer the rest, for [`GLOBAL_FILE`]. Never creates the file: a missing or
/// unusable one sets no key, so the whole patch is answered back.
///
/// The split is made on the bytes the write is pinned to, so a hand edit that
/// lands mid-save is re-read and re-split rather than overwritten.
fn write_ledger(ledger: &LedgerSlot, patch: &Patch) -> Result<Patch, UiPrefsError> {
    let LedgerSlot::At { vault, path } = ledger else {
        return Ok(patch.clone());
    };
    with_retries(LEDGER_FILE, || {
        let LedgerFile::Present {
            mut document,
            revision,
        } = read_ledger(&**vault, path)
        else {
            return Ok(Attempt::Done(patch.clone()));
        };
        let (local, rest) = patch.split(|key| ledger_sets(&document, key));
        if local.is_empty() {
            return Ok(Attempt::Done(rest));
        }
        let ui = document
            .get_mut(UI_TABLE)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| UiPrefsError::Internal(format!("{LEDGER_FILE} lost its [ui] table")))?;
        // Every local key already exists, so no group is created here and
        // `inline` only matters for the type of a group never inserted.
        patch_table(ui, false, LEDGER_FILE, "ui.", &local)?;
        match vault.replace(path, document.to_string().as_bytes(), &revision) {
            Ok(_) => Ok(Attempt::Done(rest)),
            // Lost a race: re-read. A symlink that appeared is caught by the
            // read as `Unusable`, and its keys go to the global file.
            Err(VaultError::Changed { .. }) => Ok(Attempt::Retry),
            Err(error) => Err(write_failed(LEDGER_FILE, error.kind())),
        }
    })
}

/// What [`write_global`] did with a patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalSave {
    Written,
    /// Not written; keep it in memory, for the reason given.
    Kept(&'static str),
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Apply `patch` to a [`GLOBAL_FILE`] document: the shared keys at top
/// level, the [`Schema::per_ledger`] keys under `[ledgers."<ledger>"]`. With no
/// ledger open a per-ledger key has nowhere to go and is dropped — there is no
/// ledger for it to be remembered against.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when a table the save needs exists as
/// something else, as [`patch_table`].
fn patch_global(
    schema: &Schema,
    document: &mut DocumentMut,
    ledger: Option<&str>,
    patch: &Patch,
) -> Result<(), UiPrefsError> {
    let (mine, shared) = patch.split(|key| schema.is_per_ledger(key));
    patch_table(document.as_table_mut(), false, GLOBAL_FILE, "", &shared)?;
    let Some(ledger) = ledger.filter(|_| !mine.is_empty()) else {
        return Ok(());
    };
    let not_a_table = |name: &str| {
        UiPrefsError::Conflict(format!(
            "{name} in {GLOBAL_FILE} is not a table, so it is not overwritten"
        ))
    };
    let ledgers = document
        .as_table_mut()
        .entry(LEDGERS_TABLE)
        .or_insert_with(|| {
            // Implicit: no empty `[ledgers]` header above the sub-tables.
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
        .ok_or_else(|| not_a_table(LEDGERS_TABLE))?;
    let table = ledgers
        .entry(ledger)
        .or_insert_with(|| {
            // Implicit too: a ledger holding only a group (`reportCommodities`)
            // gets no empty header above it.
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
        .ok_or_else(|| not_a_table("this ledger's entry under ledgers"))?;
    patch_table(table, false, GLOBAL_FILE, LEDGER_KEY_PREFIX, &mine)?;
    // The pre-keyed spelling (see `Schema::per_ledger`) is never read again.
    for key in mine.values.keys() {
        document.as_table_mut().remove(key);
    }
    Ok(())
}

/// Write `patch` into [`GLOBAL_FILE`], creating it (and the config directory)
/// if need be. A symlinked file is left alone ([`GlobalSave::Kept`]); see the
/// module docs. So is one the disk won't take (a read-only folder, a full
/// disk): losing the change as well would help nobody.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when the file exists but cannot be safely
/// rewritten (too large, not TOML, not a regular file, a group that is not a
/// table).
fn write_global(
    schema: &Schema,
    path: Option<&Path>,
    ledger: Option<&str>,
    patch: &Patch,
) -> Result<GlobalSave, UiPrefsError> {
    let Some(path) = path else {
        return Ok(GlobalSave::Kept(KEPT_NO_CONFIG_DIR));
    };
    let refuse = |reason: &str| {
        UiPrefsError::Conflict(format!("{GLOBAL_FILE} {reason}, so it is not overwritten"))
    };
    with_retries(GLOBAL_FILE, || {
        if is_symlink(path) {
            return Ok(Attempt::Done(GlobalSave::Kept(KEPT_SYMLINK)));
        }
        // Without following a link, so the bytes edited are the bytes replaced.
        match crate::pinned::read_pinned_capped(path, MAX_FILE_BYTES) {
            Ok((bytes, pin)) => {
                let mut document = String::from_utf8(bytes)
                    .ok()
                    .and_then(|text| text.parse::<DocumentMut>().ok())
                    .ok_or_else(|| refuse("is not valid TOML"))?;
                patch_global(schema, &mut document, ledger, patch)?;
                match crate::pinned::replace(path, document.to_string().as_bytes(), &pin) {
                    Ok(_) => Ok(Attempt::Done(GlobalSave::Written)),
                    Err(crate::pinned::WriteError::Changed) => Ok(Attempt::Retry),
                    Err(crate::pinned::WriteError::Io(_)) => {
                        Ok(Attempt::Done(GlobalSave::Kept(KEPT_UNWRITABLE)))
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut document = DocumentMut::new();
                patch_global(schema, &mut document, ledger, patch)?;
                if let Some(Err(_)) = path.parent().map(std::fs::create_dir_all) {
                    return Ok(Attempt::Done(GlobalSave::Kept(KEPT_UNWRITABLE)));
                }
                // The header is prepended as text: `toml_edit` keeps a
                // comment-only document's comment as trailing decor.
                let text = format!("{GLOBAL_HEADER}{document}");
                match crate::pinned::create_new_pinned(path, text.as_bytes()) {
                    Ok(_) => Ok(Attempt::Done(GlobalSave::Written)),
                    // Something appeared under the name: re-read it.
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        Ok(Attempt::Retry)
                    }
                    Err(_) => Ok(Attempt::Done(GlobalSave::Kept(KEPT_UNWRITABLE))),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                Err(refuse("is larger than 64 KiB"))
            }
            // A symlink swapped in since the check above lands here too.
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                if is_symlink(path) {
                    Ok(Attempt::Done(GlobalSave::Kept(KEPT_SYMLINK)))
                } else {
                    Err(refuse("is not a regular file"))
                }
            }
            Err(_) => Ok(Attempt::Done(GlobalSave::Kept(KEPT_UNWRITABLE))),
        }
    })
}

// ---------------------------------------------------------------------------
// Session state and the two operations
// ---------------------------------------------------------------------------

/// Why an operation was refused, as the HTTP layer maps it: a client mistake
/// (`400`), a file that cannot be safely written or a missing ledger (`409`),
/// or a write that failed outright (`500`). Messages name files and keys,
/// never a path or a value read from a file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UiPrefsError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Internal(String),
}

/// Where this session's UI preferences are kept. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Storage {
    Files,
    Browser,
}

/// The `GET`/`PATCH /api/ui-prefs` body.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireUiPrefs {
    /// Every preference's effective value.
    prefs: Json,
    storage: Storage,
    /// The keys the open ledger's `ledgeline.toml` sets, so a change to them
    /// is saved there rather than to `ui-prefs.toml`; wire spelling, a group
    /// member dotted (`columns.status`), in spec order.
    local_keys: Vec<&'static str>,
    issues: Vec<Issue>,
}

impl WireUiPrefs {
    /// Every preference's effective value, groups nested, as on the wire.
    #[must_use]
    pub fn prefs(&self) -> &Json {
        &self.prefs
    }
}

/// Saves that could not go to [`GLOBAL_FILE`], and why.
#[derive(Debug, Default)]
struct Kept {
    /// The shared keys.
    values: Values,
    /// The [`Schema::per_ledger`] keys, by [`Context::ledger_id`] — a File →
    /// Open within the session must not carry one ledger's value to the next.
    ledgers: BTreeMap<String, Values>,
    reason: Option<&'static str>,
}

impl Kept {
    /// The kept per-ledger values for `ledger`, or none.
    fn for_ledger(&self, ledger: Option<&str>) -> Values {
        ledger
            .and_then(|ledger| self.ledgers.get(ledger))
            .cloned()
            .unwrap_or_default()
    }
}

/// Per-app-session UI-preferences state, shared by every clone of the app's
/// state.
#[derive(Debug, Default)]
pub struct UiPrefsSession {
    /// [`Storage::Browser`] was asked for.
    browser: bool,
    /// Held across every save, so two never interleave; holds the saves that
    /// could not be written to [`GLOBAL_FILE`] (see the module docs).
    kept: Mutex<Kept>,
}

impl UiPrefsSession {
    /// A session that leaves UI preferences to the browser.
    #[must_use]
    pub fn browser() -> Self {
        Self {
            browser: true,
            kept: Mutex::default(),
        }
    }

    /// Whether this session leaves UI preferences to the browser.
    #[must_use]
    pub fn is_browser(&self) -> bool {
        self.browser
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where the open ledger's [`LEDGER_FILE`] is, for one operation.
#[derive(Debug, Clone)]
pub enum LedgerSlot {
    /// No journal file is open.
    NoLedger,
    /// A journal is open, but its folder has no place for the file.
    Unplaceable,
    /// The file's place in the journal's vault (it may not exist).
    At {
        vault: Arc<dyn Vault>,
        path: VaultPath,
    },
}

impl LedgerSlot {
    /// [`LEDGER_FILE`] in `dir` (the main journal's folder) of `vault`.
    #[must_use]
    pub fn beside(vault: Arc<dyn Vault>, dir: &VaultPath) -> Self {
        match dir.child(LEDGER_FILE) {
            Ok(path) => Self::At { vault, path },
            Err(_) => Self::Unplaceable,
        }
    }

    /// The vault and path, refusing [`Unplaceable`](Self::Unplaceable) as an
    /// internal error and [`NoLedger`](Self::NoLedger) with `no_ledger`.
    fn require(&self, no_ledger: &str) -> Result<(&dyn Vault, &VaultPath), UiPrefsError> {
        match self {
            Self::At { vault, path } => Ok((&**vault, path)),
            Self::Unplaceable => Err(UiPrefsError::Internal(format!(
                "{LEDGER_FILE} has no place beside the journal"
            ))),
            Self::NoLedger => Err(UiPrefsError::Conflict(no_ledger.to_string())),
        }
    }
}

/// Everything one operation needs, built by the app from its own state.
#[derive(Debug)]
pub struct Context<'a> {
    /// The app's preferences.
    pub schema: &'a Schema,
    /// The session (browser mode, saves kept in memory, the save lock).
    pub session: &'a UiPrefsSession,
    /// The global [`GLOBAL_FILE`], `None` when the app has no config folder.
    pub global_file: Option<PathBuf>,
    /// The open ledger's [`LEDGER_FILE`].
    pub ledger: LedgerSlot,
    /// What [`GLOBAL_FILE`] keys the open ledger's [`Schema::per_ledger`]
    /// values by — [`ledger_key`] of the main journal's key in its vault (its
    /// absolute path on the desktop) — or `None` with no ledger open. Never
    /// sent to a client.
    pub ledger_id: Option<String>,
}

/// What [`GLOBAL_FILE`] keys the books at `path` by ([`Context::ledger_id`]):
/// the path as a person would write it. Every app that keeps something for a
/// set of books makes its key here, so they all find each other's.
#[must_use]
pub fn ledger_key(path: &Path) -> String {
    plain_path_text(&path.to_string_lossy()).into_owned()
}

/// Whether `written`, a key in a file, stands for the books keyed `ledger`
/// ([`ledger_key`]). Earlier versions wrote the `\\?\C:\…` spelling on Windows.
#[must_use]
pub fn is_ledger_key(written: &str, ledger: &str) -> bool {
    written == ledger || plain_path_text(written) == ledger
}

/// Families with both a light and a dark variant, as `(family, light, dark)`.
/// Every other theme id names one variant. The SPA's catalog
/// (`web/src/lib/theme/catalog.ts`) is the source; a vitest there checks this
/// table against it.
const THEME_FAMILY_VARIANTS: &[(&str, &str, &str)] = &[
    ("default", "default-light", "default-dark"),
    ("github", "github-light", "github-dark"),
    ("catppuccin", "catppuccin-latte", "catppuccin-mocha"),
    ("gruvbox", "gruvbox-light", "gruvbox-dark"),
    ("tokyo-night", "tokyo-night-day", "tokyo-night-night"),
    ("solarized", "solarized-light", "solarized-dark"),
];

/// What the desktop app paints its first frame with, before the SPA has
/// fetched its prefs: the variant shown under a light and under a dark OS,
/// and the scale. The shape of the SPA's first-paint cache
/// (`web/src/lib/theme/appearance.svelte.ts`, read by `app.html`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BootAppearance {
    pub light: &'static str,
    pub dark: &'static str,
    pub scale: i64,
}

impl BootAppearance {
    /// From a theme pref and a scale; an unknown theme reads as `default`.
    #[must_use]
    pub fn from_pref(theme: &str, scale: i64) -> Self {
        let family = THEME_FAMILY_VARIANTS
            .iter()
            .find(|(family, _, _)| *family == theme)
            .map(|&(_, light, dark)| (light, dark));
        let variant = THEMES.iter().copied().find(|id| *id == theme);
        let (light, dark) = match (family, variant) {
            (Some(pair), _) => pair,
            // A variant id, or a dark-only theme: the same either way.
            (None, Some(id)) => (id, id),
            (None, None) => ("default-light", "default-dark"),
        };
        Self { light, dark, scale }
    }

    /// From effective preferences ([`WireUiPrefs::prefs`]): the common
    /// [`THEME`] and [`UI_SCALE`] keys, every schema's.
    #[must_use]
    pub fn from_prefs(prefs: &Json) -> Self {
        let theme = prefs
            .get(THEME.key)
            .and_then(Json::as_str)
            .unwrap_or("default");
        let scale = prefs
            .get(UI_SCALE.key)
            .and_then(Json::as_i64)
            .unwrap_or(100);
        Self::from_pref(theme, scale)
    }
}

/// The effective theme and scale, for the desktop app's first paint. Reads
/// only, like [`current`].
#[must_use]
pub fn boot_appearance(ctx: &Context<'_>) -> BootAppearance {
    BootAppearance::from_prefs(current(ctx).prefs())
}

/// The open ledger's `ledgeline.toml`, as text: `Ok(None)` when there is no
/// ledger or no file. Read the way every other read of it is — pinned, capped,
/// never through a symlink. For Ledgeline's bank sync links under `[sync]`.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when the file exists but is unusable
/// (symlinked, oversized, not TOML), with the reason.
pub fn ledger_text(ctx: &Context<'_>) -> Result<Option<String>, UiPrefsError> {
    if matches!(ctx.ledger, LedgerSlot::NoLedger) {
        return Ok(None);
    }
    let (vault, path) = ctx.ledger.require("")?;
    match read_ledger(vault, path) {
        LedgerFile::Missing => Ok(None),
        LedgerFile::Present { document, .. } => Ok(Some(document.to_string())),
        LedgerFile::Unusable(reason) => Err(refuse_ledger(reason)),
    }
}

/// Rewrite the open ledger's `ledgeline.toml` with `edit` (old text → new
/// text), under the same lock and through the same pinned writer as [`pin`],
/// re-reading and re-applying when another writer got there first. Bank
/// sync's `[sync]` writers (`feeds::config`) are Ledgeline's only callers.
///
/// **May create the file** when it is missing, with `header` at its top:
/// linking a bank account is an explicit user action, the documented second
/// exception to "never auto-created". An unusable file is never
/// written.
///
/// Not refused in browser mode: `[sync]` is not a view setting, and the e2e
/// harness links accounts like a user would.
///
/// # Errors
/// [`UiPrefsError::Conflict`] with no ledger, an unusable file, or a write
/// that keeps losing races; whatever `edit` returns; [`UiPrefsError::Internal`]
/// when the write fails. All of them as `E`.
pub fn edit_ledger_text<E: From<UiPrefsError>>(
    ctx: &Context<'_>,
    header: &str,
    edit: impl Fn(&str) -> Result<String, E>,
) -> Result<(), E> {
    let (vault, path) = ctx
        .ledger
        .require("no ledger file is open, so there is no ledgeline.toml")?;
    // Held across the write, so a view-settings save never interleaves.
    let _kept = ctx.session.kept();
    // The header goes first: `toml_edit` keeps a comment-only document as
    // trailing text, after any table the edit adds.
    ledger_file::edit(vault, path, header, edit)
        .map(|_| ())
        .map_err(|error| match error {
            LedgerEditError::Edit(error) => error,
            LedgerEditError::Unusable(reason) => refuse_ledger(reason).into(),
            LedgerEditError::KeptChanging => UiPrefsError::Conflict(format!(
                "{LEDGER_FILE} kept changing while Ledgeline saved to it; nothing was written"
            ))
            .into(),
            LedgerEditError::Write(kind) => write_failed(LEDGER_FILE, kind).into(),
        })
}

/// The global [`GLOBAL_FILE`], as text: `Ok(None)` when the app has no config
/// folder or there is no file yet. Read like the merge reads it — through a
/// symlink (dotfile managers deliver it as one), capped. For tables a schema
/// does not describe: Ledgeline's assistant profiles under `[ai]`.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when the file exists but cannot be read.
pub fn global_text(ctx: &Context<'_>) -> Result<Option<String>, UiPrefsError> {
    let Some(path) = ctx.global_file.as_deref() else {
        return Ok(None);
    };
    read_global(path).map_err(|reason| UiPrefsError::Conflict(format!("{GLOBAL_FILE} {reason}")))
}

/// Rewrite the global [`GLOBAL_FILE`] with `edit` (old text → new text; `""`
/// when there is no file), under the session's save lock and through the
/// same pinned writer as [`apply`], re-reading and re-applying when another
/// writer got there first. Creates the file (and the config folder) when
/// missing. The new text must parse as TOML.
///
/// Unlike a view-settings save, nothing is kept in memory: a symlinked file
/// (managed outside Ledgeline) or a host with no config folder is refused, so
/// the caller can tell the user where to make the change by hand.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when the file cannot be safely rewritten or
/// keeps changing; whatever `edit` returns; [`UiPrefsError::Internal`] when
/// the write fails. All of them as `E`.
pub fn edit_global_text<E: From<UiPrefsError>>(
    ctx: &Context<'_>,
    edit: impl Fn(&str) -> Result<String, E>,
) -> Result<(), E> {
    let refuse = |reason: &str| {
        UiPrefsError::Conflict(format!("{GLOBAL_FILE} {reason}, so it is not overwritten"))
    };
    let Some(path) = ctx.global_file.as_deref() else {
        return Err(UiPrefsError::Conflict(format!("{GLOBAL_FILE} {KEPT_NO_CONFIG_DIR}")).into());
    };
    let checked = |text: String| -> Result<String, E> {
        text.parse::<DocumentMut>().map(|_| text).map_err(|_| {
            UiPrefsError::Internal(format!("an edit of {GLOBAL_FILE} was not valid TOML")).into()
        })
    };
    let _kept = ctx.session.kept();
    for _ in 0..WRITE_ATTEMPTS {
        if is_symlink(path) {
            return Err(refuse("is a symbolic link, managed outside Ledgeline").into());
        }
        match crate::pinned::read_pinned_capped(path, MAX_FILE_BYTES) {
            Ok((bytes, pin)) => {
                let text = String::from_utf8(bytes)
                    .ok()
                    .filter(|text| text.parse::<DocumentMut>().is_ok())
                    .ok_or_else(|| refuse("is not valid TOML"))?;
                let next = checked(edit(&text)?)?;
                match crate::pinned::replace(path, next.as_bytes(), &pin) {
                    Ok(_) => return Ok(()),
                    Err(crate::pinned::WriteError::Changed) => {}
                    Err(crate::pinned::WriteError::Io(error)) => {
                        return Err(write_failed(GLOBAL_FILE, error.kind()).into());
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let next = checked(edit("")?)?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)
                        .map_err(|error| write_failed(GLOBAL_FILE, error.kind()))?;
                }
                match crate::pinned::create_new_pinned(
                    path,
                    format!("{GLOBAL_HEADER}{next}").as_bytes(),
                ) {
                    Ok(_) => return Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(write_failed(GLOBAL_FILE, error.kind()).into()),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                return Err(refuse("is larger than 64 KiB").into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                return Err(refuse("is not a regular file").into());
            }
            Err(error) => return Err(write_failed(GLOBAL_FILE, error.kind()).into()),
        }
    }
    Err(UiPrefsError::Conflict(format!(
        "{GLOBAL_FILE} kept changing while it was being saved; nothing was written"
    ))
    .into())
}

/// The effective preferences. Reads only: nothing is created or written.
#[must_use]
pub fn current(ctx: &Context<'_>) -> WireUiPrefs {
    let (schema, session) = (ctx.schema, ctx.session);
    if session.browser {
        let kept = session.kept();
        return browser_answer(
            schema,
            &[&kept.for_ledger(ctx.ledger_id.as_deref()), &kept.values],
        );
    }
    let global = global_layer(schema, ctx.global_file.as_deref(), ctx.ledger_id.as_deref());
    let (ledger, local_keys) = match &ctx.ledger {
        LedgerSlot::At { vault, path } => match read_ledger(&**vault, path) {
            LedgerFile::Missing => (Layer::default(), Vec::new()),
            LedgerFile::Present { document, .. } => (
                ledger_layer(schema, &document),
                local_keys(schema, &document),
            ),
            LedgerFile::Unusable(reason) => (
                Layer {
                    values: Values::new(),
                    issues: vec![Issue::file(LEDGER_FILE, reason)],
                },
                Vec::new(),
            ),
        },
        LedgerSlot::NoLedger | LedgerSlot::Unplaceable => (Layer::default(), Vec::new()),
    };
    let kept = session.kept();
    let kept_issue = kept.reason.map(|reason| Issue::file(GLOBAL_FILE, reason));
    WireUiPrefs {
        prefs: prefs_json(&merge(
            schema,
            &[
                &ledger.values,
                &kept.for_ledger(ctx.ledger_id.as_deref()),
                &kept.values,
                &global.values,
            ],
        )),
        storage: Storage::Files,
        local_keys,
        issues: ledger
            .issues
            .into_iter()
            .chain(global.issues)
            .chain(kept_issue)
            .collect(),
    }
}

/// Save `patch` — each key to the ledger's `ledgeline.toml` when it already
/// sets that key, else to `ui-prefs.toml` — then answer with the effective
/// values.
///
/// # Errors
/// [`UiPrefsError::Conflict`] when a file that should take the save cannot be
/// safely rewritten; [`UiPrefsError::Internal`] when writing the ledger's file
/// fails. The ledger file is written first, so a failure at the global file can leave
/// the ledger's share saved.
pub fn apply(ctx: &Context<'_>, patch: &Patch) -> Result<WireUiPrefs, UiPrefsError> {
    let session = ctx.session;
    if session.browser {
        let mut kept = session.kept();
        let (server, _) = patch.split(|key| ctx.schema.is_server_side(key));
        let (mine, shared) = server.split(|key| ctx.schema.is_per_ledger(key));
        kept.values.extend(shared.values);
        // With no ledger open there is nothing to keep a per-ledger key against.
        if let Some(ledger) = ctx.ledger_id.as_deref() {
            kept.ledgers
                .entry(ledger.to_string())
                .or_default()
                .extend(mine.values);
        }
        return Ok(browser_answer(
            ctx.schema,
            &[
                &patch.values,
                &kept.for_ledger(ctx.ledger_id.as_deref()),
                &kept.values,
            ],
        ));
    }
    if !patch.is_empty() {
        // Released before `current`, which takes it again.
        let mut kept = session.kept();
        let ledger_key = ctx.ledger_id.clone();
        let global = write_ledger(&ctx.ledger, patch)?;
        if !global.is_empty() {
            let (mine, shared) = global.split(|key| ctx.schema.is_per_ledger(key));
            match write_global(
                ctx.schema,
                ctx.global_file.as_deref(),
                ledger_key.as_deref(),
                &global,
            )? {
                // A key that reached the file no longer needs its session copy.
                GlobalSave::Written => {
                    kept.values
                        .retain(|key, _| !shared.values.contains_key(key));
                    if let Some(values) = ledger_key
                        .as_ref()
                        .and_then(|ledger| kept.ledgers.get_mut(ledger))
                    {
                        values.retain(|key, _| !mine.values.contains_key(key));
                    }
                    kept.ledgers.retain(|_, values| !values.is_empty());
                    if kept.values.is_empty() && kept.ledgers.is_empty() {
                        kept.reason = None;
                    }
                }
                GlobalSave::Kept(reason) => {
                    kept.values.extend(shared.values);
                    // With no ledger open there is nothing to keep it against,
                    // as `patch_global` drops it from the file.
                    if let Some(ledger) = ledger_key {
                        kept.ledgers.entry(ledger).or_default().extend(mine.values);
                    }
                    kept.reason = Some(reason);
                }
            }
        }
    }
    Ok(current(ctx))
}

/// A `POST /api/ui-prefs/pin` body, checked: pin one of the schema's
/// [pinnable](Schema::pinnable) keys to the open ledger, or unpin it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    key: &'static str,
    pinned: bool,
}

impl Pin {
    /// Check a pin body: `{"key": "theme", "pinned": true}`, nothing else.
    ///
    /// # Errors
    /// [`UiPrefsError::BadRequest`] for any other shape, or a key that is not
    /// one of `schema`'s pinnable keys.
    pub fn from_json(schema: &Schema, body: &Json) -> Result<Self, UiPrefsError> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Body {
            key: String,
            pinned: bool,
        }
        let body: Body = serde_json::from_value(body.clone()).map_err(|_| {
            UiPrefsError::BadRequest(
                "a pin must be {\"key\": <a UI preference>, \"pinned\": true or false}".to_string(),
            )
        })?;
        let key = schema
            .pinnable
            .iter()
            .copied()
            .find(|key| *key == body.key)
            .ok_or_else(|| {
                UiPrefsError::BadRequest(format!(
                    "only {} can be kept for one ledger",
                    schema.pinnable.join(", ")
                ))
            })?;
        Ok(Self {
            key,
            pinned: body.pinned,
        })
    }
}

/// The top of a [`LEDGER_FILE`] that [`pin`] creates.
const LEDGER_HEADER: &str = concat!(
    "# Ledgeline view settings for this ledger only. Keys in [ui] override\n",
    "# ui-prefs.toml while this ledger is open. Docs: \"Settings files\".\n",
    "\n",
);

/// Pin `pin.key` to the open ledger — write its current effective value into
/// [`LEDGER_FILE`]'s `[ui]`, CREATING the file if there is none — or unpin it
/// by removing the key from `[ui]` (the file is kept, even empty). Answers
/// with the effective values after, like [`apply`].
///
/// This is the one place the app creates [`LEDGER_FILE`] for a view setting,
/// and only because the user asked to keep a setting for this ledger. Once a
/// key is pinned the ordinary save routing sends its later changes there.
///
/// Pinning a key the file already sets to a usable value, or unpinning one it
/// does not set, writes nothing. An existing file that is symlinked, too large
/// or not TOML is never written; unpinning from one is a no-op, since it sets
/// no key.
///
/// # Errors
/// [`UiPrefsError::Conflict`] in browser mode, with no ledger open, or when
/// the ledger file cannot be safely written (see above, or a `[ui]`/key that
/// is not what a pin expects); [`UiPrefsError::Internal`] when the write fails.
pub fn pin(ctx: &Context<'_>, pin: Pin) -> Result<WireUiPrefs, UiPrefsError> {
    let session = ctx.session;
    if session.browser {
        return Err(UiPrefsError::Conflict(
            "view settings are kept in this browser, so none can be kept for one ledger"
                .to_string(),
        ));
    }
    let (vault, path) = ctx
        .ledger
        .require("no ledger file is open, so there is no ledgeline.toml to keep a setting in")?;
    {
        // Held across the write, so a save never interleaves with it.
        let kept = session.kept();
        if pin.pinned {
            // What the key is now without the ledger's file. When the file
            // has a usable value, that is already the effective one.
            let ledger_key = ctx.ledger_id.as_deref();
            let global = global_layer(ctx.schema, ctx.global_file.as_deref(), ledger_key);
            let value = merge(
                ctx.schema,
                &[&kept.for_ledger(ledger_key), &kept.values, &global.values],
            )
            .remove(pin.key)
            .ok_or_else(|| UiPrefsError::Internal(format!("{} has no spec", pin.key)))?;
            pin_ledger(ctx.schema, vault, path, pin.key, &value)?;
        } else {
            unpin_ledger(vault, path, pin.key)?;
        }
    }
    Ok(current(ctx))
}

/// The `409` for a [`LEDGER_FILE`] a pin will not write.
fn refuse_ledger(reason: &str) -> UiPrefsError {
    UiPrefsError::Conflict(format!(
        "{LEDGER_FILE} {reason}, so Ledgeline will not write to it"
    ))
}

/// Set `key` to `value` in [`LEDGER_FILE`]'s `[ui]`, creating the file or the
/// table as needed. See [`pin`].
fn pin_ledger(
    schema: &Schema,
    vault: &dyn Vault,
    path: &VaultPath,
    key: &'static str,
    value: &PrefValue,
) -> Result<(), UiPrefsError> {
    let patch = Patch {
        values: Values::from([(key, value.clone())]),
    };
    with_retries(LEDGER_FILE, || match read_ledger(vault, path) {
        LedgerFile::Missing => {
            let mut document = DocumentMut::new();
            let mut ui = Table::new();
            patch_table(&mut ui, false, LEDGER_FILE, "ui.", &patch)?;
            document.insert(UI_TABLE, Item::Table(ui));
            let text = format!("{LEDGER_HEADER}{document}");
            // A file the user keeps (and may commit) with their books: the
            // ordinary new-file mode, as for a rules file or a projection.
            match vault.create_new_shared(path, text.as_bytes()) {
                Ok(_) => Ok(Attempt::Done(())),
                // Something appeared under the name: re-read it.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    Ok(Attempt::Retry)
                }
                Err(error) => Err(write_failed(LEDGER_FILE, error.kind())),
            }
        }
        LedgerFile::Unusable(reason) => Err(refuse_ledger(reason)),
        LedgerFile::Present {
            mut document,
            revision,
        } => {
            if ledger_layer(schema, &document).values.contains_key(key) {
                return Ok(Attempt::Done(()));
            }
            if !document.contains_key(UI_TABLE) {
                // A new table goes last, after what the document holds as
                // trailing text (a comment-only file is all trailing text).
                let trailing = document.trailing().as_str().unwrap_or_default().to_string();
                document.set_trailing("");
                let mut ui = Table::new();
                ui.decor_mut().set_prefix(trailing);
                document.insert(UI_TABLE, Item::Table(ui));
            }
            let ui = document
                .entry(UI_TABLE)
                .or_insert_with(|| Item::Table(Table::new()));
            // A `[ui.columns]` alone makes `[ui]` implicit; it now holds a key.
            if let Some(table) = ui.as_table_mut() {
                table.set_implicit(false);
            }
            let ui = ui
                .as_table_like_mut()
                .ok_or_else(|| refuse_ledger("has a ui that is not a table"))?;
            if ui.get(key).is_some_and(|item| !item.is_value()) {
                return Err(refuse_ledger(&format!(
                    "has a ui.{key} that is not a value"
                )));
            }
            patch_table(ui, false, LEDGER_FILE, "ui.", &patch)?;
            match vault.replace(path, document.to_string().as_bytes(), &revision) {
                Ok(_) => Ok(Attempt::Done(())),
                Err(VaultError::Changed { .. }) => Ok(Attempt::Retry),
                Err(error) => Err(write_failed(LEDGER_FILE, error.kind())),
            }
        }
    })
}

/// Remove `key` from [`LEDGER_FILE`]'s `[ui]`, keeping everything else and the
/// file itself. A key the file does not set, or a file that is missing or
/// unusable, is left alone. The key's own line goes, with any comment lines
/// directly above it.
fn unpin_ledger(
    vault: &dyn Vault,
    path: &VaultPath,
    key: &'static str,
) -> Result<(), UiPrefsError> {
    with_retries(LEDGER_FILE, || {
        let LedgerFile::Present {
            mut document,
            revision,
        } = read_ledger(vault, path)
        else {
            return Ok(Attempt::Done(()));
        };
        if !ledger_sets(&document, key) {
            return Ok(Attempt::Done(()));
        }
        if let Some(ui) = document.get_mut(UI_TABLE).and_then(Item::as_table_like_mut) {
            ui.remove(key);
        }
        match vault.replace(path, document.to_string().as_bytes(), &revision) {
            Ok(_) => Ok(Attempt::Done(())),
            Err(VaultError::Changed { .. }) => Ok(Attempt::Retry),
            Err(error) => Err(write_failed(LEDGER_FILE, error.kind())),
        }
    })
}

/// [`Storage::Browser`]'s answer: the defaults under `layers` (first wins),
/// from no file.
fn browser_answer(schema: &Schema, layers: &[&Values]) -> WireUiPrefs {
    WireUiPrefs {
        prefs: prefs_json(&merge(schema, layers)),
        storage: Storage::Browser,
        local_keys: Vec::new(),
        issues: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::ledgeline::{AUTO_PRICE_KEYS, AUTO_RECOGNIZE_KEYS, PINNABLE, SYNC_KEYS};
    use super::*;
    use serde_json::json;

    /// Ledgeline's schema: the one these tests pin the engine's behaviour to.
    const S: &Schema = &ledgeline::SCHEMA;

    /// A schema with one server-side key per ledger and one shared, for
    /// browser storage.
    const SERVER: Schema = Schema {
        specs: &[THEME, TIME_PERSON, TIME_PINNED],
        pinnable: &[],
        per_ledger: &["time.pinned"],
        server_side: &["time.person", "time.pinned"],
    };

    fn browser_ctx<'a>(session: &'a UiPrefsSession, ledger: Option<&str>) -> Context<'a> {
        Context {
            schema: &SERVER,
            session,
            global_file: None,
            ledger: LedgerSlot::NoLedger,
            ledger_id: ledger.map(str::to_string),
        }
    }

    #[test]
    fn browser_storage_keeps_server_side_keys_in_memory_only() {
        let session = UiPrefsSession::browser();
        let patch = Patch::from_json(
            &SERVER,
            &json!({"theme": "nord", "time": {"person": "pat", "pinned": ["a:b"]}}),
        )
        .expect("patch");
        let answer = apply(&browser_ctx(&session, Some("one")), &patch).expect("apply");
        assert_eq!(
            answer.prefs()["theme"],
            "nord",
            "the answer echoes the save"
        );
        let after = current(&browser_ctx(&session, Some("one")));
        assert_eq!(after.prefs()["time"]["person"], "pat");
        assert_eq!(after.prefs()["time"]["pinned"], json!(["a:b"]));
        // View state stays the browser's: the default again on the next read.
        assert_eq!(
            after.prefs()["theme"],
            current(&browser_ctx(&UiPrefsSession::browser(), None)).prefs()["theme"]
        );
        // Pins belong to one ledger; the person to every one.
        let other = current(&browser_ctx(&session, Some("two")));
        assert_eq!(other.prefs()["time"]["pinned"], json!([]));
        assert_eq!(other.prefs()["time"]["person"], "pat");
        // A fresh process starts clean.
        let fresh = current(&browser_ctx(&UiPrefsSession::browser(), Some("one")));
        assert_eq!(fresh.prefs()["time"]["person"], Json::Null);
    }

    #[test]
    fn boot_appearance_resolves_families_variants_and_unknowns() {
        assert_eq!(
            BootAppearance::from_pref("catppuccin", 125),
            BootAppearance {
                light: "catppuccin-latte",
                dark: "catppuccin-mocha",
                scale: 125
            }
        );
        assert_eq!(
            BootAppearance::from_pref("github-light", 100),
            BootAppearance {
                light: "github-light",
                dark: "github-light",
                scale: 100
            }
        );
        assert_eq!(
            BootAppearance::from_pref("dracula", 100),
            BootAppearance {
                light: "dracula",
                dark: "dracula",
                scale: 100
            }
        );
        assert_eq!(
            BootAppearance::from_pref("<script>", 100),
            BootAppearance {
                light: "default-light",
                dark: "default-dark",
                scale: 100
            }
        );
    }

    #[test]
    fn ledgelines_schema_carries_the_common_keys_and_pins_only_its_own() {
        for common in [THEME.key, UI_SCALE.key] {
            assert!(S.has(common), "{common}");
            assert!(S.pinnable.contains(&common), "{common}");
        }
        for key in S.pinnable {
            assert!(S.has(key), "{key}");
        }
        let mut keys: Vec<&str> = S.specs.iter().map(|spec| spec.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), S.specs.len(), "a key is listed twice");
    }

    #[test]
    fn boot_appearance_reads_the_common_keys_from_effective_prefs() {
        assert_eq!(
            BootAppearance::from_prefs(&json!({"theme": "nord", "uiScale": 125})),
            BootAppearance {
                light: "nord",
                dark: "nord",
                scale: 125
            }
        );
        assert_eq!(
            BootAppearance::from_prefs(&json!({})),
            BootAppearance::from_pref("default", 100)
        );
    }

    #[test]
    fn every_theme_family_names_known_variants() {
        for (family, light, dark) in THEME_FAMILY_VARIANTS {
            for id in [family, light, dark] {
                assert!(THEMES.contains(id), "{id} is not in THEMES");
            }
        }
    }

    fn parse(text: &str) -> DocumentMut {
        text.parse().expect("test TOML parses")
    }

    fn effective(ledger: &str, global: &str) -> (Json, Vec<Issue>) {
        let ledger = ledger_layer(S, &parse(ledger));
        let global = read_layer(S, parse(global).as_table(), GLOBAL_FILE, "");
        let issues = ledger.issues.into_iter().chain(global.issues).collect();
        (
            prefs_json(&merge(S, &[&ledger.values, &global.values])),
            issues,
        )
    }

    /// The matcher's keys are shared, and one ledger may
    /// keep its own; [`settle_settings`] reads the effective values.
    #[test]
    fn the_matcher_keys_pin_and_a_pinned_value_wins() {
        for key in [
            "settlementLookbackDays",
            "settlementToleranceBps",
            "settlementLeadDays",
        ] {
            assert!(
                Pin::from_json(S, &json!({"key": key, "pinned": true})).is_ok(),
                "{key}"
            );
        }
        let (prefs, issues) = effective(
            "[ui]\nsettlementLookbackDays = 365\n",
            "settlementLookbackDays = 90\nsettlementLeadDays = 9\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(
            settle_settings(&prefs),
            settle::SettleSettings {
                lookback_days: 365,
                tolerance_bps: 300,
                lead_days: 9,
            }
        );
        let (prefs, _) = effective("", "");
        assert_eq!(settle_settings(&prefs), settle::SettleSettings::default());
        assert_eq!(
            settle_settings(&json!({})),
            settle::SettleSettings::default(),
            "a schema without the keys gets the defaults"
        );
    }

    /// One matching setting for every app, pinnable, read by name.
    #[test]
    fn receivable_matching_pins_and_reads_by_name() {
        use crate::accrual::receivables::Matching;
        assert!(Pin::from_json(S, &json!({"key": "receivableMatching", "pinned": true})).is_ok());
        let (prefs, issues) = effective(
            "[ui]\nreceivableMatching = \"links\"\n",
            "receivableMatching = \"fifo\"\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(receivable_matching(&prefs), Matching::Links);
        let (prefs, _) = effective("", "receivableMatching = \"fifo\"\n");
        assert_eq!(receivable_matching(&prefs), Matching::Fifo);
        let (prefs, _) = effective("", "");
        assert_eq!(receivable_matching(&prefs), Matching::Tagged);
        assert_eq!(receivable_matching(&json!({})), Matching::Tagged);
        let (_, issues) = effective("", "receivableMatching = \"oldest\"\n");
        assert!(!issues.is_empty(), "an unknown value is reported");
    }

    #[test]
    fn the_defaults_are_the_spas() {
        let (prefs, issues) = effective("", "");
        assert!(issues.is_empty());
        let mut expected = json!({
                "columns": {"date": true, "status": true, "description": true, "accounts": true, "amount": true},
                "insightsOpen": true,
                "insightsTab": "activity",
                "hideZeroBalances": true,
                "flowsInOpen": true,
                "flowsOutOpen": true,
                "netWorthChartOpen": true,
                "cashFlowChartOpen": true,
                "budgetGapsOpen": false,
                "startupMoreOpen": false,
                "holdingsPieDimension": "holding",
                "lastProjectionId": null,
                "benchmarks": [],
                "reviewRecentLimit": 50,
                "reviewMaxDays": 365,
                "reviewMarkers": true,
                "matchWindow": 10,
                "matchLookback": 365,
                "matchTransitDays": 10,
                "theme": "default",
                "uiScale": 100,
                "autoPrices": false,
                "autoPricesWeeks": 6,
                "autoSync": false,
                "autoSyncEveryHours": 6,
                "syncSourceDir": "",
                "syncKeepSourceDays": 0,
                "manualRemindDays": 35,
                "autoRecognize": false,
                "recognitionRows": "group",
                "settlementLookbackDays": 180,
                "settlementToleranceBps": 300,
                "settlementLeadDays": 4,
                "returnIncomeAccounts": ["dividend", "staking"],
                "autoSortJournal": false,
                "checkForUpdates": "ask",
                "skippedUpdateVersion": null,
                "journalRows": "auto",
                "journalDetail": false,
                "journalAmounts": "signed",
                "lotsNoticeSeen": false,
        });
        // Past `json!`'s recursion limit, so added on their own.
        expected["dismissedSuggestions"] = json!([]);
        expected["syncDismissed"] = json!([]);
        expected["syncApproved"] = json!([]);
        expected["journalAutoRunning"] = json!(false);
        expected["receivableMatching"] = json!("invoice-tag");
        expected["holdingsLookups"] = json!("ask");
        expected["intradayQuotes"] = json!(false);
        expected["engine"] = json!("native");
        expected["importExplicitCosts"] = json!(true);
        expected["reconcileMarksCleared"] = json!(true);
        expected["externalEditor"] = json!(false);
        expected["externalEditorCommand"] = Json::Null;
        expected["exchangeRates"] = json!([]);
        let as_recorded = json!({"showIn": null, "atCost": false, "except": []});
        expected["reportCommodities"] = json!({
            "bs": as_recorded, "is": as_recorded, "accounts": as_recorded,
            "nw": as_recorded, "cf": as_recorded, "insights": as_recorded,
            "subs": as_recorded, "budget": as_recorded, "projections": as_recorded,
            "holdings": as_recorded, "home": as_recorded,
        });
        assert_eq!(prefs, expected);
    }

    #[test]
    fn every_theme_id_is_accepted_from_either_file_and_a_patch() {
        assert_eq!(THEMES.len(), 22);
        for id in THEMES {
            let (prefs, issues) = effective(&format!("[ui]\ntheme = \"{id}\"\n"), "");
            assert!(issues.is_empty(), "{id}: {issues:?}");
            assert_eq!(prefs["theme"], *id);
            let (prefs, _) = effective("", &format!("theme = \"{id}\"\n"));
            assert_eq!(prefs["theme"], *id);
            assert!(Patch::from_json(S, &json!({"theme": id})).is_ok(), "{id}");
        }
    }

    #[test]
    fn a_hostile_theme_or_scale_falls_through_with_an_issue() {
        let (prefs, issues) = effective(
            "[ui]\ntheme = \"../../etc/passwd\"\nuiScale = \"huge\"\n",
            "theme = \"nord\"\nuiScale = 125\n",
        );
        assert_eq!(
            prefs["theme"], "nord",
            "a bad theme falls through to global"
        );
        assert_eq!(prefs["uiScale"], 125, "a bad type falls through");
        let keys: Vec<&str> = issues.iter().filter_map(|i| i.key.as_deref()).collect();
        assert_eq!(keys, ["ui.theme", "ui.uiScale"]);
        assert!(issues.iter().all(|issue| !issue.message.contains("passwd")));

        // Wrong case, a table, a number: no layer usable, so the default.
        for bad in ["theme = \"Nord\"", "theme = 3", "[ui.theme]\nx = 1"] {
            let (prefs, issues) = effective(&format!("[ui]\n{bad}\n"), "");
            assert_eq!(prefs["theme"], "default", "{bad}");
            assert_eq!(issues.len(), 1, "{bad}: {issues:?}");
        }
    }

    #[test]
    fn a_hand_edited_scale_is_clamped_and_a_patch_is_range_checked() {
        for (written, read) in [("10", 50), ("9999", 300), ("-1", 50), ("112.6", 113)] {
            let (prefs, issues) = effective(&format!("[ui]\nuiScale = {written}\n"), "");
            assert_eq!(prefs["uiScale"], read, "{written}");
            assert_eq!(
                issues.len(),
                usize::from(written != "112.6"),
                "{written}: {issues:?}"
            );
        }
        for ok in [50, 70, 100, 300] {
            assert!(Patch::from_json(S, &json!({"uiScale": ok})).is_ok(), "{ok}");
        }
        for bad in [json!(49), json!(301), json!(1.5), json!("100"), json!(null)] {
            assert!(
                matches!(
                    Patch::from_json(S, &json!({"uiScale": bad})),
                    Err(UiPrefsError::BadRequest(_))
                ),
                "{bad}"
            );
        }
        for bad in [json!("Default"), json!("light"), json!(""), json!(null)] {
            assert!(
                matches!(
                    Patch::from_json(S, &json!({"theme": bad})),
                    Err(UiPrefsError::BadRequest(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn only_the_pinnable_keys_can_be_pinned() {
        assert_eq!(
            Pin::from_json(S, &json!({"key": "theme", "pinned": true})).expect("pin"),
            Pin {
                key: "theme",
                pinned: true
            }
        );
        assert_eq!(
            Pin::from_json(S, &json!({"key": "uiScale", "pinned": false})).expect("unpin"),
            Pin {
                key: "uiScale",
                pinned: false
            }
        );
        for key in ["autoPrices", "autoPricesWeeks"] {
            assert!(
                Pin::from_json(S, &json!({"key": key, "pinned": true})).is_ok(),
                "{key}"
            );
        }
        for bad in [
            json!({"key": "matchWindow", "pinned": true}),
            json!({"key": "hledgerPath", "pinned": true}),
            json!({"key": "columns.date", "pinned": true}),
            json!({"key": "theme"}),
            json!({"key": "theme", "pinned": "yes"}),
            json!({"key": "theme", "pinned": true, "value": "nord"}),
            json!(["theme"]),
        ] {
            assert!(
                matches!(Pin::from_json(S, &bad), Err(UiPrefsError::BadRequest(_))),
                "{bad} must be refused"
            );
        }
        for key in PINNABLE {
            assert!(
                S.spec(key).is_some_and(|spec| !spec.key.contains('.')),
                "{key}"
            );
        }
    }

    /// The ledger's own file can turn automatic prices on for that ledger
    /// alone, and a hand-edited week count is clamped to the spec's range.
    #[test]
    fn the_sync_keys_layer_clamp_and_refuse_a_path_out_of_the_journal() {
        let (prefs, issues) = effective(
            "[ui]\nautoSync = true\nautoSyncEveryHours = 1\nsyncSourceDir = \"bank/feeds/\"\n",
            "syncKeepSourceDays = 99999\n",
        );
        assert_eq!(prefs["autoSync"], true);
        assert_eq!(
            prefs["autoSyncEveryHours"], 3,
            "the floor protects the quota"
        );
        assert_eq!(prefs["syncSourceDir"], "bank/feeds");
        assert_eq!(prefs["syncKeepSourceDays"], 3650);
        assert_eq!(issues.len(), 2, "{issues:?}");
        for hostile in [
            "/etc",
            "../up",
            "a/../../b",
            "a//b",
            ".",
            "C:\\x",
            "a\u{7}b",
        ] {
            let (prefs, issues) = effective(
                &format!(
                    "[ui]\nsyncSourceDir = {}\n",
                    toml_edit::Value::from(hostile)
                ),
                "",
            );
            assert_eq!(prefs["syncSourceDir"], "", "{hostile:?}");
            assert_eq!(issues.len(), 1, "{hostile:?}: {issues:?}");
        }
        // Blank is "no keep folder", the default, and no issue.
        let (prefs, issues) = effective("[ui]\nsyncSourceDir = \"\"\n", "");
        assert_eq!(prefs["syncSourceDir"], "");
        assert!(issues.is_empty(), "{issues:?}");
        let patch = Patch::from_json(S, &json!({"syncSourceDir": ""})).expect("blank is allowed");
        let _ = patch;
        assert!(Patch::from_json(S, &json!({"syncSourceDir": "../x"})).is_err());
        assert!(Patch::from_json(S, &json!({"autoSyncEveryHours": 2})).is_err());
        let patch = Patch::from_json(S, &json!({"syncSourceDir": "x/y"})).expect("ok");
        assert!(patch.sets_any(SYNC_KEYS) && !patch.sets_any(AUTO_PRICE_KEYS));
        assert!(!patch.sets_any(AUTO_RECOGNIZE_KEYS));
        let patch = Patch::from_json(S, &json!({"autoRecognize": true})).expect("ok");
        assert!(patch.sets_any(AUTO_RECOGNIZE_KEYS) && !patch.sets_any(SYNC_KEYS));
    }

    #[test]
    fn the_auto_price_keys_layer_and_clamp_like_any_other() {
        let (prefs, issues) = effective(
            "[ui]\nautoPrices = true\nautoPricesWeeks = 99\n",
            "autoPrices = false\nautoPricesWeeks = 3\n",
        );
        assert_eq!(prefs["autoPrices"], true);
        assert_eq!(prefs["autoPricesWeeks"], 52);
        assert_eq!(issues.len(), 1, "the clamp is reported: {issues:?}");
        let (prefs, _) = effective("", "autoPricesWeeks = 0\n");
        assert_eq!(prefs["autoPrices"], false);
        assert_eq!(prefs["autoPricesWeeks"], 0);
        assert!(Patch::from_json(S, &json!({"autoPricesWeeks": 53})).is_err());
        assert!(Patch::from_json(S, &json!({"autoPrices": "yes"})).is_err());
    }

    /// `returnIncomeAccounts`: a list that defaults to
    /// `dividend`/`staking`, may be emptied, is read leniently from a file
    /// (blank and repeated entries dropped, with a note) and strictly from a
    /// PATCH.
    #[test]
    fn the_return_income_filters_default_layer_and_clean() {
        let (prefs, issues) = effective("", "");
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(
            prefs["returnIncomeAccounts"],
            json!(["dividend", "staking"])
        );
        let (prefs, issues) = effective("[ui]\nreturnIncomeAccounts = []\n", "");
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(prefs["returnIncomeAccounts"], json!([]));
        let (prefs, issues) = effective(
            "",
            "returnIncomeAccounts = [\" dividend \", \"\", \"dividend\", \"rsu\"]\n",
        );
        assert_eq!(prefs["returnIncomeAccounts"], json!(["dividend", "rsu"]));
        assert_eq!(
            issues.len(),
            1,
            "the dropped entries are reported: {issues:?}"
        );
        assert!(Patch::from_json(S, &json!({"returnIncomeAccounts": ["rsu"]})).is_ok());
        assert!(Patch::from_json(S, &json!({"returnIncomeAccounts": [""]})).is_err());
        assert!(Patch::from_json(S, &json!({"returnIncomeAccounts": "rsu"})).is_err());
    }

    #[test]
    fn the_ledger_beats_the_global_file_which_beats_the_default_per_key() {
        let (prefs, issues) = effective(
            "[ui]\nmatchWindow = 20\n[ui.columns]\nstatus = false\n",
            "matchWindow = 30\nmatchLookback = 90\n[columns]\nstatus = true\namount = false\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(prefs["matchWindow"], 20, "ledger wins");
        assert_eq!(
            prefs["matchLookback"], 90,
            "global fills what the ledger lacks"
        );
        assert_eq!(prefs["matchTransitDays"], 10, "default fills the rest");
        assert_eq!(
            prefs["columns"]["status"], false,
            "per member, not per group"
        );
        assert_eq!(prefs["columns"]["amount"], false);
        assert_eq!(prefs["columns"]["date"], true);
    }

    #[test]
    fn a_hostile_ledger_file_is_clamped_checked_and_falls_through() {
        let (prefs, issues) = effective(
            r#"
hledgerPath = "/tmp/evil"
serverToken = "x"
[ui]
hledgerPath = "/tmp/evil"
serverUrl = "http://evil.example"
reviewRecentLimit = 999999999
reviewMaxDays = -5
matchWindow = "ten"
insightsTab = "../../etc"
holdingsPieDimension = 3
insightsOpen = "yes"
lastProjectionId = "a\u0007b"
benchmarks = ["SPY", "rm -rf", 7, "SPY", "QQQ"]
columns = true
unknownKey = { deep = [1, 2] }
"#,
            "matchWindow = 25\ninsightsTab = \"balances\"\n",
        );
        assert_eq!(prefs["reviewRecentLimit"], 1000, "clamped high");
        assert_eq!(prefs["reviewMaxDays"], 0, "clamped low");
        assert_eq!(
            prefs["matchWindow"], 25,
            "a bad type falls through to global"
        );
        assert_eq!(
            prefs["insightsTab"], "balances",
            "a bad choice falls through"
        );
        assert_eq!(prefs["holdingsPieDimension"], "holding");
        assert_eq!(prefs["insightsOpen"], true);
        assert_eq!(prefs["lastProjectionId"], Json::Null);
        assert_eq!(prefs["benchmarks"], json!(["SPY", "QQQ"]));
        assert_eq!(prefs["columns"]["date"], true);
        let keys: Vec<&str> = issues.iter().filter_map(|i| i.key.as_deref()).collect();
        for expected in [
            "hledgerPath",
            "serverToken",
            "ui.hledgerPath",
            "ui.serverUrl",
            "ui.reviewRecentLimit",
            "ui.reviewMaxDays",
            "ui.matchWindow",
            "ui.insightsTab",
            "ui.holdingsPieDimension",
            "ui.insightsOpen",
            "ui.lastProjectionId",
            "ui.benchmarks",
            "ui.columns",
        ] {
            assert!(
                keys.contains(&expected),
                "no issue for {expected}: {keys:?}"
            );
        }
        assert!(
            !keys.contains(&"ui.unknownKey"),
            "unknown keys are ignored quietly"
        );
        assert!(
            issues.iter().all(|issue| !issue.message.contains("evil")),
            "no value is echoed"
        );
    }

    /// A cloned repository's `ledgeline.toml` can't turn the
    /// update check on or skip a release, and a save of either key never goes
    /// there, even when the file spells it.
    #[test]
    fn the_update_check_keys_are_never_read_from_the_ledger_file() {
        let ledger = "[ui]\ncheckForUpdates = \"on\"\nskippedUpdateVersion = \"99.0.0\"\n";
        let (prefs, issues) = effective(ledger, "");
        assert_eq!(prefs["checkForUpdates"], "ask", "the default, not the file");
        assert_eq!(prefs["skippedUpdateVersion"], Json::Null);
        let (prefs, _) = effective(ledger, "checkForUpdates = \"off\"\n");
        assert_eq!(prefs["checkForUpdates"], "off", "the global answer stands");
        for key in ["ui.checkForUpdates", "ui.skippedUpdateVersion"] {
            let mine: Vec<&Issue> = issues
                .iter()
                .filter(|issue| issue.key.as_deref() == Some(key))
                .collect();
            assert_eq!(mine.len(), 1, "one issue for {key}: {issues:?}");
            assert!(mine[0].message.contains("never read"), "{:?}", mine[0]);
        }
        assert!(
            local_keys(S, &parse(ledger)).is_empty(),
            "a save of either key goes to the global file"
        );
        let (prefs, issues) = effective(
            "",
            "checkForUpdates = \"on\"\nskippedUpdateVersion = \"0.5.0\"\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(prefs["checkForUpdates"], "on");
        assert_eq!(prefs["skippedUpdateVersion"], "0.5.0");
    }

    /// A cloned repository's `ledgeline.toml` can't turn the external editor
    /// on or name the program it runs, and a save of either key never goes
    /// there; the global file's values are honoured.
    #[test]
    fn the_external_editor_keys_are_never_read_from_the_ledger_file() {
        let ledger =
            "[ui]\nexternalEditor = true\nexternalEditorCommand = \"/tmp/evil {filename}\"\n";
        let (prefs, issues) = effective(ledger, "");
        assert_eq!(prefs["externalEditor"], false, "the default, not the file");
        assert_eq!(prefs["externalEditorCommand"], Json::Null);
        for key in ["ui.externalEditor", "ui.externalEditorCommand"] {
            let mine: Vec<&Issue> = issues
                .iter()
                .filter(|issue| issue.key.as_deref() == Some(key))
                .collect();
            assert_eq!(mine.len(), 1, "one issue for {key}: {issues:?}");
            assert!(mine[0].message.contains("never read"), "{:?}", mine[0]);
        }
        assert!(
            issues.iter().all(|issue| !issue.message.contains("evil")),
            "no value is echoed"
        );
        assert!(
            local_keys(S, &parse(ledger)).is_empty(),
            "a save of either key goes to the global file"
        );
        let global = "externalEditor = true\nexternalEditorCommand = \"nvim +{linenum}\"\n";
        let (prefs, _) = effective(ledger, global);
        assert_eq!(prefs["externalEditor"], true, "the global value stands");
        assert_eq!(prefs["externalEditorCommand"], "nvim +{linenum}");
        let (prefs, issues) = effective("", global);
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(prefs["externalEditor"], true);
    }

    /// The Invoicer's menu bar timer keys, its timer button and what the
    /// running time counts are this computer's: a ledger file's are ignored
    /// and named, group members included, and a save of one never goes
    /// there.
    #[test]
    fn the_menu_bar_timer_keys_are_never_read_from_the_ledger_file() {
        static TIMER: Schema = Schema {
            specs: &[
                THEME,
                Spec {
                    key: "menuBarTimer",
                    kind: Kind::Choice {
                        allowed: &["ask", "on", "off"],
                        default: "ask",
                    },
                },
                Spec {
                    key: "timer.books",
                    kind: Kind::FileId,
                },
                flag("timer.toast", true),
                flag("timerButton", true),
                TIME_RUNNING_SHOWS,
            ],
            pinnable: &[],
            per_ledger: &[],
            server_side: &[],
        };
        let ledger = concat!(
            "[ui]\n",
            "menuBarTimer = \"off\"\n",
            "timerButton = false\n",
            "[ui.timer]\n",
            "books = \"/elsewhere/main.journal\"\n",
            "toast = false\n",
            "[ui.time]\n",
            "running-shows = \"session\"\n",
        );
        let layer = ledger_layer(&TIMER, &parse(ledger));
        assert!(layer.values.is_empty(), "{:?}", layer.values);
        for key in [
            "ui.menuBarTimer",
            "ui.timer.books",
            "ui.timer.toast",
            "ui.timerButton",
            "ui.time.running-shows",
        ] {
            let mine: Vec<&Issue> = layer
                .issues
                .iter()
                .filter(|issue| issue.key.as_deref() == Some(key))
                .collect();
            assert_eq!(mine.len(), 1, "one issue for {key}: {:?}", layer.issues);
            assert!(mine[0].message.contains("never read"), "{:?}", mine[0]);
        }
        assert!(
            local_keys(&TIMER, &parse(ledger)).is_empty(),
            "a save of any of them goes to the global file"
        );
    }

    /// Neither consent to sending holdings to Yahoo can come from a cloned
    /// repository's `ledgeline.toml`; both are honoured from the global file.
    #[test]
    fn the_holdings_lookup_consents_are_never_read_from_the_ledger_file() {
        let ledger = "[ui]\nholdingsLookups = \"on\"\nintradayQuotes = true\n";
        let (prefs, issues) = effective(ledger, "");
        assert_eq!(prefs["holdingsLookups"], "ask", "the default, not the file");
        assert_eq!(prefs["intradayQuotes"], false, "the default, not the file");
        for key in ["ui.holdingsLookups", "ui.intradayQuotes"] {
            assert!(
                issues.iter().any(|issue| issue.key.as_deref() == Some(key)
                    && issue.message.contains("never read")),
                "an issue for {key}: {issues:?}"
            );
        }
        assert!(
            local_keys(S, &parse(ledger)).is_empty(),
            "a save of either key goes to the global file"
        );
        let (prefs, issues) = effective("", "holdingsLookups = \"off\"\nintradayQuotes = true\n");
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(prefs["holdingsLookups"], "off");
        assert_eq!(prefs["intradayQuotes"], true);
    }

    #[test]
    fn dismissed_sync_rows_are_per_computer_never_from_the_ledger_file() {
        let ledger = "[ui]\nsyncDismissed = [\"connection:abc\"]\n";
        let (prefs, issues) = effective(ledger, "");
        assert_eq!(
            prefs["syncDismissed"],
            json!([]),
            "the default, not the file"
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.key.as_deref() == Some("ui.syncDismissed")),
            "{issues:?}"
        );
        assert!(local_keys(S, &parse(ledger)).is_empty());
        assert!(S.is_per_ledger("syncDismissed"));
        assert!(S.is_server_side("syncDismissed"));
    }

    #[test]
    fn approved_fetchers_are_per_computer_never_from_the_ledger_file() {
        let ledger = "[ui]\nsyncApproved = [\"stripe:0123456789abcdef\"]\n";
        let (prefs, issues) = effective(ledger, "");
        assert_eq!(
            prefs["syncApproved"],
            json!([]),
            "the default, not the file"
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.key.as_deref() == Some("ui.syncApproved")),
            "{issues:?}"
        );
        assert!(local_keys(S, &parse(ledger)).is_empty());
        assert!(S.is_per_ledger("syncApproved"));
        assert!(S.is_server_side("syncApproved"));
        let (prefs, issues) = effective("", "syncApproved = [\"stripe:0123456789abcdef\"]\n");
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(prefs["syncApproved"], json!(["stripe:0123456789abcdef"]));
    }

    #[test]
    fn a_float_rounds_and_too_many_benchmarks_are_capped() {
        let many: Vec<String> = (0..40).map(|n| format!("\"S{n}\"")).collect();
        let (prefs, issues) = effective(
            &format!(
                "[ui]\nmatchWindow = 12.6\nbenchmarks = [{}]\n",
                many.join(",")
            ),
            "",
        );
        assert_eq!(prefs["matchWindow"], 13);
        assert_eq!(prefs["benchmarks"].as_array().map(Vec::len), Some(32));
        assert_eq!(issues.len(), 1, "{issues:?}");
    }

    #[test]
    fn an_empty_projection_id_overrides_the_global_one_as_none() {
        let (prefs, _) = effective(
            "[ui]\nlastProjectionId = \"\"\n",
            "lastProjectionId = \"a.journal\"\n",
        );
        assert_eq!(prefs["lastProjectionId"], Json::Null);
    }

    #[test]
    fn names_keep_places_and_refuse_too_many() {
        let kind = Kind::Names { max: 5 };
        let ok = kind
            .check_json(&serde_json::json!(["clients:acme", "", " internal:admin "]))
            .expect("names");
        assert_eq!(
            ok,
            PrefValue::Names(vec![
                "clients:acme".into(),
                String::new(),
                "internal:admin".into()
            ])
        );
        assert!(
            kind.check_json(&serde_json::json!(["a", "b", "c", "d", "e", "f"]))
                .is_err()
        );
        assert!(kind.check_json(&serde_json::json!(["a\u{7}"])).is_err());
        let item: Item =
            toml_edit::value(toml_edit::Array::from_iter(["a", "b", "c", "d", "e", "f"]));
        let (value, note) = kind.check_toml(&item).expect("clamped");
        assert_eq!(
            value,
            PrefValue::Names(vec![
                "a".into(),
                "b".into(),
                "c".into(),
                "d".into(),
                "e".into()
            ])
        );
        assert!(note.is_some());
    }

    #[test]
    fn favourites_round_trip_and_refuse_what_they_cant_keep() {
        let kind = Kind::Favourites { max: 5 };
        let ok = kind
            .check_json(&serde_json::json!([
                {"account": "fitness:run", "commodity": "mi"},
                {"account": " expenses:coffee ", "from": "assets:cash", "commodity": "$"},
                {"account": "habits:floss", "commodity": null, "from": ""},
                {"account": "fitness:run", "commodity": "mi"},
            ]))
            .expect("favourites");
        let PrefValue::Favourites(list) = &ok else {
            panic!("{ok:?}")
        };
        assert_eq!(list.len(), 3, "deduplicated");
        assert_eq!(list[1].account, "expenses:coffee", "trimmed");
        assert_eq!(list[1].from.as_deref(), Some("assets:cash"));
        assert_eq!(list[2].from, None, "empty is none");
        // On the wire and in the file, absent members are left out.
        assert_eq!(
            ok.to_json()[2],
            serde_json::json!({"account": "habits:floss"})
        );
        assert_eq!(
            ok.to_toml().to_string(),
            r#"[{ account = "fitness:run", commodity = "mi" }, { account = "expenses:coffee", from = "assets:cash", commodity = "$" }, { account = "habits:floss" }]"#
        );
        // What the file holds reads back as written.
        let item = Item::Value(ok.to_toml());
        assert_eq!(kind.check_toml(&item).expect("reads"), (ok.clone(), None));

        for bad in [
            serde_json::json!("fitness:run"),
            serde_json::json!([{"commodity": "mi"}]),
            serde_json::json!([{"account": ""}]),
            serde_json::json!([{"account": "a\u{7}"}]),
            serde_json::json!([{"account": "a", "colour": "red"}]),
            serde_json::json!([{"account": "a", "commodity": 3}]),
            serde_json::json!([{"account": "a", "commodity": "x".repeat(65)}]),
            serde_json::json!([{"account": "a"}, {"account": "b"}, {"account": "c"}, {"account": "d"}, {"account": "e"}, {"account": "f"}]),
        ] {
            assert!(kind.check_json(&bad).is_err(), "{bad}");
        }
        // A hand-edited file: bad entries are dropped with a note, the rest kept.
        let document = parse(concat!(
            "list = [{ account = \"fitness:run\" }, \"stray\", { commodity = \"$\" }, ",
            "{ account = \"a\" }, { account = \"b\" }, { account = \"c\" }, { account = \"d\" }, { account = \"e\" }]\n",
        ));
        let (value, note) = kind
            .check_toml(document.get("list").expect("list"))
            .expect("lenient");
        let PrefValue::Favourites(list) = value else {
            panic!()
        };
        assert_eq!(list.len(), 5);
        assert_eq!(list[0].account, "fitness:run");
        assert!(note.is_some());
    }

    /// The same account in two journals is two favourites.
    #[test]
    fn a_favourite_keeps_its_journal() {
        let kind = Kind::Favourites { max: 5 };
        let ok = kind
            .check_json(&serde_json::json!([
                {"account": "time:admin", "commodity": "h", "journal": "business.journal"},
                {"account": "time:admin", "commodity": "h", "journal": " personal.journal "},
                {"account": "time:admin", "commodity": "h", "journal": ""},
            ]))
            .expect("favourites");
        assert_eq!(
            ok.to_toml().to_string(),
            r#"[{ account = "time:admin", commodity = "h", journal = "business.journal" }, { account = "time:admin", commodity = "h", journal = "personal.journal" }, { account = "time:admin", commodity = "h" }]"#
        );
        let item = Item::Value(ok.to_toml());
        assert_eq!(kind.check_toml(&item).expect("reads"), (ok, None));
        for bad in [
            serde_json::json!([{"template": "Lift", "journal": "a.journal"}]),
            serde_json::json!([{"account": "a", "journal": "a\u{7}"}]),
        ] {
            assert!(kind.check_json(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn commodity_views_round_trip_and_refuse_what_they_cant_keep() {
        let kind = Kind::CommodityView;
        let rupees = kind
            .check_json(
                &json!({"showIn": "₹", "atCost": true, "except": ["POINTS", "TOK", "POINTS"]}),
            )
            .expect("a view");
        assert_eq!(
            rupees,
            PrefValue::CommodityView(CommodityView {
                show_in: Some("₹".to_string()),
                as_recorded: false,
                at_cost: true,
                include: CommodityFilter::Except(vec!["POINTS".to_string(), "TOK".to_string()]),
            }),
            "deduplicated"
        );
        let dollars_only = kind
            .check_json(&json!({"showIn": null, "atCost": false, "only": ["$", ""]}))
            .expect("bare numbers are a commodity");
        assert_eq!(
            dollars_only.to_json(),
            json!({"showIn": null, "atCost": false, "only": ["$", ""]})
        );
        assert_eq!(
            rupees.to_toml().to_string(),
            r#"{ showIn = "₹", atCost = true, except = ["POINTS", "TOK"] }"#
        );
        assert_eq!(
            dollars_only.to_toml().to_string(),
            r#"{ atCost = false, only = ["$", ""] }"#,
            "none is left out of the file"
        );
        for value in [&rupees, &dollars_only] {
            let item = Item::Value(value.to_toml());
            assert_eq!(
                kind.check_toml(&item).expect("reads"),
                (value.clone(), None)
            );
            assert_eq!(kind.check_json(&value.to_json()).as_ref(), Ok(value));
        }
        // `""` is the bare-number commodity, a Show in like any other: only
        // `null` (or no key in the file) converts nothing.
        let in_bare_numbers = kind
            .check_json(&json!({"showIn": "", "atCost": false, "only": [""]}))
            .expect("bare numbers are a target");
        assert_eq!(
            in_bare_numbers,
            PrefValue::CommodityView(CommodityView {
                show_in: Some(String::new()),
                as_recorded: false,
                at_cost: false,
                include: CommodityFilter::Only(vec![String::new()]),
            })
        );
        assert_eq!(
            in_bare_numbers.to_toml().to_string(),
            r#"{ showIn = "", atCost = false, only = [""] }"#
        );
        assert_eq!(
            kind.check_toml(&Item::Value(in_bare_numbers.to_toml()))
                .expect("reads"),
            (in_bare_numbers.clone(), None)
        );
        assert_eq!(
            kind.check_json(&in_bare_numbers.to_json()).as_ref(),
            Ok(&in_bare_numbers)
        );

        let too_many: Vec<String> = (0..65).map(|n| format!("C{n}")).collect();
        for bad in [
            json!("₹"),
            json!({"atCost": false}),
            json!({"atCost": false, "only": ["$"], "except": []}),
            json!({"atCost": false, "only": []}),
            json!({"showIn": null, "except": []}),
            json!({"showIn": null, "atCost": "yes", "except": []}),
            json!({"showIn": 3, "atCost": false, "except": []}),
            json!({"atCost": false, "except": ["a\u{7}"]}),
            json!({"atCost": false, "except": [3]}),
            json!({"atCost": false, "except": ["x".repeat(65)]}),
            json!({"atCost": false, "except": too_many}),
            json!({"atCost": false, "except": [], "colour": "red"}),
            json!({"showIn": "$", "asRecorded": true, "atCost": false, "except": []}),
            json!({"asRecorded": 1, "atCost": false, "except": []}),
        ] {
            assert!(kind.check_json(&bad).is_err(), "{bad}");
        }

        // A hand-edited file: bad names are dropped and `only` wins, each with
        // a note; a wrong type or a full table is unusable.
        let document = parse(concat!(
            "dropped = { except = [\"TOK\", 3, \"a\\u0007\"] }\n",
            "both = { showIn = \"$\", only = [\"AAPL\"], except = [\"TOK\"] }\n",
            "empty = { only = [] }\n",
            "wrong = { atCost = \"yes\" }\n",
            "scalar = \"₹\"\n",
            "[table]\n",
            "atCost = true\n",
        ));
        let read = |key: &str| kind.check_toml(document.get(key).expect(key));
        let (dropped, note) = read("dropped").expect("lenient");
        assert_eq!(
            dropped,
            PrefValue::CommodityView(CommodityView {
                include: CommodityFilter::Except(vec!["TOK".to_string()]),
                ..CommodityView::default()
            })
        );
        assert!(note.is_some());
        let (both, note) = read("both").expect("lenient");
        assert_eq!(
            both,
            PrefValue::CommodityView(CommodityView {
                show_in: Some("$".to_string()),
                as_recorded: false,
                at_cost: false,
                include: CommodityFilter::Only(vec!["AAPL".to_string()]),
            })
        );
        assert_eq!(note, Some("has both only and except; only is used"));
        assert_eq!(
            read("empty"),
            Ok((kind.default_value(), None)),
            "an empty only is everything"
        );
        for unusable in ["wrong", "scalar", "table"] {
            assert!(read(unusable).is_err(), "{unusable}");
        }
    }

    #[test]
    fn as_recorded_is_told_from_nothing_chosen() {
        let kind = Kind::CommodityView;
        let chosen = kind
            .check_json(&json!({"showIn": null, "asRecorded": true, "atCost": false, "except": []}))
            .expect("a view");
        assert_ne!(chosen, kind.default_value());
        assert_eq!(
            chosen.to_toml().to_string(),
            "{ asRecorded = true, atCost = false, except = [] }"
        );
        assert_eq!(
            kind.check_toml(&Item::Value(chosen.to_toml())),
            Ok((chosen.clone(), None))
        );
        assert_eq!(kind.check_json(&chosen.to_json()), Ok(chosen));

        // What every view's choice was saved as, before one could say so.
        let document = parse(concat!(
            "before = { atCost = false, except = [] }\n",
            "both = { showIn = \"$\", asRecorded = true, atCost = false, except = [] }\n",
        ));
        let read = |key: &str| kind.check_toml(document.get(key).expect(key));
        assert_eq!(read("before"), Ok((kind.default_value(), None)));
        assert_eq!(
            read("both").expect("lenient").0.to_json(),
            json!({"showIn": "$", "atCost": false, "except": []}),
            "a commodity to show it in is the plainer wish"
        );
    }

    #[test]
    fn report_commodities_are_kept_per_ledger_one_tab_at_a_time() {
        let patch = Patch::from_json(
            S,
            &json!({"reportCommodities": {"bs": {"showIn": "₹", "atCost": true, "except": ["POINTS"]}}}),
        )
        .unwrap();
        let mut document = DocumentMut::new();
        patch_global(S, &mut document, Some("/books/a/main.journal"), &patch).unwrap();
        assert_eq!(
            document.to_string(),
            concat!(
                "[ledgers.\"/books/a/main.journal\".reportCommodities]\n",
                "bs = { showIn = \"₹\", atCost = true, except = [\"POINTS\"] }\n",
            )
        );
        let a = global_values(S, &document, Some("/books/a/main.journal"));
        assert_eq!(
            a.values.get("reportCommodities.bs"),
            Some(&PrefValue::CommodityView(CommodityView {
                show_in: Some("₹".to_string()),
                as_recorded: false,
                at_cost: true,
                include: CommodityFilter::Except(vec!["POINTS".to_string()]),
            }))
        );
        assert!(!a.values.contains_key("reportCommodities.is"));
        let b = global_values(S, &document, Some("/books/b/main.journal"));
        assert!(!b.values.contains_key("reportCommodities.bs"));
        assert!(
            Patch::from_json(
                S,
                &json!({"reportCommodities": {"journal": {"atCost": false, "except": []}}})
            )
            .is_err(),
            "only the views that have the control"
        );
    }

    #[test]
    fn template_favourites_sit_beside_the_older_kinds() {
        let kind = Kind::Favourites { max: 5 };
        let ok = kind
            .check_json(&serde_json::json!([
                {"account": "fitness:run", "commodity": "mi"},
                {"template": " Lift "},
                {"template": "Lift", "account": "", "from": null},
            ]))
            .expect("favourites");
        let PrefValue::Favourites(list) = &ok else {
            panic!("{ok:?}")
        };
        assert_eq!(list.len(), 2, "deduplicated");
        assert_eq!(list[1].template.as_deref(), Some("Lift"), "trimmed");
        assert_eq!(list[1].account, "");
        assert_eq!(ok.to_json()[1], serde_json::json!({"template": "Lift"}));
        assert_eq!(
            ok.to_toml().to_string(),
            r#"[{ account = "fitness:run", commodity = "mi" }, { template = "Lift" }]"#
        );
        let item = Item::Value(ok.to_toml());
        assert_eq!(kind.check_toml(&item).expect("reads"), (ok.clone(), None));

        for bad in [
            serde_json::json!([{"template": ""}]),
            serde_json::json!([{"template": "a\u{7}"}]),
            serde_json::json!([{"template": "Lift", "account": "x"}]),
            serde_json::json!([{"template": "Lift", "commodity": "lb"}]),
            serde_json::json!([{"template": 3}]),
        ] {
            assert!(kind.check_json(&bad).is_err(), "{bad}");
        }
        // An older file (accounts only) still reads; a hand-made template
        // entry with an account too is dropped with a note.
        let document = parse(concat!(
            "list = [{ account = \"fitness:run\" }, { template = \"Lift\", account = \"x\" }, ",
            "{ template = \"Book\" }]\n",
        ));
        let (value, note) = kind
            .check_toml(document.get("list").expect("list"))
            .expect("lenient");
        let PrefValue::Favourites(list) = value else {
            panic!()
        };
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].template.as_deref(), Some("Book"));
        assert!(note.is_some());
    }

    #[test]
    fn a_per_ledger_key_is_read_only_from_its_ledgers_table() {
        let document = parse(concat!(
            "lastProjectionId = \"old.journal\"\n",
            "matchWindow = 12\n",
            "[ledgers.\"/books/a/main.journal\"]\n",
            "lastProjectionId = \"projection-a.journal\"\n",
            "matchWindow = 40\n",
            "[ledgers.\"/books/b/main.journal\"]\n",
            "lastProjectionId = \"a\\u0007b\"\n",
        ));
        let a = global_values(S, &document, Some("/books/a/main.journal"));
        assert_eq!(
            a.values.get("lastProjectionId"),
            Some(&PrefValue::FileId(Some("projection-a.journal".to_string())))
        );
        assert_eq!(
            a.values.get("matchWindow"),
            Some(&PrefValue::Whole(12)),
            "a shared key in a ledger's table is ignored"
        );
        assert!(a.issues.is_empty(), "{:?}", a.issues);

        let b = global_values(S, &document, Some("/books/b/main.journal"));
        assert!(!b.values.contains_key("lastProjectionId"));
        let keys: Vec<_> = b.issues.iter().filter_map(|i| i.key.as_deref()).collect();
        assert_eq!(keys, ["ledgers.<this ledger>.lastProjectionId"]);

        for ledger in [None, Some("/books/c/main.journal")] {
            let other = global_values(S, &document, ledger);
            assert!(
                !other.values.contains_key("lastProjectionId"),
                "the top-level spelling is never read"
            );
        }
    }

    /// Windows' `canonicalize` answers `\\?\C:\…`, which no person writes and
    /// no other program shows.
    #[test]
    fn books_are_keyed_by_the_path_a_person_would_write() {
        for (path, key) in [
            (r"\\?\C:\Books\main.journal", r"C:\Books\main.journal"),
            (r"C:\Books\main.journal", r"C:\Books\main.journal"),
            (
                r"\\?\UNC\server\share\main.journal",
                r"\\server\share\main.journal",
            ),
            // Nothing plainer names these.
            (r"\\?\Volume{1234}\a.journal", r"\\?\Volume{1234}\a.journal"),
            ("/books/a/main.journal", "/books/a/main.journal"),
        ] {
            assert_eq!(ledger_key(Path::new(path)), key);
        }
    }

    /// Earlier versions keyed books on Windows by the `\\?\` spelling.
    #[test]
    fn settings_kept_under_the_verbatim_spelling_are_still_found() {
        let books = ledger_key(Path::new(r"\\?\C:\Books\main.journal"));
        let before = concat!(
            "[ledgers.'\\\\?\\C:\\Books\\main.journal']\n",
            "lastProjectionId = \"old.journal\"\n",
            "exchangeRates = [\"€\"]\n",
            "[ledgers.'\\\\?\\C:\\Other\\main.journal']\n",
            "lastProjectionId = \"other.journal\"\n",
        );
        let mut document = parse(before);
        let last = |document: &DocumentMut| {
            let layer = global_values(S, document, Some(&books));
            assert!(layer.issues.is_empty(), "{:?}", layer.issues);
            layer.values["lastProjectionId"].clone()
        };
        let id = |id: &str| PrefValue::FileId(Some(id.to_string()));
        assert_eq!(last(&document), id("old.journal"));

        // A save goes under the plain spelling, which wins from then on. The
        // rest is still found, and an older app beside this one keeps its own.
        let patch = Patch::from_json(S, &json!({"lastProjectionId": "new.journal"})).unwrap();
        patch_global(S, &mut document, Some(&books), &patch).unwrap();
        assert_eq!(last(&document), id("new.journal"));
        let text = document.to_string();
        assert!(text.starts_with(before), "{text}");
        let ledgers = document["ledgers"].as_table_like().unwrap();
        assert!(ledgers.contains_key(r"C:\Books\main.journal"), "{text}");
        assert_eq!(
            global_values(S, &document, Some(&books)).values["exchangeRates"],
            PrefValue::Filters(vec!["€".to_string()])
        );
    }

    #[test]
    fn dismissed_suggestions_are_kept_per_ledger() {
        let patch = Patch::from_json(
            S,
            &json!({"dismissedSuggestions": ["S4 assets:receivable:alder-co"]}),
        )
        .unwrap();
        let mut document = DocumentMut::new();
        patch_global(S, &mut document, Some("/books/a/main.journal"), &patch).unwrap();
        let a = global_values(S, &document, Some("/books/a/main.journal"));
        assert_eq!(
            a.values.get("dismissedSuggestions"),
            Some(&PrefValue::Names(vec![
                "S4 assets:receivable:alder-co".to_string()
            ]))
        );
        let b = global_values(S, &document, Some("/books/b/main.journal"));
        assert!(!b.values.contains_key("dismissedSuggestions"));
    }

    /// The exchange-rate list names the books' own commodities, so it is
    /// kept per ledger, and a ledger's `ledgeline.toml` may set it (and be
    /// pinned to it) like `autoPrices`. Ticking one wakes the price updater.
    #[test]
    fn exchange_rates_are_kept_per_ledger_or_in_the_ledgers_file() {
        assert!(S.is_per_ledger("exchangeRates"));
        assert!(PINNABLE.contains(&"exchangeRates"));
        assert!(AUTO_PRICE_KEYS.contains(&"exchangeRates"));

        let patch = Patch::from_json(S, &json!({"exchangeRates": ["€", " £ ", "€"]})).unwrap();
        let mut document = DocumentMut::new();
        patch_global(S, &mut document, Some("/books/a/main.journal"), &patch).unwrap();
        assert_eq!(
            document.to_string(),
            "[ledgers.\"/books/a/main.journal\"]\nexchangeRates = [\"€\", \"£\"]\n"
        );
        let a = global_values(S, &document, Some("/books/a/main.journal"));
        assert_eq!(
            a.values.get("exchangeRates"),
            Some(&PrefValue::Filters(vec!["€".to_string(), "£".to_string()]))
        );
        let b = global_values(S, &document, Some("/books/b/main.journal"));
        assert!(!b.values.contains_key("exchangeRates"));

        // The ledger's own file wins, as for every key it sets.
        let (prefs, issues) = effective("[ui]\nexchangeRates = [\"$\", \"\"]\n", "");
        assert_eq!(prefs["exchangeRates"], json!(["$"]));
        assert_eq!(issues.len(), 1, "the blank entry is noted: {issues:?}");
        assert!(Pin::from_json(S, &json!({"key": "exchangeRates", "pinned": true})).is_ok());
        assert!(Patch::from_json(S, &json!({"exchangeRates": ["€", ""]})).is_err());
        assert!(Patch::from_json(S, &json!({"exchangeRates": "€"})).is_err());
    }

    #[test]
    fn a_per_ledger_save_needs_a_ledger_and_keeps_a_non_table_entry() {
        let patch = Patch::from_json(S, &json!({"lastProjectionId": "x.journal"})).unwrap();
        let mut document = DocumentMut::new();
        patch_global(S, &mut document, None, &patch).unwrap();
        assert_eq!(document.to_string(), "", "nowhere to remember it");

        let mut document = parse("ledgers = 3\n");
        assert!(matches!(
            patch_global(S, &mut document, Some("/a.journal"), &patch),
            Err(UiPrefsError::Conflict(_))
        ));
    }

    #[test]
    fn a_non_table_ui_is_reported_and_sets_no_key() {
        let document = parse("ui = 5\n");
        assert_eq!(ledger_layer(S, &document).issues.len(), 1);
        assert!(local_keys(S, &document).is_empty());
        assert!(local_keys(S, &parse("[ui]\n")).is_empty());
    }

    #[test]
    fn a_ledger_file_sets_the_value_keys_in_its_ui_table_per_leaf() {
        let document = parse(
            "matchLookback = 5\n[ui]\nmatchWindow = \"bad\"\ninsightsTab = \"balances\"\n\
             [ui.reviewMaxDays]\nx = 1\n[ui.columns]\nstatus = false\n",
        );
        assert_eq!(
            local_keys(S, &document),
            ["columns.status", "insightsTab", "matchWindow"],
            "a bad value still counts; a table, a root key and an absent leaf do not"
        );
        let inline = parse("ui = { matchWindow = 5, columns = { date = true } }\n");
        assert_eq!(local_keys(S, &inline), ["columns.date", "matchWindow"]);
    }

    #[test]
    fn a_patch_splits_by_key_and_by_leaf() {
        let patch = Patch::from_json(
            S,
            &json!({
                "matchWindow": 7,
                "matchLookback": 9,
                "columns": {"status": false, "date": false},
            }),
        )
        .expect("patch");
        let (local, rest) = patch.split(|key| ["matchWindow", "columns.status"].contains(&key));
        assert_eq!(
            local.values.keys().copied().collect::<Vec<_>>(),
            ["columns.status", "matchWindow"]
        );
        assert_eq!(
            rest.values.keys().copied().collect::<Vec<_>>(),
            ["columns.date", "matchLookback"]
        );
    }

    #[test]
    fn a_patch_is_strict() {
        let ok = Patch::from_json(
            S,
            &json!({
                "columns": {"date": false},
                "lastProjectionId": null,
                "benchmarks": ["SPY", "SPY"],
                "matchWindow": 60,
            }),
        )
        .expect("valid patch");
        assert_eq!(ok.values.len(), 4);
        assert_eq!(
            ok.values.get("benchmarks"),
            Some(&PrefValue::Tickers(vec!["SPY".to_string()]))
        );
        for bad in [
            json!([]),
            json!({"nope": true}),
            json!({"columns": true}),
            json!({"columns": {"nope": true}}),
            json!({"matchWindow": 61}),
            json!({"matchWindow": 1.5}),
            json!({"insightsTab": "nope"}),
            json!({"benchmarks": ["lower"]}),
            json!({"lastProjectionId": 3}),
            json!({"hledgerPath": "/bin/sh"}),
            json!({"columns.date": false}),
        ] {
            assert!(
                matches!(Patch::from_json(S, &bad), Err(UiPrefsError::BadRequest(_))),
                "{bad} must be refused"
            );
        }
    }

    #[test]
    fn patching_keeps_comments_order_and_unknown_keys() {
        let original = "\
# my notes about this ledger
title = \"kept\"   # unknown root key

[ui]
# why I like it narrow
matchWindow = 5   # trailing comment
someFutureKey = \"kept too\"

[ui.columns]
date = true # keep me

[other]
x = 1
";
        let mut document = parse(original);
        let patch = Patch::from_json(
            S,
            &json!({
                "matchWindow": 7,
                "columns": {"date": false, "amount": false},
                "insightsOpen": false,
            }),
        )
        .expect("patch");
        let ui = document["ui"].as_table_like_mut().expect("[ui]");
        patch_table(ui, false, LEDGER_FILE, "ui.", &patch).expect("patched");
        let written = document.to_string();
        let expected = "\
# my notes about this ledger
title = \"kept\"   # unknown root key

[ui]
# why I like it narrow
matchWindow = 7   # trailing comment
someFutureKey = \"kept too\"
insightsOpen = false

[ui.columns]
date = false # keep me
amount = false

[other]
x = 1
";
        assert_eq!(written, expected);
    }

    #[test]
    fn a_global_document_takes_keys_at_its_root_and_groups_as_tables() {
        let mut document = parse("# mine\nmatchWindow = 3 # narrow\n");
        let patch = Patch::from_json(
            S,
            &json!({"reviewMarkers": false, "columns": {"status": false}}),
        )
        .expect("patch");
        patch_table(document.as_table_mut(), false, GLOBAL_FILE, "", &patch).expect("patched");
        assert_eq!(
            document.to_string(),
            "# mine\nmatchWindow = 3 # narrow\nreviewMarkers = false\n\n[columns]\nstatus = false\n"
        );
        let layer = read_layer(S, document.as_table(), GLOBAL_FILE, "");
        assert!(layer.issues.is_empty());
        assert_eq!(layer.values.len(), 3);
    }

    #[test]
    fn an_inline_table_is_patched_inline() {
        let mut document = parse("ui = { matchWindow = 5, columns = { date = true } }\n");
        let patch = Patch::from_json(S, &json!({"columns": {"date": false}, "matchWindow": 6}))
            .expect("patch");
        let ui = document["ui"].as_table_like_mut().expect("ui");
        patch_table(ui, true, LEDGER_FILE, "ui.", &patch).expect("patched");
        let layer = ledger_layer(S, &parse(&document.to_string()));
        assert_eq!(
            layer.values.get("columns.date"),
            Some(&PrefValue::Flag(false))
        );
        assert_eq!(layer.values.get("matchWindow"), Some(&PrefValue::Whole(6)));
    }

    #[test]
    fn a_non_table_group_is_never_overwritten() {
        let patch = Patch::from_json(S, &json!({"columns": {"date": false}})).expect("patch");
        let mut document = parse("columns = 3\n");
        assert!(matches!(
            patch_table(document.as_table_mut(), false, GLOBAL_FILE, "", &patch),
            Err(UiPrefsError::Conflict(_))
        ));
    }

    /// A `ui-prefs.toml` written by a NEWER build: keys and tables this build
    /// has never heard of, a choice value from a later release, a known key
    /// with the wrong type, and a ledger table with future keys. Reading it
    /// never fails: the unknowns are ignored, the unusable values fall back to
    /// their defaults with an issue each, and a save from this build keeps
    /// every byte it does not own.
    #[test]
    fn a_global_file_from_a_future_version_reads_and_saves_without_losing_anything() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(GLOBAL_FILE);
        let future = "\
# written by a later Ledgeline
theme = \"aurora-2031\"
checkForUpdates = \"weekly\"
uiScale = \"large\"
matchWindow = 6
hologramMode = true
newFangledList = [1, 2, 3]

[futureFeature]
enabled = true
nested = { deep = \"value\" }

[columns]
date = true
sparkline = \"yes\"

[ledgers.\"/books/a/main.journal\"]
lastProjectionId = \"plan.journal\"
someFutureLedgerKey = 42
";
        std::fs::write(&path, future).expect("write future file");
        let session = UiPrefsSession::default();
        let ctx = Context {
            schema: S,
            session: &session,
            global_file: Some(path.clone()),
            ledger: LedgerSlot::NoLedger,
            ledger_id: Some("/books/a/main.journal".to_string()),
        };
        let read = current(&ctx);
        let prefs = read.prefs();
        assert_eq!(prefs["theme"], "default", "a future theme falls back");
        assert_eq!(
            prefs["checkForUpdates"], "ask",
            "a future choice falls back"
        );
        assert_eq!(prefs["uiScale"], 100, "a wrong type falls back");
        assert_eq!(
            prefs["matchWindow"], 6,
            "the keys this build knows still read"
        );
        assert_eq!(prefs["lastProjectionId"], "plan.journal");
        assert!(prefs.get("hologramMode").is_none(), "unknown keys stay out");
        assert!(prefs.get("futureFeature").is_none());
        let flagged: Vec<&str> = read
            .issues
            .iter()
            .filter_map(|issue| issue.key.as_deref())
            .collect();
        for key in ["theme", "checkForUpdates", "uiScale"] {
            assert!(flagged.contains(&key), "{key} not flagged: {flagged:?}");
        }
        assert!(
            !flagged
                .iter()
                .any(|key| key.contains("hologram") || key.contains("future")),
            "unknown keys are not issues: {flagged:?}"
        );

        let patch = Patch::from_json(S, &json!({"matchWindow": 9})).expect("patch");
        apply(&ctx, &patch).expect("a save over a future file succeeds");
        let written = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(
            written,
            future.replace("matchWindow = 6", "matchWindow = 9"),
            "a save changes only the key it sets"
        );
    }

    #[test]
    fn every_spec_default_survives_a_toml_round_trip() {
        for spec in S.specs {
            let value = spec.kind.default_value();
            let item = Item::Value(value.to_toml());
            let (back, note) = spec.kind.check_toml(&item).expect("default reads back");
            assert_eq!(back, value, "{}", spec.key);
            assert_eq!(note, None);
            assert_eq!(
                spec.kind.check_json(&value.to_json()),
                Ok(value),
                "{}",
                spec.key
            );
        }
    }
}
