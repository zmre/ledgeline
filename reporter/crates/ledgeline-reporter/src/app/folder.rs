//! One open folder, as the app holds it: Reporter's [`ReportRoot`] over it,
//! MBR's server over the same folder (through the [`StripVault`]), the views
//! picked in the app, a cache of pre-flighted journals, and the change
//! events the watcher sends. File → Open builds a new one and swaps it in
//! whole.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use axum::Router;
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
use super::vault::{StripVault, Views};

/// The fence language Reporter renders itself (MD2).
pub(crate) const FENCE_LANGUAGE: &str = reporter_core::report::FENCE_LANGUAGE;

/// MBR's settings folder.
pub(crate) const MBR_DIR: &str = ".mbr";

/// Folders whose changes are never a report's or a journal's: build output
/// and dependencies (MBR's `watcher_ignore_dirs`, plus the scan's skips).
#[cfg(any(feature = "server", feature = "mobile"))]
pub(crate) const IGNORED_DIRS: &[&str] = &["target", "node_modules", "build", "dist", "result"];

/// The note type report pages have.
const REPORT_TYPE: &str = "report";

/// The least MBR does with raw HTML in a report: authors
/// can't run script.
const RAW_HTML_FLOOR: RawHtmlPolicy = RawHtmlPolicy::Sanitize;

/// The theme the pages are told to use (a `ui-prefs` theme id), shared by
/// every folder this process opens: the customiser reads it on each rebuild.
pub(crate) type ThemeName = Arc<RwLock<String>>;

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
    /// change the watcher reports.
    inputs: Mutex<HashMap<Vec<VaultPath>, Arc<Inputs>>>,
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

    /// React to files `changed` on disk (absolute paths): forget the cached
    /// pre-flights (and the folder's journals, when a journal or a folder
    /// changed), bring MBR up to date (it has no watcher of its own: a
    /// changed report reloads its page through MBR's live reload, a changed
    /// `.mbr/` template or config is reloaded), then tell every listener.
    /// The watcher calls it for each settled burst; the editor's routes call
    /// it for their own writes, so those never wait on the watcher.
    pub(crate) async fn apply_changes(&self, changed: &[PathBuf]) {
        self.forget_inputs();
        if changed.iter().any(|path| may_change_journals(path)) {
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
        if changed
            .iter()
            .filter(in_mbr)
            .any(|p| p.extension().is_some_and(|e| e == "html"))
        {
            server.reload_templates();
        }
        if let Some(config) = changed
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
        for path in changed.iter().filter(|p| !in_mbr(p)) {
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
        let mut paths: Vec<String> = changed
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

    /// [`Self::apply_changes`] for files inside the folder (root-relative).
    pub(crate) async fn wrote(&self, paths: &[&VaultPath]) {
        let changed: Vec<PathBuf> = paths.iter().map(|p| self.root.join(p.as_str())).collect();
        self.apply_changes(&changed).await;
    }

    /// Tell the open report that the app itself just wrote `files`, at once
    /// rather than after the watcher's quiet period: the pre-flights are
    /// forgotten and the SPA hears `changed` with the files (root-relative;
    /// a file outside the folder by its name). Track's entries and sync's
    /// imports both publish this way.
    pub(crate) fn announce_written(&self, files: &[VaultPath]) {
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
    pub(crate) fn set_receivable_matching(
        &self,
        matching: ledgeline_core::accrual::receivables::Matching,
    ) {
        self.report_root.set_receivable_matching(matching);
    }

    /// `journals` pre-flighted, from the cache when nothing changed since.
    ///
    /// # Errors
    /// The pre-flight's refusal.
    pub(crate) fn inputs(&self, journals: &[VaultPath]) -> Result<Arc<Inputs>, InputsError> {
        let key = journals.to_vec();
        if let Some(inputs) = self
            .inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return Ok(Arc::clone(inputs));
        }
        let inputs = Arc::new(self.report_root.preflight(journals)?);
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, Arc::clone(&inputs));
        Ok(inputs)
    }

    /// The cached pre-flight that parsed `journal`, and where it is in it.
    pub(crate) fn preflighted(&self, journal: &VaultPath) -> Option<(Arc<Inputs>, usize)> {
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .find_map(|inputs| {
                let at = inputs.journals().iter().position(|j| j == journal)?;
                Some((Arc::clone(inputs), at))
            })
    }

    /// Pre-flight the journals of every report in the folder, once, at open:
    /// the first renders are faster, and the watcher learns which folders
    /// outside this one the journals read from (a file outside that a later
    /// edit starts including is watched from the next open). Problems are
    /// left for the renders to report.
    pub(crate) fn warm(&self) {
        let root = &self.report_root;
        let (paths, _) = root.report_paths();
        let mut seen: Vec<Vec<VaultPath>> = Vec::new();
        for path in paths {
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
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .flat_map(|inputs| inputs.sources())
            .map(|source| source.path.clone())
            .collect()
    }

    /// Of [`Self::sources`], those whose contents are no longer what the
    /// pre-flights read. A file that can't be read now is left for the next
    /// render to report.
    #[cfg(feature = "mobile")]
    pub(crate) fn rewritten_sources(&self) -> Vec<VaultPath> {
        let read: Vec<reporter_core::root::SourceStamp> = {
            let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
            inputs
                .values()
                .flat_map(|inputs| inputs.sources().iter().cloned())
                .collect()
        };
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
        let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<PathBuf> = inputs
            .values()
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

/// `path` with every symlink resolved: canonical when it exists, else its
/// folder canonical and its name kept (a file just deleted), else as given.
#[cfg(feature = "server")]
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
