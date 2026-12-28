//! One open folder, as the app holds it: Reporter's [`ReportRoot`] over it,
//! MBR's server over the same folder (through the [`StripVault`]), the views
//! picked in the app, a cache of pre-flighted journals, and the change
//! events the watcher sends. File → Open builds a new one and swaps it in
//! whole.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use axum::Router;
use ledgeline_core::accrual::receivables::Matching;
use ledgeline_core::vault::VaultPath;
use ledgeline_shell::events::{self, Changed};
use mbr_core::Config as MbrConfig;
use mbr_core::change_event::{ChangeEventType, FileChangeEvent};
use mbr_core::raw_html::RawHtmlPolicy;
use mbr_server::{EmbeddedStorage, LiveServer, Server, ServerConfig};
use reporter_core::{Inputs, InputsError, ReportRoot};
use tokio::sync::broadcast;

use super::APP;
use super::storage::Storage;
use super::vault::{StripVault, Views, is_markdown};

/// The fence language Reporter renders itself (MD2).
pub(crate) const FENCE_LANGUAGE: &str = reporter_core::report::FENCE_LANGUAGE;

/// MBR's settings folder.
pub(crate) const MBR_DIR: &str = ".mbr";

/// Folders whose changes are never a report's or a journal's: build output
/// and dependencies (MBR's `watcher_ignore_dirs`, plus the scan's skips).
pub(crate) const IGNORED_DIRS: &[&str] = &["target", "node_modules", "build", "dist", "result"];

/// The note type report pages have.
const REPORT_TYPE: &str = "report";

/// The least MBR does with raw HTML in a report: authors
/// can't run script.
const RAW_HTML_FLOOR: RawHtmlPolicy = RawHtmlPolicy::Sanitize;

/// The theme the pages are told to use (a `ui-prefs` theme id), shared by
/// every folder this process opens: the customiser reads it on each rebuild.
pub(crate) type ThemeName = Arc<RwLock<String>>;

/// One pre-flight, run or running: requests for the same journals wait for it
/// instead of parsing them again. Forgetting it (a change on disk) takes it
/// out of the folder's map, so a parse of the old text that is still running
/// is never what a later request gets.
type PreFlight = OnceLock<Result<Arc<Inputs>, InputsError>>;

/// Reads the shared `receivableMatching` preference; `None` once the app is
/// closing.
pub(crate) type ReadMatching = Box<dyn Fn() -> Option<Matching> + Send + Sync>;

/// How payments are matched when the folder doesn't say.
#[derive(Default)]
struct SharedMatching {
    read: Option<ReadMatching>,
    /// What the cached pre-flights were made with.
    used: Matching,
}

/// A file the app wrote and announced.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Told {
    /// What it held then ([`content`]).
    held: Option<String>,
    /// Whether the folder's journals, and which includes which, have been
    /// forgotten since anything but entries changed in it.
    scanned: bool,
}

/// What an app's own write changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wrote<'a> {
    /// Only entries, in a file that held `before`: which journals the folder
    /// has, and which includes which, are as they were then.
    Entries { before: &'a [u8] },
    /// Anything.
    Anything,
}

/// An open folder.
pub(crate) struct OpenFolder {
    /// The folder, canonical.
    root: PathBuf,
    /// The journal the folder was opened by, if it was (Open in Ledgeline).
    journal: Option<PathBuf>,
    storage: Storage,
    report_root: ReportRoot,
    live: Arc<LiveServer>,
    mbr: Router,
    views: Arc<Views>,
    changes: broadcast::Sender<Changed>,
    /// Pre-flighted journals by the journal list asked for; emptied on every
    /// change the journals may read ([`Self::apply_changes`]).
    inputs: Mutex<HashMap<Vec<VaultPath>, Arc<PreFlight>>>,
    /// The files the app wrote and told its listeners of, by real path, each
    /// with what it held then ([`content`]): what the watcher then reports
    /// is no news ([`Self::told_of`]).
    told: Mutex<HashMap<PathBuf, Told>>,
    /// The shared preference the pre-flights read, and what it said last.
    matching: Mutex<SharedMatching>,
    /// The folder the last export was saved in (PDF and Excel
    /// both start there, else in the books folder). Memory only.
    export_dir: Mutex<Option<PathBuf>>,
    /// Report texts handed to the editors, by revision (decisions
    /// 2026-12-09): a save after a snapshot write is rebased, not refused.
    served: super::served::ServedTexts,
    /// `snapshots: auto`'s throttle. Memory only.
    #[cfg(feature = "server")]
    auto_snapshots: super::auto_snapshots::AutoSnapshots,
}

impl std::fmt::Debug for OpenFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenFolder")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// What the user asked to open, resolved: a folder, or a journal and its
/// folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub root: PathBuf,
    pub journal: Option<PathBuf>,
}

impl Target {
    /// `path` (a folder, or a journal) resolved and made canonical.
    ///
    /// # Errors
    /// When it doesn't exist, or is a file that isn't a journal.
    pub(crate) fn of(path: &Path) -> Result<Self, String> {
        let canonical = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if canonical.is_dir() {
            return Ok(Self {
                root: canonical,
                journal: None,
            });
        }
        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !reporter_core::root::is_journal_name(&name) {
            return Err(format!(
                "{}: open a folder of reports, or a journal (.journal, .hledger, .ledger, .j, \
                 .timedot, .timeclock)",
                path.display()
            ));
        }
        let root = canonical
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("{}: no folder", path.display()))?;
        Ok(Self {
            root,
            journal: Some(canonical),
        })
    }
}

impl OpenFolder {
    /// [`Self::open_in`] on this computer's disk.
    ///
    /// # Errors
    /// As [`Self::open_in`].
    #[cfg(test)]
    pub(crate) fn open(
        target: &Target,
        gui: bool,
        theme: ThemeName,
        templates: Option<PathBuf>,
    ) -> Result<Self, String> {
        let storage = Storage::Disk(target.root.clone());
        Self::open_in(target, storage, gui, theme, templates)
    }

    /// Open `target` with its files in `storage`, and MBR over its folder.
    /// Must run inside the tokio runtime (MBR's server spawns its tasks on
    /// it).
    ///
    /// # Errors
    /// Why MBR can't start over the folder (its `.mbr/config.toml`).
    pub(crate) fn open_in(
        target: &Target,
        storage: Storage,
        gui: bool,
        theme: ThemeName,
        templates: Option<PathBuf>,
    ) -> Result<Self, String> {
        let root = target.root.clone();
        let views = Arc::new(Views::default());
        let config = mbr_config(&root).map_err(|e| format!("MBR configuration: {e}"))?;
        let read_root = root.clone();
        let customize_views = Arc::clone(&views);
        let customize_storage = storage.clone();
        let live = LiveServer::init_with(
            config,
            gui,
            Arc::new(move || mbr_config(&read_root)),
            Arc::new(move |config: ServerConfig| {
                customize(
                    config,
                    &customize_storage,
                    &customize_views,
                    &theme.read().unwrap_or_else(PoisonError::into_inner),
                    templates.as_deref(),
                )
            }),
        )
        .map_err(|e| format!("starting MBR: {e}"))?;
        Ok(Self {
            report_root: ReportRoot::shared(storage.books()),
            storage,
            mbr: live.router(),
            live,
            journal: target.journal.clone(),
            root,
            views,
            changes: events::channel(),
            inputs: Mutex::new(HashMap::new()),
            told: Mutex::new(HashMap::new()),
            matching: Mutex::default(),
            export_dir: Mutex::new(None),
            served: super::served::ServedTexts::default(),
            #[cfg(feature = "server")]
            auto_snapshots: super::auto_snapshots::AutoSnapshots::default(),
        })
    }

    /// The folder, canonical.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The folder's name, for the title bar and the sidebar.
    pub(crate) fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string())
    }

    /// The journal the folder was opened by, if it was.
    pub(crate) fn journal(&self) -> Option<&Path> {
        self.journal.as_deref()
    }

    /// Where the folder's files are read and written.
    pub(crate) fn storage(&self) -> &Storage {
        &self.storage
    }

    /// Reporter's view of the folder.
    pub(crate) fn report_root(&self) -> &ReportRoot {
        &self.report_root
    }

    /// The report texts handed to the editors, by revision.
    pub(crate) fn served(&self) -> &super::served::ServedTexts {
        &self.served
    }

    /// MBR's router for this folder.
    pub(crate) fn mbr(&self) -> &Router {
        &self.mbr
    }

    /// MBR's server answering now.
    pub(crate) fn mbr_server(&self) -> Arc<Server> {
        self.live.current()
    }

    /// Rebuild MBR's server (a new theme for the pages): MD7.
    pub(crate) async fn rebuild_mbr(&self) {
        if let Err(error) = self.live.rebuild().await {
            eprintln!("{}: MBR not rebuilt: {error}", APP.log_prefix);
        }
    }

    /// Where an export's save dialog starts: the folder the last export went
    /// to, while it still exists, else the books folder.
    pub(crate) fn export_dir(&self) -> PathBuf {
        self.export_dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| self.root.clone())
    }

    /// Remember the folder `saved` (an exported file) is in.
    pub(crate) fn exported_to(&self, saved: &Path) {
        if let Some(dir) = saved.parent().filter(|d| !d.as_os_str().is_empty()) {
            *self
                .export_dir
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(dir.to_path_buf());
        }
    }

    /// `snapshots: auto`'s throttle for this folder.
    #[cfg(feature = "server")]
    pub(crate) fn auto_snapshots(&self) -> &super::auto_snapshots::AutoSnapshots {
        &self.auto_snapshots
    }

    /// The views picked in the app.
    pub(crate) fn views(&self) -> &Arc<Views> {
        &self.views
    }

    /// Listen for change events.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Changed> {
        self.changes.subscribe()
    }

    /// React to files `changed` on disk (absolute paths), as the watcher
    /// finds them. Those the app wrote itself were reacted to then
    /// ([`Self::wrote`], [`Self::announce_written`]), so for them only MBR
    /// looks at the folder again: nothing is read or drawn twice.
    pub(crate) async fn apply_changes(&self, changed: &[PathBuf]) {
        let told: Vec<Option<Told>> = changed.iter().map(|path| self.told_of(path)).collect();
        let news: Vec<PathBuf> = changed
            .iter()
            .zip(&told)
            .filter(|(_, told)| told.is_none())
            .map(|(path, _)| path.clone())
            .collect();
        let new_journals = changed.iter().zip(&told).any(|(path, told)| {
            may_change_journals(path) && !told.as_ref().is_some_and(|told| told.scanned)
        });
        self.react(&news, new_journals).await;
        for (path, told) in changed.iter().zip(told) {
            if let Some(told) = told {
                self.scanned(path, &told);
            }
        }
    }

    /// React to `news`, the changed files nothing has reacted to yet: forget
    /// the cached pre-flights, unless only reports' text or snapshot images
    /// changed (and the folder's journals, when there may be `new_journals`
    /// or includes), bring MBR up to date (it has no watcher of its own:
    /// a changed report reloads its page through MBR's live reload, a changed
    /// `.mbr/` template or config is reloaded), then tell every listener.
    async fn react(&self, news: &[PathBuf], new_journals: bool) {
        if !news.is_empty() && self.may_change_inputs(news) {
            self.forget_inputs();
        }
        if new_journals {
            self.report_root.forget_journals();
        }
        let root = self.root();
        let server = self.mbr_server();
        let repo = Arc::clone(server.repo());
        repo.wait_for_scan().await;
        server.refresh().await;
        let in_mbr = |p: &&PathBuf| {
            p.strip_prefix(root)
                .is_ok_and(|rel| rel.starts_with(MBR_DIR))
        };
        if news
            .iter()
            .filter(in_mbr)
            .any(|p| p.extension().is_some_and(|e| e == "html"))
        {
            server.reload_templates();
        }
        if let Some(config) = news
            .iter()
            .filter(in_mbr)
            .find(|p| p.file_name().is_some_and(|n| n == "config.toml"))
        {
            // MBR's live server follows its config file through this channel.
            let _ = server.file_changes().send(FileChangeEvent {
                path: config.to_string_lossy().into_owned(),
                relative_path: format!("{MBR_DIR}/config.toml"),
                event: ChangeEventType::Modified,
            });
        }
        // MBR's live reload reloads a page whose markdown changed; with the
        // embedded vault it has no watcher of its own, so it hears it here
        // (a frontmatter-only edit, e.g. a new layout, needs the reload).
        for path in news.iter().filter(|p| !in_mbr(p)) {
            let is_markdown = path.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown")
            });
            if let (true, Ok(rel)) = (is_markdown, path.strip_prefix(root)) {
                let _ = server.file_changes().send(FileChangeEvent {
                    path: path.to_string_lossy().into_owned(),
                    relative_path: rel.to_string_lossy().replace('\\', "/"),
                    event: ChangeEventType::Modified,
                });
            }
        }
        let mut paths: Vec<String> = news
            .iter()
            .filter(|p| !in_mbr(p))
            .map(|p| self.shown(p))
            .filter(|name| !name.is_empty())
            .collect();
        paths.sort();
        paths.dedup();
        if !paths.is_empty() {
            self.announce(paths);
        }
    }

    /// `path` as listeners hear of it: relative to the folder, or a file
    /// outside it by its name alone.
    pub(crate) fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(self.root()) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// React to the app's own write of files inside the folder
    /// (root-relative) now, not when the watcher settles.
    pub(crate) async fn wrote(&self, paths: &[&VaultPath]) {
        let changed: Vec<PathBuf> = paths.iter().map(|p| self.root.join(p.as_str())).collect();
        self.tell(&changed, Wrote::Anything);
        let new_journals = changed.iter().any(|path| may_change_journals(path));
        self.react(&changed, new_journals).await;
    }

    /// Remember what `files` (absolute paths), about to be announced, hold.
    /// Read before the announcement: a later change is then news, whoever
    /// makes it.
    fn tell(&self, files: &[PathBuf], wrote: Wrote) {
        let told: Vec<(PathBuf, Option<String>)> = files
            .iter()
            .map(|file| {
                let real = real_path(file);
                let held = content(&real);
                (real, held)
            })
            .collect();
        let before = match wrote {
            Wrote::Entries { before } => Some(token(before)),
            Wrote::Anything => None,
        };
        let mut known = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        for (real, held) in told {
            // Only entries since the last scan: nothing to scan again for.
            let scanned = before.is_some()
                && known
                    .get(&real)
                    .is_some_and(|told| told.scanned && told.held == before);
            known.insert(real, Told { held, scanned });
        }
    }

    /// The journals were forgotten with `file` as `told` says, unless it was
    /// written again since.
    fn scanned(&self, file: &Path, told: &Told) {
        if let Some(now) = self
            .told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&real_path(file))
            && now.held == told.held
        {
            now.scanned = true;
        }
    }

    /// What the app wrote to `file` and announced, while it still holds that.
    /// Once it doesn't, what it holds next is news, even the same again.
    fn told_of(&self, file: &Path) -> Option<Told> {
        let real = real_path(file);
        let told = self
            .told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&real)
            .cloned()?;
        if content(&real) == told.held {
            return Some(told);
        }
        self.told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&real);
        None
    }

    /// Tell the open report that the app itself just wrote `files`, at once
    /// rather than after the watcher's quiet period: the pre-flights are
    /// forgotten and the SPA hears `changed` with the files (root-relative;
    /// a file outside the folder by its name). Track's entries and sync's
    /// imports both publish this way.
    pub(crate) fn announce_written(&self, files: &[VaultPath], wrote: Wrote) {
        let vault = self.report_root.vault();
        let local: Vec<PathBuf> = files.iter().filter_map(|f| vault.local_path(f)).collect();
        self.tell(&local, wrote);
        self.forget_inputs();
        let mut names: Vec<String> = files
            .iter()
            .map(|file| {
                if file.is_outside() {
                    file.file_name().unwrap_or_default().to_string()
                } else {
                    file.as_str().to_string()
                }
            })
            .collect();
        names.sort();
        names.dedup();
        if !names.is_empty() {
            self.announce(names);
        }
    }

    /// Tell every listener `paths` changed (root-relative).
    pub(crate) fn announce(&self, paths: Vec<String>) {
        // No listener is no error.
        let _ = self.changes.send(Changed { paths });
    }

    /// Match payments as the shared `receivableMatching` preference says
    /// when the folder doesn't say (see `ReportRoot::set_receivable_matching`).
    /// `read` is asked before each pre-flight: Ledgeline and the Invoicer
    /// change the preference too.
    pub(crate) fn follow_receivable_matching(&self, read: ReadMatching) {
        self.matching
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .read = Some(read);
    }

    /// Take the preference as it is now, dropping the pre-flights made with
    /// another.
    fn refresh_receivable_matching(&self) {
        let mut matching = self.matching.lock().unwrap_or_else(PoisonError::into_inner);
        let now = matching.read.as_ref().and_then(|read| read());
        if let Some(now) = now.filter(|now| *now != matching.used) {
            matching.used = now;
            self.report_root.set_receivable_matching(now);
            self.forget_inputs();
        }
    }

    /// `journals` pre-flighted, from the cache when nothing changed since.
    /// Asked for by several requests at once, they are parsed once.
    ///
    /// # Errors
    /// The pre-flight's refusal (never cached: the next request tries again).
    pub(crate) fn inputs(&self, journals: &[VaultPath]) -> Result<Arc<Inputs>, InputsError> {
        self.refresh_receivable_matching();
        let pre_flight = Arc::clone(
            self.inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(journals.to_vec())
                .or_default(),
        );
        let result = pre_flight
            .get_or_init(|| self.report_root.preflight(journals).map(Arc::new))
            .clone();
        if result.is_err() {
            let mut cached = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
            if cached
                .get(journals)
                .is_some_and(|now| Arc::ptr_eq(now, &pre_flight))
            {
                cached.remove(journals);
            }
        }
        result
    }

    /// The pre-flights done so far.
    fn pre_flighted(&self) -> Vec<Arc<Inputs>> {
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter_map(|pre_flight| pre_flight.get()?.as_ref().ok().map(Arc::clone))
            .collect()
    }

    /// The cached pre-flight that parsed `journal`, and where it is in it.
    pub(crate) fn preflighted(&self, journal: &VaultPath) -> Option<(Arc<Inputs>, usize)> {
        self.pre_flighted().into_iter().find_map(|inputs| {
            let at = inputs.journals().iter().position(|j| j == journal)?;
            Some((inputs, at))
        })
    }

    /// Whether the files `changed` (absolute paths) may change what a
    /// pre-flight read. A report's text and its snapshot images don't, so
    /// saving a report leaves its journals parsed; a journal can include any
    /// file, though, so a note or an image one of them read does.
    fn may_change_inputs(&self, changed: &[PathBuf]) -> bool {
        if !changed.iter().all(|path| is_report_output(path)) {
            return true;
        }
        let cached: Vec<Arc<PreFlight>> = self
            .inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(Arc::clone)
            .collect();
        let vault = self.report_root.vault();
        let reads_one = |inputs: &Arc<Inputs>| {
            inputs.sources().iter().any(|source| {
                is_report_output(&vault.key(&source.path))
                    || vault
                        .local_path(&source.path)
                        .is_some_and(|file| is_report_output(&real_path(&file)))
            })
        };
        cached.iter().any(|pre_flight| match pre_flight.get() {
            // Still running: it can't say yet what it reads.
            None => true,
            Some(result) => result.as_ref().is_ok_and(reads_one),
        })
    }

    /// Pre-flight the journals of every report in the folder, once, after it
    /// opens: the first renders are faster, and the watcher learns which
    /// folders outside this one the journals read from (a file outside that a
    /// later edit starts including is watched from the next open). Problems
    /// are left for the renders to report. Stops when `wanted` says the folder
    /// is no longer open.
    #[cfg(feature = "server")]
    pub(crate) fn warm(&self, wanted: impl Fn() -> bool) {
        let root = &self.report_root;
        let (paths, _) = root.report_paths();
        let mut seen: Vec<Vec<VaultPath>> = Vec::new();
        for path in paths {
            if !wanted() {
                return;
            }
            let Ok(report) = root.load(&path) else {
                continue;
            };
            let Ok(journals) = root.resolve_journals(&path, &report.frontmatter) else {
                continue;
            };
            if !seen.contains(&journals.paths) {
                let _ = self.inputs(&journals.paths);
                seen.push(journals.paths);
            }
        }
    }

    /// Forget every pre-flight (a file changed on disk).
    pub(crate) fn forget_inputs(&self) {
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Every file the cached pre-flights read (journals and their includes).
    #[cfg(feature = "mobile")]
    pub(crate) fn sources(&self) -> std::collections::BTreeSet<VaultPath> {
        self.pre_flighted()
            .iter()
            .flat_map(|inputs| inputs.sources())
            .map(|source| source.path.clone())
            .collect()
    }

    /// Of [`Self::sources`], those whose contents are no longer what the
    /// pre-flights read. A file that can't be read now is left for the next
    /// render to report.
    #[cfg(any(feature = "mobile", feature = "server"))]
    pub(crate) fn rewritten_sources(&self) -> Vec<VaultPath> {
        let read: Vec<reporter_core::root::SourceStamp> = self
            .pre_flighted()
            .iter()
            .flat_map(|inputs| inputs.sources().iter().cloned())
            .collect();
        let vault = self.report_root.vault();
        let mut rewritten: Vec<VaultPath> = read
            .into_iter()
            .filter(|source| {
                vault
                    .read_pinned(&source.path, None)
                    .is_ok_and(|(_, revision)| revision.token() != source.revision)
            })
            .map(|source| source.path)
            .collect();
        rewritten.sort();
        rewritten.dedup();
        rewritten
    }

    /// Every file the cached pre-flights read (journals and their includes)
    /// that really lives outside the folder, as its real path: an include
    /// by `../` or an absolute path, and a symlink's target wherever the
    /// link itself sits. The watcher follows their folders too (a link's
    /// own folder only sees the link change, never its target).
    #[cfg(feature = "server")]
    pub(crate) fn outside_sources(&self) -> Vec<PathBuf> {
        let root = real_path(&self.root);
        let vault = self.report_root.vault();
        let mut out: Vec<PathBuf> = self
            .pre_flighted()
            .iter()
            .flat_map(|i| i.sources().iter())
            .filter_map(|source| vault.local_path(&source.path))
            .map(|local| real_path(&local))
            .filter(|real| !real.starts_with(&root))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// What tells one content of `file` from another; `None` when it can't be
/// read (gone, or a folder).
fn content(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    Some(token(&bytes))
}

/// `bytes` as [`content`] says them.
fn token(bytes: &[u8]) -> String {
    ledgeline_core::edit::Fingerprint::of_bytes(bytes).token()
}

/// `path` with every symlink resolved: canonical when it exists, else its
/// folder canonical and its name kept (a file just deleted), else as given.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}

/// Whether `path` is by its name a report's text or a snapshot image.
fn is_report_output(path: &Path) -> bool {
    let image = path.extension().is_some_and(|e| e == "svg")
        && path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(reporter_core::snapshot::FOLDER_SUFFIX));
    image || path.to_str().is_some_and(is_markdown)
}

/// Whether a change at `path` can change which journals the folder has: a
/// journal (added, removed, renamed, or its includes edited), or a path with
/// no extension (likely a folder moved or removed, journals and all).
fn may_change_journals(path: &Path) -> bool {
    path.extension().is_none()
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(reporter_core::root::is_journal_name)
}

/// MBR's configuration for `root`: its own `.mbr/config.toml` and `MBR_*`
/// read at that root, then what Reporter decides whatever those say: no
/// in-browser editing, raw HTML at least sanitized.
pub(crate) fn mbr_config(root: &Path) -> Result<MbrConfig, mbr_core::errors::MbrError> {
    let mut config = MbrConfig::read_at_root(root)?;
    config.edit_enabled = false;
    config.raw_html = config.raw_html.strictest(RAW_HTML_FLOOR);
    Ok(config)
}

/// The host's changes to every MBR server config (MD7's customiser): the
/// [`StripVault`], the widget and theme in every page's head, the report
/// fence claimed (MD2) and folded (MD3, MBR's default), MBR's page shortcuts
/// off (MD9: Reporter owns the keys), per-note page templates off for
/// reports (MD8), editing and tasks off, and Reporter's own page template
/// (`templates`: no MBR chrome). The CSP is set per response by
/// [`super::mbr::fallback`] (it names the origin a request came to).
pub(crate) fn customize(
    mut config: ServerConfig,
    storage: &Storage,
    views: &Arc<Views>,
    theme: &str,
    templates: Option<&Path>,
) -> ServerConfig {
    // A folder's `.mbr/config.toml` may name a `template_folder` or a
    // `static_folder` anywhere (security finding 7): the templates are
    // Reporter's own or MBR's built-ins (when Reporter's couldn't be
    // written), never a folder the books name, and there is no static
    // folder fallback.
    config.template_folder = templates.map(Path::to_path_buf);
    config.static_folder = String::new();
    // No oEmbed fetches for bare URLs in a report (security finding 8): a
    // report page never reaches out to the network on its author's say.
    config.oembed_timeout_ms = 0;
    config.embedded = Some(EmbeddedStorage {
        vault: Arc::new(StripVault::new(storage, Arc::clone(views))),
        snapshot: None,
    });
    config.extra_head_html = Some(head_html(theme));
    if !config.claimed_languages.iter().any(|l| l == FENCE_LANGUAGE) {
        config.claimed_languages.push(FENCE_LANGUAGE.to_string());
    }
    config.page_shortcuts = false;
    if !config
        .page_templates_disabled_for
        .iter()
        .any(|t| t == REPORT_TYPE || t == "*")
    {
        config
            .page_templates_disabled_for
            .push(REPORT_TYPE.to_string());
    }
    config.edit_enabled = false;
    config.tasks_enabled = false;
    config.raw_html = config.raw_html.strictest(RAW_HTML_FLOOR);
    config.content_security_policy = super::mbr::fallback_policies();
    config
}

/// What every page's head gets (MBR emits it last, MD5): the theme the
/// widget applies, its stylesheet and its script. `theme` is a known theme
/// id ([`ledgeline_core::ui_prefs::THEMES`]); anything else is `default`.
pub(crate) fn head_html(theme: &str) -> String {
    let theme = if ledgeline_core::ui_prefs::THEMES.contains(&theme) {
        theme
    } else {
        "default"
    };
    format!(
        "<meta name=\"ledgeline-reporter-theme\" content=\"{theme}\">\
         <link rel=\"stylesheet\" href=\"{prefix}widget.css\">\
         <script defer src=\"{prefix}widget.js\"></script>",
        prefix = super::HOST_PREFIX
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_opens_its_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = dir.path().join("main.journal");
        std::fs::write(&journal, "").expect("write");
        let target = Target::of(&journal).expect("a journal");
        let root = dir.path().canonicalize().expect("canonical");
        assert_eq!(target.root, root);
        assert_eq!(target.journal, Some(root.join("main.journal")));
        let folder = Target::of(dir.path()).expect("a folder");
        assert_eq!(folder.journal, None);
        let note = dir.path().join("x.md");
        std::fs::write(&note, "").expect("write");
        assert!(Target::of(&note).is_err());
        assert!(Target::of(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn the_head_names_a_known_theme_only() {
        assert!(head_html("github-dark").contains("content=\"github-dark\""));
        let hostile = head_html("\"><script>x</script>");
        assert!(hostile.contains("content=\"default\""), "{hostile}");
        assert!(!hostile.contains("<script>x"));
        assert!(hostile.contains("<script defer src=\"/.ledgeline-reporter/widget.js\"></script>"));
    }

    #[test]
    fn the_customiser_claims_the_fence_and_turns_mbr_shortcuts_off() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = mbr_config(dir.path()).expect("config");
        let views = Arc::new(Views::default());
        let server = customize(
            ServerConfig::from(&config),
            &Storage::Disk(dir.path().to_path_buf()),
            &views,
            "default",
            None,
        );
        assert!(server.claimed_languages.iter().any(|l| l == FENCE_LANGUAGE));
        assert!(!server.page_shortcuts);
        assert!(!server.edit_enabled);
        assert!(!server.tasks_enabled);
        assert!(server.embedded.is_some());
        assert!(
            server
                .page_templates_disabled_for
                .iter()
                .any(|t| t == "report")
        );
        assert!(
            server
                .collapsed_fences
                .iter()
                .any(|f| f.language == FENCE_LANGUAGE),
            "MBR's default folds the report fence"
        );
        assert_eq!(server.template_folder, None);
        assert_eq!(server.static_folder, "");
        assert_eq!(server.oembed_timeout_ms, 0);
        // A second pass changes nothing more.
        let again = customize(
            server,
            &Storage::Disk(dir.path().to_path_buf()),
            &views,
            "default",
            None,
        );
        assert_eq!(
            again
                .claimed_languages
                .iter()
                .filter(|l| *l == FENCE_LANGUAGE)
                .count(),
            1
        );
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    // Security findings 7 and 8: a folder's `.mbr/config.toml` can't point
    // MBR at its own template or static folder, and oEmbed never fetches.
    #[test]
    fn a_folders_mbr_config_cant_choose_template_or_static_folders() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join(".mbr")).expect("mkdir");
        std::fs::write(
            dir.path().join(".mbr/config.toml"),
            "template_folder = \"theirs/templates\"\nstatic_folder = \"theirs/static\"\n\
             oembed_timeout_ms = 5000\n",
        )
        .expect("config");
        let config = mbr_config(dir.path()).expect("config");
        let views = Arc::new(Views::default());
        let theirs = ServerConfig::from(&config);
        assert!(
            theirs.template_folder.is_some(),
            "MBR reads the folder's choice"
        );
        assert_eq!(theirs.static_folder, "theirs/static");
        let ours = dir.path().join("reporter-templates");
        for templates in [Some(ours.as_path()), None] {
            let server = customize(
                ServerConfig::from(&config),
                &Storage::Disk(dir.path().to_path_buf()),
                &views,
                "default",
                templates,
            );
            assert_eq!(server.template_folder.as_deref(), templates);
            assert_eq!(server.static_folder, "");
            assert_eq!(server.oembed_timeout_ms, 0);
        }
    }
}

#[cfg(test)]
mod export_dir_tests {
    use super::*;

    // Excel and PDF start where the last export went, else in
    // the books folder (never Downloads).
    #[tokio::test(flavor = "multi_thread")]
    async fn exports_start_in_the_last_export_folder_else_the_books() {
        let dir = tempfile::tempdir().expect("tempdir");
        let books = dir.path().join("books");
        let out = dir.path().join("out");
        std::fs::create_dir_all(&books).expect("books");
        std::fs::create_dir_all(&out).expect("out");
        let target = Target::of(&books).expect("target");
        let folder = OpenFolder::open(
            &target,
            false,
            Arc::new(RwLock::new("default".into())),
            None,
        )
        .expect("opens");
        assert_eq!(folder.export_dir(), target.root);
        folder.exported_to(&out.join("health.xlsx"));
        assert_eq!(folder.export_dir(), out);
        std::fs::remove_dir(&out).expect("rmdir");
        assert_eq!(folder.export_dir(), target.root, "a folder that's gone");
    }
}

#[cfg(test)]
mod inputs_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ledgeline_core::vault::{Entry, LocalVault, Revision, Vault, VaultError};

    use super::*;

    /// A disk vault that runs `on_read` after each read of a journal, with
    /// the bytes already in hand: a change landing while a pre-flight runs.
    struct Hooked {
        disk: LocalVault,
        on_read: Box<dyn Fn() + Send + Sync>,
    }

    impl std::fmt::Debug for Hooked {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Hooked")
        }
    }

    impl Vault for Hooked {
        fn root(&self) -> &Path {
            self.disk.root()
        }
        fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
            self.disk.stat(path)
        }
        fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
            self.disk.list_dir(dir, cap)
        }
        fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
            self.disk.canonicalize(path)
        }
        fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
            self.disk.read_prefix(path, max_len)
        }
        fn read_pinned(
            &self,
            path: &VaultPath,
            max_len: Option<u64>,
        ) -> Result<(Vec<u8>, Revision), VaultError> {
            let read = self.disk.read_pinned(path, max_len);
            if path.as_str().ends_with(".journal") {
                (self.on_read)();
            }
            read
        }
        fn replace(
            &self,
            path: &VaultPath,
            bytes: &[u8],
            expected: &Revision,
        ) -> Result<Revision, VaultError> {
            self.disk.replace(path, bytes, expected)
        }
        fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
            self.disk.write_atomic(path, bytes)
        }
        fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
            self.disk.create_new(path, bytes)
        }
        fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
            self.disk.create_dir_all(path)
        }
        fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
            self.disk.remove_file(path)
        }
        fn key(&self, path: &VaultPath) -> PathBuf {
            self.disk.key(path)
        }
        fn vault_path(&self, key: &Path) -> Result<VaultPath, VaultError> {
            self.disk.vault_path(key)
        }
        fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
            self.disk.local_path(path)
        }
    }

    const BEFORE: &str = "2026-01-01 before\n    expenses:food  $1\n    assets:cash\n";
    const AFTER: &str = "2026-01-01 after\n    expenses:food  $2\n    assets:cash\n";

    /// A folder with one journal, opened over a [`Hooked`] vault.
    fn hooked_storage(target: &Target, on_read: Box<dyn Fn() + Send + Sync>) -> Storage {
        Storage::Host {
            vault: Arc::new(Hooked {
                disk: LocalVault::new(&target.root),
                on_read,
            }),
            mbr_probe: None,
        }
    }

    fn hooked(on_read: Box<dyn Fn() + Send + Sync>) -> (tempfile::TempDir, Arc<OpenFolder>) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.journal"), BEFORE).expect("write");
        let target = Target::of(dir.path()).expect("target");
        let storage = hooked_storage(&target, on_read);
        let theme = Arc::new(RwLock::new("default".to_string()));
        let folder = OpenFolder::open_in(&target, storage, false, theme, None).expect("opens");
        (dir, Arc::new(folder))
    }

    fn journal() -> Vec<VaultPath> {
        vec![VaultPath::new("a.journal").expect("a path")]
    }

    fn description(inputs: &Inputs) -> &str {
        inputs.parsed()[0].journal.transactions[0]
            .description
            .as_str()
    }

    // A journal saved while its pre-flight runs: the parse of the old text
    // must not be what the next request gets.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_during_a_pre_flight_is_not_lost() {
        let opened: Arc<Mutex<Option<Arc<OpenFolder>>>> = Arc::default();
        let hook = Arc::clone(&opened);
        let (_dir, folder) = hooked(Box::new(move || {
            // Once: the change lands during the first pre-flight.
            if let Some(folder) = hook.lock().expect("lock").take() {
                std::fs::write(folder.root().join("a.journal"), AFTER).expect("write");
                folder.forget_inputs();
            }
        }));
        *opened.lock().expect("lock") = Some(Arc::clone(&folder));
        folder.inputs(&journal()).expect("a pre-flight");
        let next = folder.inputs(&journal()).expect("a pre-flight");
        assert_eq!(description(&next), "after");
    }

    // The page asks for a report's details and its blocks at once: one parse
    // answers both.
    #[tokio::test(flavor = "multi_thread")]
    async fn requests_at_once_share_one_pre_flight() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let (_dir, folder) = hooked(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }));
        folder.inputs(&journal()).expect("a pre-flight");
        let once = reads.swap(0, Ordering::SeqCst);
        folder.forget_inputs();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    start.wait();
                    folder.inputs(&journal()).expect("a pre-flight");
                });
            }
        });
        assert_eq!(reads.load(Ordering::SeqCst), once);
    }

    // A refusal is not remembered: the file may be there the next time.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_pre_flight_is_tried_again() {
        let (dir, folder) = hooked(Box::new(|| {}));
        let file = dir.path().join("a.journal");
        std::fs::remove_file(&file).expect("rm");
        assert!(folder.inputs(&journal()).is_err());
        std::fs::write(&file, AFTER).expect("write");
        let inputs = folder.inputs(&journal()).expect("a pre-flight");
        assert_eq!(description(&inputs), "after");
    }

    // Saving a report's text or its snapshot images leaves the journals
    // parsed; anything a journal may read drops them.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_changes_the_journals_may_read_drop_the_pre_flights() {
        let (dir, folder) = hooked(Box::new(|| {}));
        std::fs::write(dir.path().join("in.md"), "; a journal in a note\n").expect("write");
        std::fs::write(dir.path().join("b.journal"), "include in.md\n").expect("write");
        let root = folder.root().to_path_buf();
        let kept = async |changed: &[&str], journal: &str| {
            let journals = vec![VaultPath::new(journal).expect("a path")];
            let before = folder.inputs(&journals).expect("a pre-flight");
            let changed: Vec<PathBuf> = changed.iter().map(|name| root.join(name)).collect();
            folder.apply_changes(&changed).await;
            Arc::ptr_eq(&before, &folder.inputs(&journals).expect("a pre-flight"))
        };
        assert!(kept(&["report.md"], "a.journal").await);
        assert!(kept(&["report.md", "report.snapshots/lr-1.svg"], "a.journal").await);
        for changed in ["a.journal", "ledgeline.toml", "new.csv", "a-folder"] {
            assert!(!kept(&[changed], "a.journal").await, "{changed}");
        }
        assert!(!kept(&["report.md", "a.journal"], "a.journal").await);
        assert!(
            !kept(&["in.md"], "b.journal").await,
            "a note that is a journal"
        );
    }

    // What the app wrote and announced, the watcher then reports: one redraw,
    // not two. Whatever the file holds after that is news again, even what it
    // held before.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_apps_own_write_is_announced_once() {
        let (dir, folder) = hooked(Box::new(|| {}));
        let file = folder.root().join("a.journal");
        let changed = std::slice::from_ref(&file);
        let mut events = folder.subscribe();
        let mut heard = || {
            std::iter::from_fn(|| events.try_recv().ok())
                .map(|event| event.paths)
                .collect::<Vec<_>>()
        };
        std::fs::write(&file, AFTER).expect("write");
        folder.announce_written(
            &journal(),
            Wrote::Entries {
                before: BEFORE.as_bytes(),
            },
        );
        assert_eq!(heard(), [["a.journal"]]);
        let read = folder.inputs(&journal()).expect("a pre-flight");
        assert_eq!(description(&read), "after");
        folder.apply_changes(changed).await;
        assert!(heard().is_empty());
        assert!(Arc::ptr_eq(
            &read,
            &folder.inputs(&journal()).expect("a pre-flight")
        ));
        // A file of someone else's in the same burst is still news.
        let other = dir.path().join("b.journal");
        std::fs::write(&other, BEFORE).expect("write");
        let other = real_path(&other);
        folder.apply_changes(&[file.clone(), other]).await;
        assert_eq!(heard(), [["b.journal"]]);
        for text in [BEFORE, AFTER] {
            std::fs::write(&file, text).expect("write");
            folder.apply_changes(changed).await;
            assert_eq!(heard(), [["a.journal"]], "{text}");
            let read = folder.inputs(&journal()).expect("a pre-flight");
            assert!(text.contains(description(&read)));
        }
    }

    // An entry can't change which journals the folder has, so only the first
    // one after another program's edit scans the folder again.
    #[tokio::test(flavor = "multi_thread")]
    async fn entries_dont_scan_the_folder_again() {
        let (_dir, folder) = hooked(Box::new(|| {}));
        let file = folder.root().join("a.journal");
        let changed = std::slice::from_ref(&file);
        let scan = || folder.report_root().standalone_journals();
        let write = |before: &str, after: &str| {
            std::fs::write(&file, after).expect("write");
            folder.announce_written(
                &journal(),
                Wrote::Entries {
                    before: before.as_bytes(),
                },
            );
        };
        let entry = |n: usize| {
            format!(
                "{BEFORE}{}",
                "\n2026-01-02 more\n    a  1\n    b\n".repeat(n)
            )
        };
        let first = scan();
        write(BEFORE, &entry(1));
        folder.apply_changes(changed).await;
        let second = scan();
        assert!(!Arc::ptr_eq(&first, &second), "not known to be scanned yet");
        for n in 2..4 {
            write(&entry(n - 1), &entry(n));
            folder.apply_changes(changed).await;
            assert!(Arc::ptr_eq(&second, &scan()), "entry {n}");
        }
        // Edited elsewhere just before the next entry, and the watcher hears
        // of both at once: the edit may have added an include.
        std::fs::write(folder.root().join("b.journal"), BEFORE).expect("write");
        let edited = format!("include b.journal\n{}", entry(3));
        write(
            &edited,
            &format!("{edited}\n2026-01-03 last\n    a  1\n    b\n"),
        );
        folder.apply_changes(changed).await;
        assert_eq!(*scan(), *journal());
        // Something else of the app's own, then an entry on top of it.
        let after = std::fs::read_to_string(&file).expect("read");
        let known = scan();
        let goal = format!("{after}\naccount c\n");
        std::fs::write(&file, &goal).expect("write");
        folder.announce_written(&journal(), Wrote::Anything);
        write(
            &goal,
            &format!("{goal}\n2026-01-04 on top\n    a  1\n    b\n"),
        );
        folder.apply_changes(changed).await;
        assert!(!Arc::ptr_eq(&known, &scan()));
    }

    // Big books take seconds to read: the window doesn't wait for them.
    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_opens_before_its_journals_are_read() {
        use crate::app::{AppState, Follow};
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        const LONG: Duration = Duration::from_secs(20);
        let dir = tempfile::tempdir().expect("tempdir");
        let books = dir.path().join("books");
        std::fs::create_dir(&books).expect("mkdir");
        std::fs::write(books.join("a.journal"), BEFORE).expect("write");
        std::fs::write(
            books.join("r.md"),
            "---\ntype: report\njournal: a.journal\n---\n\n```ledgeline-report\nbal\n```\n",
        )
        .expect("write");
        let target = Target::of(&books).expect("target");
        let opened = Arc::new(AtomicBool::new(false));
        let gate = Arc::clone(&opened);
        let storage = hooked_storage(
            &target,
            Box::new(move || {
                let started = Instant::now();
                while !gate.load(Ordering::SeqCst) && started.elapsed() < LONG {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }),
        );
        let state = AppState::new(ledgeline_shell::AppDirs::under(dir.path()), None, false);
        let started = Instant::now();
        let folder = state
            .open_in(&target, storage, Follow::Changes)
            .expect("opens");
        assert!(started.elapsed() < LONG, "it waited for the journals");
        assert!(folder.preflighted(&journal()[0]).is_none());
        opened.store(true, Ordering::SeqCst);
        while folder.preflighted(&journal()[0]).is_none() {
            assert!(started.elapsed() < LONG * 2, "they are never read");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
