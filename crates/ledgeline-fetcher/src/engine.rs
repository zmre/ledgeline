//! The engine: a recipe in, sorted CSV rows out.
//!
//! 1. Resolve the date range: `--since` (hledger's progress for the rules
//!    file, by default) minus `--lookback`, to `--until` (a date, or days
//!    before today) or today in `--tz`.
//! 2. Split it into `--window` windows, halving any window whose first page
//!    reports more results than `--cap`. With no start date the whole range
//!    from `--epoch` is one window, so only the halving splits it.
//! 3. Page through each window's summary call and pull out `--records`.
//!    With `--newest-first`, stop after the first page that reaches back
//!    before the window.
//! 4. Drop repeats by `--id` (windows can overlap) and records dated
//!    outside the range.
//! 5. Run the detail call per record, at most [`DETAIL_CONCURRENCY`] at a
//!    time, through the detail cache; the response sits under `detail`.
//!    Detail calls are paced by `--detail-rate` when given, else they share
//!    `--rate` with the list call.
//! 6. Compute `date` (in `--tz`) and `id`, shape, and sort.
//!
//! The engine writes nothing but the detail cache (and the spec download
//! cache): no progress files, because hledger runs the fetcher on every dry
//! run too. Warnings are returned, never printed.
//!
//! One host per login: a recipe with `--auth` may only contact the host its
//! profile is bound to. Otherwise a hostile recipe could fetch private data
//! with your login and pass fields of it to another server in a detail call
//! or a next-page URL. Statically known URLs (the list call, a spec
//! operation's server, the fixed start of `--detail-url`) are checked before
//! anything is sent; every request is checked again just before it goes out,
//! which covers URLs built from responses. The `--spec` download is the one
//! exception: it carries no response data and never carries credentials.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Days, FixedOffset, Local, NaiveDate, NaiveDateTime, Utc};
use futures::{StreamExt, TryStreamExt, stream};
use serde_json::Value;
use url::Url;

use crate::auth::{Login, LoginCheck, Profiles};
use crate::cache::{Cache, CacheKey, Entry, Lookup};
use crate::config::{
    CacheSettings, JsonPath, Paging, ProfileName, Recipe, RequestSpec, Since, Template, Ttl,
};
use crate::csv_out::{self, SortKeys};
use crate::error::{Error, Result};
use crate::http::{Client, Clock, Method, PreparedRequest, Response, RetryPolicy, SystemClock};
use crate::paging::{self, Pager};
use crate::progress::{Progress, ProgressSink};
use crate::shape::{self, Row};
use crate::since;
use crate::spec::{self, LoadOptions, Operation, Spec};
use crate::template::{self, DateVars};
use crate::window::{self, DateWindow, Refine, ResultCount};

/// Detail calls in flight at once. Pacing (`--detail-rate`, else `--rate`)
/// still applies; this only overlaps the waiting.
pub const DETAIL_CONCURRENCY: usize = 4;

/// Where "fetch everything" starts when the recipe has no `--epoch`.
const DEFAULT_EPOCH: (i32, u32, u32) = (1970, 1, 1);

/// Runs recipes. Holds what outlives one run: the credential store, the
/// clock, and where caches live.
#[derive(Clone)]
pub struct Fetcher {
    profiles: Profiles,
    clock: Arc<dyn Clock>,
    retry: Option<RetryPolicy>,
    cache_root: Option<PathBuf>,
    spec_options: LoadOptions,
}

impl std::fmt::Debug for Fetcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fetcher")
            .field("cache_root", &self.cache_root)
            .field("spec_options", &self.spec_options)
            .finish_non_exhaustive()
    }
}

/// Per-run settings that don't belong in the recipe.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// The rules file `--since=latest` reads hledger's progress for. The CLI
    /// infers it from the args file (`x.largs` → `x.rules`).
    pub rules_file: Option<PathBuf>,
    /// Replaces the recipe's `--since` (Ledgeline passes its own).
    pub since: Option<Since>,
    /// Replaces the recipe's `--until`.
    pub until: Option<NaiveDate>,
    /// Where progress goes (pages, details, waits); see [`crate::progress`].
    pub progress: Option<ProgressSink>,
}

impl RunOptions {
    /// Options for the recipe file at `path`: `--since=latest` reads
    /// hledger's progress for the rules file beside it (`x.largs` →
    /// `x.rules`).
    #[must_use]
    pub fn for_recipe_file(path: &Path) -> Self {
        Self {
            rules_file: Some(since::rules_file_for(path)),
            ..Self::default()
        }
    }

    /// Report progress to `f`.
    #[must_use]
    pub fn with_progress(self, f: impl Fn(&Progress) + Send + Sync + 'static) -> Self {
        Self {
            progress: Some(ProgressSink::new(f)),
            ..self
        }
    }
}

/// The dates a run would fetch, worked out without fetching anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateRange {
    /// The first day (after `--lookback`); `None` fetches everything from
    /// `--epoch`.
    pub start: Option<NaiveDate>,
    /// The last day.
    pub until: NaiveDate,
    /// Anything odd met on the way (unreadable progress lines, no rules
    /// file for `--since=latest`).
    pub warnings: Vec<String>,
}

/// A run's result: the pinned header, the rows sorted by date then id
/// (groups kept together), and anything the user should hear about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    pub header: Vec<String>,
    pub rows: Vec<Row>,
    pub warnings: Vec<String>,
}

impl Output {
    /// The CSV text.
    ///
    /// # Errors
    /// [`Error::Csv`] or [`Error::Io`] from the writer.
    pub fn to_csv(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write_csv(&mut out)?;
        Ok(out)
    }

    /// Write the CSV to `out` (a file, a pipe to hledger, a buffer).
    ///
    /// # Errors
    /// [`Error::Csv`] or [`Error::Io`] from the writer.
    pub fn write_csv<W: std::io::Write>(&self, out: W) -> Result<()> {
        csv_out::write(out, &self.header, &self.rows)
    }
}

/// What the `columns` command shows: every field the spec lists for the
/// records (and their detail), plus any field one live record has that the
/// spec misses, each with a sample value when the live record had one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Columns {
    pub fields: Vec<Field>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// In `--columns` syntax (`files.filename`, `detail.stats.total`).
    pub path: String,
    pub sample: Option<String>,
    /// Listed by the spec (otherwise only seen in the live record).
    pub in_spec: bool,
}

impl Fetcher {
    /// A fetcher over `profiles`, with the system clock, the default retry
    /// policy and the OS cache folders.
    #[must_use]
    pub fn new(profiles: Profiles) -> Self {
        Self {
            profiles,
            clock: Arc::new(SystemClock),
            retry: None,
            cache_root: None,
            spec_options: LoadOptions::default(),
        }
    }

    /// Time for pacing, retries, cache ages and "today".
    #[must_use]
    pub fn with_clock(self, clock: Arc<dyn Clock>) -> Self {
        Self { clock, ..self }
    }

    #[must_use]
    pub fn with_retry(self, retry: RetryPolicy) -> Self {
        Self {
            retry: Some(retry),
            ..self
        }
    }

    /// The detail cache folder when the recipe has no `--cache-dir` (a host
    /// app's own cache folder). `--no-cache` still turns it off.
    #[must_use]
    pub fn with_cache_root(self, root: impl Into<PathBuf>) -> Self {
        Self {
            cache_root: Some(root.into()),
            ..self
        }
    }

    #[must_use]
    pub fn with_spec_options(self, spec_options: LoadOptions) -> Self {
        Self {
            spec_options,
            ..self
        }
    }

    /// The profiles this fetcher logs in with.
    #[must_use]
    pub fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// The dates [`Fetcher::run`] would fetch: `--since` (hledger's progress
    /// for `opts.rules_file`, by default) less `--lookback`, to `--until` or
    /// today in `--tz`. Reads hledger's state files; sends nothing.
    ///
    /// # Errors
    /// A bad `--tz`, or a state file that exists but can't be read.
    pub async fn date_range(&self, recipe: &Recipe, opts: &RunOptions) -> Result<DateRange> {
        let zone = Zone::parse(recipe.tz.as_deref())?;
        let since = opts.since.clone().unwrap_or_else(|| recipe.since.clone());
        let resolved = since::resolve(
            &since,
            opts.rules_file.as_deref(),
            &recipe.base_dir,
            recipe.lookback_days,
        )
        .await?;
        Ok(DateRange {
            start: resolved.start,
            until: until_of(recipe, opts, zone, self.clock.now()),
            warnings: resolved.warnings,
        })
    }

    /// Remove a profile, its stored access token, and its detail cache
    /// (in [`Fetcher::with_cache_root`]'s folder, else the OS cache
    /// folder), as `auth remove` does.
    ///
    /// # Errors
    /// The secret store failing, or a cache folder that can't be removed.
    pub async fn remove_profile(&self, name: &ProfileName) -> Result<()> {
        self.profiles.remove(name).await?;
        let cache = self
            .cache_root
            .clone()
            .map(Cache::at)
            .or_else(|| Cache::from_settings(&CacheSettings::default()));
        match cache {
            Some(cache) => cache.remove_profile(name).await,
            None => Ok(()),
        }
    }

    /// Check that a profile can log in without calling its API: client
    /// credentials get an access token (kept for later runs), a command
    /// runs. See [`Login::check`].
    ///
    /// # Errors
    /// No such profile, or the token request or command failing.
    pub async fn check_login(&self, name: &ProfileName) -> Result<LoginCheck> {
        let login = self.profiles.login(name).await?;
        let client = Client::new(None)?.with_clock(Arc::clone(&self.clock));
        let client = match &self.retry {
            Some(retry) => client.with_retry(*retry),
            None => client,
        };
        login.check(&client).await
    }

    /// Fetch, shape and sort everything the recipe describes.
    ///
    /// Rows are collected in memory: hledger reads the whole CSV before
    /// converting anyway, and the rows must be sorted before writing.
    ///
    /// # Errors
    /// Any recipe, auth, HTTP, spec or shape failure. Nothing partial is
    /// returned.
    /// The future is `Send`, so it can run on a multi-thread runtime.
    /// Dropping it cancels the run: nothing more is sent, no partial output
    /// exists, and the detail cache holds only whole entries (each is
    /// written to a temporary file and renamed into place).
    pub async fn run(&self, recipe: &Recipe, opts: &RunOptions) -> Result<Output> {
        let header = shape::header(&recipe.shape)?;
        let session = Session::open(self, recipe, opts).await?;
        let range = session.range(self, opts).await?;
        let listed = session.list(&range).await?;
        let records = session.details(listed.records).await?;
        let shaped = session.shape_all(records, &range)?;
        let rows = csv_out::sort_rows(shaped.rows, &SortKeys::from_header(&header))?;
        Ok(Output {
            header,
            rows,
            warnings: [
                session.login_warnings(),
                session.warnings,
                range.warnings,
                listed.warnings,
                shaped.warnings,
            ]
            .concat()
            .into_iter()
            .fold(Vec::new(), push_unique),
        })
    }

    /// The fields available to `--columns`: from the spec, and from the
    /// first record of one live page (the newest window), detail included.
    ///
    /// # Errors
    /// As [`Fetcher::run`].
    pub async fn columns(&self, recipe: &Recipe, opts: &RunOptions) -> Result<Columns> {
        let session = Session::open(self, recipe, opts).await?;
        let spec_fields = session.spec_fields()?;
        let until = session.until(opts);
        let days = u64::from(recipe.window_days.unwrap_or(30).max(1));
        let start = until.checked_sub_days(Days::new(days - 1)).unwrap_or(until);
        let window = DateWindow::new(start, until)
            .ok_or_else(|| Error::Recipe("empty date range".to_string()))?;
        let page = session.first_page(window).await?;
        let first = page.into_iter().next();
        let (sample, warnings) = match first {
            Some(record) => (session.with_detail(record).await.map(Some)?, Vec::new()),
            None => (
                None,
                vec![format!(
                    "no records between {start} and {until}, so no sample values"
                )],
            ),
        };
        let live = sample.as_ref().map(shape::flatten).unwrap_or_default();
        let sample_of = |path: &str| {
            live.iter()
                .find(|(p, _)| p == path)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        };
        let from_spec = spec_fields.iter().map(|path| Field {
            path: path.clone(),
            sample: sample_of(path),
            in_spec: true,
        });
        let extra = live
            .iter()
            .filter(|(p, _)| !spec_fields.contains(p))
            .map(|(p, v)| Field {
                path: p.clone(),
                sample: Some(v.clone()).filter(|v| !v.is_empty()),
                in_spec: false,
            });
        Ok(Columns {
            fields: from_spec.chain(extra).collect(),
            warnings: [session.login_warnings(), session.warnings, warnings].concat(),
        })
    }
}

fn push_unique(acc: Vec<String>, w: String) -> Vec<String> {
    if acc.contains(&w) {
        acc
    } else {
        acc.into_iter().chain([w]).collect()
    }
}

// ------------------------------------------------------------------ session

/// One run's resolved pieces.
struct Session<'a> {
    recipe: &'a Recipe,
    clock: Arc<dyn Clock>,
    /// Paced by `--rate`: the list call and its pages, and detail calls too
    /// unless `--detail-rate` gives them their own pace.
    client: Client,
    detail_client: Option<Client>,
    /// The run's login, shared by both clients.
    login: Option<Arc<Login>>,
    /// Set when the recipe logs in: the only host it may contact.
    bound: Option<BoundHost>,
    spec: Option<Spec>,
    list_op: Option<Operation>,
    detail_op: Option<Operation>,
    cache: Option<Cache>,
    zone: Zone,
    warnings: Vec<String>,
    progress: Option<ProgressSink>,
    /// List pages and records so far, for progress.
    pages: AtomicUsize,
    listed: AtomicUsize,
    /// Detail calls done, and how many of them the cache answered.
    details_done: AtomicUsize,
    details_cached: AtomicUsize,
}

/// The fetch's date range.
struct Range {
    /// `None`: fetch everything.
    start: Option<NaiveDate>,
    until: NaiveDate,
    windows: Vec<DateWindow>,
    warnings: Vec<String>,
}

impl Range {
    fn contains(&self, date: NaiveDate) -> bool {
        date <= self.until && self.start.is_none_or(|s| date >= s)
    }

    fn first_day(&self) -> Option<NaiveDate> {
        self.windows.first().map(|w| w.start)
    }
}

struct Listed {
    records: Vec<Value>,
    warnings: Vec<String>,
}

struct Shaped {
    rows: Vec<Row>,
    warnings: Vec<String>,
}

enum WindowResult {
    Split(DateWindow, DateWindow),
    Records(Vec<Value>, Vec<String>),
}

impl<'a> Session<'a> {
    async fn open(fetcher: &Fetcher, recipe: &'a Recipe, opts: &RunOptions) -> Result<Session<'a>> {
        // One login for the run, so the list and detail clients share an
        // OAuth access token.
        let login = match &recipe.auth {
            Some(name) => Some((name, Arc::new(fetcher.profiles.login(name).await?))),
            None => None,
        };
        let bound = login.as_ref().map(|(name, login)| BoundHost {
            profile: name.0.clone(),
            host: login.profile().host.to_ascii_lowercase(),
        });
        // One client per pace: APIs often meter listing (GitHub search, 30 a
        // minute) apart from plain reads (5,000 an hour), and each client's
        // pacer also holds back only its own calls when a quota runs out.
        let client_at = |rate| -> Result<Client> {
            let client = Client::new(rate)?.with_clock(Arc::clone(&fetcher.clock));
            let client = match &fetcher.retry {
                Some(retry) => client.with_retry(*retry),
                None => client,
            };
            let client = match &opts.progress {
                Some(sink) => client.with_progress(sink.clone()),
                None => client,
            };
            Ok(match &login {
                Some((_, login)) => client.with_login(Arc::clone(login)),
                None => client,
            })
        };
        let client = client_at(recipe.rate)?;
        let detail_client = recipe.detail_rate.map(|r| client_at(Some(r))).transpose()?;
        // Allowed whatever the login: the spec is fetched by its own client,
        // without credentials, and no response data goes into its URL.
        let spec = match &recipe.spec {
            Some(source) => {
                Some(spec::load(source, &recipe.base_dir, &fetcher.spec_options).await?)
            }
            None => None,
        };
        let op = |req: &RequestSpec| -> Result<Option<Operation>> {
            match (&req.op, &spec) {
                (Some(id), Some(spec)) => {
                    let op = spec.operation(id)?;
                    Ok(Some(match &recipe.server {
                        Some(server) => Operation {
                            server: server.clone(),
                            ..op
                        },
                        None => op,
                    }))
                }
                (Some(id), None) => Err(Error::Recipe(format!(
                    "--op={id} needs --spec to look the operation up in"
                ))),
                (None, _) => Ok(None),
            }
        };
        let list_op = op(&recipe.request)?;
        let detail_op = recipe
            .detail
            .as_ref()
            .map(|d| op(&d.request))
            .transpose()?
            .flatten();
        if let Some(bound) = &bound {
            bound.check_static("the list call", &recipe.request, list_op.as_ref())?;
            if let Some(d) = &recipe.detail {
                bound.check_static("the detail call", &d.request, detail_op.as_ref())?;
            }
        }
        let cache = if recipe.cache.disabled || recipe.cache.dir.is_some() {
            Cache::from_settings(&recipe.cache)
        } else {
            fetcher
                .cache_root
                .clone()
                .map(Cache::at)
                .or_else(|| Cache::from_settings(&recipe.cache))
        };
        let warnings = match (&recipe.detail, &cache) {
            (Some(_), None) if !recipe.cache.disabled => {
                vec!["no cache folder on this computer; detail calls aren't cached".to_string()]
            }
            _ => Vec::new(),
        };
        Ok(Session {
            recipe,
            clock: Arc::clone(&fetcher.clock),
            client,
            detail_client,
            login: login.map(|(_, login)| login),
            bound,
            spec,
            list_op,
            detail_op,
            cache,
            zone: Zone::parse(recipe.tz.as_deref())?,
            warnings,
            progress: opts.progress.clone(),
            pages: AtomicUsize::new(0),
            listed: AtomicUsize::new(0),
            details_done: AtomicUsize::new(0),
            details_cached: AtomicUsize::new(0),
        })
    }

    fn report(&self, progress: impl FnOnce() -> Progress) {
        if let Some(sink) = &self.progress {
            sink.emit(progress());
        }
    }

    /// Token-store trouble the login met (the run went on without it).
    fn login_warnings(&self) -> Vec<String> {
        self.login
            .as_ref()
            .map(|l| l.warnings())
            .unwrap_or_default()
    }

    async fn range(&self, fetcher: &Fetcher, opts: &RunOptions) -> Result<Range> {
        let recipe = self.recipe;
        let resolved = fetcher.date_range(recipe, opts).await?;
        let until = resolved.until;
        let epoch = recipe.epoch.unwrap_or_else(default_epoch);
        let windows = match resolved.start {
            Some(start) => window::split(start, until, recipe.window_days.unwrap_or(0)),
            // Everything: one window, halved only as the cap demands, rather
            // than decades of mostly empty fixed windows.
            None => DateWindow::new(epoch, until).into_iter().collect(),
        };
        let warnings = match (resolved.start, windows.is_empty()) {
            (Some(start), true) => vec![format!(
                "nothing to fetch: the start date {start} is after {until}"
            )],
            _ => Vec::new(),
        };
        Ok(Range {
            start: resolved.start,
            until,
            windows,
            warnings: [resolved.warnings, warnings].concat(),
        })
    }

    /// The last day to fetch: the run's, else the recipe's, else today.
    fn until(&self, opts: &RunOptions) -> NaiveDate {
        until_of(self.recipe, opts, self.zone, self.clock.now())
    }

    /// Every record of every window, without repeats by id.
    async fn list(&self, range: &Range) -> Result<Listed> {
        // A stack, so halves are fetched in date order before later windows.
        let mut todo: Vec<DateWindow> = range.windows.iter().rev().copied().collect();
        let mut records = Vec::new();
        let mut warnings = Vec::new();
        while let Some(w) = todo.pop() {
            match self.fetch_window(w, range).await? {
                WindowResult::Split(a, b) => todo.extend([b, a]),
                WindowResult::Records(found, notes) => {
                    records.extend(found);
                    warnings.extend(notes);
                }
            }
        }
        let (records, _) = records.into_iter().fold(
            (Vec::new(), HashSet::new()),
            |(mut kept, mut seen), record| {
                let first_time = self
                    .id_of(&record)
                    .ok()
                    .flatten()
                    .is_none_or(|id| seen.insert(id));
                // Out-of-range records only come from the padded outer edges.
                let in_range = self.date_of(&record).is_none_or(|d| range.contains(d));
                if first_time && in_range {
                    kept.push(record);
                }
                (kept, seen)
            },
        );
        Ok(Listed { records, warnings })
    }

    /// The summary request for a window. The range's outer edges are
    /// widened by a day: APIs filter in their own timezone (usually UTC), so
    /// a record late on the last day in `--tz` can sit on the next UTC day.
    /// Records outside the range are dropped afterwards.
    fn summary_request(&self, w: DateWindow, range: &Range) -> Result<PreparedRequest> {
        let pad = |d: NaiveDate, first: bool| {
            let edge = if first {
                range.first_day() == Some(d)
            } else {
                range.until == d
            };
            match (edge, first) {
                (true, true) => d.pred_opt().unwrap_or(d),
                (true, false) => d.succ_opt().unwrap_or(d),
                (false, _) => d,
            }
        };
        let dates = DateVars::new(pad(w.start, true), pad(w.end, false));
        let lookup = template::lookup(Some(&dates), &self.recipe.vars, None);
        self.build(&self.recipe.request, self.list_op.as_ref(), &lookup)
    }

    async fn fetch_window(&self, w: DateWindow, range: &Range) -> Result<WindowResult> {
        let first = self.summary_request(w, range)?;
        let mut pager = Pager::new(self.recipe.paging.clone(), first.clone());
        let mut next = Some(first);
        let mut records = Vec::new();
        let mut warnings = Vec::new();
        let mut first_page = true;
        while let Some(req) = next {
            let what = if first_page {
                "the list call"
            } else {
                "the next page"
            };
            let response = self.send(what, req).await?;
            let body = response.json()?;
            if first_page {
                match window::refine(w, self.count(&body), self.recipe.cap) {
                    Refine::Keep => {}
                    Refine::Split(a, b) => return Ok(WindowResult::Split(a, b)),
                    Refine::OverCapOneDay { warning } => warnings.push(warning),
                }
                first_page = false;
            }
            let page = self.records_of(body)?;
            // Newest first: once a page reaches back before the window, the
            // pages after it hold nothing newer.
            let reached_start = self.recipe.newest_first
                && page
                    .iter()
                    .any(|r| self.date_of(r).is_some_and(|d| d < w.start));
            next = if reached_start {
                None
            } else {
                pager.next(&response, page.len())?
            };
            let pages = self.pages.fetch_add(1, Ordering::Relaxed) + 1;
            let listed = self.listed.fetch_add(page.len(), Ordering::Relaxed) + page.len();
            self.report(|| Progress::Page {
                pages,
                records: listed,
            });
            records.extend(page);
        }
        Ok(WindowResult::Records(records, warnings))
    }

    /// The first page of one window, for `columns`.
    async fn first_page(&self, w: DateWindow) -> Result<Vec<Value>> {
        let range = Range {
            start: Some(w.start),
            until: w.end,
            windows: vec![w],
            warnings: Vec::new(),
        };
        let response = self
            .send("the list call", self.summary_request(w, &range)?)
            .await?;
        self.records_of(response.json()?)
    }

    fn count(&self, body: &Value) -> ResultCount {
        let at = |p: &Option<JsonPath>| p.as_ref().and_then(|p| crate::jsonpath::get(body, p));
        ResultCount {
            total: at(&self.recipe.total).and_then(Value::as_u64),
            incomplete: at(&self.recipe.incomplete)
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn records_of(&self, body: Value) -> Result<Vec<Value>> {
        let found = match &self.recipe.records {
            Some(path) => crate::jsonpath::get(&body, path).cloned().ok_or_else(|| {
                Error::Shape(format!("--records={}: not in the response", path.0))
            })?,
            None => body,
        };
        Ok(match found {
            Value::Array(items) => items,
            Value::Null => Vec::new(),
            one => vec![one],
        })
    }

    /// Each record with its detail merged under `detail`, in order.
    async fn details(&self, records: Vec<Value>) -> Result<Vec<Value>> {
        if self.recipe.detail.is_none() {
            return Ok(records);
        }
        let total = records.len();
        stream::iter(records)
            .map(|r| async move {
                let merged = self.with_detail(r).await?;
                let done = self.details_done.fetch_add(1, Ordering::Relaxed) + 1;
                self.report(|| Progress::Detail {
                    done,
                    total,
                    cached: self.details_cached.load(Ordering::Relaxed),
                });
                Ok::<_, Error>(merged)
            })
            .buffered(DETAIL_CONCURRENCY)
            .try_collect()
            .await
    }

    async fn with_detail(&self, record: Value) -> Result<Value> {
        let Some(detail) = &self.recipe.detail else {
            return Ok(record);
        };
        let req = {
            let vars = &self.recipe.vars;
            detail
                .request
                .templates()
                .into_iter()
                .try_for_each(|t| template::check_shadowing(t, vars, &record))?;
            let lookup = template::lookup(None, vars, Some(&record));
            self.build(&detail.request, self.detail_op.as_ref(), &lookup)?
        };
        // Page-number paging puts its start page on the first request, and
        // that request is the cache key.
        let req = Pager::new(detail.paging.clone(), req).first().clone();
        let body = self.fetch_cached(req, detail.ttl).await?;
        let value = match &detail.records {
            Some(path) => crate::jsonpath::get(&body, path)
                .cloned()
                .unwrap_or(Value::Null),
            None => body,
        };
        match record {
            Value::Object(map) => Ok(Value::Object(
                map.into_iter()
                    .chain([("detail".to_string(), value)])
                    .collect(),
            )),
            _ => Err(Error::Shape(
                "a detail call needs each record to be a JSON object".to_string(),
            )),
        }
    }

    /// A detail response, every page of it merged, from the cache when
    /// fresh, revalidated with the first page's ETag when stale.
    ///
    /// The merged response is cached under the first page's request, not
    /// each page: a cached page lacks the `Link` header that leads to the
    /// next, and one entry means one revalidation per record. A 304 for the
    /// first page keeps the merged entry; anything else refetches every
    /// page.
    async fn fetch_cached(&self, req: PreparedRequest, ttl: Ttl) -> Result<Value> {
        let Some(cache) = &self.cache else {
            let first = self.send_detail(req.clone()).await?;
            return self.all_pages(req, &first).await;
        };
        let key = CacheKey::for_request(&req, self.recipe.auth.as_ref());
        let now = self.clock.now();
        let fetched = match cache.get_at(&key, ttl, now).await {
            Lookup::Fresh(entry) => {
                self.details_cached.fetch_add(1, Ordering::Relaxed);
                return Ok(entry.body);
            }
            Lookup::Revalidate(entry) => {
                let etag = entry.etag.clone().unwrap_or_default();
                let response = self
                    .send_detail(req.clone().with_header("If-None-Match", etag))
                    .await?;
                if response.is_not_modified() {
                    cache.put(&key, &entry.clone().refreshed(now)).await?;
                    self.details_cached.fetch_add(1, Ordering::Relaxed);
                    return Ok(entry.body);
                }
                response
            }
            Lookup::Miss => self.send_detail(req.clone()).await?,
        };
        let body = self.all_pages(req, &fetched).await?;
        let entry = Entry::new(
            now,
            fetched.header("etag").map(str::to_string),
            fetched.status,
            body,
        );
        cache.put(&key, &entry).await?;
        Ok(entry.body)
    }

    /// The first detail page's body with the items of any further pages
    /// (`--detail-paginate`) appended to its `--detail-concat` list, or to
    /// the body itself when that is the list.
    async fn all_pages(&self, req: PreparedRequest, first: &Response) -> Result<Value> {
        let body = first.json()?;
        let Some(detail) = self
            .recipe
            .detail
            .as_ref()
            .filter(|d| d.paging != Paging::None)
        else {
            return Ok(body);
        };
        let concat = detail.concat.clone().unwrap_or_default();
        let items_of = |page: &Value| -> Result<Vec<Value>> {
            match crate::jsonpath::get(page, &concat) {
                Some(Value::Array(items)) => Ok(items.clone()),
                None | Some(Value::Null) => Ok(Vec::new()),
                Some(_) => Err(Error::Shape(format!(
                    "--detail-concat={}: not a list in the detail response",
                    concat.0
                ))),
            }
        };
        let mut pager = Pager::new(detail.paging.clone(), req);
        let mut items = items_of(&body)?;
        let mut next = pager.next(first, items.len())?;
        while let Some(req) = next {
            let response = self.send_detail(req).await?;
            let page = items_of(&response.json()?)?;
            next = pager.next(&response, page.len())?;
            items.extend(page);
        }
        let mut merged = body;
        // No list on the first page: nothing to append to.
        if let Some(slot) = crate::jsonpath::get_mut(&mut merged, &concat) {
            *slot = Value::Array(items);
        }
        Ok(merged)
    }

    /// Send a list or next-page request, after checking a logged-in
    /// recipe's host. `what` names the call in the refusal.
    async fn send(&self, what: &str, req: PreparedRequest) -> Result<Response> {
        self.send_on(&self.client, what, req).await
    }

    /// Send a detail request at the detail pace.
    async fn send_detail(&self, req: PreparedRequest) -> Result<Response> {
        let client = self.detail_client.as_ref().unwrap_or(&self.client);
        self.send_on(client, DETAIL, req).await
    }

    async fn send_on(&self, client: &Client, what: &str, req: PreparedRequest) -> Result<Response> {
        if let Some(bound) = &self.bound {
            bound.check(what, req.host())?;
        }
        client.send(req).await
    }

    /// Render a request spec: a `--url` as given, or a spec operation with
    /// its parameters placed.
    fn build(
        &self,
        req: &RequestSpec,
        op: Option<&Operation>,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<PreparedRequest> {
        let render = |pairs: &[(String, Template)]| -> Result<Vec<(String, String)>> {
            pairs
                .iter()
                .map(|(n, t)| Ok((n.clone(), t.render(lookup)?)))
                .collect()
        };
        let params = render(&req.params)?;
        let headers = render(&req.headers)?;
        let body = req
            .body
            .as_ref()
            .map(|t| t.render(lookup).map(String::into_bytes))
            .transpose()?;
        let (method, url, query, op_headers) = match (op, &req.url) {
            (Some(op), _) => {
                let built = spec::build_url(op, &params)?;
                (op.method.clone(), built.url, built.query, built.headers)
            }
            (None, Some(url)) => ("GET".to_string(), url.render(lookup)?, params, Vec::new()),
            (None, None) => {
                return Err(Error::Recipe("--url or --op is required".to_string()));
            }
        };
        let method = req.method.clone().unwrap_or(method);
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| Error::Recipe(format!("bad HTTP method {method}")))?;
        let start = PreparedRequest::new(method, paging::parse_url(&url)?).with_body(body);
        let with_query = query
            .into_iter()
            .fold(start, |r, (n, v)| r.with_query(n, v));
        Ok(op_headers
            .into_iter()
            .chain(headers)
            .fold(with_query, |r, (n, v)| r.with_header(n, v)))
    }

    /// The fields `columns` lists from the spec, in `--columns` syntax.
    fn spec_fields(&self) -> Result<Vec<String>> {
        let Some(spec) = &self.spec else {
            return Ok(Vec::new());
        };
        let fields = |op: Option<&Operation>, records: Option<&JsonPath>, prefix: &str| {
            op.map(|op| spec.response_fields(op, records))
                .transpose()
                .map(|f| {
                    f.unwrap_or_default()
                        .into_iter()
                        .map(|p| format!("{prefix}{}", p.replace("[]", "")))
                        .collect::<Vec<_>>()
                })
        };
        let list = fields(self.list_op.as_ref(), self.recipe.records.as_ref(), "")?;
        let detail = fields(
            self.detail_op.as_ref(),
            self.recipe.detail.as_ref().and_then(|d| d.records.as_ref()),
            "detail.",
        )?;
        Ok(list.into_iter().chain(detail).fold(Vec::new(), push_unique))
    }

    fn id_of(&self, record: &Value) -> Result<Option<String>> {
        self.recipe
            .id
            .as_ref()
            .map(|t| template::render_record(t, &[], &self.recipe.vars, record))
            .transpose()
    }

    fn date_of(&self, record: &Value) -> Option<NaiveDate> {
        let path = self.recipe.date.as_ref()?;
        let value = shape::resolve(record, &path.0)?;
        self.zone.date_of(value)
    }

    /// Dates, ids, rows. A record without a usable date or id is skipped
    /// with a warning rather than written with a blank one.
    fn shape_all(&self, records: Vec<Value>, range: &Range) -> Result<Shaped> {
        let date_path = self.recipe.date.as_ref().map(|p| p.0.as_str());
        records.into_iter().try_fold(
            Shaped {
                rows: Vec::new(),
                warnings: Vec::new(),
            },
            |acc, record| {
                let date = match date_path {
                    None => Ok(None),
                    Some(p) => self
                        .date_of(&record)
                        .map(Some)
                        .ok_or_else(|| format!("a record has no usable date at `{p}`; skipped")),
                };
                let id = self
                    .id_of(&record)
                    .map_err(|e| format!("a record has no id ({e}); skipped"));
                match (date, id) {
                    (Err(w), _) | (_, Err(w)) => Ok(Shaped {
                        warnings: acc.warnings.into_iter().chain([w]).collect(),
                        ..acc
                    }),
                    (Ok(Some(d)), _) if !range.contains(d) => Ok(acc),
                    (Ok(date), Ok(id)) => {
                        let extra: Vec<(String, String)> = date
                            .map(|d| ("date".to_string(), d.format("%Y-%m-%d").to_string()))
                            .into_iter()
                            .chain(id.map(|i| ("id".to_string(), i)))
                            .collect();
                        let rows = shape::rows_with_vars(
                            &self.recipe.shape,
                            &record,
                            &extra,
                            &self.recipe.vars,
                        )?;
                        Ok(Shaped {
                            rows: acc.rows.into_iter().chain(rows).collect(),
                            ..acc
                        })
                    }
                }
            },
        )
    }
}

// ------------------------------------------------------------- one host

const DETAIL: &str = "the detail call";

/// The host a logged-in recipe is limited to, and the profile that binds it.
struct BoundHost {
    profile: String,
    /// `host` or `host:port`, lower-case, as [`PreparedRequest::host`].
    host: String,
}

impl BoundHost {
    /// Refuse `target` unless it is the bound host.
    fn check(&self, what: &str, target: Option<String>) -> Result<()> {
        let target = target.map(|t| t.to_ascii_lowercase());
        if target.as_deref() == Some(self.host.as_str()) {
            return Ok(());
        }
        let bound = &self.host;
        let target = target.unwrap_or_else(|| "a URL without a host".to_string());
        Err(Error::Auth(format!(
            "refused to contact {target} for {what}: this recipe logs in with the `{}` profile, \
             which belongs to {bound}, so every request it makes must go to {bound}. A request \
             to another host could pass on data fetched with your login.",
            self.profile
        )))
    }

    /// Check a request spec's host where it is known before any data
    /// arrives: a spec operation's server, or a `--url` whose host comes
    /// before any placeholder. Hosts built from data are checked per request.
    fn check_static(&self, what: &str, req: &RequestSpec, op: Option<&Operation>) -> Result<()> {
        let url = match (op, &req.url) {
            (Some(op), _) => Url::parse(&op.server).ok(),
            (None, Some(t)) => static_origin(&t.0),
            (None, None) => None,
        };
        match url {
            Some(url) => self.check(what, PreparedRequest::get(url).host()),
            None => Ok(()),
        }
    }
}

/// The scheme and host of a URL template, when they come before its first
/// placeholder.
fn static_origin(template: &str) -> Option<Url> {
    let fixed = template.split("${").next().unwrap_or("");
    let (_, rest) = fixed.split_once("://")?;
    let whole = fixed.len() == template.len();
    let host_ends = whole || rest.contains(['/', '?', '#']);
    host_ends.then(|| Url::parse(fixed).ok()).flatten()
}

/// The last day to fetch: the run's, else the recipe's, else today in the
/// zone.
fn until_of(recipe: &Recipe, opts: &RunOptions, zone: Zone, now: DateTime<Utc>) -> NaiveDate {
    let today = zone.today(now);
    opts.until
        .or(recipe.until.map(|u| u.on(today)))
        .unwrap_or(today)
}

fn default_epoch() -> NaiveDate {
    let (y, m, d) = DEFAULT_EPOCH;
    NaiveDate::from_ymd_opt(y, m, d).unwrap_or_default()
}

// --------------------------------------------------------------- timezones

/// `--tz`: where a timestamp's calendar date is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zone {
    Local,
    Utc,
    Fixed(FixedOffset),
}

impl Zone {
    fn parse(tz: Option<&str>) -> Result<Zone> {
        match tz {
            None | Some("local") => Ok(Zone::Local),
            Some("utc") => Ok(Zone::Utc),
            Some(offset) => DateTime::parse_from_rfc3339(&format!("2000-01-01T00:00:00{offset}"))
                .map(|d| Zone::Fixed(*d.offset()))
                .map_err(|_| Error::Recipe(format!("--tz={offset}: not an offset"))),
        }
    }

    fn date_at(self, at: DateTime<Utc>) -> NaiveDate {
        match self {
            Zone::Local => at.with_timezone(&Local).date_naive(),
            Zone::Utc => at.date_naive(),
            Zone::Fixed(offset) => at.with_timezone(&offset).date_naive(),
        }
    }

    fn today(self, now: DateTime<Utc>) -> NaiveDate {
        self.date_at(now)
    }

    /// A record's date: RFC 3339 timestamps are converted to this zone;
    /// plain dates (`2026-12-07`, GA4's `20261207`) and timestamps without
    /// an offset are taken as already local; numbers are unix seconds (or
    /// milliseconds, when too large to be seconds).
    fn date_of(self, value: &Value) -> Option<NaiveDate> {
        match value {
            Value::Number(n) => {
                let n = n.as_i64()?;
                let at = if n.abs() >= 100_000_000_000 {
                    DateTime::from_timestamp_millis(n)
                } else {
                    DateTime::from_timestamp(n, 0)
                };
                at.map(|t| self.date_at(t))
            }
            Value::String(s) => {
                let s = s.trim();
                DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|t| self.date_at(t.with_timezone(&Utc)))
                    .or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                    .or_else(|| NaiveDate::parse_from_str(s, "%Y%m%d").ok())
                    .or_else(|| {
                        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f"))
                            .ok()
                            .map(|t| t.date())
                    })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn static_origin_needs_the_whole_host() {
        let host = |t: &str| static_origin(t).and_then(|u| PreparedRequest::get(u).host());
        assert_eq!(
            host("https://api.x.test/a/${id}").as_deref(),
            Some("api.x.test")
        );
        assert_eq!(
            host("http://127.0.0.1:8080?q=${id}").as_deref(),
            Some("127.0.0.1:8080")
        );
        assert_eq!(host("https://API.x.test").as_deref(), Some("api.x.test"));
        // The host itself has a placeholder: only checked per request.
        assert_eq!(host("https://${sub}.x.test/a"), None);
        assert_eq!(host("https://x.test${path}"), None);
        assert_eq!(host("${url}"), None);
    }

    #[test]
    fn record_dates_follow_the_zone() {
        let west = Zone::parse(Some("-07:00")).unwrap();
        assert_eq!(
            west.date_of(&json!("2026-12-01T03:00:00Z")),
            Some(d("2026-11-30"))
        );
        assert_eq!(
            Zone::Utc.date_of(&json!("2026-12-01T03:00:00Z")),
            Some(d("2026-12-01"))
        );
        assert_eq!(
            Zone::Utc.date_of(&json!("2026-11-30T23:30:00.000-07:00")),
            Some(d("2026-12-01"))
        );
        assert_eq!(west.date_of(&json!("2026-12-07")), Some(d("2026-12-07")));
        assert_eq!(west.date_of(&json!("20261207")), Some(d("2026-12-07")));
        assert_eq!(
            Zone::Utc.date_of(&json!(1_800_000_000)),
            Some(d("2027-01-15"))
        );
        assert_eq!(
            Zone::Utc.date_of(&json!(1_800_000_000_000_i64)),
            Some(d("2027-01-15"))
        );
        assert_eq!(west.date_of(&json!("soon")), None);
        assert_eq!(west.date_of(&json!(null)), None);
        assert!(Zone::parse(Some("nope")).is_err());
    }
}
