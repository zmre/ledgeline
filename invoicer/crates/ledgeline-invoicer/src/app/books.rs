//! One open books folder, as the app holds it: the invoicer [`Session`]
//! (journal, `[books]`, document index), and the MBR server over the same
//! folder. File → Open builds a new one and swaps it in whole.
//!
//! The reconciler (ARCHITECTURE §5.4) runs here: once over every sent
//! invoice when the books open, then on every settled change the watcher
//! reports, over only the invoices the change touched (§5.6). Without a
//! watcher (the iOS app), [`OpenBooks::open_in`] opens over the app's vault
//! and the host's refresh (`super::refresh`) finds the changes itself and
//! applies them the same way.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use axum::Router;
use invoicer_core::edit;
use invoicer_core::reconcile::{self, ReconcileOptions, Reconciled};
use invoicer_core::session::{OpenError, Session};
use invoicer_core::settings::{Settings, SettingsError};
use invoicer_core::time::{TimeBooks, TimeOpError};
use ledgeline_core::accrual::books_config;
use ledgeline_core::accrual::receivables::Matching;
use ledgeline_core::time::book::TimePaths;
use ledgeline_core::time::model::TimeBook;
use ledgeline_core::vault::{Vault, VaultPath};
use mbr_core::Config as MbrConfig;
use mbr_core::raw_html::RawHtmlPolicy;
use mbr_core::standalone::Renderer;
use mbr_server::{LiveServer, Server};
use tokio::sync::broadcast;

use super::APP;
use super::preview::DraftPreviews;
use crate::starters;

/// The settings file beside the main journal: `[books]` and `[invoicer]`.
pub(super) const SETTINGS_FILE: &str = "ledgeline.toml";

/// One settled change on disk, after the books were re-read and reconciled:
/// what `GET /api/events` sends the SPA, so it reloads what it shows. The
/// paths are relative to the books folder (a journal outside it by its file
/// name).
pub(crate) use ledgeline_shell::events::Changed;

/// This computer's `ui-prefs.toml` changed on disk: what `GET /api/events`
/// sends the SPA as `prefs`, so it reads its preferences again.
pub(crate) use ledgeline_shell::events::PrefsChanged;

/// MBR over the books folder, one of two ways.
pub(super) enum MbrServer {
    /// The desktop's: MBR's own watcher keeps its index current, and a
    /// change to `.mbr/config.toml` rebuilds the server by itself. The last
    /// holder dropped (this, or a router still answering a request) stops
    /// its background tasks.
    Live(Arc<LiveServer>),
    /// No watcher (the iOS app, [`OpenBooks::open_in`]): a server over
    /// embedded storage, brought up to date by the refresh.
    #[cfg(any(feature = "mobile", test))]
    Embedded(Box<super::refresh::EmbeddedMbr>),
}

impl MbrServer {
    /// The server answering requests now.
    fn current(&self) -> Arc<Server> {
        match self {
            Self::Live(live) => live.current(),
            #[cfg(any(feature = "mobile", test))]
            Self::Embedded(embedded) => embedded.current(),
        }
    }

    /// A router that hands each request to the current server.
    fn router(&self) -> Router {
        match self {
            Self::Live(live) => live.router(),
            #[cfg(any(feature = "mobile", test))]
            Self::Embedded(embedded) => embedded.router(),
        }
    }
}

/// An open books folder.
pub(crate) struct OpenBooks {
    /// The main journal, canonical.
    journal: PathBuf,
    pub(super) vault: Arc<dyn Vault>,
    pub(super) main: VaultPath,
    session: Mutex<Session>,
    /// MBR's router over the books folder.
    mbr: Router,
    /// MBR over the books folder.
    pub(super) mbr_server: MbrServer,
    /// What the last refresh saw of the folder (no watcher: the iOS app).
    #[cfg(any(feature = "mobile", test))]
    pub(super) refresh: super::refresh::RefreshState,
    /// The preview's renderer (`POST /api/preview`), built on first use and
    /// again whenever MBR's server is rebuilt (a `.mbr/config.toml` change),
    /// paired with the server it was built for.
    renderer: Mutex<Option<(Arc<Server>, Arc<Renderer>)>>,
    /// Change events, sent once each settled change has been applied
    /// ([`OpenBooks::apply_changes`]). Dropped with the books, which ends
    /// every listener's stream (File → Open: the SPA reconnects to the new
    /// books).
    changes: broadcast::Sender<Changed>,
    /// `ui-prefs.toml` changed on disk ([`OpenBooks::prefs_changed`]): sent
    /// by the desktop window's watcher, which follows that file while these
    /// books are open. Dropped with the books, as [`Self::changes`] is.
    prefs: broadcast::Sender<PrefsChanged>,
    /// Where `ui-prefs.toml` is: [`Self::use_matching`]'s.
    app_dirs: OnceLock<ledgeline_shell::AppDirs>,
    /// The payment matching the `paid:` mirrors were last written by; `None`
    /// until [`Self::reconcile_all`] ran. Not the session's, which every
    /// request brings up to date ([`Self::follow_matching`]).
    mirrored_by: Mutex<Option<Matching>>,
    /// The editor's unsaved previews.
    drafts: DraftPreviews,
    /// The time book, read on first use and again after any
    /// change to a time file ([`Self::forget_time`]). The tracker's last
    /// stop is the app state's, kept per machine (`AppState::last_stops`).
    time: Mutex<TimeCache>,
    /// Serializes this app's time writes: each re-reads and re-applies on a
    /// change on disk, but two of ours needn't race.
    time_writes: Mutex<()>,
}

/// [`OpenBooks`]' time state.
#[derive(Default)]
pub(crate) struct TimeCache {
    /// The book as last read, with the settings it was read under.
    book: Option<(Arc<TimeBook>, TimePaths)>,
}

impl std::fmt::Debug for OpenBooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenBooks")
            .field("journal", &self.journal)
            .finish_non_exhaustive()
    }
}

impl OpenBooks {
    /// Open the books whose main journal is `journal`, and MBR over its
    /// folder. Must run inside the tokio runtime (MBR's server spawns its
    /// tasks on it).
    ///
    /// # Errors
    /// Why the books or MBR's configuration can't be opened.
    #[cfg_attr(
        not(any(feature = "server", test)),
        allow(
            dead_code,
            reason = "the desktop's open; the iOS app opens with `open_in`"
        )
    )]
    pub(crate) fn open(journal: &Path, gui: bool) -> Result<Self, OpenFailure> {
        let journal = journal
            .canonicalize()
            .map_err(|e| OpenFailure::other(format!("{}: {e}", journal.display())))?;
        let session = Session::open_local(&journal).map_err(|e| OpenFailure::of(&e))?;
        let live = mbr_live(session.vault().root(), gui).map_err(OpenFailure::other)?;
        Ok(Self::assemble(journal, session, MbrServer::Live(live)))
    }

    /// The books whose main journal is `main` in `vault` — the iOS app's
    /// vault over the folder it was granted, written through its file
    /// coordinator — and MBR over the same folder without a watcher
    /// ([`MbrServer::Embedded`]): MBR reads the folder with `std::fs` at
    /// `vault.root()`, and `mbr_probe` tells it which files
    /// are listed but not downloaded. Must run inside the tokio runtime, as
    /// [`Self::open`].
    ///
    /// # Errors
    /// As [`Self::open`].
    #[cfg(any(feature = "mobile", test))]
    pub(crate) fn open_in(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        mbr_probe: Option<mbr_core::vault::AvailabilityProbe>,
    ) -> Result<Self, OpenFailure> {
        // Before the books are read, so a change made while they open is
        // seen by the first refresh (at worst twice, which is harmless).
        let stamp = super::refresh::stamp(&*vault);
        let journal = vault.local_path(&main).unwrap_or_else(|| vault.key(&main));
        let session = Session::open(vault, main).map_err(|e| OpenFailure::of(&e))?;
        let config = mbr_config(session.vault().root())
            .map_err(|e| OpenFailure::other(format!("MBR configuration: {e}")))?;
        let embedded =
            super::refresh::EmbeddedMbr::start(config, mbr_probe, session.shared_vault())
                .map_err(OpenFailure::other)?;
        let books = Self::assemble(journal, session, MbrServer::Embedded(Box::new(embedded)));
        // A note, template or time file not on the device is not in the
        // books yet: ask for it now, and say so until the refresh that
        // finds it downloaded reads it in.
        let not_downloaded: Vec<VaultPath> = stamp.not_downloaded().cloned().collect();
        books.refresh.seed(stamp);
        let needed = books.needed(&not_downloaded);
        if !needed.is_empty() {
            books.vault.request_download(&needed);
        }
        books.refresh.set_pending(needed);
        Ok(books)
    }

    /// The books over `session`, with MBR's `mbr_server`.
    fn assemble(journal: PathBuf, session: Session, mbr_server: MbrServer) -> Self {
        let vault = session.shared_vault();
        let main = session.main().clone();
        Self {
            journal,
            vault,
            main,
            session: Mutex::new(session),
            mbr: mbr_server.router(),
            mbr_server,
            #[cfg(any(feature = "mobile", test))]
            refresh: super::refresh::RefreshState::default(),
            renderer: Mutex::new(None),
            changes: ledgeline_shell::events::channel(),
            prefs: ledgeline_shell::events::channel(),
            app_dirs: OnceLock::new(),
            mirrored_by: Mutex::new(None),
            drafts: DraftPreviews::default(),
            time: Mutex::new(TimeCache::default()),
            time_writes: Mutex::new(()),
        }
    }

    /// MBR's standalone renderer over the books folder, for previews of
    /// unsaved text (MBR-CHANGES M3). One renderer serves every preview: it
    /// loads MBR's templates once and never rescans the folder; its body
    /// wikilinks resolve against the live server's index, which MBR's
    /// watcher (or, without one, the refresh) keeps current.
    ///
    /// # Errors
    /// When MBR's configuration or templates can't be read.
    pub(crate) fn renderer(&self) -> Result<Arc<Renderer>, String> {
        let server = self.mbr_server.current();
        let mut slot = self.renderer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((built_for, renderer)) = slot.as_ref()
            && Arc::ptr_eq(built_for, &server)
        {
            return Ok(Arc::clone(renderer));
        }
        let config =
            mbr_config(self.vault.root()).map_err(|e| format!("MBR configuration: {e}"))?;
        let renderer = Arc::new(
            Renderer::new(&config)
                .map_err(|e| format!("MBR templates: {e}"))?
                .with_wikilink_index(Arc::clone(&server.repo().wikilink_index)),
        );
        *slot = Some((server, Arc::clone(&renderer)));
        Ok(renderer)
    }

    /// MBR's `[pdf]` settings for the books folder (paper, margins,
    /// timeout), read afresh: a template's own `@page` still wins.
    ///
    /// # Errors
    /// When MBR's configuration can't be read.
    pub(crate) fn pdf_config(&self) -> Result<mbr_core::pdf_config::PdfConfig, String> {
        mbr_config(self.vault.root())
            .map(|config| config.pdf)
            .map_err(|e| format!("MBR configuration: {e}"))
    }

    /// The main journal, canonical.
    pub(crate) fn journal(&self) -> &Path {
        &self.journal
    }

    /// The books folder's vault.
    pub(crate) fn vault(&self) -> &Arc<dyn Vault> {
        &self.vault
    }

    /// The main journal in the vault.
    pub(crate) fn main(&self) -> &VaultPath {
        &self.main
    }

    /// The editor's unsaved previews.
    pub(crate) fn drafts(&self) -> &DraftPreviews {
        &self.drafts
    }

    /// MBR's router for this folder.
    pub(crate) fn mbr(&self) -> &Router {
        &self.mbr
    }

    /// MBR's note index for this folder, as its library façade: the same
    /// scan and backlink index its pages use (MBR-CHANGES M1, M2).
    pub(crate) fn mbr_site(&self) -> mbr_core::site::Site {
        self.mbr_server.current().site()
    }

    /// Read `receivableMatching` for these books (the books' pin, else
    /// `app_dirs`' shared `ui-prefs.toml`, else the default; the default in
    /// browser mode) and match unlinked payments by it. Before the first
    /// reconcile, so the `paid:` mirrors follow the setting.
    pub(crate) fn use_matching(&self, app_dirs: &ledgeline_shell::AppDirs) {
        let app_dirs = self.app_dirs.get_or_init(|| app_dirs.clone());
        Self::read_matching(app_dirs, &mut self.session());
    }

    fn read_matching(app_dirs: &ledgeline_shell::AppDirs, session: &mut Session) -> Matching {
        let matching = crate::matching::receivable_matching_in(
            app_dirs,
            session,
            &super::prefs::session_from_env(),
        );
        session.set_matching(matching);
        matching
    }

    /// `receivableMatching` may have changed (saved here, by another app or
    /// by hand): when it did, bring every invoice's `paid:` in line with it,
    /// as opening the books does. Otherwise nothing is written.
    pub(crate) fn follow_matching(&self) -> Option<Reconciled> {
        let app_dirs = self.app_dirs.get()?;
        let mut session = self.session();
        let matching = Self::read_matching(app_dirs, &mut session);
        let mut mirrored_by = self.mirrored_by();
        if mirrored_by.is_none_or(|by| by == matching) {
            return None;
        }
        *mirrored_by = Some(matching);
        reconcile_in(&mut session, None)
    }

    fn mirrored_by(&self) -> MutexGuard<'_, Option<Matching>> {
        self.mirrored_by
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The session, locked. A panic while it was held leaves it usable: the
    /// session reads its files afresh before every write.
    pub(crate) fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Mirror the books into every sent invoice's `paid:` (the reconciler,
    /// on open), logging what changed.
    pub(crate) fn reconcile_all(&self) -> Option<Reconciled> {
        let mut session = self.session();
        // Read the payment state now, so the first change diffs against it.
        let _ = session.book_states();
        *self.mirrored_by() = Some(session.matching());
        reconcile_in(&mut session, None)
    }

    /// Copy in the starter templates invoices name by `template:` but the
    /// books don't have yet (on open; [`crate::starters::install_referenced`]).
    pub(crate) fn install_starters(&self) -> Vec<VaultPath> {
        let mut session = self.session();
        install_starters_in(&mut session, None)
    }

    /// The time book's settings and paths, read now (`ledgeline.toml
    /// [time]` may have changed).
    ///
    /// # Errors
    /// When `[time]` or a configured path is unusable.
    pub(crate) fn time_books(&self) -> Result<TimeBooks, TimeOpError> {
        TimeBooks::open(Arc::clone(&self.vault), self.main.clone())
    }

    /// The time book, from the cache when it was read under the same
    /// paths; `None` before setup.
    ///
    /// # Errors
    /// When the roll-up doesn't parse.
    pub(crate) fn time_book(
        &self,
        books: &TimeBooks,
    ) -> Result<Option<Arc<TimeBook>>, TimeOpError> {
        let mut cache = self.time.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((book, paths)) = &cache.book
            && *paths == books.paths
        {
            return Ok(Some(Arc::clone(book)));
        }
        let book = books.load()?.map(Arc::new);
        cache.book = book
            .as_ref()
            .map(|book| (Arc::clone(book), books.paths.clone()));
        Ok(book)
    }

    /// Drop the cached time book: a time file changed (on disk, or by
    /// this app's own write).
    pub(crate) fn forget_time(&self) {
        self.time
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .book = None;
    }

    /// Hold while writing time files.
    pub(crate) fn time_writes(&self) -> MutexGuard<'_, ()> {
        self.time_writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `path` (a local path the watcher reported) is part of the
    /// time book: a `.timedot`/`.timeclock` file anywhere under the folder,
    /// or the roll-up, the accounts file or any file the book read.
    pub(crate) fn is_time_file(&self, path: &Path) -> bool {
        if path
            .extension()
            .is_some_and(|ext| ext == "timedot" || ext == "timeclock")
        {
            return true;
        }
        let Ok(vault_path) = self.vault.vault_path(path) else {
            return false;
        };
        let cache = self.time.lock().unwrap_or_else(PoisonError::into_inner);
        cache.book.as_ref().is_some_and(|(book, paths)| {
            vault_path == paths.rollup
                || vault_path == paths.accounts
                || book.sources.iter().any(|s| s.path == vault_path)
        }) || TimeBooks::open(Arc::clone(&self.vault), self.main.clone()).is_ok_and(|books| {
            vault_path == books.paths.rollup || vault_path == books.paths.accounts
        })
    }

    /// The books' files the last look (the open, then each refresh) found
    /// listed but not downloaded, their downloads requested:
    /// what the SPA's "Downloading…" notice names. Always empty on the
    /// desktop, whose reads wait for a download.
    pub(crate) fn downloading(&self) -> Vec<VaultPath> {
        #[cfg(any(feature = "mobile", test))]
        let pending = self.refresh.pending();
        #[cfg(not(any(feature = "mobile", test)))]
        let pending = Vec::new();
        pending
    }

    /// The notes among [`Self::downloading`]: while any is missing from the
    /// index, a new number could repeat a draft's and a Send could go out
    /// without the company's details, so those wait (`503`).
    pub(crate) fn downloading_notes(&self) -> Vec<VaultPath> {
        self.downloading()
            .into_iter()
            .filter(|path| is_markdown(Path::new(path.as_str())))
            .collect()
    }

    /// Listen for change events ([`Changed`]).
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Changed> {
        self.changes.subscribe()
    }

    /// Listen for `ui-prefs.toml` changes ([`PrefsChanged`]).
    pub(crate) fn subscribe_prefs(&self) -> broadcast::Receiver<PrefsChanged> {
        self.prefs.subscribe()
    }

    /// `ui-prefs.toml` changed on disk (the watcher saw it): tell every
    /// listener, so the SPA reads its preferences, and the tracker its pins,
    /// again. Another app's save (Ledgeline Timer's, Ledgeline's) and this
    /// app's own alike: the SPA keeps an edit of its own that is still being
    /// saved (`invoicer/web/src/lib/uiPrefs.svelte.ts`).
    #[cfg_attr(
        not(feature = "server"),
        allow(dead_code, reason = "the watcher's; the iOS app has none")
    )]
    pub(crate) fn prefs_changed(&self) {
        // No listener is no error.
        let _ = self.prefs.send(PrefsChanged);
    }

    /// React to the files `changed` on disk (a settled watcher burst):
    /// [`Self::reload_changed`], then tell every listener (the SPA's
    /// `GET /api/events`) which of the files it shows changed. PDFs and
    /// other files the app doesn't read are no event.
    #[cfg_attr(
        not(any(feature = "server", test)),
        allow(
            dead_code,
            reason = "the watcher's; the iOS refresh calls `apply_reporting`"
        )
    )]
    pub(crate) fn apply_changes(&self, changed: &[PathBuf]) -> Option<Reconciled> {
        self.apply_reporting(changed).0
    }

    /// [`Self::apply_changes`], also answering why a re-read was skipped
    /// (the journal or `ledgeline.toml` no longer reads), for a caller that
    /// reports it: the iOS refresh. The change event is sent either way: it
    /// is what brings the SPA the problem.
    pub(super) fn apply_reporting(
        &self,
        changed: &[PathBuf],
    ) -> (Option<Reconciled>, Option<String>) {
        // The time book follows the roll-up and every file it reads,
        // as the recognition file is followed.
        let time: BTreeSet<&PathBuf> = changed.iter().filter(|p| self.is_time_file(p)).collect();
        let settings_file = self.vault.root().join(SETTINGS_FILE);
        if !time.is_empty() || changed.iter().any(|p| same_file(p, &settings_file)) {
            self.forget_time();
        }
        let (report, problem) = match self.reload_changed(changed) {
            Ok(report) => (report, None),
            Err(problem) => (None, Some(problem)),
        };
        let journal_names: BTreeSet<_> = self
            .session()
            .journal_files()
            .iter()
            .filter_map(|f| f.file_name().map(ToOwned::to_owned))
            .collect();
        let settings = self.vault.root().join(SETTINGS_FILE);
        let mut paths: Vec<String> = changed
            .iter()
            .filter(|p| {
                is_markdown(p)
                    || is_html(p)
                    || same_file(p, &settings)
                    || p.file_name().is_some_and(|n| journal_names.contains(n))
                    || time.contains(p)
            })
            .filter_map(|p| match self.vault.vault_path(p) {
                Ok(path) => Some(path.to_string()),
                Err(_) => p.file_name().map(|n| n.to_string_lossy().into_owned()),
            })
            .collect();
        paths.sort();
        paths.dedup();
        if !paths.is_empty() {
            // No listener is no error.
            let _ = self.changes.send(Changed { paths });
        }
        (report, problem)
    }

    /// Re-read the files `changed` on disk, then reconcile the invoices
    /// they touched.
    ///
    /// - a markdown or `.html` file under the folder: the document index
    ///   refreshes it (an `.html` file may be a template); a draft whose
    ///   amounts no longer match its rows is recalculated
    ///   (`recalc-on-save`), and a starter template a document names is
    ///   copied in;
    /// - a journal file: the journal and `[books]` are read again, and the
    ///   invoices whose payment state moved are reconciled;
    /// - `ledgeline.toml`: when `[invoicer]` changed, the session is opened
    ///   afresh (the index and its caches with it) and every invoice is
    ///   reconciled; when only `[books]` did, the journal is read again and
    ///   every invoice reconciled; when neither did (the Settings page's own
    ///   Save echoing back, a theme pin, a bank link), nothing. A file that
    ///   no longer reads keeps the books as they were (the Settings page
    ///   says why).
    ///
    /// Returns the reconciler's report when it ran.
    ///
    /// # Errors
    /// Why a re-read was skipped (logged too): the books stay as they were.
    fn reload_changed(&self, changed: &[PathBuf]) -> Result<Option<Reconciled>, String> {
        let root = self.vault.root().to_path_buf();
        let mut session = self.session();
        let journal_names: BTreeSet<_> = session
            .journal_files()
            .iter()
            .filter_map(|f| f.file_name().map(ToOwned::to_owned))
            .collect();
        let settings = root.join(SETTINGS_FILE);
        let settings_changed = changed.iter().any(|p| same_file(p, &settings));
        if settings_changed {
            // Our own Save echoes back, and a theme pin or a bank link
            // changes another table: nothing to redo when `[invoicer]` and
            // `[books]` read as before.
            let fresh_settings = Settings::read(&*self.vault);
            let fresh_books = books_config::read(&*self.vault, &self.main);
            let same_settings = fresh_settings.as_ref().ok() == Some(session.settings());
            let same_books = fresh_books.as_ref().ok() == Some(session.books_config());
            if same_settings && same_books {
                return Ok(None);
            }
            if same_settings {
                // `[books]` alone (a basis, closed-through): the journal's
                // roles and the payment state, not the index.
                return match session.reload_books() {
                    Ok(_) => Ok(reconcile_in(&mut session, None)),
                    Err(error) => Err(skipped(&error)),
                };
            }
            return match reopen(&mut session, &self.vault, &self.main) {
                Ok(report) => Ok(report),
                // The page reads the file itself, so the change event (sent
                // by the caller) is what brings it the problem.
                Err(error) => Err(skipped(&error)),
            };
        }

        let mut numbers: BTreeSet<String> = BTreeSet::new();
        // Markdown notes, and `.html` files (templates: `/api/templates`
        // lists what the index's scan found).
        let markdown: Vec<VaultPath> = changed
            .iter()
            .filter(|p| is_markdown(p) || is_html(p))
            .filter_map(|p| self.vault.vault_path(p).ok())
            .collect();
        if !markdown.is_empty() {
            let (index, vault) = session.parts_mut();
            let refreshed = index.refresh(vault, &markdown);
            numbers.extend(
                refreshed
                    .updated
                    .iter()
                    .filter_map(|p| index.doc(p).and_then(|d| d.number()))
                    .map(str::to_string),
            );
            // An outside edit to a draft's rows: its amounts follow
            // (`[invoicer] recalc-on-save`, drafts only). Its own write comes
            // back as a change whose amounts agree, so it ends there.
            for path in &refreshed.updated {
                match edit::recalc_on_save(index, vault, path) {
                    Ok(Some(done)) => eprintln!(
                        "{}: {path}: recalculated {} amount(s) after an edit",
                        APP.log_prefix,
                        done.changes.len()
                    ),
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("{}: {path}: not recalculated: {error}", APP.log_prefix)
                    }
                }
            }
            // A `template:` naming a starter not copied in yet (a hand edit).
            install_starters_in(&mut session, Some(&refreshed.updated));
        }

        let journal_touched = changed.iter().any(|p| {
            p.file_name()
                .is_some_and(|name| journal_names.contains(name))
        });
        let mut everything = false;
        if journal_touched && !session.changed_journal_files().is_empty() {
            match session.reload_books() {
                Ok(Some(before)) => {
                    numbers.extend(session.book_states().changed_since(&before));
                }
                Ok(None) => everything = true,
                Err(error) => return Err(skipped(&error)),
            }
            eprintln!("{}: reloaded {}", APP.log_prefix, self.journal.display());
        }
        Ok(if everything {
            reconcile_in(&mut session, None)
        } else if numbers.is_empty() {
            None
        } else {
            reconcile_in(&mut session, Some(numbers.into_iter().collect()))
        })
    }
}

/// A skipped re-read's message, logged as the watcher always has.
fn skipped(error: &OpenError) -> String {
    eprintln!("{}: reload skipped: {error}", APP.log_prefix);
    error.to_string()
}

/// Why the books couldn't open.
#[derive(Debug, Clone)]
pub(crate) struct OpenFailure {
    /// The error, for the log and the open dialog.
    pub message: String,
    /// The problem in the books' `ledgeline.toml` (`[invoicer]` or
    /// `[books]`), in plain words, when that is why: the app then serves
    /// the Settings page over them anyway.
    pub in_settings: Option<String>,
}

impl OpenFailure {
    pub(crate) fn other(message: String) -> Self {
        Self {
            message,
            in_settings: None,
        }
    }

    fn of(error: &OpenError) -> Self {
        let in_settings = match error {
            OpenError::Settings(SettingsError::Invalid { message, .. }) => Some(format!(
                "the invoicer settings in ledgeline.toml have a problem. {message}"
            )),
            OpenError::Settings(SettingsError::Unreadable(_)) => {
                Some("ledgeline.toml can't be read.".to_string())
            }
            OpenError::Books(error) => Some(error.to_string()),
            OpenError::Path { .. } | OpenError::Journal { .. } => None,
        };
        Self {
            message: error.to_string(),
            in_settings,
        }
    }
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<OpenFailure> for String {
    fn from(failure: OpenFailure) -> Self {
        failure.message
    }
}

/// Open `session`'s books afresh (`[invoicer]` changed: the index is built
/// with the new settings, its caches with it), then copy in the starters
/// documents name and reconcile every invoice. The session is unchanged
/// when they don't open.
///
/// # Errors
/// Why the books don't open with the file as it is now.
pub(crate) fn reopen(
    session: &mut Session,
    vault: &Arc<dyn Vault>,
    main: &VaultPath,
) -> Result<Option<Reconciled>, OpenError> {
    let matching = session.matching();
    *session = Session::open(Arc::clone(vault), main.clone())?.with_matching(matching);
    let _ = session.book_states();
    install_starters_in(session, None);
    Ok(reconcile_in(session, None))
}

/// Read the journal again after this app wrote it (Send, Void, …), so the
/// next request (the Books panel, the invoice's checks) sees the booking.
///
/// The books bridge writes through its own copy of the session's journal
/// editor, so the session still holds the journal as it was; the watcher
/// would catch up after its debounce, but the SPA asks again at once. A
/// no-op when the journal is as the session read it.
pub(crate) fn reload_after_write(session: &mut Session) {
    crate::flows::reload_logged(session);
}

/// Log what a books write did to `number`'s paid mirror ([`crate::flows`]
/// refreshed it), as [`reconcile_in`] logs.
pub(crate) fn log_mirror(report: Option<&Reconciled>) {
    if let Some(report) = report {
        log_reconciled(report);
    }
}

/// [`starters::install_referenced`] over `only` (or every document),
/// logging what it copied. Returns the files copied. Over every document
/// (the books opening), untouched copies of older starters are upgraded
/// first ([`starters::upgrade_in`]).
fn install_starters_in(session: &mut Session, only: Option<&[VaultPath]>) -> Vec<VaultPath> {
    if only.is_none() {
        for path in starters::upgrade_in(session) {
            eprintln!(
                "{}: updated {path}, an unedited starter template, for MBR's Tera 2",
                APP.log_prefix
            );
        }
    }
    let (copied, failed) = starters::install_referenced(session, only);
    for path in &copied {
        eprintln!(
            "{}: copied the starter template to {path} (an invoice names it)",
            APP.log_prefix
        );
    }
    for (file, error) in &failed {
        eprintln!(
            "{}: the starter template {file} wasn't copied: {error}",
            APP.log_prefix
        );
    }
    copied
}

/// Reconcile `only` (or every sent invoice), logging the outcome.
pub(crate) fn reconcile_in(session: &mut Session, only: Option<Vec<String>>) -> Option<Reconciled> {
    let books = session.invoice_books();
    let loaded = match books.load() {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("{}: reconcile skipped: {error}", APP.log_prefix);
            return None;
        }
    };
    let states = session.book_states().clone();
    let (index, _) = session.parts_mut();
    let report = reconcile::reconcile_with(
        &books,
        index,
        &loaded,
        &states,
        &ReconcileOptions {
            only,
            dry_run: false,
            matching: states.matching(),
        },
    );
    log_reconciled(&report);
    Some(report)
}

/// Each mirror a reconcile changed, or couldn't write, on stderr.
fn log_reconciled(report: &Reconciled) {
    for change in &report.changed {
        eprintln!(
            "{}: {}: paid: {} -> {}",
            APP.log_prefix,
            change.path,
            change.before.as_deref().unwrap_or("(none)"),
            change.after
        );
    }
    for failure in &report.failed {
        eprintln!(
            "{}: {}: paid: not written: {}",
            APP.log_prefix, failure.path, failure.error
        );
    }
}

/// Whether `path` is a markdown note (by extension, as MBR's default).
pub(super) fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// Whether `path` is an HTML file (a template, perhaps).
pub(super) fn is_html(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))
}

/// Whether `a` and `b` name the same file, comparing canonical parents (the
/// file itself may be mid-rename).
fn same_file(a: &Path, b: &Path) -> bool {
    a.file_name() == b.file_name()
        && match (
            a.parent().and_then(|d| d.canonicalize().ok()),
            b.parent().and_then(|d| d.canonicalize().ok()),
        ) {
            (Some(x), Some(y)) => x == y,
            _ => a == b,
        }
}

/// MBR's configuration for the books folder `root`: its own
/// `.mbr/config.toml` and `MBR_*` read at that root (no search upward), then
/// what the invoicer decides whatever those say:
///
/// - MBR's in-browser editing is off. The invoicer writes the files through
///   its own API, where every write is token-gated and hash-checked.
/// - Raw HTML in a note is at least sanitized ([`RAW_HTML_FLOOR`]).
/// - MBR's `Content-Security-Policy` is the invoicer's
///   ([`super::mbr::content_security_policy`]).
pub(super) fn mbr_config(root: &Path) -> Result<MbrConfig, mbr_core::errors::MbrError> {
    let mut config = MbrConfig::read_at_root(root)?;
    config.edit_enabled = false;
    config.raw_html = config.raw_html.strictest(RAW_HTML_FLOOR);
    config.content_security_policy = super::mbr::content_security_policy();
    Ok(config)
}

/// The least MBR does with raw HTML in a note (SEC-1): a pasted timesheet
/// cell, a shared customer note or an invoice body can hold `<script>` or
/// `<img onerror=…>`. `sanitize` keeps formatting (`<br>` in a table cell,
/// `<details>`) and drops scripts, handlers, `style`, frames, forms and
/// script URLs; a books folder can ask for `escape` in its
/// `.mbr/config.toml` (`raw_html = "escape"`), never for less.
pub(crate) const RAW_HTML_FLOOR: RawHtmlPolicy = RawHtmlPolicy::Sanitize;

/// MBR over `root`: a [`LiveServer`], so a change to the folder's
/// `.mbr/config.toml` applies without a restart (read with the same
/// overrides).
fn mbr_live(root: &Path, gui: bool) -> Result<Arc<LiveServer>, String> {
    let config = mbr_config(root).map_err(|e| format!("MBR configuration: {e}"))?;
    let root = root.to_path_buf();
    LiveServer::init(config, gui, Arc::new(move || mbr_config(&root)))
        .map_err(|e| format!("starting MBR: {e}"))
}
