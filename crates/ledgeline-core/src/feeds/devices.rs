//! Sync state shared between devices: one `.ledgeline-sync-<device>.toml` per
//! device in the books root.
//!
//! ```toml
//! # Ledgeline sync state for one device. Each device writes only its own file;
//! # Ledgeline reads them all. Safe to delete: the device starts afresh.
//! version = 1
//! device = "7f3c9a41e2b8"
//! updated = 2026-12-14T15:02:11Z
//!
//! [connection.simplefin-main]
//! last_success = 2026-12-14T15:02:11Z
//! fetched_through = 2026-12-14
//! running = { started = 2026-12-14T15:01:40Z, expires = 2026-12-14T15:11:40Z, app = "reporter" }
//! requests = [
//!   2026-12-14T09:00:03Z,
//!   2026-12-14T15:02:00Z,
//! ]
//!
//! [source.amazon]
//! last_success = 2026-12-14T15:02:09Z
//! fetched_through = 2026-12-13
//! seen = [
//!   "2026-12-01 112-3345-1",
//! ]
//! latest = { date = 2026-12-13, count = 2 }
//! files = [
//!   { path = "2026/imports/amazon-dec.csv", size = 18231, modified = 2026-12-13T21:04:00Z },
//! ]
//! ```
//!
//! Each device writes only its own file and reads every file, then [`merge`]s
//! them. The merged view answers three questions:
//! - **the shared schedule**: [`is_due`] is false while *any* device synced
//!   within the interval, so devices take turns;
//! - **where the next fetch starts**: [`fetch_start`], the newest
//!   `fetched_through`;
//! - **the lock**: a `running` claim with an expiry. [`claim_status`] says
//!   whether another device holds it, and [`settle_winner`] picks one device
//!   when two claimed at once. Every device applies the same rule, so they
//!   agree without talking.
//!
//! It also converts between the merged dedup state and hledger's own
//! `.seen.<csv>` / `.latest.<csv>` files ([`seen_text`], [`parse_seen`],
//! [`latest_text`], [`parse_latest`]), which the importer writes into a
//! private staging folder before hledger runs and reads back afterwards.
//!
//! # No I/O
//!
//! Nothing here touches the filesystem, the network or the clock. Every "now"
//! is a parameter in epoch seconds (UTC), so tests run on fake clocks.
//!
//! # Untrusted input
//!
//! The files travel with the books (a cloud folder, a git repo), so [`parse`]
//! treats them like `ledgeline.toml`:
//! - over [`MAX_FILE_BYTES`], or not TOML, or the wrong `version`, or no valid
//!   `device`: an error the caller logs before skipping that one file;
//! - an unknown key is ignored, and a bad entry or field is dropped with a
//!   warning, so one damaged section hides nothing else;
//! - connection and source ids follow the same rules as in `ledgeline.toml`.
//!
//! [`merge`] then limits what a broken clock or a hostile file could abuse:
//! - a `last_success` more than [`CLOCK_SKEW_SECS`] in the future is dropped,
//!   so no file can say "synced just now" forever;
//! - a request time that far ahead counts as now;
//! - `fetched_through` is capped at tomorrow (UTC), and a `latest` dated after
//!   tomorrow is kept apart ([`MergedSource::latest_too_new`]), so a source
//!   that needs it stops with a problem instead of skipping every row, or
//!   importing every row again as if it had no `latest`;
//! - a claim lasts at most [`CLAIM_TTL_SECS`] from its start or last renewal,
//!   and one started or renewed in the future is ignored, so no file can hold
//!   the lock forever.
//!
//! The device id is always the one *inside* the file. A cloud conflict copy
//! (`… (conflicted copy).toml`, `… 2.toml`) is merged like any other file,
//! which is harmless because every field merges as a union or a maximum.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use toml_edit::{
    Array, Date, Datetime, DocumentMut, InlineTable, Item, Offset, Table, TableLike, Time, Value,
};

use super::config::{check_books_path, check_connection_id, check_source_id};
use super::sanitize;
use crate::reports::periods::{civil_from_days, days_from_civil};

/// The format version this module reads and writes.
pub const VERSION: i64 = 1;

/// The largest device file [`parse`] reads. `seen` grows by about 30 bytes per
/// imported row, so this holds well over 100,000 rows.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

/// How far in the future another device's clock may be before its times are
/// clamped to now.
pub const CLOCK_SKEW_SECS: i64 = 5 * 60;

/// How long a `running` claim lasts. A run renews it; a crash leaves one that
/// expires. [`merge`] caps every claim at `started` plus this.
pub const CLAIM_TTL_SECS: i64 = 10 * 60;

/// How many UTC days of request timestamps a device keeps: today and the two
/// before, as the server's `sync-state.json` does, for a clock that moved.
pub const REQUEST_DAYS_KEPT: i64 = 3;

/// The most request timestamps read or kept per connection. SimpleFIN allows
/// a few dozen a day, so this only bounds a hostile file.
pub const MAX_REQUESTS: usize = 1_000;

/// The longest `seen` entry kept.
const MAX_SEEN_BYTES: usize = 1_024;

/// The most warnings one parse reports; the rest are counted.
const MAX_WARNINGS: usize = 50;

const FILE_PREFIX: &str = ".ledgeline-sync-";
const FILE_SUFFIX: &str = ".toml";
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;

/// 9999-12-31T23:59:59Z: the last second a TOML datetime can hold.
const MAX_EPOCH: i64 = 253_402_300_799;

const HEADER: &str = "# Ledgeline sync state for one device. Each device writes only its own file;\n\
                      # Ledgeline reads them all. Safe to delete: the device starts afresh.\n";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A device's id: 12 lowercase hex digits, random, made on its first sync.
/// Never a host or user name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(String);

impl DeviceId {
    /// The id's length in characters.
    pub const LEN: usize = 12;

    /// `text` as an id, if it is exactly 12 lowercase hex digits.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        is_device_id(text).then(|| Self(text.to_string()))
    }

    /// The id spelled from 6 random bytes (the caller supplies the
    /// randomness).
    #[must_use]
    pub fn from_bytes(bytes: [u8; 6]) -> Self {
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// The id's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_device_id(text: &str) -> bool {
    text.len() == DeviceId::LEN && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Which app holds a claim. Anything this version doesn't know reads as
/// [`App::Unknown`], never as an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum App {
    /// The Ledgeline desktop app.
    Ledgeline,
    /// Ledgeline Reporter.
    Reporter,
    /// A command-line tool.
    Cli,
    /// A name this version doesn't know, or none.
    Unknown,
}

impl App {
    /// The app named `text`.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text {
            "ledgeline" => Self::Ledgeline,
            "reporter" => Self::Reporter,
            "cli" => Self::Cli,
            _ => Self::Unknown,
        }
    }

    /// The name written to the file.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ledgeline => "ledgeline",
            Self::Reporter => "reporter",
            Self::Cli => "cli",
            Self::Unknown => "unknown",
        }
    }
}

/// A calendar date, as days after 1970-01-01.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SyncDate(i64);

impl SyncDate {
    /// The date `days` days after 1970-01-01.
    #[must_use]
    pub const fn from_days(days: i64) -> Self {
        Self(days)
    }

    /// The UTC date of epoch second `epoch`.
    #[must_use]
    pub const fn of_epoch(epoch: i64) -> Self {
        Self(epoch.div_euclid(DAY))
    }

    /// A real calendar date written `YYYY-MM-DD`.
    #[must_use]
    pub fn from_iso(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let shaped = bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
        if !shaped {
            return None;
        }
        let field = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
        civil_days(field(0..4)?, field(5..7)?, field(8..10)?).map(Self)
    }

    /// Days after 1970-01-01.
    #[must_use]
    pub const fn days(self) -> i64 {
        self.0
    }

    /// `YYYY-MM-DD`.
    #[must_use]
    pub fn iso(self) -> String {
        let (year, month, day) = civil_from_days(self.0);
        format!("{year:04}-{month:02}-{day:02}")
    }
}

impl fmt::Display for SyncDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.iso())
    }
}

/// "This device is running this unit until `expires`."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claim {
    /// When the claim was made, epoch seconds. Orders the settle.
    pub started: i64,
    /// When it was last renewed, epoch seconds, if ever.
    pub renewed: Option<i64>,
    /// When it lapses unless renewed, epoch seconds. [`merge`] caps it at
    /// the later of `started` and `renewed`, plus [`CLAIM_TTL_SECS`].
    pub expires: i64,
    /// The app that made it.
    pub app: App,
}

/// What every unit (connection or source) records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    /// The last run that finished, epoch seconds.
    pub last_success: Option<i64>,
    /// The as-of date the next fetch starts from (less any overlap).
    pub fetched_through: Option<SyncDate>,
    /// This device's claim, while it runs the unit.
    pub running: Option<Claim>,
}

/// hledger's date dedup state: the newest date imported, and how many rows on
/// that date.
///
/// Ordered by date, then count, which is how two of them merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Latest {
    /// The newest row date imported.
    pub date: SyncDate,
    /// How many rows on that date were imported (at least 1).
    pub count: u32,
}

/// A file a watch last read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileStamp {
    /// Relative to the books folder, `/`-separated.
    pub path: String,
    /// Bytes.
    pub size: u64,
    /// Modification time, epoch seconds.
    pub modified: i64,
}

/// A source's import state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dedup {
    /// `DATE ID` per row imported by rules with `dedup uid`.
    pub seen: BTreeSet<String>,
    /// For rules using hledger's date dedup.
    pub latest: Option<Latest>,
    /// What a watch last read, to skip an unchanged watch.
    pub files: Vec<FileStamp>,
}

/// One `[connection.<id>]`: a SimpleFIN connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionState {
    /// Times and claim.
    pub progress: Progress,
    /// When this device sent each SimpleFIN request, epoch seconds, oldest
    /// first. One entry per request, so two in the same second appear twice.
    pub requests: Vec<i64>,
}

/// One `[source.<id>]`: a `[[sync.source]]` by id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceState {
    /// Times and claim.
    pub progress: Progress,
    /// What hledger needs to skip rows already imported.
    pub dedup: Dedup,
}

/// One device's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFile {
    /// The device that wrote it.
    pub device: DeviceId,
    /// When it was last written, epoch seconds.
    pub updated: i64,
    /// By connection id.
    pub connections: BTreeMap<String, ConnectionState>,
    /// By source id.
    pub sources: BTreeMap<String, SourceState>,
}

/// A connection or a source, by id: the unit that is scheduled and locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit<'a> {
    /// A `[[sync.connection]]` id.
    Connection(&'a str),
    /// A `[[sync.source]]` id.
    Source(&'a str),
}

/// A value read from untrusted text, with what was dropped along the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed<T> {
    /// What was read.
    pub value: T,
    /// One line per dropped entry or field, safe to log.
    pub warnings: Vec<String>,
}

/// Why a device file was skipped as a whole.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeviceFileError {
    /// Over [`MAX_FILE_BYTES`].
    #[error("the sync state file is {bytes} bytes, over the {MAX_FILE_BYTES}-byte limit")]
    TooLarge {
        /// The file's size.
        bytes: usize,
    },
    /// Not TOML. The text is sanitized.
    #[error("the sync state file isn't valid TOML: {0}")]
    InvalidToml(String),
    /// `version` missing or not one this version reads.
    #[error("the sync state file's version isn't {VERSION}")]
    Version,
    /// `device` missing or not 12 lowercase hex digits.
    #[error("the sync state file has no valid `device` id")]
    Device,
}

// ---------------------------------------------------------------------------
// File names
// ---------------------------------------------------------------------------

/// `.ledgeline-sync-<device>.toml`: the file `device` writes.
#[must_use]
pub fn file_name(device: &DeviceId) -> String {
    format!("{FILE_PREFIX}{device}{FILE_SUFFIX}")
}

/// Whether `name` is a device file, including a cloud conflict copy:
/// `.ledgeline-sync-<id> (conflicted copy …).toml` (Dropbox, Google Drive's
/// `(1)`) or `.ledgeline-sync-<id> 2.toml` (iCloud).
///
/// The id in the name only picks files out of a folder; the device a file
/// belongs to is always the `device` inside it.
#[must_use]
pub fn is_device_file(name: &str) -> bool {
    let Some(middle) = name
        .strip_prefix(FILE_PREFIX)
        .and_then(|rest| rest.strip_suffix(FILE_SUFFIX))
    else {
        return false;
    };
    let Some((id, rest)) = middle.split_at_checked(DeviceId::LEN) else {
        return false;
    };
    is_device_id(id) && (rest.is_empty() || is_numbered_copy(rest) || is_conflict_copy(rest))
}

/// ` 2`: iCloud's copy.
fn is_numbered_copy(rest: &str) -> bool {
    rest.strip_prefix(' ')
        .is_some_and(|n| (1..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// ` (…)`: Dropbox's "conflicted copy", Google Drive's `(1)`.
fn is_conflict_copy(rest: &str) -> bool {
    rest.strip_prefix(" (")
        .and_then(|inner| inner.strip_suffix(')'))
        .is_some_and(|inner| {
            !inner.is_empty()
                && inner.len() <= 200
                && !inner
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '/' | '\\'))
        })
}

// ---------------------------------------------------------------------------
// Parse
// ---------------------------------------------------------------------------

/// Warnings, capped so a hostile file can't flood the log.
#[derive(Default)]
struct Warnings {
    kept: Vec<String>,
    more: usize,
}

impl Warnings {
    fn push(&mut self, warning: String) {
        if self.kept.len() < MAX_WARNINGS {
            self.kept.push(warning);
        } else {
            self.more += 1;
        }
    }

    fn finish(mut self) -> Vec<String> {
        if self.more > 0 {
            self.kept.push(format!("…and {} more", self.more));
        }
        self.kept
    }
}

/// Read a device file.
///
/// # Errors
/// The file is too big, isn't TOML, has another `version` or no valid
/// `device`: the caller logs it and skips the file.
pub fn parse(text: &str) -> Result<Parsed<DeviceFile>, DeviceFileError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(DeviceFileError::TooLarge { bytes: text.len() });
    }
    let document = text.parse::<DocumentMut>().map_err(|error| {
        let message = error.to_string();
        let line = message
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        DeviceFileError::InvalidToml(sanitize(line))
    })?;
    let root = document.as_table();
    if root.get("version").and_then(Item::as_integer) != Some(VERSION) {
        return Err(DeviceFileError::Version);
    }
    let device = root
        .get("device")
        .and_then(Item::as_str)
        .and_then(DeviceId::parse)
        .ok_or(DeviceFileError::Device)?;
    let mut warnings = Warnings::default();
    let updated = read_time(root, "updated", "the file", &mut warnings).unwrap_or(0);
    let connections = read_units(root, "connection", check_connection_id, &mut warnings)
        .into_iter()
        .map(|(id, table)| {
            let context = format!("connection.{id}");
            let state = ConnectionState {
                progress: read_progress(table, &context, &mut warnings),
                requests: read_requests(table, &context, &mut warnings),
            };
            (id.to_string(), state)
        })
        .collect();
    let sources = read_units(root, "source", check_source_id, &mut warnings)
        .into_iter()
        .map(|(id, table)| {
            let context = format!("source.{id}");
            let state = SourceState {
                progress: read_progress(table, &context, &mut warnings),
                dedup: Dedup {
                    seen: read_seen(table, &context, &mut warnings),
                    latest: read_latest(table, &context, &mut warnings),
                    files: read_files(table, &context, &mut warnings),
                },
            };
            (id.to_string(), state)
        })
        .collect();
    Ok(Parsed {
        value: DeviceFile {
            device,
            updated,
            connections,
            sources,
        },
        warnings: warnings.finish(),
    })
}

/// The `[<key>.<id>]` tables whose id passes `check`.
fn read_units<'a>(
    root: &'a Table,
    key: &str,
    check: fn(&str) -> Result<(), String>,
    warnings: &mut Warnings,
) -> Vec<(&'a str, &'a dyn TableLike)> {
    let Some(item) = root.get(key) else {
        return Vec::new();
    };
    let Some(parent) = item.as_table_like() else {
        warnings.push(format!("`{key}` isn't a table; ignored"));
        return Vec::new();
    };
    parent
        .iter()
        .filter_map(|(id, item)| {
            if let Err(why) = check(id) {
                warnings.push(format!("skipped a `{key}` entry: {why}"));
                return None;
            }
            let table = item.as_table_like();
            if table.is_none() {
                warnings.push(format!("`{key}.{id}` isn't a table; ignored"));
            }
            table.map(|table| (id, table))
        })
        .collect()
}

fn read_progress(table: &dyn TableLike, context: &str, warnings: &mut Warnings) -> Progress {
    Progress {
        last_success: read_time(table, "last_success", context, warnings),
        fetched_through: read_date(table, "fetched_through", context, warnings),
        running: read_claim(table, context, warnings),
    }
}

/// `key` as a datetime; absent is `None`, anything else is warned about.
fn read_time(
    table: &dyn TableLike,
    key: &str,
    context: &str,
    warnings: &mut Warnings,
) -> Option<i64> {
    let item = table.get(key)?;
    let time = item.as_datetime().and_then(epoch_of);
    if time.is_none() {
        warnings.push(format!("{context}: `{key}` isn't a date and time; ignored"));
    }
    time
}

fn read_date(
    table: &dyn TableLike,
    key: &str,
    context: &str,
    warnings: &mut Warnings,
) -> Option<SyncDate> {
    let item = table.get(key)?;
    let date = item.as_datetime().and_then(date_of);
    if date.is_none() {
        warnings.push(format!("{context}: `{key}` isn't a date; ignored"));
    }
    date
}

fn read_claim(table: &dyn TableLike, context: &str, warnings: &mut Warnings) -> Option<Claim> {
    let item = table.get("running")?;
    let claim = item.as_table_like().and_then(|running| {
        let time = |key| running.get(key)?.as_datetime().and_then(epoch_of);
        // `renewed` is optional, but one that isn't a time spoils the claim.
        let renewed = match running.get("renewed") {
            None => None,
            Some(_) => Some(time("renewed")?),
        };
        Some(Claim {
            started: time("started")?,
            renewed,
            expires: time("expires")?,
            app: running
                .get("app")
                .and_then(Item::as_str)
                .map_or(App::Unknown, App::parse),
        })
    });
    if claim.is_none() {
        warnings.push(format!(
            "{context}: `running` needs `started` and `expires` times (and `renewed`, if any, a time); ignored"
        ));
    }
    claim
}

/// The values of array `key`, or `None` (warned) when it isn't one.
fn read_array<'a>(
    table: &'a dyn TableLike,
    key: &str,
    context: &str,
    warnings: &mut Warnings,
) -> Option<&'a Array> {
    let array = table.get(key)?.as_array();
    if array.is_none() {
        warnings.push(format!("{context}: `{key}` isn't a list; ignored"));
    }
    array
}

fn warn_dropped(warnings: &mut Warnings, context: &str, key: &str, dropped: usize, what: &str) {
    if dropped > 0 {
        warnings.push(format!(
            "{context}: dropped {dropped} `{key}` entr{} that {what}",
            if dropped == 1 { "y" } else { "ies" }
        ));
    }
}

fn read_requests(table: &dyn TableLike, context: &str, warnings: &mut Warnings) -> Vec<i64> {
    let Some(array) = read_array(table, "requests", context, warnings) else {
        return Vec::new();
    };
    let mut times: Vec<i64> = array
        .iter()
        .filter_map(|value| value.as_datetime().and_then(epoch_of))
        .collect();
    warn_dropped(
        warnings,
        context,
        "requests",
        array.len() - times.len(),
        "aren't dates and times",
    );
    times.sort_unstable();
    keep_newest_requests(&mut times, context, warnings);
    times
}

/// Keep at most [`MAX_REQUESTS`], the newest.
fn keep_newest_requests(times: &mut Vec<i64>, context: &str, warnings: &mut Warnings) {
    if times.len() > MAX_REQUESTS {
        let extra = times.len() - MAX_REQUESTS;
        times.drain(..extra);
        warn_dropped(warnings, context, "requests", extra, "were over the limit");
    }
}

fn read_seen(table: &dyn TableLike, context: &str, warnings: &mut Warnings) -> BTreeSet<String> {
    let Some(array) = read_array(table, "seen", context, warnings) else {
        return BTreeSet::new();
    };
    let mut bad = 0;
    let seen = array
        .iter()
        .filter_map(|value| {
            let entry = value.as_str().and_then(seen_entry);
            bad += usize::from(entry.is_none());
            entry
        })
        .collect();
    warn_dropped(warnings, context, "seen", bad, "aren't `DATE ID` text");
    seen
}

fn read_latest(table: &dyn TableLike, context: &str, warnings: &mut Warnings) -> Option<Latest> {
    let item = table.get("latest")?;
    let latest = item.as_table_like().and_then(|latest| {
        Some(Latest {
            date: latest.get("date")?.as_datetime().and_then(date_of)?,
            count: latest
                .get("count")?
                .as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)?,
        })
    });
    if latest.is_none() {
        warnings.push(format!(
            "{context}: `latest` needs a `date` and a positive `count`; ignored"
        ));
    }
    latest
}

fn read_files(table: &dyn TableLike, context: &str, warnings: &mut Warnings) -> Vec<FileStamp> {
    let Some(item) = table.get("files") else {
        return Vec::new();
    };
    // `files = [{…}]` or `[[source.x.files]]`: either reads.
    let entries: Vec<Option<&dyn TableLike>> = if let Some(array) = item.as_array() {
        array
            .iter()
            .map(|value| value.as_inline_table().map(|t| t as &dyn TableLike))
            .collect()
    } else if let Some(tables) = item.as_array_of_tables() {
        tables.iter().map(|t| Some(t as &dyn TableLike)).collect()
    } else {
        warnings.push(format!("{context}: `files` isn't a list; ignored"));
        return Vec::new();
    };
    let total = entries.len();
    let mut files: Vec<FileStamp> = entries
        .into_iter()
        .flatten()
        .filter_map(file_stamp)
        .collect();
    warn_dropped(
        warnings,
        context,
        "files",
        total - files.len(),
        "need a books `path`, a `size` and a `modified` time",
    );
    files.sort();
    files.dedup();
    files
}

fn file_stamp(table: &dyn TableLike) -> Option<FileStamp> {
    let path = table.get("path")?.as_str()?;
    check_books_path("path", path, false).ok()?;
    Some(FileStamp {
        path: path.to_string(),
        size: table
            .get("size")?
            .as_integer()
            .and_then(|n| u64::try_from(n).ok())?,
        modified: table.get("modified")?.as_datetime().and_then(epoch_of)?,
    })
}

// ---------------------------------------------------------------------------
// Serialize
// ---------------------------------------------------------------------------

/// The file's text: a header saying what it is, then the tables sorted by id,
/// `seen` sorted and one entry per line, so diffs stay small.
#[must_use]
pub fn serialize(file: &DeviceFile) -> String {
    let mut document = DocumentMut::new();
    let root = document.as_table_mut();
    root.insert("version", toml_edit::value(VERSION));
    root.insert("device", toml_edit::value(file.device.as_str()));
    root.insert("updated", toml_edit::value(datetime_of(file.updated)));
    if !file.connections.is_empty() {
        root.insert(
            "connection",
            unit_tables(&file.connections, |state| {
                let mut table = progress_table(&state.progress);
                let mut requests = state.requests.clone();
                requests.sort_unstable();
                if !requests.is_empty() {
                    table.insert(
                        "requests",
                        Item::Value(listed(requests.into_iter().map(|t| datetime_of(t).into()))),
                    );
                }
                table
            }),
        );
    }
    if !file.sources.is_empty() {
        root.insert(
            "source",
            unit_tables(&file.sources, |state| {
                let mut table = progress_table(&state.progress);
                let dedup = &state.dedup;
                if !dedup.seen.is_empty() {
                    table.insert(
                        "seen",
                        Item::Value(listed(dedup.seen.iter().map(|s| s.as_str().into()))),
                    );
                }
                if let Some(latest) = dedup.latest {
                    let mut inline = InlineTable::new();
                    inline.insert("date", toml_date(latest.date).into());
                    inline.insert("count", i64::from(latest.count).into());
                    table.insert("latest", inline_item(inline));
                }
                if !dedup.files.is_empty() {
                    let mut files = dedup.files.clone();
                    files.sort();
                    table.insert(
                        "files",
                        Item::Value(listed(files.iter().map(|file| {
                            let mut inline = InlineTable::new();
                            inline.insert("path", file.path.as_str().into());
                            inline.insert(
                                "size",
                                i64::try_from(file.size).unwrap_or(i64::MAX).into(),
                            );
                            inline.insert("modified", datetime_of(file.modified).into());
                            inline.fmt();
                            Value::InlineTable(inline)
                        }))),
                    );
                }
                table
            }),
        );
    }
    format!("{HEADER}{document}")
}

/// `[<parent>.<id>]` per entry, in id order, under an implicit parent.
fn unit_tables<T>(entries: &BTreeMap<String, T>, build: impl Fn(&T) -> Table) -> Item {
    let mut parent = Table::new();
    parent.set_implicit(true);
    for (id, entry) in entries {
        parent.insert(id, Item::Table(build(entry)));
    }
    Item::Table(parent)
}

fn progress_table(progress: &Progress) -> Table {
    let mut table = Table::new();
    if let Some(time) = progress.last_success {
        table.insert("last_success", toml_edit::value(datetime_of(time)));
    }
    if let Some(date) = progress.fetched_through {
        table.insert("fetched_through", toml_edit::value(toml_date(date)));
    }
    if let Some(claim) = progress.running {
        let mut inline = InlineTable::new();
        inline.insert("started", datetime_of(claim.started).into());
        if let Some(renewed) = claim.renewed {
            inline.insert("renewed", datetime_of(renewed).into());
        }
        inline.insert("expires", datetime_of(claim.expires).into());
        inline.insert("app", claim.app.as_str().into());
        table.insert("running", inline_item(inline));
    }
    table
}

fn inline_item(mut inline: InlineTable) -> Item {
    inline.fmt();
    Item::Value(Value::InlineTable(inline))
}

/// An array with one value per line and a trailing comma.
fn listed(values: impl IntoIterator<Item = Value>) -> Value {
    let mut array = Array::new();
    for mut value in values {
        value.decor_mut().set_prefix("\n  ");
        value.decor_mut().set_suffix("");
        array.push_formatted(value);
    }
    if !array.is_empty() {
        array.set_trailing("\n");
        array.set_trailing_comma(true);
    }
    Value::Array(array)
}

// ---------------------------------------------------------------------------
// Time conversions
// ---------------------------------------------------------------------------

/// Days after 1970-01-01 of a real calendar date.
fn civil_days(year: i64, month: i64, day: i64) -> Option<i64> {
    let days = days_from_civil(year, month, day);
    (civil_from_days(days) == (year, month, day)).then_some(days)
}

fn toml_date_days(date: Date) -> Option<i64> {
    civil_days(
        i64::from(date.year),
        i64::from(date.month),
        i64::from(date.day),
    )
}

/// An offset datetime as epoch seconds. A local datetime (no offset) is read
/// as UTC, which is what Ledgeline writes.
fn epoch_of(datetime: &Datetime) -> Option<i64> {
    let days = toml_date_days(datetime.date?)?;
    let time = datetime.time?;
    let second = time.second.unwrap_or(0);
    if time.hour > 23 || time.minute > 59 || second > 60 {
        return None;
    }
    let offset = match datetime.offset {
        None | Some(Offset::Z) => 0,
        Some(Offset::Custom { minutes }) => i64::from(minutes) * 60,
    };
    Some(
        days * DAY
            + i64::from(time.hour) * HOUR
            + i64::from(time.minute) * 60
            + i64::from(second.min(59))
            - offset,
    )
}

/// A date with no time.
fn date_of(datetime: &Datetime) -> Option<SyncDate> {
    if datetime.time.is_some() || datetime.offset.is_some() {
        return None;
    }
    toml_date_days(datetime.date?).map(SyncDate)
}

/// `days` as a TOML date, clamped to years 1970–9999.
fn toml_calendar_date(days: i64) -> Date {
    let (year, month, day) = civil_from_days(days.clamp(0, MAX_EPOCH / DAY));
    Date {
        year: u16::try_from(year).unwrap_or(9999),
        month: u8::try_from(month).unwrap_or(1),
        day: u8::try_from(day).unwrap_or(1),
    }
}

fn toml_date(date: SyncDate) -> Datetime {
    Datetime {
        date: Some(toml_calendar_date(date.0)),
        time: None,
        offset: None,
    }
}

/// Epoch seconds as a UTC datetime, clamped to what TOML can hold.
fn datetime_of(epoch: i64) -> Datetime {
    let epoch = epoch.clamp(0, MAX_EPOCH);
    let seconds = epoch.rem_euclid(DAY);
    let part = |n: i64| u8::try_from(n).unwrap_or(0);
    Datetime {
        date: Some(toml_calendar_date(epoch.div_euclid(DAY))),
        time: Some(Time {
            hour: part(seconds / HOUR),
            minute: part(seconds % HOUR / 60),
            second: Some(part(seconds % 60)),
            nanosecond: None,
        }),
        offset: Some(Offset::Z),
    }
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

/// The newest `last_success`, and the device that recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Success {
    /// Epoch seconds, at most [`CLOCK_SKEW_SECS`] ahead of the merge's now.
    pub at: i64,
    /// Who recorded it ("Imported 2 h ago on another device").
    pub device: DeviceId,
}

/// An unexpired claim, with its device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldClaim {
    /// The device that holds it.
    pub device: DeviceId,
    /// The app on that device.
    pub app: App,
    /// When it was made, epoch seconds.
    pub started: i64,
    /// When it lapses, capped at the later of `started` and `renewed`, plus
    /// [`CLAIM_TTL_SECS`].
    pub expires: i64,
}

/// Every device's progress on one unit, merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergedProgress {
    /// The newest.
    pub last_success: Option<Success>,
    /// The newest, at most tomorrow (UTC).
    pub fetched_through: Option<SyncDate>,
    /// Every claim unexpired at the merge's `now`, earliest first.
    pub claims: Vec<HeldClaim>,
}

/// One connection, merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergedConnection {
    /// Times and claims.
    pub progress: MergedProgress,
    /// Every device's request timestamps, oldest first. Conflict copies of
    /// one device count once.
    pub requests: Vec<i64>,
}

/// One source, merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergedSource {
    /// Times and claims.
    pub progress: MergedProgress,
    /// `seen` united, the newest `latest`, and the `files` of the entry with
    /// the newest `last_success`.
    pub dedup: Dedup,
    /// The newest `latest` dated after tomorrow, which `dedup` leaves out: an
    /// imported row dated ahead, or a broken file. Rows can't be told new by
    /// date until then, so this is never the same as having no `latest`.
    pub latest_too_new: Option<SyncDate>,
}

/// Every device file in the books, merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Merged {
    /// By connection id.
    pub connections: BTreeMap<String, MergedConnection>,
    /// By source id.
    pub sources: BTreeMap<String, MergedSource>,
    /// What the merge dropped as impossible (a `last_success` in the future,
    /// a `latest` after tomorrow), sorted, safe to log.
    pub warnings: Vec<String>,
}

impl Merged {
    /// `unit`'s merged progress, if any device has recorded it.
    #[must_use]
    pub fn progress(&self, unit: Unit<'_>) -> Option<&MergedProgress> {
        match unit {
            Unit::Connection(id) => self.connections.get(id).map(|c| &c.progress),
            Unit::Source(id) => self.sources.get(id).map(|s| &s.progress),
        }
    }
}

/// Whether `time` is more than [`CLOCK_SKEW_SECS`] ahead of `now`.
fn in_the_future(time: i64, now: i64) -> bool {
    time > now.saturating_add(CLOCK_SKEW_SECS)
}

/// A request time more than [`CLOCK_SKEW_SECS`] ahead of `now` counts as
/// `now` (it still counts against today's quota).
fn clamp_time(time: i64, now: i64) -> i64 {
    if in_the_future(time, now) { now } else { time }
}

/// The latest date a `fetched_through` or `latest` may name: tomorrow, UTC
/// (a local date can be a day ahead of UTC).
#[must_use]
pub fn latest_date_allowed(now: i64) -> SyncDate {
    SyncDate(now.div_euclid(DAY) + 1)
}

/// A `last_success` the merge believes: one in the future is dropped, so a
/// static file can't say "synced just now" forever.
fn believable_success(time: Option<i64>, now: i64) -> Option<i64> {
    time.filter(|t| !in_the_future(*t, now))
}

/// A claim as the merge sees it: ignored if it starts or was renewed in the
/// future, capped at TTL after its later of the two, gone once expired.
fn live_claim(device: &DeviceId, claim: &Claim, now: i64) -> Option<HeldClaim> {
    let renewed = claim.renewed.unwrap_or(claim.started);
    if in_the_future(claim.started, now) || in_the_future(renewed, now) {
        return None;
    }
    let expires = claim
        .expires
        .min(claim.started.max(renewed).saturating_add(CLAIM_TTL_SECS));
    (expires > now).then(|| HeldClaim {
        device: device.clone(),
        app: claim.app,
        started: claim.started,
        expires,
    })
}

/// Fold one device's progress into the merged one.
fn merge_progress(
    into: &mut MergedProgress,
    (device, unit): (&DeviceId, &str),
    from: &Progress,
    now: i64,
    warnings: &mut Vec<String>,
) {
    let success = believable_success(from.last_success, now);
    if success.is_none() && from.last_success.is_some() {
        warnings.push(format!(
            "device {device}, {unit}: `last_success` is in the future; ignored"
        ));
    }
    if let Some(at) = success {
        let newer = into
            .last_success
            .as_ref()
            .is_none_or(|old| (at, Reverse(device)) > (old.at, Reverse(&old.device)));
        if newer {
            into.last_success = Some(Success {
                at,
                device: device.clone(),
            });
        }
    }
    into.fetched_through = into.fetched_through.max(
        from.fetched_through
            .map(|d| d.min(latest_date_allowed(now))),
    );
    if let Some(claim) = from
        .running
        .as_ref()
        .and_then(|c| live_claim(device, c, now))
    {
        into.claims.push(claim);
    }
}

fn claim_order(a: &HeldClaim, b: &HeldClaim) -> std::cmp::Ordering {
    (a.started, &a.device, a.expires).cmp(&(b.started, &b.device, b.expires))
}

/// Merge every parsed device file, conflict copies included, as of `now`.
///
/// | Field | Merged as |
/// |---|---|
/// | `last_success` | newest (one in the future is dropped, with a warning) |
/// | `fetched_through` | newest (at most tomorrow, UTC) |
/// | `seen` | union |
/// | `latest` | newest date; same date → larger count (after tomorrow: kept apart as `latest_too_new`, with a warning) |
/// | `files` | the entry with the newest `last_success` (ties: lower device id) |
/// | `requests` | every device's, with conflict copies of one device counted once |
/// | `running` | every unexpired claim, with its device |
#[must_use]
pub fn merge<'a>(files: impl IntoIterator<Item = &'a DeviceFile>, now: i64) -> Merged {
    let mut merged = Merged::default();
    // Per connection, per device: how many requests at each second. Copies of
    // one device share their history, so they combine by the larger count,
    // not the sum; different devices add up.
    let mut requests: BTreeMap<&str, BTreeMap<&DeviceId, BTreeMap<i64, usize>>> = BTreeMap::new();
    // Per source: the `(last_success, device)` whose `files` are kept.
    let mut files_from: BTreeMap<&str, (i64, &DeviceId)> = BTreeMap::new();

    for file in files {
        let device = &file.device;
        for (id, state) in &file.connections {
            let entry = merged.connections.entry(id.clone()).or_default();
            let unit = format!("connection.{id}");
            merge_progress(
                &mut entry.progress,
                (device, &unit),
                &state.progress,
                now,
                &mut merged.warnings,
            );
            let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
            for time in &state.requests {
                *counts.entry(clamp_time(*time, now)).or_default() += 1;
            }
            let known = requests.entry(id).or_default().entry(device).or_default();
            for (time, count) in counts {
                let slot = known.entry(time).or_default();
                *slot = (*slot).max(count);
            }
        }
        for (id, state) in &file.sources {
            let entry = merged.sources.entry(id.clone()).or_default();
            let unit = format!("source.{id}");
            merge_progress(
                &mut entry.progress,
                (device, &unit),
                &state.progress,
                now,
                &mut merged.warnings,
            );
            let dedup = &mut entry.dedup;
            dedup.seen.extend(state.dedup.seen.iter().cloned());
            let latest = state
                .dedup
                .latest
                .filter(|latest| latest.date <= latest_date_allowed(now));
            if let Some(too_new) = state.dedup.latest.filter(|_| latest.is_none()) {
                entry.latest_too_new = entry.latest_too_new.max(Some(too_new.date));
                merged.warnings.push(format!(
                    "device {device}, {unit}: `latest` is after tomorrow; not used"
                ));
            }
            let dedup = &mut entry.dedup;
            dedup.latest = dedup.latest.max(latest);
            let at = believable_success(state.progress.last_success, now).unwrap_or(i64::MIN);
            let replace = files_from
                .get(id.as_str())
                .is_none_or(|(old_at, old_device)| {
                    (at, Reverse(device), &state.dedup.files)
                        > (*old_at, Reverse(*old_device), &dedup.files)
                });
            if replace {
                files_from.insert(id, (at, device));
                dedup.files.clone_from(&state.dedup.files);
            }
        }
    }

    for (id, by_device) in requests {
        if let Some(entry) = merged.connections.get_mut(id) {
            let mut times: Vec<i64> = by_device
                .values()
                .flat_map(|counts| {
                    counts
                        .iter()
                        .flat_map(|(time, count)| std::iter::repeat_n(*time, *count))
                })
                .collect();
            times.sort_unstable();
            entry.requests = times;
        }
    }
    let progresses = merged
        .connections
        .values_mut()
        .map(|c| &mut c.progress)
        .chain(merged.sources.values_mut().map(|s| &mut s.progress));
    for progress in progresses {
        progress.claims.sort_by(claim_order);
        progress.claims.dedup();
    }
    merged.warnings.sort();
    merged.warnings.dedup();
    merged
}

// ---------------------------------------------------------------------------
// Requests (SimpleFIN's daily quota)
// ---------------------------------------------------------------------------

/// How many SimpleFIN requests every device has sent on `now`'s UTC day for
/// `connection`: the count the daily quota is checked against, as
/// `ledgeline-server` counts it per UTC day (`utc_day`, `requests_on`).
#[must_use]
pub fn requests_today(merged: &Merged, connection: &str, now: i64) -> u32 {
    let today = now.div_euclid(DAY);
    let count = merged.connections.get(connection).map_or(0, |c| {
        c.requests
            .iter()
            .filter(|t| t.div_euclid(DAY) == today)
            .count()
    });
    u32::try_from(count).unwrap_or(u32::MAX)
}

// ---------------------------------------------------------------------------
// Lock
// ---------------------------------------------------------------------------

/// Whether a unit is free to run here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimStatus {
    /// No other device holds an unexpired claim.
    Free,
    /// Another device does ("Syncing on another device").
    HeldElsewhere {
        /// The device holding it (the earliest claim, if several).
        device: DeviceId,
        /// The app on that device.
        app: App,
        /// When it started, epoch seconds.
        since: i64,
    },
}

/// Whether another device than `me` holds an unexpired claim on `unit` at
/// `now`. My own claims (from any copy of my file) are ignored.
#[must_use]
pub fn claim_status(merged: &Merged, unit: Unit<'_>, me: &DeviceId, now: i64) -> ClaimStatus {
    merged
        .progress(unit)
        .and_then(|progress| {
            progress
                .claims
                .iter()
                .filter(|claim| &claim.device != me && claim.expires > now)
                .min_by(|a, b| claim_order(a, b))
        })
        .map_or(ClaimStatus::Free, |claim| ClaimStatus::HeldElsewhere {
            device: claim.device.clone(),
            app: claim.app,
            since: claim.started,
        })
}

/// The device that runs `unit` when several claimed it: the earliest
/// unexpired `started`, ties to the lower device id. `None` when nobody holds
/// a claim. Every device applies this same rule after the settle wait.
#[must_use]
pub fn settle_winner(merged: &Merged, unit: Unit<'_>, now: i64) -> Option<DeviceId> {
    merged.progress(unit).and_then(|progress| {
        progress
            .claims
            .iter()
            .filter(|claim| claim.expires > now)
            .min_by(|a, b| claim_order(a, b))
            .map(|claim| claim.device.clone())
    })
}

// ---------------------------------------------------------------------------
// Schedule
// ---------------------------------------------------------------------------

/// Whether auto sync should run `unit`: true unless some device's
/// `last_success` is within `every_hours` of `now`.
#[must_use]
pub fn is_due(merged: &Merged, unit: Unit<'_>, every_hours: u32, now: i64) -> bool {
    let interval = i64::from(every_hours) * HOUR;
    merged
        .progress(unit)
        .and_then(|progress| progress.last_success.as_ref())
        .is_none_or(|success| now.saturating_sub(success.at) >= interval)
}

/// Where the next fetch of `unit` starts: the newest `fetched_through` on any
/// device (the caller subtracts its overlap).
#[must_use]
pub fn fetch_start(merged: &Merged, unit: Unit<'_>) -> Option<SyncDate> {
    merged
        .progress(unit)
        .and_then(|progress| progress.fetched_through)
}

// ---------------------------------------------------------------------------
// Writing my own file
// ---------------------------------------------------------------------------

impl DeviceFile {
    /// An empty file for `device`.
    #[must_use]
    pub fn new(device: DeviceId, now: i64) -> Self {
        Self {
            device,
            updated: now,
            connections: BTreeMap::new(),
            sources: BTreeMap::new(),
        }
    }

    /// `unit`'s progress, if this file records it.
    #[must_use]
    pub fn progress(&self, unit: Unit<'_>) -> Option<&Progress> {
        match unit {
            Unit::Connection(id) => self.connections.get(id).map(|c| &c.progress),
            Unit::Source(id) => self.sources.get(id).map(|s| &s.progress),
        }
    }

    /// `unit`'s progress, created empty if missing.
    pub fn progress_mut(&mut self, unit: Unit<'_>) -> &mut Progress {
        match unit {
            Unit::Connection(id) => {
                &mut self.connections.entry(id.to_string()).or_default().progress
            }
            Unit::Source(id) => &mut self.sources.entry(id.to_string()).or_default().progress,
        }
    }

    /// Claim `unit` for `app`: `started` now, `expires` after
    /// [`CLAIM_TTL_SECS`].
    pub fn set_claim(&mut self, unit: Unit<'_>, app: App, now: i64) {
        self.progress_mut(unit).running = Some(Claim {
            started: now,
            renewed: None,
            expires: now.saturating_add(CLAIM_TTL_SECS),
            app,
        });
        self.updated = now;
    }

    /// Renew my claim on `unit`: `renewed` = now and `expires` = now +
    /// [`CLAIM_TTL_SECS`]; `started` stays, so the settle order doesn't
    /// change. False when I hold no claim on it.
    pub fn renew_claim(&mut self, unit: Unit<'_>, now: i64) -> bool {
        let Some(claim) = self
            .progress_mut_existing(unit)
            .and_then(|p| p.running.as_mut())
        else {
            return false;
        };
        claim.renewed = Some(now);
        claim.expires = now.saturating_add(CLAIM_TTL_SECS);
        self.updated = now;
        true
    }

    /// Drop my claim on `unit` (I lost the settle, or I'm done).
    pub fn clear_claim(&mut self, unit: Unit<'_>, now: i64) {
        if let Some(progress) = self.progress_mut_existing(unit) {
            progress.running = None;
        }
        self.updated = now;
    }

    fn progress_mut_existing(&mut self, unit: Unit<'_>) -> Option<&mut Progress> {
        match unit {
            Unit::Connection(id) => self.connections.get_mut(id).map(|c| &mut c.progress),
            Unit::Source(id) => self.sources.get_mut(id).map(|s| &mut s.progress),
        }
    }

    /// Note one SimpleFIN request for `connection` at `now` (before sending
    /// it), dropping my timestamps older than [`REQUEST_DAYS_KEPT`] days.
    pub fn record_request(&mut self, connection: &str, now: i64) {
        self.connections
            .entry(connection.to_string())
            .or_default()
            .requests
            .push(now);
        self.prune_requests(now);
        self.updated = now;
    }

    /// Drop my request timestamps from before the last [`REQUEST_DAYS_KEPT`]
    /// UTC days, and keep at most [`MAX_REQUESTS`]. Call before writing.
    pub fn prune_requests(&mut self, now: i64) {
        let first_day = now.div_euclid(DAY) - (REQUEST_DAYS_KEPT - 1);
        for state in self.connections.values_mut() {
            state.requests.retain(|t| t.div_euclid(DAY) >= first_day);
            state.requests.sort_unstable();
            keep_newest_requests(&mut state.requests, "", &mut Warnings::default());
        }
    }

    /// Record a finished run of `unit` at `now`: `last_success` = now,
    /// `fetched_through` moves forward (never back), my claim is cleared and
    /// `updated` set.
    ///
    /// For a source, `dedup` is what hledger left in the staging folder
    /// ([`parse_seen`], [`parse_latest`]) plus the files a watch read: `seen`
    /// is added to mine, `latest` merges as newest, and `files` replaces
    /// mine. A connection has no dedup state, so `dedup` is ignored.
    pub fn record_run(
        &mut self,
        unit: Unit<'_>,
        now: i64,
        fetched_through: Option<SyncDate>,
        dedup: Dedup,
    ) {
        let progress = self.progress_mut(unit);
        progress.last_success = Some(now);
        progress.fetched_through = progress.fetched_through.max(fetched_through);
        progress.running = None;
        if let Unit::Source(id) = unit
            && let Some(state) = self.sources.get_mut(id)
        {
            state.dedup.seen.extend(dedup.seen);
            state.dedup.latest = state.dedup.latest.max(dedup.latest);
            state.dedup.files = dedup.files;
        }
        self.updated = now;
    }
}

// ---------------------------------------------------------------------------
// hledger's dedup files
// ---------------------------------------------------------------------------

/// A `seen` entry: `DATE ID`, trimmed, with a real date, a non-empty id, no
/// control characters and at most [`MAX_SEEN_BYTES`].
fn seen_entry(text: &str) -> Option<String> {
    let entry = text.trim();
    let (date, id) = entry.split_once(' ')?;
    let ok = entry.len() <= MAX_SEEN_BYTES
        && SyncDate::from_iso(date).is_some()
        && !id.trim().is_empty()
        && !entry.chars().any(char::is_control);
    ok.then(|| entry.to_string())
}

/// `.seen.<csv>` as hledger writes it for `dedup uid`: one `DATE ID` line per
/// imported row.
#[must_use]
pub fn seen_text(seen: &BTreeSet<String>) -> String {
    seen.iter().map(|entry| format!("{entry}\n")).collect()
}

/// The newest date in `seen` and how many entries are on it: what `latest`
/// would say of the same rows. `None` when `seen` is empty.
#[must_use]
pub fn newest_seen(seen: &BTreeSet<String>) -> Option<Latest> {
    let date_of = |entry: &String| SyncDate::from_iso(entry.split_whitespace().next()?);
    let date = seen.iter().next_back().and_then(date_of)?;
    let on_it = seen.iter().rev().take_while(|e| date_of(e) == Some(date));
    Some(Latest {
        date,
        count: u32::try_from(on_it.count()).unwrap_or(u32::MAX),
    })
}

/// Read a `.seen.<csv>`. Blank lines are skipped silently, malformed ones with
/// a warning.
#[must_use]
pub fn parse_seen(text: &str) -> Parsed<BTreeSet<String>> {
    let mut warnings = Warnings::default();
    let seen = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .filter_map(|(index, line)| {
            let entry = seen_entry(line);
            if entry.is_none() {
                warnings.push(format!(
                    "line {} of the seen file isn't `DATE ID`; skipped",
                    index + 1
                ));
            }
            entry
        })
        .collect();
    Parsed {
        value: seen,
        warnings: warnings.finish(),
    }
}

/// `.latest.<csv>` as hledger's date dedup writes it: `date` once per row
/// imported on that date. Empty when `count` is 0.
#[must_use]
pub fn latest_text(date: SyncDate, count: u32) -> String {
    format!("{date}\n").repeat(usize::try_from(count).unwrap_or(0))
}

/// Read a `.latest.<csv>`: the newest date and how many lines name it. Blank
/// lines are skipped silently, malformed ones with a warning.
#[must_use]
pub fn parse_latest(text: &str) -> Parsed<Option<Latest>> {
    let mut warnings = Warnings::default();
    let dates: Vec<SyncDate> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .filter_map(|(index, line)| {
            let date = SyncDate::from_iso(line.trim());
            if date.is_none() {
                warnings.push(format!(
                    "line {} of the latest file isn't a date; skipped",
                    index + 1
                ));
            }
            date
        })
        .collect();
    let latest = dates.iter().max().map(|newest| Latest {
        date: *newest,
        count: u32::try_from(dates.iter().filter(|d| *d == newest).count()).unwrap_or(u32::MAX),
    });
    Parsed {
        value: latest,
        warnings: warnings.finish(),
    }
}

#[cfg(test)]
#[path = "devices_tests.rs"]
mod tests;
