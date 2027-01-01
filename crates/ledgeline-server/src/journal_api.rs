//! The journal-view routes: the computations the SPA used to
//! run over the whole downloaded journal, answered here from the snapshot so a
//! client fetches only what it draws. The logic lives in
//! [`ledgeline_core::view`]; this module is routing, caching and transport.
//!
//! # Transport contract, shared by every route here
//!
//! - **Snapshot `ETag`.** Each body is a pure function of the snapshot and the
//!   request URL, so the snapshot's `ETag` is a valid validator for it (HTTP
//!   caches key on the URL; the query string is part of it). An
//!   `If-None-Match` hit answers `304` before any work is done.
//! - **The blocking pool.** CPU work runs through [`reports_api::compute`], the
//!   same semaphore-bounded `spawn_blocking` every report uses.
//! - **Token-guarded and gzip'd** like their peers: the routes are registered
//!   above the router's `route_layer`, inside the global compression layer.
//!
//! # Per-snapshot caches ([`ViewCache`])
//!
//! Whatever a route derives from the whole journal and could reuse is computed
//! lazily, at most once per snapshot, and dies with it — a hot-swap publishes a
//! new snapshot with an empty cache, so nothing here can go stale.

use crate::error::AppError;
use crate::filter_api;
use crate::location::JournalLocation;
use crate::reports_api::{self, parse_date, parse_opt_date, today_utc};
use crate::review_api::{self, ReviewRow, ReviewWindow};
use crate::{AppState, Snapshot, generation_of, if_none_match_hits};
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use ledgeline_core::journal_meta;
use ledgeline_core::model::{AmountStyle, Commodity};
use ledgeline_core::reports::{
    Conversion, Interval, Money, ReportCommodities, ReportError, ReportMeta, ReportPrices,
    RootCategory, ShowIn, main_money,
};
use ledgeline_core::review::ReviewIndex;
use ledgeline_core::scope::{Filter, Scope};
use ledgeline_core::suggest::Vocabulary;
use ledgeline_core::view::Classes;
use ledgeline_core::view::cash::{CashBalancesView, cash_balances_view, cash_balances_view_shown};
use ledgeline_core::view::checks::{
    BodyDates, Diagnostics, EngineChecks, WireFlag, assert_findings, diagnostics_body,
    engine_checks_with, local_findings,
};
use ledgeline_core::view::filter::{JournalFilter, display_order, filter_positions, kept_mask};
use ledgeline_core::view::legs::{self, LegRow, Run, Shape};
use ledgeline_core::view::rows::{
    GroupedRows, RecognitionGroup, RecognitionMode, RowContext, RowSlot, Transfer, TransferEnd,
    Transfers, haystack,
};
use ledgeline_core::view::running::{
    AssertionMark, BalanceWindow, PostingRef, RunningBalance, RunningCell, WireBalanceSeries,
    WireMark, WireRunning, WireRunningSummary, posting_order,
};
use ledgeline_core::view::series::{
    ChartMode, ChartSpec, GroupBy, Grouping, JournalView, SignTable, chart, debit_credit_totals,
    grouped_chart, parse_category, sign_table, summary,
};
use ledgeline_core::view::shown::{ShownInsights, shown_insights};
use ledgeline_core::view::suppress::Suppression;
use ledgeline_core::view::wire::DeclaredStyles;
use ledgeline_core::{Journal, journals};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// How many distinct `today`s keep their problem list cached per snapshot. One
/// is the steady state (every client asks with its own local date); a few cover
/// clients either side of midnight or in other zones.
const DIAGNOSTICS_DAYS: usize = 4;

/// One `today`'s problem list, plus its full serialized body once asked for.
pub(crate) struct DiagnosticsEntry {
    today: String,
    pub(crate) diagnostics: Arc<Diagnostics>,
    full_body: OnceLock<Bytes>,
}

/// Lazily-built, per-snapshot derivations shared by the routes in this module.
#[derive(Default)]
pub(crate) struct ViewCache {
    /// Every account's engine classification.
    classes: OnceLock<Arc<Classes>>,
    /// What the user hid from the problem list: the `problems:` tags and the
    /// `[books] ignore-problems-through` cutoff.
    suppression: OnceLock<Arc<Suppression>>,
    /// The engine diagnostics (unbalanced, assertions, account tags, stock
    /// findings): whole-journal passes that do not depend on the date. Keeps
    /// the raw assertion failures from the same run for the running-balance
    /// marks, so the journal is never checked twice.
    engine: OnceLock<Arc<EngineChecks>>,
    /// Engine + local findings per client `today`, most recent last.
    diagnostics: Mutex<Vec<Arc<DiagnosticsEntry>>>,
    /// The declared commodity styles every row and summary renders with.
    declared: OnceLock<Arc<DeclaredStyles>>,
    /// Every transaction position in display order (date desc, tindex desc).
    order: OnceLock<Arc<Vec<u32>>>,
    /// Every transaction's lowercase search text, by position — built only
    /// when a filter first carries a query. A collapsing transfer half's is
    /// both halves'.
    haystacks: OnceLock<Arc<Vec<Box<str>>>>,
    /// The valid transfer links and which of them collapse into one row.
    transfers: OnceLock<Arc<Transfers>>,
    /// Every commodity's sign conventions over the whole journal.
    signs: OnceLock<Arc<SignTable>>,
    /// Which commodities are money ([`Money::with_rates`]): what the summary
    /// leads with. A pass over every posting, so built once per snapshot.
    money: OnceLock<Arc<Money>>,
    /// Each posted commodity's report style ([`journal_meta::report_styles`]):
    /// what the debit and credit totals round to, as the xlsx export does.
    report_styles: OnceLock<Arc<BTreeMap<Commodity, AmountStyle>>>,
    /// The prices Home's commodity choice values with
    /// ([`reports_api::report_prices`]): a pass over every transaction's
    /// costs, so built once per snapshot, on the first request that asks.
    report_prices: OnceLock<Result<Arc<ReportPrices>, ReportError>>,
    /// The money a report opens in when nobody has chosen ([`main_money`]):
    /// a pass over every posting, built on the first request that asks.
    main_money: OnceLock<Result<Option<Commodity>, ReportError>>,
    /// Every transaction's posting lines and `compact` flag, by position —
    /// built when a layout is first asked for.
    shapes: OnceLock<Arc<Vec<Shape>>>,
    /// Recent filter results, most recently used last ([`FILTER_CACHE`]).
    filters: Mutex<Vec<(JournalFilter, Arc<Filtered>)>>,
    /// What recent report filters pick, most recently used last
    /// ([`SCOPE_CACHE`]). Each is built once: the reports on a page ask for
    /// the same one at the same time.
    scopes: Mutex<Vec<(Filter, ScopeSlot)>>,
    /// The names a filter can pick by, for suggestions while one is typed.
    vocabulary: OnceLock<Arc<Vocabulary>>,
    /// Every posting in hledger's evaluation order. Lazy, NOT
    /// prewarmed: most sessions never pin an account.
    posting_order: OnceLock<Arc<Vec<PostingRef>>>,
    /// Recent pinned subtrees' running balances, most recently used last
    /// ([`RUNNING_CACHE`]). One build covers every commodity, so switching the
    /// commodity picker costs nothing. Keyed on the root and, for a balance
    /// over a search, the filter without its dates (see [`RunningKey`]).
    running: Mutex<Vec<(RunningKey, Arc<Running>)>>,
    /// Where the journal lives, for the review index's "can this file be
    /// written?" question. `None` for a journal with no backing file, whose
    /// transactions are then all "not editable".
    storage: Option<Arc<JournalLocation>>,
    /// The review index: every transaction's review state,
    /// whether it is unknown and editable, and the similarity-key buckets.
    review: OnceLock<Arc<ReviewIndex>>,
    /// The `GET /api/payees` body.
    pub(crate) payees: OnceLock<Bytes>,
    /// The `GET /api/tags` body.
    pub(crate) tags: OnceLock<Bytes>,
    /// `[books]`, the accounts' accrual roles, the gate and the
    /// recognition file (`recognition: Option<Arc<RecognitionBook>>`), read
    /// on first use ([`crate::accrual_api::AccrualView`]).
    accrual: OnceLock<Arc<crate::accrual_api::AccrualView>>,
    /// Where the recognition file's parse is kept across snapshots: shared by
    /// every snapshot of one state.
    book_cache: Arc<ledgeline_core::accrual::book::BookCache>,
}

/// What one filter keeps, in display order.
pub(crate) struct Filtered {
    /// Every transaction the filter keeps: what totals and charts sum over.
    pub(crate) positions: Vec<u32>,
    /// The rows those transactions show as — `positions` with each linked
    /// transfer pair collapsed to its anchoring half: what
    /// `total`, offsets and positions count.
    pub(crate) rows: Vec<u32>,
}

fn overflowed(root: &str, error: &impl std::fmt::Display) -> AppError {
    AppError::Internal(format!(
        "the running balance of {root:?} overflowed: {error}"
    ))
}

/// How many filter results each snapshot keeps. Scrolling one view asks for
/// the same filter block after block, and the summary, chart and position
/// routes ask for it again; a handful covers flipping between recent filters.
const FILTER_CACHE: usize = 8;

/// How many report filters each snapshot keeps what they pick of. The reports
/// share one, so this covers changing it back and forth.
const SCOPE_CACHE: usize = 4;

/// What one filter picks, once the first request for it has worked it out.
type ScopeSlot = Arc<OnceLock<Arc<Scope>>>;

/// How many pinned roots each snapshot keeps a running balance for.
const RUNNING_CACHE: usize = 4;

/// What a cached running balance was built for: the pinned root, and the
/// undated filter whose matching transactions it sums — `None` for the whole
/// journal. Only a search narrows the sum, so a filter without one is never
/// part of a key: changing the dates or the account selection alone reuses
/// the whole-journal build.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunningKey {
    root: String,
    matching: Option<JournalFilter>,
}

/// A pinned subtree's running balance and its assertion marks, built together.
/// A balance over a search carries no marks: the marks are the whole
/// journal's verdicts, read from the whole-journal build.
pub(crate) struct Running {
    balance: RunningBalance,
    marks: BTreeMap<Commodity, Vec<AssertionMark>>,
}

impl ViewCache {
    /// A fresh cache for `journal`, warmed on a background thread so the
    /// first requests after a load or an edit find the expensive derivations
    /// already built (see [`ViewCache::prewarm`]).
    pub(crate) fn warmed(
        journal: &Arc<Journal>,
        storage: Option<Arc<JournalLocation>>,
        book_cache: Arc<ledgeline_core::accrual::book::BookCache>,
    ) -> Arc<Self> {
        let cache = Arc::new(Self {
            storage,
            book_cache,
            ..Self::default()
        });
        let weak = Arc::downgrade(&cache);
        let journal = Arc::clone(journal);
        // A failure to spawn only means the first requests build these
        // themselves, which is exactly what they would do without the warm-up.
        let _ = std::thread::Builder::new()
            .name("ledgeline-view-warm".to_string())
            .spawn(move || Self::prewarm(&weak, &journal));
        cache
    }

    /// Build, in the order the SPA's first screen asks for them: the display
    /// order and the problem list (every row embeds its flags, and the badge
    /// counts them), then the summary's inputs (its review counts among them),
    /// then the search text.
    ///
    /// Each step re-checks that the snapshot still exists: an edit publishes a
    /// new snapshot, and warming a superseded one is wasted work. Everything is
    /// a `OnceLock`, so a request racing a step simply shares its answer.
    fn prewarm(cache: &std::sync::Weak<Self>, journal: &Journal) {
        let today = today_utc();
        let steps: [&dyn Fn(&Self); 8] = [
            &|view| drop(view.order(journal)),
            &|view| drop(view.transfers(journal)),
            &|view| drop(view.diagnostics(journal, &today)),
            &|view| drop(view.signs(journal)),
            &|view| drop(view.money(journal)),
            &|view| drop(view.declared(journal)),
            &|view| drop(view.review(journal)),
            &|view| drop(view.haystacks(journal)),
        ];
        for step in steps {
            let Some(view) = cache.upgrade() else { return };
            step(&view);
        }
    }

    fn order(&self, journal: &Journal) -> Arc<Vec<u32>> {
        Arc::clone(self.order.get_or_init(|| Arc::new(display_order(journal))))
    }

    fn haystacks(&self, journal: &Journal) -> Arc<Vec<Box<str>>> {
        Arc::clone(self.haystacks.get_or_init(|| {
            let declared = self.declared(journal);
            let mut haystacks: Vec<Box<str>> = journal
                .transactions
                .iter()
                .map(|txn| haystack(txn, &declared).into_boxed_str())
                .collect();
            self.transfers(journal).join_haystacks(&mut haystacks);
            Arc::new(haystacks)
        }))
    }

    /// The transfer links of `journal`, built on first use.
    pub(crate) fn transfers(&self, journal: &Journal) -> Arc<Transfers> {
        Arc::clone(
            self.transfers
                .get_or_init(|| Arc::new(Transfers::of(journal))),
        )
    }

    pub(crate) fn classes(&self, journal: &Journal) -> Arc<Classes> {
        Arc::clone(self.classes.get_or_init(|| Arc::new(Classes::of(journal))))
    }

    /// Which of `journal`'s commodities are money, built on first use.
    fn money(&self, journal: &Journal) -> Arc<Money> {
        Arc::clone(
            self.money
                .get_or_init(|| Arc::new(Money::with_rates(journal))),
        )
    }

    /// The review index for `journal`, built on first use. A transaction is
    /// editable when the user's own edit may change its file
    /// ([`journals::editable_sources`]: every file a write may target, plus a
    /// file the journal reads from outside its folder, which an edit writes
    /// through to).
    pub(crate) fn review(&self, journal: &Journal) -> Arc<ReviewIndex> {
        Arc::clone(self.review.get_or_init(|| {
            let writable: HashSet<PathBuf> = self
                .storage
                .as_deref()
                .map_or_else(HashSet::new, |location| {
                    journals::editable_sources(&**location.vault(), journal)
                });
            Arc::new(ReviewIndex::build_with(
                journal,
                &self.classes(journal),
                |file| writable.contains(file),
                &self.suppression(journal),
            ))
        }))
    }

    /// Every finding for `today`: the date-free engine half memoized for the
    /// snapshot, the `assert` rules and the local rules memoized per date.
    pub(crate) fn diagnostics(&self, journal: &Journal, today: &str) -> Arc<DiagnosticsEntry> {
        let cached = |entries: &Vec<Arc<DiagnosticsEntry>>| {
            entries.iter().find(|entry| entry.today == today).cloned()
        };
        if let Some(hit) = cached(&self.lock_diagnostics()) {
            return hit;
        }
        // The engine half and the local rules are independent passes (the
        // local ones need the account classes first): run them side by side.
        let (engine, local) = std::thread::scope(|scope| {
            let engine = scope.spawn(|| self.engine(journal));
            // The `assert` rules lead the dated findings: they are engine
            // diagnostics, dated only by a rule's relative period.
            let mut local = assert_findings(journal, today);
            local.extend(local_findings(journal, &self.classes(journal), today));
            // The six recognition findings, when the helpers are on.
            local.extend(crate::accrual_api::findings(
                &self.accrual(journal),
                journal,
                today,
            ));
            let engine = engine
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
            (engine, local)
        });
        let diagnostics =
            Diagnostics::new(&engine.findings, local).filtered(journal, &self.suppression(journal));
        let entry = Arc::new(DiagnosticsEntry {
            today: today.to_string(),
            diagnostics: Arc::new(diagnostics),
            full_body: OnceLock::new(),
        });
        let mut entries = self.lock_diagnostics();
        // A concurrent request may have filled it while this one computed.
        if let Some(hit) = cached(&entries) {
            return hit;
        }
        if entries.len() == DIAGNOSTICS_DAYS {
            entries.remove(0);
        }
        entries.push(Arc::clone(&entry));
        entry
    }

    /// The accrual view of `journal`, built on first use.
    pub(crate) fn accrual(&self, journal: &Journal) -> Arc<crate::accrual_api::AccrualView> {
        Arc::clone(self.accrual.get_or_init(|| {
            Arc::new(crate::accrual_api::AccrualView::build(
                journal,
                self.storage.as_deref(),
                &self.book_cache,
            ))
        }))
    }

    /// The accrual view, if a request already built it.
    pub(crate) fn accrual_if_built(&self) -> Option<Arc<crate::accrual_api::AccrualView>> {
        self.accrual.get().cloned()
    }

    /// Where the recognition file's parse is cached.
    pub(crate) fn book_cache(&self) -> &ledgeline_core::accrual::book::BookCache {
        &self.book_cache
    }

    pub(crate) fn storage(&self) -> Option<&JournalLocation> {
        self.storage.as_deref()
    }

    fn engine(&self, journal: &Journal) -> Arc<EngineChecks> {
        Arc::clone(
            self.engine
                .get_or_init(|| Arc::new(engine_checks_with(journal, &self.suppression(journal)))),
        )
    }

    /// What the user hid from the problem list, read on first use: the
    /// journal's `problems:` tags and `[books] ignore-problems-through`.
    pub(crate) fn suppression(&self, journal: &Journal) -> Arc<Suppression> {
        Arc::clone(self.suppression.get_or_init(|| {
            let accrual = self.accrual(journal);
            Arc::new(Suppression::of(
                journal,
                accrual.config.ignore_problems_through.as_deref(),
            ))
        }))
    }

    fn posting_order(&self, journal: &Journal) -> Arc<Vec<PostingRef>> {
        Arc::clone(
            self.posting_order
                .get_or_init(|| Arc::new(posting_order(journal))),
        )
    }

    /// The running balance of `root`'s subtree — from the cache when a recent
    /// request pinned the same root. `400` when no posting is in the subtree:
    /// an empty column would read as a zero balance, which it is not.
    fn running(&self, journal: &Journal, root: &str) -> Result<Arc<Running>, AppError> {
        let key = RunningKey {
            root: root.to_string(),
            matching: None,
        };
        self.cached_running(key, || {
            let balance = RunningBalance::build(journal, &self.posting_order(journal), root)
                .map_err(|error| overflowed(root, &error))?;
            if balance.is_empty() {
                return Err(AppError::BadRequest(format!(
                    "no posting is in the account {root:?} or under it"
                )));
            }
            let marks = balance.assertion_marks(journal, &self.engine(journal).assertion_failures);
            Ok(Running { balance, marks })
        })
    }

    /// The running balance the rows of `filter` show for `root`, when it is
    /// not the whole journal's: with a search or a report's filter, only the transactions `filter`
    /// keeps (its dates aside) are summed — `hledger reg -H ROOT QUERY`, so
    /// the first row in range opens at the matching balance before it. `None`
    /// without either. An empty result is fine: nothing matched, and every
    /// row carries a zero balance.
    fn searched_running(
        &self,
        journal: &Journal,
        root: &str,
        filter: &JournalFilter,
    ) -> Result<Option<Arc<Running>>, AppError> {
        if !filter.is_selective() {
            return Ok(None);
        }
        let matching = filter.undated();
        let key = RunningKey {
            root: root.to_string(),
            matching: Some(matching.clone()),
        };
        self.hold_scope(journal, &matching);
        self.cached_running(key, || {
            let haystacks = matching.searches_text().then(|| self.haystacks(journal));
            let keep = kept_mask(journal, haystacks.as_deref().map(Vec::as_slice), &matching);
            let balance =
                RunningBalance::build_matching(journal, &self.posting_order(journal), root, |at| {
                    keep.get(at.position as usize)
                        .is_some_and(|kept| *kept)
                        .then(|| matching.balance_posting(journal, at))
                        .flatten()
                })
                .map_err(|error| overflowed(root, &error))?;
            Ok(Running {
                balance,
                marks: BTreeMap::new(),
            })
        })
        .map(Some)
    }

    /// `key`'s running balance from the cache, or built by `build` and cached.
    fn cached_running(
        &self,
        key: RunningKey,
        build: impl FnOnce() -> Result<Running, AppError>,
    ) -> Result<Arc<Running>, AppError> {
        {
            let mut cache = self.lock_running();
            if let Some(at) = cache.iter().position(|(held, _)| *held == key) {
                let hit = cache.remove(at);
                let running = Arc::clone(&hit.1);
                cache.push(hit);
                return Ok(running);
            }
        }
        let running = Arc::new(build()?);
        let mut cache = self.lock_running();
        if cache.len() == RUNNING_CACHE {
            cache.remove(0);
        }
        cache.push((key, Arc::clone(&running)));
        Ok(running)
    }

    fn lock_running(&self) -> std::sync::MutexGuard<'_, Vec<(RunningKey, Arc<Running>)>> {
        // Entries are pushed and removed whole; a poisoned lock is still sound.
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn report_styles(&self, journal: &Journal) -> Arc<BTreeMap<Commodity, AmountStyle>> {
        Arc::clone(
            self.report_styles
                .get_or_init(|| Arc::new(journal_meta::report_styles(journal))),
        )
    }

    /// The prices a commodity choice values with, built on first use.
    pub(crate) fn report_prices(
        &self,
        journal: &Journal,
    ) -> Result<Arc<ReportPrices>, ReportError> {
        self.report_prices
            .get_or_init(|| reports_api::report_prices(journal).map(Arc::new))
            .clone()
    }

    /// The money `journal` is mostly kept in, worked out on first use.
    pub(crate) fn main_money(&self, journal: &Journal) -> Result<Option<Commodity>, ReportError> {
        self.main_money
            .get_or_init(|| Ok(main_money(journal, &*self.report_prices(journal)?)?))
            .clone()
    }

    pub(crate) fn declared(&self, journal: &Journal) -> Arc<DeclaredStyles> {
        Arc::clone(
            self.declared
                .get_or_init(|| Arc::new(DeclaredStyles::of(journal))),
        )
    }

    fn signs(&self, journal: &Journal) -> Arc<SignTable> {
        Arc::clone(
            self.signs
                .get_or_init(|| Arc::new(sign_table(journal, &self.classes(journal)))),
        )
    }

    /// Every transaction's [`Shape`] as an ordinary row, by position.
    fn shapes(&self, journal: &Journal) -> Arc<Vec<Shape>> {
        Arc::clone(self.shapes.get_or_init(|| {
            Arc::new(
                journal
                    .transactions
                    .iter()
                    .map(|txn| Shape::of(LegRow::Txn(txn)))
                    .collect(),
            )
        }))
    }

    /// Give `filter` what its report's filter picks, from the reports' cache.
    fn hold_scope(&self, journal: &Journal, filter: &JournalFilter) {
        if let Some(report) = filter.report_filter() {
            filter.use_scope(self.scope(journal, report));
        }
    }

    /// The positions `filter` keeps and the rows they show as, in display
    /// order — from the cache when a recent request asked the same question.
    pub(crate) fn filtered(&self, journal: &Journal, filter: &JournalFilter) -> Arc<Filtered> {
        self.hold_scope(journal, filter);
        {
            let mut cache = self.lock_filters();
            if let Some(at) = cache.iter().position(|(key, _)| key == filter) {
                let hit = cache.remove(at);
                let positions = Arc::clone(&hit.1);
                cache.push(hit);
                return positions;
            }
        }
        let order = self.order(journal);
        let haystacks = filter.searches_text().then(|| self.haystacks(journal));
        let positions = filter_positions(
            journal,
            &order,
            haystacks.as_deref().map(Vec::as_slice),
            filter,
        );
        let rows = self.transfers(journal).collapse(&positions);
        let positions = Arc::new(Filtered { positions, rows });
        let mut cache = self.lock_filters();
        if cache.len() == FILTER_CACHE {
            cache.remove(0);
        }
        cache.push((filter.clone(), Arc::clone(&positions)));
        positions
    }

    /// What `filter` picks of `journal`, from the cache when a recent request
    /// used the same filter.
    pub(crate) fn scope(&self, journal: &Journal, filter: &Filter) -> Arc<Scope> {
        let slot = {
            // Entries are pushed and removed whole; a poisoned lock is still
            // sound.
            let mut cache = self.scopes.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = match cache.iter().position(|(held, _)| held == filter) {
                Some(at) => cache.remove(at),
                None => {
                    if cache.len() == SCOPE_CACHE {
                        cache.remove(0);
                    }
                    (filter.clone(), Arc::default())
                }
            };
            let slot = Arc::clone(&entry.1);
            cache.push(entry);
            slot
        };
        Arc::clone(slot.get_or_init(|| Arc::new(filter.apply(journal))))
    }

    /// The names in `journal` that a filter can pick by.
    pub(crate) fn vocabulary(&self, journal: &Journal) -> Arc<Vocabulary> {
        Arc::clone(
            self.vocabulary
                .get_or_init(|| Arc::new(Vocabulary::of(journal))),
        )
    }

    fn lock_filters(&self) -> std::sync::MutexGuard<'_, Vec<(JournalFilter, Arc<Filtered>)>> {
        // Entries are pushed and removed whole; a poisoned lock is still sound.
        self.filters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_diagnostics(&self) -> std::sync::MutexGuard<'_, Vec<Arc<DiagnosticsEntry>>> {
        // The list is only ever pushed to or trimmed whole; a panic elsewhere
        // cannot leave it half-written, so a poisoned lock is still sound.
        self.diagnostics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The snapshot `ETag` extended with the client's `today`, for a body that
/// depends on the date as well as the journal. A request that omits `today`
/// defaults to the server's date, which moves at midnight with the URL
/// unchanged — the suffix keeps a cached answer from outliving its day.
pub(crate) fn dated_etag(snapshot: &Snapshot, today: &str) -> HeaderValue {
    let opaque = snapshot.etag.to_str().unwrap_or_default().trim_matches('"');
    HeaderValue::from_str(&format!("\"{opaque}-{today}\""))
        .unwrap_or_else(|_| snapshot.etag.clone())
}

/// A `200` JSON body carrying `etag`.
pub(crate) fn ok_json(etag: HeaderValue, body: Bytes) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )
        .body(Body::from(body))
        .unwrap_or_else(|error| crate::error::response_build_failed(&error))
}

/// The `304` for a client already holding the answer tagged `etag`.
pub(crate) fn not_modified(etag: HeaderValue) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))
        .body(Body::empty())
        .unwrap_or_else(|error| crate::error::response_build_failed(&error))
}

/// Answer from `job` on the blocking pool, or `304` without running it when
/// the client already holds this snapshot's body for this URL.
pub(crate) async fn conditional<F>(
    snapshot: Arc<Snapshot>,
    headers: &HeaderMap,
    job: F,
) -> Result<Response, AppError>
where
    F: FnOnce(&Snapshot) -> Result<Bytes, AppError> + Send + 'static,
{
    let etag = snapshot.etag.clone();
    conditional_tagged(snapshot, etag, headers, job).await
}

/// [`conditional`] with an explicit validator (see [`dated_etag`]).
pub(crate) async fn conditional_tagged<F>(
    snapshot: Arc<Snapshot>,
    etag: HeaderValue,
    headers: &HeaderMap,
    job: F,
) -> Result<Response, AppError>
where
    F: FnOnce(&Snapshot) -> Result<Bytes, AppError> + Send + 'static,
{
    if if_none_match_hits(headers, &etag) {
        return Ok(not_modified(etag));
    }
    let body = reports_api::compute(move || job(&snapshot)).await?.0;
    Ok(ok_json(etag, body))
}

/// Serialize a body, mapping the (unreachable) serializer error to a `500`.
pub(crate) fn to_bytes<T: serde::Serialize>(value: &T) -> Result<Bytes, AppError> {
    serde_json::to_vec(value)
        .map(Bytes::from)
        .map_err(|error| AppError::Internal(format!("serializing the response failed: {error}")))
}

/// `?asOf=YYYY-MM-DD&value=&valueIn=&atCost=&only=&except=` — the cash
/// view's date (default: today, UTC) and Home's commodity choice
/// ([`CommodityChoiceParams`]). The SPA always sends its own local date, so
/// the server's zone never decides it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CashQuery {
    as_of: Option<String>,
    value: Option<String>,
    value_in: Option<String>,
    at_cost: Option<String>,
    only: Option<String>,
    except: Option<String>,
}

/// Home's commodity choice on its three routes (cash balances, the journal
/// summary and its chart): `value`, `valueIn`, `atCost`, `only` and
/// `except`, as the reports read them ([`reports_api::parse_conversion`]).
/// As recorded is the default.
macro_rules! commodity_choice {
    ($($query:ty),+) => {$(
        impl $query {
            fn conversion(&self) -> Result<Conversion, AppError> {
                reports_api::parse_conversion(reports_api::ConversionQuery {
                    value: self.value.as_deref(),
                    value_in: self.value_in.as_deref(),
                    at_cost: self.at_cost.as_deref(),
                    only: self.only.as_deref(),
                    except: self.except.as_deref(),
                })
                .map(|(conversion, _)| conversion)
            }
        }
    )+};
}

commodity_choice!(CashQuery, SummaryQuery, ChartQuery);

/// The block a view in fewer than two commodities answers with: it offers
/// no choice ([`ShownInsights::commodities`] is what one that does offers),
/// so nothing is priced to fill it.
fn single_commodity_block(present: &[String]) -> reports_api::WireCommodities {
    reports_api::WireCommodities::from(&ReportCommodities {
        present: present.iter().map(|c| Commodity(c.clone())).collect(),
        show_in: Vec::new(),
        has_costs: false,
    })
}

/// `{…CashBalancesView, commodityOptions, meta}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CashBody<'a> {
    #[serde(flatten)]
    view: &'a CashBalancesView,
    /// What the view can be filtered by and shown in: the Commodities
    /// control's `commodities` block, under a name of its own because the
    /// view's `commodities` is already its selector's list.
    commodity_options: reports_api::WireCommodities,
    /// What no price reached, and the costs that stood in for prices.
    meta: reports_api::WireReportMeta,
}

/// `GET /api/balances/cash?asOf=` — cash and short-term-liability balances
/// as of a date, for every commodity the view holds
/// ([`ledgeline_core::view::cash`]).
///
/// Named for what it is rather than nested under `/api/reports`: it is the
/// journal tab's Balances view, deliberately NARROWER than the balance sheet
/// (as-written amounts by default), and it ignores the journal filter.
///
/// Home's commodity choice can narrow it, take amounts at cost or show it in
/// one commodity, each balance valued at `asOf`
/// ([`cash_balances_view_shown`]); `commodityOptions` and `meta` say what it
/// could be shown in and what no price reached.
pub(crate) async fn cash_balances(
    State(state): State<AppState>,
    Query(query): Query<CashQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let conversion = query.conversion()?;
    let as_of = parse_date("asOf", query.as_of, today_utc)?;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let classes = snapshot.view.classes(journal);
        if conversion.is_identity() {
            let view = cash_balances_view(journal, &classes, &as_of);
            if view.commodities.len() < 2 {
                return to_bytes(&CashBody {
                    commodity_options: single_commodity_block(&view.commodities),
                    meta: reports_api::WireReportMeta::converted(&ReportMeta::default()),
                    view: &view,
                });
            }
        }
        let prices = snapshot.view.report_prices(journal)?;
        let shown = cash_balances_view_shown(journal, &classes, &as_of, &prices, &conversion)?;
        to_bytes(&CashBody {
            view: &shown.view,
            commodity_options: reports_api::WireCommodities::from(&shown.commodities),
            meta: reports_api::WireReportMeta::converted(&shown.meta),
        })
    })
    .await
}

/// `?today=YYYY-MM-DD&limit=N&hidden=1` — the client's local date (default:
/// today, UTC), an optional cap on the entries returned, and whether to list
/// the hidden findings too.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsQuery {
    today: Option<String>,
    limit: Option<usize>,
    hidden: Option<String>,
}

/// `GET /api/diagnostics?today=&limit=` — every problem the badge counts and
/// the drawer lists ([`ledgeline_core::view::checks`]): the engine diagnostics,
/// then pending, uncategorized, negative-cash, missing-description and
/// future-date as of the client's `today`.
///
/// `{count, maxSeverity, diagnostics, hidden}`: `count` and `maxSeverity`
/// describe the whole visible list even when `limit` truncates it, so the
/// always-mounted badge asks for `limit=0` and pays for no entries; the drawer
/// asks for all of them. Each transaction finding carries its 1-based
/// `tindex`, date and description (and the legacy 0-based `txnIndex`), so
/// nothing needs the journal to draw it.
///
/// What the user hid (a `problems:` tag, `[books] ignore-problems-through`)
/// is left out and counted in `hidden: {count, byTag, byDate, through,
/// closedThrough}`; with `hidden=1` the hidden findings are listed too, each
/// in its place and marked `"hidden": "tag" | "date"`.
pub(crate) async fn diagnostics(
    State(state): State<AppState>,
    Query(query): Query<DiagnosticsQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let today = parse_date("today", query.today, today_utc)?;
    let show_hidden = match query.hidden.as_deref() {
        None | Some("0" | "false") => false,
        Some("1" | "true") => true,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "hidden must be 1 or 0, got {other:?}"
            )));
        }
    };
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &today);
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let entry = snapshot.view.diagnostics(&snapshot.journal, &today);
        let accrual = snapshot.view.accrual(&snapshot.journal);
        let dates = BodyDates {
            through: accrual.config.ignore_problems_through.as_deref(),
            closed_through: accrual.config.closed_through.as_deref(),
        };
        let body = |limit| {
            to_bytes(&diagnostics_body(
                &snapshot.journal,
                &entry.diagnostics,
                limit,
                show_hidden,
                dates,
            ))
        };
        if query.limit.is_some() || show_hidden {
            return body(query.limit);
        }
        if let Some(body) = entry.full_body.get() {
            return Ok(body.clone());
        }
        let body = body(None)?;
        Ok(entry.full_body.get_or_init(|| body).clone())
    })
    .await
}

// ---------------------------------------------------------------------------
// The windowed journal
// ---------------------------------------------------------------------------

/// The journal filter every windowed route shares, spelled as the SPA's URL
/// already spells it: `from`/`to` inclusive ISO dates, `accounts` a
/// comma-separated list of subtree roots, `q` the search (plain text, or an
/// hledger query whose relative dates are read against `today`). `400` for
/// a query that can't be read, saying why.
pub(crate) fn journal_filter(
    from: Option<String>,
    to: Option<String>,
    accounts: Option<&str>,
    q: Option<&str>,
    within: Option<&str>,
    today: &str,
) -> Result<JournalFilter, AppError> {
    let within = Filter::parse(within.unwrap_or_default(), today)
        .map_err(|error| AppError::Filter(error.to_string()))?;
    let accounts = accounts
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .map(str::to_string);
    let search = q.unwrap_or_default();
    JournalFilter::new(
        parse_opt_date("from", from)?,
        parse_opt_date("to", to)?,
        accounts,
        search,
        today,
    )
    .map(|filter| filter.within(within))
    .map_err(|why| AppError::BadRequest(format!("can't search for `{}`: {why}", search.trim())))
}

/// The most rows one `rows` request returns.
const MAX_ROWS: usize = 1000;
/// Rows per request when `limit` is absent: one client block.
const DEFAULT_ROWS: usize = 200;

/// `?from&to&accounts&q&within&offset&limit&order&today&balance&balanceCommodity&collapse`.
///
/// `/api/journal/layout` reads the same query, so the two can never disagree
/// on which rows a view shows; it ignores the window (`offset`, `limit`) and
/// what only a row's content depends on (`today`, `balanceCommodity`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RowsQuery {
    from: Option<String>,
    to: Option<String>,
    accounts: Option<String>,
    q: Option<String>,
    /// The filter of the report the journal was opened from: only postings it
    /// picks are listed and counted ([`JournalFilter::within`]).
    within: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
    order: Option<String>,
    today: Option<String>,
    /// The pinned account: every row gains a `running` object.
    balance: Option<String>,
    /// The pinned commodity; absent or not posted in the subtree = the
    /// subtree's default.
    balance_commodity: Option<String>,
    /// `false`: one row per transaction, no transfer rows — what an export
    /// that writes transactions reads. Default `true`.
    collapse: Option<bool>,
    /// `group` (default), `hide` or `show` posted recognition
    /// entries.
    recognition: Option<String>,
    /// The months (`YYYY-MM`, comma-separated) whose group row
    /// lists its entries under it.
    expand: Option<String>,
}

/// Which rows a `/rows` or `/layout` request shows, and in what order.
struct RowSelection {
    filter: JournalFilter,
    ascending: bool,
    /// The pinned account, `None` when absent or empty.
    pin: Option<String>,
    collapse: bool,
    mode: RecognitionMode,
    expand: Option<String>,
}

impl RowSelection {
    fn parse(query: &RowsQuery) -> Result<Self, AppError> {
        let today = parse_date("today", query.today.clone(), today_utc)?;
        Ok(Self {
            filter: journal_filter(
                query.from.clone(),
                query.to.clone(),
                query.accounts.as_deref(),
                query.q.as_deref(),
                query.within.as_deref(),
                &today,
            )?,
            ascending: ascending(query.order.as_deref())?,
            pin: query.balance.clone().filter(|account| !account.is_empty()),
            collapse: query.collapse.unwrap_or(true),
            mode: recognition_mode(query.recognition.as_deref())?,
            expand: query.expand.clone(),
        })
    }

    /// The rows of `filtered` this selection shows, newest first (`ascending`
    /// is the caller's to apply), and how many recognition entries
    /// `recognition=hide` left out.
    fn slots(
        &self,
        view: &ViewCache,
        journal: &Journal,
        filtered: &Filtered,
    ) -> (Vec<RowSlot>, usize) {
        let shown = if self.collapse {
            &filtered.rows
        } else {
            &filtered.positions
        };
        // Never grouped with a pinned balance (every row needs
        // its own), nor for a transaction-per-row export.
        let grouped = (self.collapse && self.pin.is_none())
            .then(|| {
                recognition_rows(
                    view,
                    journal,
                    &self.filter,
                    shown,
                    self.mode,
                    self.expand.as_deref(),
                )
            })
            .flatten();
        match grouped {
            Some(grouped) => (grouped.slots, grouped.hidden),
            None => (shown.iter().copied().map(RowSlot::Txn).collect(), 0),
        }
    }

    /// The collapsed transfer pair the row at `position` stands for.
    fn transfer<'t>(&self, transfers: &'t Transfers, position: u32) -> Option<&'t Transfer> {
        self.collapse.then(|| transfers.get(position)).flatten()
    }

    /// What `slot` is, for its height.
    fn leg_row<'j>(
        &self,
        journal: &'j Journal,
        transfers: &Transfers,
        slot: &RowSlot,
    ) -> LegRow<'j> {
        match slot {
            RowSlot::Group(_) => LegRow::RecognitionGroup,
            RowSlot::Txn(position) if self.transfer(transfers, *position).is_some() => {
                LegRow::Transfer
            }
            RowSlot::Txn(position) => LegRow::Txn(&journal.transactions[*position as usize]),
        }
    }
}

/// `{generation, total, offset, rows, recognitionHidden?, registerOf?}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowsBody<'a> {
    generation: &'a str,
    total: usize,
    offset: usize,
    rows: Vec<JournalRow<'a>>,
    /// How many posted recognition entries `recognition=hide` left
    /// out of the rows (they still count in every total).
    #[serde(skip_serializing_if = "is_zero")]
    recognition_hidden: usize,
    /// The one account the rows are a register of
    /// ([`JournalFilter::register_account`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    register_of: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A month of posted recognition entries shown as one row —
/// `{month, count, totals: [{commodity, quantity}], expanded}`.
#[derive(Serialize)]
pub(crate) struct WireRecognitionGroup {
    month: String,
    count: usize,
    totals: Vec<WireGroupTotal>,
    expanded: bool,
}

#[derive(Serialize)]
struct WireGroupTotal {
    commodity: String,
    quantity: ledgeline_core::view::wire::WireDec,
}

impl WireRecognitionGroup {
    fn of(group: &RecognitionGroup) -> Self {
        Self {
            month: group.month.clone(),
            count: group.members.len(),
            totals: group
                .totals
                .iter()
                .map(|(commodity, quantity)| WireGroupTotal {
                    commodity: commodity.clone(),
                    quantity: (*quantity).into(),
                })
                .collect(),
            expanded: group.expanded,
        }
    }
}

/// `?recognition=group|hide|show`, defaulting to `group`.
fn recognition_mode(raw: Option<&str>) -> Result<RecognitionMode, AppError> {
    match raw {
        None | Some("group") => Ok(RecognitionMode::Group),
        Some("hide") => Ok(RecognitionMode::Hide),
        Some("show") => Ok(RecognitionMode::Show),
        Some(other) => Err(AppError::BadRequest(format!(
            "recognition must be group, hide or show, got {other:?}"
        ))),
    }
}

/// `rows` (a filter result's rows, display order) under the
/// recognition mode, when the accrual helpers are on; `None` when they are
/// off and the rows stand as they are. A search expands every month it hits.
fn recognition_rows(
    view: &ViewCache,
    journal: &Journal,
    filter: &JournalFilter,
    rows: &[u32],
    mode: RecognitionMode,
    expand: Option<&str>,
) -> Option<GroupedRows> {
    let accrual = view.accrual(journal);
    if !accrual.gate.enabled {
        return None;
    }
    let recognition = accrual.rows(journal);
    if recognition.is_empty() {
        return None;
    }
    let expanded: HashSet<String> = if filter.search().is_empty() {
        expand
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|month| !month.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        rows.iter()
            .filter(|&&p| recognition.is_member(p))
            .filter_map(|&p| journal.transactions[p as usize].date.get(..7))
            .map(str::to_string)
            .collect()
    };
    Some(recognition.group(journal, rows, mode, &expanded))
}

/// One `/api/journal/rows` row: a [`ReviewRow`], plus
///
/// - `linked: true` when the transaction has a half in any valid transfer
///   link — the ⇄ icon — including one in two links, which does not
///   collapse; absent otherwise;
/// - `transfer` when the row IS a collapsed linked pair: the row itself is
///   the anchoring half, and `transfer` carries both halves (earliest
///   first) as full rows, the `match` id, and the two ends;
/// - `running` when an account is pinned: the cell of the row's
///   own transaction — for a transfer row, the anchoring half's, which is
///   the half the pin's account filter keeps.
#[derive(Serialize)]
pub(crate) struct JournalRow<'a> {
    #[serde(flatten)]
    row: ReviewRow<'a>,
    /// Whether the row stays one line in auto mode. A transfer
    /// row and a recognition group row always do.
    compact: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    linked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    transfer: Option<WireTransfer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    running: Option<WireRunning<'a>>,
    /// Set on the row standing for a month of posted
    /// recognition entries (the row itself is its latest entry).
    #[serde(rename = "recognitionGroup", skip_serializing_if = "Option::is_none")]
    recognition_group: Option<WireRecognitionGroup>,
}

/// `{matchId, halves: [row, row], from, to}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireTransfer<'a> {
    match_id: &'a str,
    halves: [TransferHalf<'a>; 2],
    from: WireTransferEnd<'a>,
    to: WireTransferEnd<'a>,
}

/// One half of a transfer row: its transaction, and whether it
/// stays one line when the transfer is expanded into its halves.
#[derive(Serialize)]
struct TransferHalf<'a> {
    #[serde(flatten)]
    row: ReviewRow<'a>,
    compact: bool,
}

/// `{index, account, label}`: one end of a transfer — its transaction's
/// `tindex`, its real account and that account's short label ("checking"),
/// either null when the half has no real posting.
#[derive(Serialize)]
pub(crate) struct WireTransferEnd<'a> {
    pub(crate) index: u32,
    pub(crate) account: Option<&'a str>,
    pub(crate) label: Option<&'a str>,
}

impl<'a> WireTransferEnd<'a> {
    fn of(journal: &Journal, end: &'a TransferEnd) -> Self {
        Self {
            index: journal.transactions[end.position as usize].index.0,
            account: end.account.as_deref(),
            label: end.label.as_deref(),
        }
    }
}

/// The pinned column for one request: the cached balance, the commodity
/// drawn, and its marks by transaction position.
struct Pin<'a> {
    /// The whole journal's running balance: the commodity, the style and the
    /// marks come from it, whatever the cells are summed over.
    running: &'a Running,
    /// What the cells are summed over: `running`, or a search's balance.
    cells: &'a RunningBalance,
    commodity: &'a Commodity,
    /// Marks shown on a row: those in `commodity`, plus every zero-check
    /// failure whatever its commodity.
    marks: HashMap<u32, Vec<&'a AssertionMark>>,
}

impl<'a> Pin<'a> {
    fn new(
        running: &'a Running,
        searched: Option<&'a Running>,
        requested: Option<&str>,
    ) -> Result<Self, AppError> {
        let commodity = running
            .balance
            .resolve_commodity(requested)
            .ok_or_else(|| AppError::Internal("an empty running balance was cached".into()))?;
        let mut marks: HashMap<u32, Vec<&AssertionMark>> = HashMap::new();
        for mark in running
            .marks
            .values()
            .flatten()
            .filter(|mark| mark.commodity == *commodity || mark.zero_check)
        {
            marks.entry(mark.at.position).or_default().push(mark);
        }
        Ok(Self {
            running,
            cells: searched.map_or(&running.balance, |searched| &searched.balance),
            commodity,
            marks,
        })
    }

    fn cell(
        &self,
        journal: &'a Journal,
        context: &RowContext<'_>,
        position: u32,
    ) -> Result<WireRunning<'a>, AppError> {
        if journal.transactions.get(position as usize).is_none() {
            return Err(AppError::Internal(format!("no row at position {position}")));
        }
        // A search's balance may never post the pinned commodity: then
        // nothing matching moved it, and every row reads zero.
        let cell = self
            .cells
            .cell(journal, &self.commodity.0, position)
            .unwrap_or(RunningCell {
                change: None,
                balance: ledgeline_core::Dec::zero(),
                touches: false,
                posted_on: None,
            });
        let style = self
            .running
            .balance
            .style(&self.commodity.0)
            .ok_or_else(|| AppError::Internal("the pinned commodity has no stream".into()))?;
        let marks = self
            .marks
            .get(&position)
            .into_iter()
            .flatten()
            .map(|mark| WireMark::new(mark, context))
            .collect();
        Ok(WireRunning::new(
            cell,
            self.commodity,
            style,
            context,
            marks,
        ))
    }
}

/// Whether a request asked for ascending (oldest-first) order.
fn ascending(order: Option<&str>) -> Result<bool, AppError> {
    match order {
        None | Some("desc") => Ok(false),
        Some("asc") => Ok(true),
        Some(other) => Err(AppError::BadRequest(format!(
            "order must be asc or desc, got {other:?}"
        ))),
    }
}

/// The flags for the transaction at `position`, as a row embeds them.
pub(crate) fn flags_of(diagnostics: &Diagnostics, position: usize) -> Vec<WireFlag<'_>> {
    diagnostics
        .for_position(position)
        .map(WireFlag::from)
        .collect()
}

/// `GET /api/journal/rows` — one window of the filtered journal, in display
/// order (`desc`, the default: newest first) or its exact reverse (`asc`, for
/// an export reading the journal oldest-first).
///
/// Each row is the domain transaction the SPA's row components render, with
/// its check findings embedded as `flags` (as of the client's `today`).
/// `total` is the filtered count, so a client can size a scroll area before it
/// has any rows; `limit` is capped at [`MAX_ROWS`].
///
/// Each linked transfer pair is ONE row (see [`JournalRow`]),
/// and `total` and `offset` count those rows. `collapse=false` serves every
/// kept transaction as its own row instead (still marked `linked`), for a
/// consumer that needs transactions, not rows.
///
/// With `balance=<account>` every row also carries `running`: the
/// subtree's change and balance in `balanceCommodity` (or the default) and
/// the assertion marks on it. The marks never depend on the filter, nor does
/// the balance unless there is a search (`q`): then it sums only the
/// transactions the filter keeps, dates aside (the range's and the search's
/// own `date:` terms), as `hledger reg -H ACCT QUERY` does — dates only hide
/// rows. An account with no posting in
/// its subtree is a `400`. Without
/// `balance` (or with it empty) there is no `running`.
pub(crate) async fn rows(
    State(state): State<AppState>,
    Query(query): Query<RowsQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let selection = RowSelection::parse(&query)?;
    let today = parse_date("today", query.today, today_utc)?;
    let offset = query.offset.unwrap_or(0);
    let limit = query.limit.unwrap_or(DEFAULT_ROWS).min(MAX_ROWS);
    let pin_commodity = query.balance_commodity;
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &today);
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let view = &snapshot.view;
        let running = selection
            .pin
            .as_deref()
            .map(|root| view.running(journal, root))
            .transpose()?;
        // With a search the cells sum only the matching transactions; the
        // commodity, style and marks stay the whole journal's.
        let searched = match (selection.pin.as_deref(), &running) {
            (Some(root), Some(_)) => view.searched_running(journal, root, &selection.filter)?,
            _ => None,
        };
        let pin = running
            .as_deref()
            .map(|running| Pin::new(running, searched.as_deref(), pin_commodity.as_deref()))
            .transpose()?;
        let filtered = view.filtered(journal, &selection.filter);
        let entry = view.diagnostics(journal, &today);
        let declared = view.declared(journal);
        let review = view.review(journal);
        let transfers = view.transfers(journal);
        let context = RowContext::new(journal, &declared);
        let review_row = |position: u32| {
            let at = position as usize;
            ReviewRow::at(
                &review,
                at,
                context.row(&journal.transactions[at], flags_of(&entry.diagnostics, at)),
            )
        };
        let (slots, hidden) = selection.slots(view, journal, &filtered);
        let half = |position: u32| TransferHalf {
            row: review_row(position),
            compact: legs::compact(&journal.transactions[position as usize]),
        };
        let window: Box<dyn Iterator<Item = &RowSlot>> = if selection.ascending {
            Box::new(slots.iter().rev().skip(offset).take(limit))
        } else {
            Box::new(slots.iter().skip(offset).take(limit))
        };
        let rows = window
            .map(|slot| {
                let (position, group) = match slot {
                    RowSlot::Txn(position) => (*position, None),
                    RowSlot::Group(group) => (group.anchor, Some(WireRecognitionGroup::of(group))),
                };
                Ok(JournalRow {
                    recognition_group: group,
                    row: review_row(position),
                    compact: legs::row_compact(selection.leg_row(journal, &transfers, slot)),
                    linked: transfers.is_linked(position),
                    transfer: selection.transfer(&transfers, position).map(|transfer| {
                        WireTransfer {
                            match_id: &transfer.id,
                            halves: transfer.halves.map(half),
                            from: WireTransferEnd::of(journal, &transfer.from),
                            to: WireTransferEnd::of(journal, &transfer.to),
                        }
                    }),
                    running: pin
                        .as_ref()
                        .map(|pin| pin.cell(journal, &context, position))
                        .transpose()?,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        to_bytes(&RowsBody {
            generation: generation_of(&snapshot.etag),
            total: slots.len(),
            offset,
            rows,
            recognition_hidden: hidden,
            register_of: selection.filter.register_account(&view.classes(journal)),
        })
    })
    .await
}

/// `{generation, total, runs}`.
#[derive(Serialize)]
struct LayoutBody<'a> {
    generation: &'a str,
    total: usize,
    runs: Vec<Run>,
}

/// `GET /api/journal/layout` — every row's height before any of
/// them loads: `{generation, total, runs: [[lines, compact, count], …]}`.
///
/// It reads `/api/journal/rows`'s query ([`RowsQuery`]) and shows the same
/// rows in the same order, so `total` and `generation` mean what they mean
/// there (and on `/summary`). Each run is `count` consecutive rows taking
/// `lines` posting lines when expanded, with the `compact` flag; the counts
/// sum to `total`. A collapsed transfer row is 2 compact lines, a
/// recognition group row 0, and generated postings count under `--auto`.
///
/// A pin matters only for which rows show (it turns off recognition
/// grouping), so no running balance is built and a pin `/rows` would refuse
/// is not refused here. The body depends on nothing but the snapshot and the
/// URL, so it carries the plain snapshot `ETag`.
pub(crate) async fn layout_route(
    State(state): State<AppState>,
    Query(query): Query<RowsQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let selection = RowSelection::parse(&query)?;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let view = &snapshot.view;
        let filtered = view.filtered(journal, &selection.filter);
        let (slots, _) = selection.slots(view, journal, &filtered);
        let transfers = view.transfers(journal);
        let shapes = view.shapes(journal);
        // An ordinary row's shape is cached per snapshot; a transfer or a
        // group row's is a constant.
        let shape = |slot: &RowSlot| match slot {
            RowSlot::Txn(position) if selection.transfer(&transfers, *position).is_none() => {
                shapes[*position as usize]
            }
            _ => Shape::of(selection.leg_row(journal, &transfers, slot)),
        };
        let runs = if selection.ascending {
            legs::runs(slots.iter().rev().map(shape))
        } else {
            legs::runs(slots.iter().map(shape))
        };
        to_bytes(&LayoutBody {
            generation: generation_of(&snapshot.etag),
            total: slots.len(),
            runs,
        })
    })
    .await
}

/// `?account=<root>`.
#[derive(Deserialize)]
pub(crate) struct RunningQuery {
    account: String,
}

/// `GET /api/journal/running?account=<root>` — what the pinned
/// account's chip and commodity picker draw: `{generation, account,
/// commodities, assertions}`.
///
/// `commodities` is every commodity the subtree posts with its posting count,
/// most postings first (ties by commodity); the first is the default
/// `rows?balance=` uses. `assertions` maps each commodity to its assertion
/// marks `{tindex, date, ok}` in hledger's evaluation order — every asserting
/// posting in the subtree under its written commodity, plus each `==`
/// zero-check failure under the commodity it failed on. An account with no
/// posting in its subtree is a `400`.
pub(crate) async fn running_route(
    State(state): State<AppState>,
    Query(query): Query<RunningQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let root = query.account;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let running = snapshot.view.running(journal, &root)?;
        to_bytes(&WithGeneration {
            generation: generation_of(&snapshot.etag),
            body: WireRunningSummary::new(journal, &running.balance, &running.marks),
        })
    })
    .await
}

/// `?account&commodity&from&to&today&interval`.
#[derive(Deserialize)]
pub(crate) struct RunningSeriesQuery {
    account: String,
    commodity: Option<String>,
    from: Option<String>,
    to: Option<String>,
    today: Option<String>,
    interval: Option<String>,
}

/// `GET /api/journal/running/series?account&commodity&from&to&today&interval`
/// — the pinned subtree's balance at the end of every
/// period of the journal filter's date range: `{generation, account,
/// commodity, style, interval, from, to, points}`.
///
/// Built from the same cached running balance as `rows?balance=`, so pinning
/// computes it once for both. `commodity` resolves exactly as the rows
/// route's `balanceCommodity` does (absent or not posted in the subtree = the
/// default). An open `from` is the subtree's first posting, an open `to` the
/// client's `today`; `interval` (daily … yearly) defaults to the holdings
/// chart's automatic choice. Each point is `{bucket, label, end, balance,
/// tindex?, failures?}`, a failure `{tindex, date, account, op, asserted,
/// calculated, expected}`. An account with no posting in its subtree, a
/// backwards range or one with more than `MAX_BUCKETS` periods is a `400`.
/// The `ETag` is dated by `today`, which an open end depends on.
pub(crate) async fn running_series_route(
    State(state): State<AppState>,
    Query(query): Query<RunningSeriesQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let from = parse_opt_date("from", query.from)?;
    let to = parse_opt_date("to", query.to)?;
    let today = parse_date("today", query.today, today_utc)?;
    let interval = query
        .interval
        .filter(|interval| !interval.is_empty())
        .map(|interval| reports_api::parse_interval(Some(&interval)))
        .transpose()?;
    let root = query.account;
    // `""` is a commodity (bare-number amounts), not "none asked": absent is.
    let requested = query.commodity;
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &today);
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let running = snapshot.view.running(journal, &root)?;
        let balance = &running.balance;
        let (Some(commodity), Some(first)) = (
            balance.resolve_commodity(requested.as_deref()),
            balance.first_date(journal),
        ) else {
            return Err(AppError::Internal(
                "an empty running balance was cached".into(),
            ));
        };
        let window =
            BalanceWindow::resolve(first, from.as_deref(), to.as_deref(), &today, interval);
        reports_api::check_range(&window.from, &window.to, Some(window.interval))?;
        let marks = running.marks.get(commodity).map_or(&[][..], Vec::as_slice);
        let points = balance
            .series(journal, &commodity.0, &window, marks)
            .map_err(|error| {
                AppError::Internal(format!("the balance series of {root:?} failed: {error}"))
            })?;
        let declared = snapshot.view.declared(journal);
        to_bytes(&WithGeneration {
            generation: generation_of(&snapshot.etag),
            body: WireBalanceSeries::new(journal, balance, commodity, &window, &points, &declared),
        })
    })
    .await
}

/// `?from&to&accounts&q&within&today&reviewLimit&reviewMaxDays` — the filter, plus
/// the client's date and review settings for the (unfiltered) review counts.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SummaryQuery {
    from: Option<String>,
    to: Option<String>,
    accounts: Option<String>,
    q: Option<String>,
    /// As on `/api/journal/rows`.
    within: Option<String>,
    today: Option<String>,
    review_limit: Option<usize>,
    review_max_days: Option<u32>,
    /// As on `/api/journal/rows`.
    recognition: Option<String>,
    expand: Option<String>,
    /// Home's commodity choice ([`commodity_choice`]).
    value: Option<String>,
    value_in: Option<String>,
    at_cost: Option<String>,
    only: Option<String>,
    except: Option<String>,
}

/// `{generation, …Summary}`.
#[derive(Serialize)]
struct WithGeneration<'a, T: Serialize> {
    generation: &'a str,
    #[serde(flatten)]
    body: T,
}

fn journal_view<'a>(
    snapshot: &'a Snapshot,
    classes: &'a Classes,
    signs: &'a SignTable,
    declared: &'a DeclaredStyles,
    money: &'a Money,
) -> JournalView<'a> {
    JournalView {
        journal: &snapshot.journal,
        classes,
        signs,
        declared,
        money,
        shown: None,
    }
}

/// `{generation, …Summary, transfers, review}`.
#[derive(Serialize)]
struct SummaryBody<'a, T: Serialize> {
    generation: &'a str,
    #[serde(flatten)]
    body: T,
    /// How many of the `total` rows are collapsed transfer pairs:
    /// nonzero means `total` counts rows, not transactions.
    transfers: usize,
    review: review_api::ReviewCounts,
    /// Posted recognition entries `recognition=hide` leaves out of
    /// the rows. They are still in every figure ("incl. N hidden").
    #[serde(rename = "recognitionHidden", skip_serializing_if = "is_zero")]
    recognition_hidden: usize,
    /// Posted recognition entries folded into month group rows.
    /// Nonzero means `total` counts rows, not transactions (as `transfers`
    /// does); omitted when nothing is folded.
    #[serde(rename = "recognitionGrouped", skip_serializing_if = "is_zero")]
    recognition_grouped: usize,
    /// What the view can be filtered by and shown in: the Commodities
    /// control's `commodities` block, under a name of its own because the
    /// summary's `commodities` is already its ranked list.
    #[serde(rename = "commodityOptions")]
    commodity_options: reports_api::WireCommodities,
    /// What no price reached, and the costs that stood in for prices.
    meta: reports_api::WireReportMeta,
    /// Why the figures are as recorded though a commodity was asked for
    /// ([`or_as_recorded`]).
    #[serde(rename = "asRecorded", skip_serializing_if = "Option::is_none")]
    as_recorded: Option<String>,
}

/// `job` under `conversion`; or, when nothing a report's filter picks can be
/// shown in the commodity asked for, as recorded, with the sentence that says
/// so. Without a report's filter that is refused, as ever.
fn or_as_recorded<T>(
    within: bool,
    conversion: &Conversion,
    job: impl Fn(&Conversion) -> Result<T, AppError>,
) -> Result<(T, Option<String>), AppError> {
    match (job(conversion), &conversion.show_in) {
        (Err(AppError::Unconvertible(_)), ShowIn::In(target)) if within => {
            let recorded = Conversion {
                show_in: ShowIn::AsRecorded,
                ..conversion.clone()
            };
            Ok((job(&recorded)?, Some(filter_api::as_recorded(&target.0))))
        }
        (answer, _) => Ok((answer?, None)),
    }
}

/// The filtered view's insights under `conversion`, or `None` for a view as
/// recorded in fewer than two commodities, which offers no choice
/// ([`single_commodity_block`]) and so prices nothing.
fn shown_for(
    snapshot: &Snapshot,
    view: JournalView<'_>,
    positions: &[u32],
    filter: &JournalFilter,
    conversion: &Conversion,
    recorded: &[String],
) -> Result<Option<ShownInsights>, AppError> {
    if conversion.is_identity() && recorded.len() < 2 {
        return Ok(None);
    }
    let prices = snapshot.view.report_prices(&snapshot.journal)?;
    Ok(Some(shown_insights(
        view, positions, filter, &prices, conversion,
    )?))
}

/// `GET /api/journal/summary` — for the filtered view: the count, the
/// footer's visible net, every commodity's income/expenses/net with its style
/// and categories, the commodities ranked by use, and the deepest account
/// ([`ledgeline_core::view::series::summary`]), and per commodity the debit
/// and credit totals of the selected accounts' postings at cost
/// (`debitCredit`, [`debit_credit_totals`]). Sign conventions are detected
/// over the whole journal and memoized per snapshot.
///
/// Plus `review`: the two review queues' sizes as of the
/// client's `today`, which IGNORE the filter — the Journal toolbar's
/// button badges. Because they depend on the date, the `ETag` does too.
///
/// Home's commodity choice reads the figures through a conversion
/// ([`ledgeline_core::view::shown`]): each posting valued at its own date,
/// what no price reaches kept in its own commodity and named in `meta`, and
/// a Show in target first. `commodityOptions` is the Commodities control's
/// block; the debit and credit totals stay as recorded.
pub(crate) async fn summary_route(
    State(state): State<AppState>,
    Query(query): Query<SummaryQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let conversion = query.conversion()?;
    let review = ReviewWindow::resolve(query.today, query.review_limit, query.review_max_days)?;
    let within = query
        .within
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    let filter = journal_filter(
        query.from,
        query.to,
        query.accounts.as_deref(),
        query.q.as_deref(),
        query.within.as_deref(),
        &review.today,
    )?;
    let mode = recognition_mode(query.recognition.as_deref())?;
    let expand = query.expand;
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &review.today);
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let cache = &snapshot.view;
        let filtered = cache.filtered(&snapshot.journal, &filter);
        let grouped = recognition_rows(
            cache,
            &snapshot.journal,
            &filter,
            &filtered.rows,
            mode,
            expand.as_deref(),
        );
        let (classes, signs, declared, money) = (
            cache.classes(&snapshot.journal),
            cache.signs(&snapshot.journal),
            cache.declared(&snapshot.journal),
            cache.money(&snapshot.journal),
        );
        let transfers = cache.transfers(&snapshot.journal);
        let view = journal_view(snapshot, &classes, &signs, &declared, &money);
        // The figures sum every kept transaction's postings; the count is
        // the rows the journal shows.
        let recorded = summary(view, &filtered.positions, &filter);
        let (shown, as_recorded) = or_as_recorded(within, &conversion, |conversion| {
            shown_for(
                snapshot,
                view,
                &filtered.positions,
                &filter,
                conversion,
                recorded.commodities(),
            )
        })?;
        let (figures, commodity_options, meta) = match &shown {
            None => (
                recorded,
                None,
                reports_api::WireReportMeta::converted(&ReportMeta::default()),
            ),
            Some(shown) => {
                let figures = if shown.amounts.is_some() {
                    summary(shown.view(view), &filtered.positions, &filter)
                } else {
                    recorded
                };
                let figures = match &shown.shown_in {
                    Some(lead) => figures.led_by(&lead.0),
                    None => figures,
                };
                (
                    figures,
                    Some(reports_api::WireCommodities::from(&shown.commodities)),
                    reports_api::WireReportMeta::converted(&shown.meta),
                )
            }
        };
        let commodity_options =
            commodity_options.unwrap_or_else(|| single_commodity_block(figures.commodities()));
        to_bytes(&SummaryBody {
            generation: generation_of(&snapshot.etag),
            // The debit and credit totals stay as recorded, as the journal's
            // rows and an export show them.
            body: figures
                .with_total(
                    grouped
                        .as_ref()
                        .map_or(filtered.rows.len(), |g| g.slots.len()),
                )
                .with_debit_credit(debit_credit_totals(
                    &snapshot.journal,
                    &filtered.positions,
                    &filter,
                    &cache.report_styles(&snapshot.journal),
                )),
            transfers: filtered
                .rows
                .iter()
                .filter(|&&position| transfers.get(position).is_some())
                .count(),
            review: review.counts(&snapshot.journal, &cache.review(&snapshot.journal)),
            recognition_hidden: grouped.as_ref().map_or(0, |g| g.hidden),
            recognition_grouped: grouped.as_ref().map_or(0, |g| {
                g.slots
                    .iter()
                    .map(|slot| match slot {
                        RowSlot::Group(group) => group.members.len(),
                        RowSlot::Txn(_) => 0,
                    })
                    .sum()
            }),
            commodity_options,
            meta,
            as_recorded,
        })
    })
    .await
}

/// `?<filter>&mode=pie|line&depth&commodity&category&interval&max&group&similar`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChartQuery {
    from: Option<String>,
    to: Option<String>,
    accounts: Option<String>,
    q: Option<String>,
    /// As on `/api/journal/rows`.
    within: Option<String>,
    /// The client's today, which a query's relative dates are read against.
    today: Option<String>,
    mode: Option<String>,
    depth: Option<usize>,
    commodity: String,
    category: Option<String>,
    interval: Option<String>,
    max: Option<usize>,
    /// What to group the money by ([`GroupBy::parse`]).
    group: Option<String>,
    /// `1` counts payees that are alike as one.
    similar: Option<String>,
    /// Home's commodity choice ([`commodity_choice`]).
    value: Option<String>,
    value_in: Option<String>,
    at_cost: Option<String>,
    only: Option<String>,
    except: Option<String>,
}

/// `{generation, …Chart, meta}`.
#[derive(Serialize)]
struct ChartBody<'a, T: Serialize> {
    generation: &'a str,
    #[serde(flatten)]
    body: T,
    /// What no price reached, and the costs that stood in for prices. The
    /// `commodityOptions` block comes with the summary of the same filter.
    meta: reports_api::WireReportMeta,
    /// Why the figures are as recorded though a commodity was asked for
    /// ([`or_as_recorded`]).
    #[serde(rename = "asRecorded", skip_serializing_if = "Option::is_none")]
    as_recorded: Option<String>,
}

/// Default and ceiling for a chart's group count.
const DEFAULT_GROUPS: usize = 6;
const MAX_GROUPS: usize = 50;
/// Deepest clamp a chart honours (account names are not deeper in practice).
const MAX_DEPTH: usize = 100;

/// The kind of account a chart is of; `None` for every kind.
pub(crate) fn chart_category(code: Option<&str>) -> Result<Option<RootCategory>, AppError> {
    match code {
        None | Some("" | "all") => Ok(None),
        Some(code) => parse_category(code)
            .map(Some)
            .ok_or_else(|| AppError::BadRequest(format!("unknown category {code:?}"))),
    }
}

fn chart_mode(mode: Option<&str>, interval: Option<&str>) -> Result<ChartMode, AppError> {
    match mode.unwrap_or("pie") {
        "pie" => Ok(ChartMode::Pie),
        "line" => match interval.unwrap_or("monthly") {
            "daily" => Ok(ChartMode::Line(Interval::Daily)),
            "weekly" => Ok(ChartMode::Line(Interval::Weekly)),
            "monthly" => Ok(ChartMode::Line(Interval::Monthly)),
            other => Err(AppError::BadRequest(format!(
                "interval must be daily, weekly or monthly, got {other:?}"
            ))),
        },
        other => Err(AppError::BadRequest(format!(
            "mode must be pie or line, got {other:?}"
        ))),
    }
}

/// What `text` groups money by.
pub(crate) fn group_by(text: &str) -> Result<GroupBy, AppError> {
    GroupBy::parse(text).ok_or_else(|| {
        AppError::BadRequest(format!(
            "{text:?} is none of auto, account, payee and tag:NAME"
        ))
    })
}

/// `GET /api/journal/chart` — the insights pie or line for the filtered view,
/// one commodity, clamped to `depth` (default 2), scoped to `category` (absent
/// or `all` = every category), the tail past `max` groups (default 6) folded
/// into `(other)`. `groups` is the rank order colours are assigned from, so an
/// account keeps its colour whichever mode is drawn. Home's commodity choice
/// reads each posting as the summary does, so `commodity` is one of the
/// summary's under the same choice.
///
/// `group` asks for the money by `account`, `payee` or `tag:NAME`, or `auto`:
/// by account, until the filter leaves one group of them, then by payee.
/// Payees and tags answer as `bars` in place of the pie or line, and every
/// answer to `group` lists the `tags` worth grouping by.
pub(crate) async fn chart_route(
    State(state): State<AppState>,
    Query(query): Query<ChartQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let conversion = query.conversion()?;
    let today = parse_date("today", query.today, today_utc)?;
    let within = query
        .within
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    let filter = journal_filter(
        query.from,
        query.to,
        query.accounts.as_deref(),
        query.q.as_deref(),
        query.within.as_deref(),
        &today,
    )?;
    let mode = chart_mode(query.mode.as_deref(), query.interval.as_deref())?;
    let category = chart_category(query.category.as_deref())?;
    let spec = ChartSpec {
        depth: query.depth.unwrap_or(2).min(MAX_DEPTH),
        commodity: query.commodity,
        category,
        max: query.max.unwrap_or(DEFAULT_GROUPS).clamp(1, MAX_GROUPS),
    };
    let similar = query.similar.as_deref() == Some("1");
    let grouping = query
        .group
        .as_deref()
        .map(|group| group_by(group).map(|by| Grouping { by, similar }))
        .transpose()?;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let cache = &snapshot.view;
        let filtered = cache.filtered(&snapshot.journal, &filter);
        let (classes, signs, declared, money) = (
            cache.classes(&snapshot.journal),
            cache.signs(&snapshot.journal),
            cache.declared(&snapshot.journal),
            cache.money(&snapshot.journal),
        );
        let view = journal_view(snapshot, &classes, &signs, &declared, &money);
        // Postings, never rows: a collapsed transfer still charts both halves.
        let chart = |view| match &grouping {
            None => chart(view, &filtered.positions, &filter, &spec, mode),
            Some(grouping) => {
                grouped_chart(view, &filtered.positions, &filter, &spec, mode, grouping)
            }
        };
        if conversion.is_identity() {
            return to_bytes(&ChartBody {
                generation: generation_of(&snapshot.etag),
                body: chart(view),
                meta: reports_api::WireReportMeta::converted(&ReportMeta::default()),
                as_recorded: None,
            });
        }
        let prices = cache.report_prices(&snapshot.journal)?;
        let (shown, as_recorded) = or_as_recorded(within, &conversion, |conversion| {
            Ok(shown_insights(
                view,
                &filtered.positions,
                &filter,
                &prices,
                conversion,
            )?)
        })?;
        to_bytes(&ChartBody {
            generation: generation_of(&snapshot.etag),
            body: chart(shown.view(view)),
            meta: reports_api::WireReportMeta::converted(&shown.meta),
            as_recorded,
        })
    })
    .await
}

/// The position of the transaction with `tindex` in `journal.transactions`.
/// Tindexes are assigned in file order, so the fast path is one probe; the
/// scan is the fallback should that ever not hold.
pub(crate) fn position_of(snapshot: &Snapshot, tindex: u32) -> Option<usize> {
    let txns = &snapshot.journal.transactions;
    let guess = usize::try_from(tindex).ok()?.checked_sub(1)?;
    if txns.get(guess).is_some_and(|txn| txn.index.0 == tindex) {
        return Some(guess);
    }
    txns.iter().position(|txn| txn.index.0 == tindex)
}

/// `?index=N&<filter>`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PositionQuery {
    index: u32,
    from: Option<String>,
    to: Option<String>,
    accounts: Option<String>,
    q: Option<String>,
    /// As on `/api/journal/rows`.
    within: Option<String>,
    /// The client's today, which a query's relative dates are read against.
    today: Option<String>,
    /// As on `/api/journal/rows`.
    recognition: Option<String>,
    expand: Option<String>,
}

/// `{generation, position, date, total}`.
#[derive(Serialize)]
struct PositionBody<'a> {
    generation: &'a str,
    /// 0-based row of the transaction in the filtered display order, or null
    /// when the filter hides it (or it does not exist). A transfer half that
    /// the filter keeps but whose pair is anchored at its partner is at its
    /// partner's row.
    position: Option<usize>,
    /// The transaction's date, so a client can widen a date filter to reveal
    /// it; null when no transaction has this index.
    date: Option<&'a str>,
    /// The filtered row count.
    total: usize,
}

/// `GET /api/journal/position?index=N&<filter>` — where the transaction with
/// `tindex` N sits in the filtered view: what a jump (problems drawer, a
/// cursor re-anchor) scrolls to without the client holding the journal.
pub(crate) async fn position_route(
    State(state): State<AppState>,
    Query(query): Query<PositionQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let today = parse_date("today", query.today, today_utc)?;
    let filter = journal_filter(
        query.from,
        query.to,
        query.accounts.as_deref(),
        query.q.as_deref(),
        query.within.as_deref(),
        &today,
    )?;
    let tindex = query.index;
    let mode = recognition_mode(query.recognition.as_deref())?;
    let expand = query.expand;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let filtered = snapshot.view.filtered(&snapshot.journal, &filter);
        let transfers = snapshot.view.transfers(&snapshot.journal);
        let grouped = recognition_rows(
            &snapshot.view,
            &snapshot.journal,
            &filter,
            &filtered.rows,
            mode,
            expand.as_deref(),
        );
        let at = position_of(snapshot, tindex);
        // The row a filtered row position shows at: itself, or the
        // group row of its month when that is collapsed.
        let slot_of = |position: u32| match &grouped {
            None => filtered.rows.iter().position(|p| *p == position),
            Some(grouped) => grouped.slots.iter().position(|slot| match slot {
                RowSlot::Txn(p) => *p == position,
                RowSlot::Group(group) => !group.expanded && group.members.contains(&position),
            }),
        };
        let row = at.and_then(|at| {
            let at = u32::try_from(at).ok()?;
            slot_of(at).or_else(|| {
                let partner = transfers.get(at)?.partner(at);
                filtered.positions.contains(&at).then(|| slot_of(partner))?
            })
        });
        to_bytes(&PositionBody {
            generation: generation_of(&snapshot.etag),
            position: row,
            date: at.map(|at| snapshot.journal.transactions[at].date.as_str()),
            total: grouped
                .as_ref()
                .map_or(filtered.rows.len(), |g| g.slots.len()),
        })
    })
    .await
}

/// `?today=` for a single transaction's flags.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TransactionQuery {
    today: Option<String>,
}

/// `GET /api/transactions/{index}` — one transaction as a row, flags and all:
/// what the edit popup opens on. A GET on the COLLECTION path stays
/// unanswered (`405`): the SPA's "can I edit?" probe depends on it.
pub(crate) async fn transaction(
    State(state): State<AppState>,
    Path(index): Path<u32>,
    Query(query): Query<TransactionQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let today = parse_date("today", query.today, today_utc)?;
    let snapshot = state.snapshot();
    let Some(at) = position_of(&snapshot, index) else {
        return Err(AppError::NotFound(format!(
            "no transaction with index {index}"
        )));
    };
    let etag = dated_etag(&snapshot, &today);
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let entry = snapshot.view.diagnostics(&snapshot.journal, &today);
        let declared = snapshot.view.declared(&snapshot.journal);
        let review = snapshot.view.review(&snapshot.journal);
        let context = RowContext::new(&snapshot.journal, &declared);
        to_bytes(&ReviewRow::at(
            &review,
            at,
            context.row(
                &snapshot.journal.transactions[at],
                flags_of(&entry.diagnostics, at),
            ),
        ))
    })
    .await
}
