//! Refresh without a watcher (plan 51 V8): the iOS app gets no change events,
//! so on foreground, pull-to-refresh and after its own writes it asks
//! [`OpenBooks::refresh`] to look for itself. What it finds goes through the
//! same [`OpenBooks::apply_reporting`] the desktop watcher's settled bursts
//! go through (`super::watch`), so the reconciler, the `paid:` mirror, the
//! document index, the time book and `GET /api/events`' `Changed` events all
//! behave as on the desktop.
//!
//! **How changes are found.** A [`FolderStamp`] of the books folder: every
//! file the watcher would report (hidden folders skipped, as
//! `watch::hidden_under` skips them), each with its size, modification time,
//! identity (`dev`, `ino`) and whether it is downloaded. One listing per
//! folder and no file read, so it costs about what MBR's own refresh does.
//! The stamp is only the pre-filter: a stamp that moved is a candidate, and
//! everything it is applied to compares content itself (the index refreshes
//! a note only if its text changed; the journal is re-read only if
//! [`invoicer_core::session::Session::changed_journal_files`] says its bytes
//! did). That content check also runs on every refresh, so a journal edit
//! that kept its size and time is still seen.
//!
//! **Not downloaded** (V11): a file listed but not on the device is never
//! applied (reading it would fail); its download is requested, the refresh
//! says [`RefreshKind::Pending`], and the stamp records it as not
//! downloaded, so its arrival is a change the next refresh applies.
//!
//! **MBR** has no watcher either ([`EmbeddedMbr`]): its index is brought up
//! to date with MBR's own stat diff (`Server::refresh`), and a change under
//! `.mbr/` re-reads its configuration: the same settings reload its
//! templates in place, other settings rebuild the server (as MBR's desktop
//! `LiveServer` does on its own).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use arc_swap::ArcSwap;
use axum::Router;
use ledgeline_core::vault::{Availability, Entry, EntryKind, FileIdentity, Vault, VaultPath};
use mbr_core::Config as MbrConfig;
use mbr_core::vault::AvailabilityProbe;
use mbr_server::{EmbeddedStorage, Server, ServerConfig};

use super::APP;
use super::books::{MbrServer, OpenBooks, SETTINGS_FILE, is_html, is_markdown, mbr_config};

/// The most files a stamp lists. A books folder holds hundreds; past this
/// the rest are not followed (and a warning says so), rather than a refresh
/// walking someone's whole drive.
const MAX_FILES: usize = 50_000;

/// MBR's folder at the books' root: its configuration and templates.
const MBR_DIR: &str = ".mbr";

/// One file as a listing describes it. See the [module docs](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    identity: Option<FileIdentity>,
    not_downloaded: bool,
}

impl Stamp {
    fn of(entry: &Entry) -> Self {
        Self {
            size: entry.size,
            modified: entry.modified,
            identity: entry.identity,
            not_downloaded: entry.availability == Availability::NotDownloaded,
        }
    }
}

/// The books folder as last looked at: its files (hidden folders skipped)
/// and, apart, MBR's `.mbr/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FolderStamp {
    files: BTreeMap<VaultPath, Stamp>,
    mbr: BTreeMap<VaultPath, Stamp>,
}

/// What moved between two [`FolderStamp`]s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FolderDiff {
    /// Files added, changed or removed (hidden folders aside), and
    /// downloaded now: what can be applied.
    pub(crate) changed: Vec<VaultPath>,
    /// Every file listed but not downloaded now, changed or not.
    pub(crate) not_downloaded: Vec<VaultPath>,
    /// Whether anything under `.mbr/` moved.
    pub(crate) mbr_changed: bool,
}

impl FolderStamp {
    /// List `vault` now. Folders that can't be listed are skipped: their
    /// files keep whatever the last stamp said of them, as removed.
    pub(crate) fn take(vault: &dyn Vault) -> Self {
        let mut budget = MAX_FILES;
        let files = walk(vault, VaultPath::root(), false, &mut budget);
        let mbr = VaultPath::new(MBR_DIR)
            .map(|dir| walk(vault, dir, true, &mut budget))
            .unwrap_or_default();
        if budget == 0 {
            eprintln!(
                "{}: refresh: more than {MAX_FILES} files in the books folder; the rest are not \
                 followed",
                APP.log_prefix
            );
        }
        Self { files, mbr }
    }

    /// What moved from `self` to `now`.
    pub(crate) fn diff(&self, now: &Self) -> FolderDiff {
        let changed = now
            .files
            .iter()
            .filter(|(path, stamp)| !stamp.not_downloaded && self.files.get(*path) != Some(stamp))
            .map(|(path, _)| path.clone())
            .chain(
                self.files
                    .keys()
                    .filter(|path| !now.files.contains_key(*path))
                    .cloned(),
            )
            .collect();
        let not_downloaded = now
            .files
            .iter()
            .filter(|(_, stamp)| stamp.not_downloaded)
            .map(|(path, _)| path.clone())
            .collect();
        FolderDiff {
            changed,
            not_downloaded,
            mbr_changed: self.mbr != now.mbr,
        }
    }
}

/// Every file under `dir`, stamped, at most `budget` of them. Hidden
/// entries are skipped unless `hidden` (`.mbr/` itself is listed whole);
/// symbolic links are not followed, as the watcher does not follow them.
fn walk(
    vault: &dyn Vault,
    dir: VaultPath,
    hidden: bool,
    budget: &mut usize,
) -> BTreeMap<VaultPath, Stamp> {
    let mut files = BTreeMap::new();
    let mut pending = vec![dir];
    while let Some(dir) = pending.pop() {
        if *budget == 0 {
            break;
        }
        let Ok(entries) = vault.list_dir(&dir, Some(*budget)) else {
            continue;
        };
        for entry in entries {
            if !hidden && entry.path.file_name().is_some_and(|n| n.starts_with('.')) {
                continue;
            }
            match entry.kind {
                EntryKind::Dir => pending.push(entry.path),
                EntryKind::File if *budget > 0 => {
                    *budget -= 1;
                    files.insert(entry.path.clone(), Stamp::of(&entry));
                }
                EntryKind::File | EntryKind::Symlink | EntryKind::Other => {}
            }
        }
    }
    files
}

/// [`OpenBooks`]' refresh state: the last stamp, and the lock that keeps
/// two refreshes from applying the same change twice.
#[derive(Default)]
pub(crate) struct RefreshState {
    /// `None` until the first look ([`OpenBooks::open_in`] seeds it).
    stamp: Mutex<Option<FolderStamp>>,
    running: tokio::sync::Mutex<()>,
}

impl RefreshState {
    /// Start from `stamp`: the folder as the books opened over it.
    pub(crate) fn seed(&self, stamp: FolderStamp) {
        *self.stamp.lock().unwrap_or_else(PoisonError::into_inner) = Some(stamp);
    }
}

/// What a refresh did, in the terms the app acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshKind {
    /// Nothing changed.
    Unchanged,
    /// Something changed and was applied: the SPA's `GET /api/events` has
    /// had its `Changed` event; a page showing an MBR frame may reload it.
    Reloaded,
    /// A file the books need is listed but not on the device: its download
    /// was requested and it was not applied. Refresh again shortly.
    Pending,
    /// A changed journal or `ledgeline.toml` no longer reads
    /// ([`Refreshed::problem`]): the books are served as they were.
    Failed,
}

/// The result of [`OpenBooks::refresh`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refreshed {
    pub kind: RefreshKind,
    /// The changed files applied, relative to the books folder.
    pub changed: Vec<String>,
    /// The files the books need that are not on the device (their download
    /// requested), relative to the books folder.
    pub not_downloaded: Vec<String>,
    /// Why the books weren't re-read, for [`RefreshKind::Failed`].
    pub problem: Option<String>,
    /// Whether MBR's index, templates or configuration changed.
    pub mbr_changed: bool,
}

/// The blocking half of a refresh: the folder, then the books.
#[derive(Default)]
struct FilesRefreshed {
    changed: Vec<String>,
    not_downloaded: Vec<String>,
    problem: Option<String>,
    mbr_changed: bool,
}

impl OpenBooks {
    /// Find what changed in the books folder since the last look and apply
    /// it as the desktop watcher would (see the [module docs](self)), then
    /// bring MBR's index up to date. Refreshes run one at a time. Must run
    /// inside the tokio runtime.
    pub(crate) async fn refresh(self: &Arc<Self>) -> Refreshed {
        let _running = self.refresh.running.lock().await;
        let books = Arc::clone(self);
        let files = tokio::task::spawn_blocking(move || books.refresh_files())
            .await
            .unwrap_or_else(|e| FilesRefreshed {
                problem: Some(format!("the refresh failed: {e}")),
                ..FilesRefreshed::default()
            });
        let mbr_changed = match &self.mbr_server {
            MbrServer::Embedded(embedded) => embedded.refresh(files.mbr_changed).await,
            // MBR's own watcher keeps a desktop server current.
            MbrServer::Live(_) => false,
        };
        let kind = if files.problem.is_some() {
            RefreshKind::Failed
        } else if !files.not_downloaded.is_empty() {
            RefreshKind::Pending
        } else if !files.changed.is_empty() || mbr_changed {
            RefreshKind::Reloaded
        } else {
            RefreshKind::Unchanged
        };
        Refreshed {
            kind,
            changed: files.changed,
            not_downloaded: files.not_downloaded,
            problem: files.problem,
            mbr_changed,
        }
    }

    /// The folder's half of [`Self::refresh`], on a blocking thread.
    fn refresh_files(&self) -> FilesRefreshed {
        let now = FolderStamp::take(&*self.vault);
        let mut slot = self
            .refresh
            .stamp
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(before) = slot.replace(now.clone()) else {
            // The first look (books opened by path): nothing to compare.
            return FilesRefreshed::default();
        };
        let diff = before.diff(&now);
        let journal_files = self.session().journal_files();
        let is_journal = |path: &Path| journal_files.iter().any(|f| f == path);
        let settings = VaultPath::new(SETTINGS_FILE).ok();

        // The not-downloaded files the books read; the rest (a PDF, an
        // image) the app never needs here.
        let needed: Vec<VaultPath> = diff
            .not_downloaded
            .iter()
            .filter(|path| {
                let local = self.vault.key(path);
                is_journal(&local)
                    || is_markdown(&local)
                    || is_html(&local)
                    || settings.as_ref() == Some(*path)
                    || self.is_time_file(&local)
            })
            .cloned()
            .collect();
        if !needed.is_empty() {
            self.vault.request_download(&needed);
        }
        let journal_pending = needed.iter().any(|p| is_journal(&self.vault.key(p)));

        let mut changed: Vec<PathBuf> = diff.changed.iter().map(|p| self.vault.key(p)).collect();
        if journal_pending {
            // Re-reading the journal would trip over the missing file: it
            // waits for the download, and the rest is applied now.
            changed.retain(|path| !is_journal(path));
        } else {
            // A journal edit a stat cannot see (same size, same time), and
            // an included file outside the folder: compared by content.
            let by_content = self.session().changed_journal_files();
            changed.extend(by_content.iter().map(|p| self.vault.key(p)));
        }
        changed.sort();
        changed.dedup();
        drop(slot);

        let problem = if changed.is_empty() {
            None
        } else {
            self.apply_reporting(&changed).1
        };
        FilesRefreshed {
            changed: changed.iter().map(|p| self.relative(p)).collect(),
            not_downloaded: needed.iter().map(ToString::to_string).collect(),
            problem,
            mbr_changed: diff.mbr_changed,
        }
    }

    /// `path` relative to the books folder (a file outside it, by its
    /// name), as the change events name files: never a full local path.
    fn relative(&self, path: &Path) -> String {
        match self.vault.vault_path(path) {
            Ok(path) => path.to_string(),
            Err(_) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }
}

/// MBR over embedded storage, without a watcher. See the
/// [module docs](self).
pub(crate) struct EmbeddedMbr {
    current: Arc<ArcSwap<Server>>,
    /// The configuration the current server was built from.
    applied: Mutex<MbrConfig>,
    probe: Option<AvailabilityProbe>,
}

impl EmbeddedMbr {
    /// The first server for `config` (read at the books' root, the
    /// invoicer's overrides applied). Must run inside the tokio runtime:
    /// `Server::init` spawns its scan.
    ///
    /// # Errors
    /// When MBR's server can't start (a template that doesn't parse).
    pub(crate) fn start(
        config: MbrConfig,
        probe: Option<AvailabilityProbe>,
    ) -> Result<Self, String> {
        let server = build(&config, probe)?;
        Ok(Self {
            current: Arc::new(ArcSwap::from_pointee(server)),
            applied: Mutex::new(config),
            probe,
        })
    }

    /// The server answering requests now.
    pub(crate) fn current(&self) -> Arc<Server> {
        self.current.load_full()
    }

    /// A router that hands each request to the current server, as MBR's
    /// `LiveServer::router` does.
    pub(crate) fn router(&self) -> Router {
        let current = Arc::clone(&self.current);
        Router::new().fallback_service(tower::service_fn(move |request: axum::extract::Request| {
            // One atomic load; the router is an `Arc` inside.
            let router = current.load().router.clone();
            tower::ServiceExt::oneshot(router, request)
        }))
    }

    /// Bring the index up to date (after the first scan), and act on a
    /// change under `.mbr/`. Whether anything MBR serves changed.
    async fn refresh(&self, mbr_changed: bool) -> bool {
        let server = self.current();
        let repo = Arc::clone(server.repo());
        // MBR's refresh compares against the stamps its scan records: a diff
        // during the first scan would report every file not yet scanned.
        repo.wait_for_scan().await;
        repo.wait_for_media().await;
        let mut changed = !server.refresh().await.is_empty();
        if mbr_changed {
            changed |= self.reconfigure(&server).await;
        }
        changed
    }

    /// `.mbr/` changed: the same settings reload the templates in place;
    /// other settings rebuild the server (a fresh scan). A configuration
    /// that doesn't read keeps the server as it is, logged.
    async fn reconfigure(&self, server: &Server) -> bool {
        let root = server.repo().vault().root().to_path_buf();
        let read = tokio::task::spawn_blocking(move || mbr_config(&root))
            .await
            .map_err(|e| e.to_string())
            .and_then(|read| read.map_err(|e| e.to_string()));
        let config = match read {
            Ok(config) => config,
            Err(error) => {
                eprintln!("{}: MBR configuration not applied: {error}", APP.log_prefix);
                return false;
            }
        };
        let same =
            config.same_settings(&self.applied.lock().unwrap_or_else(PoisonError::into_inner));
        if same {
            return server.reload_templates();
        }
        match build(&config, self.probe) {
            Ok(next) => {
                self.current.store(Arc::new(next));
                *self.applied.lock().unwrap_or_else(PoisonError::into_inner) = config;
                true
            }
            Err(error) => {
                eprintln!("{}: MBR not rebuilt: {error}", APP.log_prefix);
                false
            }
        }
    }
}

/// A server for `config` over its root, read through MBR's own vault on
/// `std::fs` (V11), with `probe` classifying not-downloaded files.
fn build(config: &MbrConfig, probe: Option<AvailabilityProbe>) -> Result<Server, String> {
    let vault = mbr_core::vault::LocalVault::new(&config.root_dir);
    let vault = match probe {
        Some(probe) => vault.with_availability_probe(probe),
        None => vault,
    };
    let server_config = ServerConfig {
        embedded: Some(EmbeddedStorage {
            vault: Arc::new(vault),
            snapshot: None,
        }),
        ..ServerConfig::from(config)
    };
    Server::init(server_config).map_err(|e| format!("starting MBR: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::vault::MemVault;

    fn vp(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    #[test]
    fn a_stamp_lists_what_the_watcher_would_see() {
        let vault = MemVault::new()
            .with_file("books.journal", "x")
            .with_file("invoices/105.md", "y")
            .with_file(".git/index", "z")
            .with_file("invoices/.105.md.swp", "w")
            .with_file(".mbr/config.toml", "v");
        let stamp = FolderStamp::take(&vault);
        let files: Vec<&str> = stamp.files.keys().map(VaultPath::as_str).collect();
        assert_eq!(files, vec!["books.journal", "invoices/105.md"]);
        let mbr: Vec<&str> = stamp.mbr.keys().map(VaultPath::as_str).collect();
        assert_eq!(mbr, vec![".mbr/config.toml"]);
    }

    #[test]
    fn the_diff_is_what_moved_and_skips_what_is_not_downloaded() {
        let vault = MemVault::new()
            .with_file("books.journal", "x")
            .with_file("invoices/105.md", "y")
            .with_file("invoices/106.md", "y");
        let before = FolderStamp::take(&vault);
        assert_eq!(before.diff(&before), FolderDiff::default(), "nothing moved");

        vault
            .write_atomic(&vp("invoices/105.md"), b"longer")
            .unwrap();
        vault.remove_file(&vp("invoices/106.md")).unwrap();
        vault.write_atomic(&vp("invoices/107.md"), b"new").unwrap();
        vault.set_availability("books.journal", Availability::NotDownloaded);
        let now = FolderStamp::take(&vault);
        let diff = before.diff(&now);
        assert_eq!(
            diff.changed,
            vec![
                vp("invoices/105.md"),
                vp("invoices/107.md"),
                vp("invoices/106.md")
            ]
        );
        assert_eq!(diff.not_downloaded, vec![vp("books.journal")]);
        assert!(!diff.mbr_changed);

        // Downloaded since: a change, applied by the next refresh.
        vault.set_availability("books.journal", Availability::Local);
        let later = FolderStamp::take(&vault);
        assert_eq!(now.diff(&later).changed, vec![vp("books.journal")]);

        vault.create_dir_all(&vp(".mbr")).unwrap();
        vault
            .write_atomic(&vp(".mbr/config.toml"), b"theme = 'x'")
            .unwrap();
        let configured = FolderStamp::take(&vault);
        let diff = later.diff(&configured);
        assert!(diff.mbr_changed);
        assert!(diff.changed.is_empty(), "hidden: not the books' change");
    }
}
