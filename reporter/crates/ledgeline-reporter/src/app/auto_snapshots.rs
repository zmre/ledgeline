//! `snapshots: auto`: the app writes a report's snapshots on
//! its own when the data behind it changes, not only when a block is saved.
//!
//! - **What triggers it.** A settled burst from the watcher ([`super::watch`])
//!   that changed a file one of the report's journals reads (the journal or
//!   anything it includes), an args file or a template. A report's own
//!   markdown changing never does, so the app's own snapshot writes can't
//!   start another.
//! - **Which reports.** Those whose frontmatter says `snapshots: auto`, or
//!   that say nothing while the global `reporter.snapshots` pref is `auto`.
//! - **How often.** At most once per [`AUTO_INTERVAL`] per report. A change
//!   inside the window is not dropped: one write is queued for when the
//!   window ends (with the data as it is then). So is one for a change that
//!   lands while a write runs, since that write may have read its data.
//! - **How.** Exactly as **Refresh snapshots** does ([`embed_blocks`]): every
//!   block run, only changed regions rewritten, nothing written when the
//!   results are the same (and then the window doesn't start), the report
//!   replaced only if it is still the revision read. Snapshots go only where
//!   [`reporter_core::ReportRoot::may_write`] allows: never outside the
//!   folder, never through a link out of it.
//! - **Not for data from outside the folder.** A report whose journals read
//!   a file outside the folder ([`reporter_core::Inputs::outside_files`]) is
//!   skipped, and the skip logged: an automatic write would copy that data
//!   into the folder (often a shared repository) without anyone asking.
//!   **Refresh snapshots** still writes it, because then someone asked.
//!
//! The state is the open folder's and memory only: reopening a folder (or
//! the app) starts every report's window afresh.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use ledgeline_core::vault::VaultPath;
use reporter_core::Report;
use reporter_core::edit::store::{self, Saved};
use reporter_core::report::SnapshotMode;

use super::APP;
use super::blocks::Engines;
use super::editor::{SnapshotPrefs, embed_blocks};
use super::folder::OpenFolder;

/// The least time between two automatic snapshot writes to one report.
pub(crate) const AUTO_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// What the watcher needs to write snapshots: the engines, and the UI
/// prefs as they are when a write runs.
#[derive(Clone)]
pub(crate) struct AutoContext {
    pub engines: Arc<Engines>,
    pub prefs: Arc<dyn Fn() -> SnapshotPrefs + Send + Sync>,
}

/// One folder's throttle: when each report was last written automatically,
/// and which have a write queued or running.
#[derive(Debug, Default)]
pub(crate) struct AutoSnapshots {
    state: Mutex<Throttle>,
}

#[derive(Debug, Default)]
struct Throttle {
    last: HashMap<VaultPath, Instant>,
    busy: HashMap<VaultPath, Busy>,
    /// Changed again while their write ran: they need another.
    missed: HashSet<VaultPath>,
}

/// Where a claimed write is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Busy {
    /// Not started: it reads the data as it is when it does.
    Waiting,
    /// Running: it may have read its data already.
    Running,
}

/// What to do about a report whose data changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Write now.
    Now,
    /// Write when the window ends, after this long.
    Later(Duration),
    /// A write is already queued, and will see this change, or is running,
    /// and another follows it ([`AutoSnapshots::reclaim`]).
    Queued,
}

impl Decision {
    /// How long until the write this decision asks for; `None` when it asks
    /// for none.
    fn delay(self) -> Option<Duration> {
        match self {
            Self::Now => Some(Duration::ZERO),
            Self::Later(wait) => Some(wait),
            Self::Queued => None,
        }
    }
}

impl AutoSnapshots {
    /// Decide for `path` at `now`, and mark it busy unless it already was.
    pub(crate) fn claim(&self, path: &VaultPath, now: Instant, interval: Duration) -> Decision {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match state.busy.get(path) {
            Some(Busy::Waiting) => return Decision::Queued,
            Some(Busy::Running) => {
                state.missed.insert(path.clone());
                return Decision::Queued;
            }
            None => state.busy.insert(path.clone(), Busy::Waiting),
        };
        match state.last.get(path) {
            Some(last) if now.duration_since(*last) < interval => {
                Decision::Later(interval - now.duration_since(*last))
            }
            _ => Decision::Now,
        }
    }

    /// The claimed write of `path` starts reading its data.
    fn start(&self, path: &VaultPath) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.busy.insert(path.clone(), Busy::Running);
    }

    /// [`Self::claim`] for a report that changed while the write just
    /// released was running: when to write it again, or `None` when it
    /// didn't change (or someone else claimed it since).
    fn reclaim(&self, path: &VaultPath, now: Instant, interval: Duration) -> Option<Duration> {
        let missed = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .missed
            .remove(path);
        if !missed {
            return None;
        }
        self.claim(path, now, interval).delay()
    }

    /// Whether a write of `path` is queued or running. Unlike [`Self::claim`],
    /// asking changes nothing.
    #[cfg(all(test, feature = "server"))]
    pub(crate) fn is_busy(&self, path: &VaultPath) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.busy.contains_key(path)
    }

    /// A claimed write is over; `wrote_at` when it changed the report (the
    /// window starts then).
    pub(crate) fn release(&self, path: &VaultPath, wrote_at: Option<Instant>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.busy.remove(path);
        if let Some(at) = wrote_at {
            state.last.insert(path.clone(), at);
        }
    }
}

/// Whether the report `text` keeps its snapshots up to date on its own:
/// its `snapshots:`, else the pref.
pub(crate) fn is_auto(text: &str, pref: Option<&str>) -> bool {
    match Report::parse(text).frontmatter.snapshots {
        Some(mode) => mode == SnapshotMode::Auto,
        None => pref == Some("auto"),
    }
}

/// The folder's `snapshots: auto` reports whose data `changed` touched
/// (absolute paths, as the watcher has them).
pub(crate) fn affected(
    folder: &OpenFolder,
    changed: &[PathBuf],
    pref: Option<&str>,
) -> Vec<VaultPath> {
    let root = folder.report_root();
    let vault = root.vault();
    let inside = |p: &PathBuf| p.strip_prefix(folder.root()).is_ok();
    // Args files and templates are read by blocks, not journals.
    let block_files = changed
        .iter()
        .any(|p| inside(p) && p.extension().is_some_and(|e| e == "args" || e == "html"));
    let data_changed = changed.iter().any(|p| {
        !p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
    });
    if !data_changed {
        return Vec::new();
    }
    // Compared by real path: a journal read through a symlink changes at
    // its target, which is the path the watcher reports.
    let changed_real: std::collections::BTreeSet<PathBuf> = changed
        .iter()
        .flat_map(|p| [p.clone(), super::folder::real_path(p)])
        .collect();
    let (paths, _) = root.report_paths();
    let mut out = Vec::new();
    for path in paths {
        let Ok(text) = store::open(root, &path).map(|opened| opened.text) else {
            continue;
        };
        if !is_auto(&text, pref) || root.may_write(&path).is_err() {
            continue;
        }
        if block_files {
            out.push(path);
            continue;
        }
        let report = Report::parse(&text);
        let Ok(journals) = root.resolve_journals(&path, &report.frontmatter) else {
            continue;
        };
        let Ok(inputs) = folder.inputs(&journals.paths) else {
            continue;
        };
        let reads_changed = inputs
            .sources()
            .iter()
            .filter_map(|source| vault.local_path(&source.path))
            .any(|file| {
                changed_real.contains(&file)
                    || changed_real.contains(&super::folder::real_path(&file))
            });
        if reads_changed {
            out.push(path);
        }
    }
    out
}

/// React to a settled burst: queue an automatic write for each affected
/// report. Runs on the watcher's thread; the work goes to the runtime.
pub(crate) fn after_change(
    runtime: &tokio::runtime::Handle,
    folder: &Arc<OpenFolder>,
    ctx: &AutoContext,
    changed: &[PathBuf],
) {
    let prefs = (ctx.prefs)();
    let mode = prefs.mode.clone();
    let reports = affected(folder, changed, mode.as_deref());
    let now = Instant::now();
    for path in reports {
        let claimed = folder.auto_snapshots().claim(&path, now, AUTO_INTERVAL);
        if let Some(delay) = claimed.delay() {
            runtime.spawn(write_when_due(
                Arc::downgrade(folder),
                ctx.clone(),
                path,
                delay,
            ));
        }
    }
}

/// Write `path` (claimed) after `delay`, and again for as long as its data
/// changes while a write runs.
async fn write_when_due(
    folder: Weak<OpenFolder>,
    ctx: AutoContext,
    path: VaultPath,
    mut delay: Duration,
) {
    loop {
        // Released however the write ends: a panic in it (or a cancelled
        // task) must not leave the report busy, and never written, again.
        let claim = Claim::new(folder.clone(), path.clone());
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let ctx = ctx.clone();
        let weak = folder.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut claim = claim;
            if let Some(folder) = weak.upgrade() {
                folder.auto_snapshots().start(&claim.path);
            }
            claim.wrote_at = write_now(&weak, &ctx, &claim.path);
        });
        if let Err(error) = task.await {
            eprintln!("{}: automatic snapshots failed: {error}", APP.log_prefix);
        }
        let again = folder.upgrade().and_then(|folder| {
            folder
                .auto_snapshots()
                .reclaim(&path, Instant::now(), AUTO_INTERVAL)
        });
        match again {
            Some(wait) => delay = wait,
            None => return,
        }
    }
}

/// A report's claim on the throttle ([`AutoSnapshots::claim`]), released
/// when dropped, with `wrote_at` when the write changed the report.
struct Claim {
    folder: Weak<OpenFolder>,
    path: VaultPath,
    wrote_at: Option<Instant>,
}

impl Claim {
    fn new(folder: Weak<OpenFolder>, path: VaultPath) -> Self {
        Self {
            folder,
            path,
            wrote_at: None,
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(folder) = self.folder.upgrade() {
            folder.auto_snapshots().release(&self.path, self.wrote_at);
        }
    }
}

/// The files outside the folder `path`'s journals read (their spellings
/// from it); empty when there are none, or when the journals can't be
/// pre-flighted (the write then fails, and says why, as it would anyway).
fn outside_inputs(folder: &OpenFolder, path: &VaultPath, text: &str) -> Vec<String> {
    let root = folder.report_root();
    let report = Report::parse(text);
    root.resolve_journals(path, &report.frontmatter)
        .ok()
        .and_then(|journals| folder.inputs(&journals.paths).ok())
        .map(|inputs| inputs.outside_files().to_vec())
        .unwrap_or_default()
}

/// The write itself, if the folder is still open and the report still
/// wants it; when it changed the report.
fn write_now(folder: &Weak<OpenFolder>, ctx: &AutoContext, path: &VaultPath) -> Option<Instant> {
    let folder = folder.upgrade()?;
    let prefs = (ctx.prefs)();
    let text = store::open(folder.report_root(), path)
        .ok()
        .map(|opened| opened.text)
        .filter(|text| is_auto(text, prefs.mode.as_deref()))?;
    let outside = outside_inputs(&folder, path, &text);
    if !outside.is_empty() {
        eprintln!(
            "{}: {path}: snapshots not updated automatically: the report reads {} from outside \
             the folder ({}); use Refresh snapshots to write them",
            APP.log_prefix,
            if outside.len() == 1 {
                "a file"
            } else {
                "files"
            },
            outside.join(", ")
        );
        return None;
    }
    let mut saved = Saved::default();
    match embed_blocks(&folder, &ctx.engines, path, None, prefs.images, &mut saved) {
        Ok(true) => {
            eprintln!("{}: snapshots updated in {path}", APP.log_prefix);
            Some(Instant::now())
        }
        Ok(false) => None,
        Err(why) => {
            eprintln!("{}: {path}: snapshots not updated: {why}", APP.log_prefix);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(p: &str) -> VaultPath {
        VaultPath::new(p).expect("a path")
    }

    #[test]
    fn the_throttle_writes_once_per_window_and_queues_one_more() {
        let auto = AutoSnapshots::default();
        let start = Instant::now();
        let a = vp("reports/a.md");
        let window = Duration::from_secs(600);
        assert_eq!(auto.claim(&a, start, window), Decision::Now);
        // A second change before the first write starts rides along with it.
        assert_eq!(auto.claim(&a, start, window), Decision::Queued);
        auto.start(&a);
        auto.release(&a, Some(start));
        assert_eq!(auto.reclaim(&a, start, window), None);
        // Inside the window: one write queued for its end.
        let later = start + Duration::from_secs(60);
        assert_eq!(
            auto.claim(&a, later, window),
            Decision::Later(Duration::from_secs(540))
        );
        assert_eq!(auto.claim(&a, later, window), Decision::Queued);
        auto.release(&a, None);
        // Another report has its own window.
        assert_eq!(auto.claim(&vp("b.md"), later, window), Decision::Now);
        // A write that changed nothing doesn't restart the window.
        let after = start + window + Duration::from_secs(1);
        assert_eq!(auto.claim(&a, after, window), Decision::Now);
        auto.release(&a, None);
        assert_eq!(auto.claim(&a, after, window), Decision::Now);
        // One that changes while its write runs is written again, once, when
        // the window that write started ends.
        auto.start(&a);
        assert_eq!(auto.claim(&a, after, window), Decision::Queued);
        assert_eq!(auto.claim(&a, after, window), Decision::Queued);
        auto.release(&a, Some(after));
        assert_eq!(auto.reclaim(&a, after, window), Some(window));
        auto.start(&a);
        auto.release(&a, None);
        assert_eq!(auto.reclaim(&a, after, window), None);
    }

    /// The `outside` fixture (`books/` reading `shared/`), copied, with
    /// `reports/garden.md` (whose journal is outside) on `snapshots: auto`,
    /// and an inside-only `reports/inside.md` beside it; the folder opened.
    fn outside_books() -> (tempfile::TempDir, Arc<OpenFolder>) {
        fn copy(src: &std::path::Path, dest: &std::path::Path) {
            std::fs::create_dir_all(dest).expect("mkdir");
            for entry in std::fs::read_dir(src).expect("read_dir") {
                let entry = entry.expect("entry");
                let to = dest.join(entry.file_name());
                if entry.file_type().expect("type").is_dir() {
                    copy(&entry.path(), &to);
                } else {
                    std::fs::copy(entry.path(), &to).expect("copy");
                }
            }
        }
        let dir = tempfile::tempdir().expect("tempdir");
        copy(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/outside"),
            dir.path(),
        );
        let books = dir.path().join("books");
        let garden = books.join("reports/garden.md");
        let text = std::fs::read_to_string(&garden).expect("garden");
        std::fs::write(
            &garden,
            text.replace("type: report\n", "type: report\nsnapshots: auto\n"),
        )
        .expect("write");
        std::fs::write(
            books.join("inside.journal"),
            "2026-11-03 Market\n    expenses:food  $20.00\n    assets:cash\n",
        )
        .expect("journal");
        std::fs::write(
            books.join("reports/inside.md"),
            "---\ntype: report\nsnapshots: auto\njournal: ../inside.journal\n---\n\n\
             ```ledgeline-report\nbal expenses\n```\n",
        )
        .expect("report");
        let target = super::super::folder::Target::of(&books).expect("target");
        let theme = Arc::new(std::sync::RwLock::new("default".to_string()));
        let folder = Arc::new(OpenFolder::open(&target, false, theme, None).expect("opens"));
        (dir, folder)
    }

    fn context() -> AutoContext {
        AutoContext {
            engines: Arc::new(Engines::default()),
            prefs: Arc::new(|| SnapshotPrefs {
                mode: None,
                images: None,
            }),
        }
    }

    // Security finding 3a: `snapshots: auto` never copies data read from
    // outside the folder into it; Refresh snapshots (asked for) still can.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_auto_report_reading_outside_the_folder_is_not_written() {
        let (_dir, folder) = outside_books();
        let garden = vp("reports/garden.md");
        let text = store::open(folder.report_root(), &garden)
            .expect("open")
            .text;
        assert!(
            !outside_inputs(&folder, &garden, &text).is_empty(),
            "garden reads outside the folder"
        );
        let inside = vp("reports/inside.md");
        let inside_text = store::open(folder.report_root(), &inside)
            .expect("open")
            .text;
        assert!(outside_inputs(&folder, &inside, &inside_text).is_empty());
        let weak = Arc::downgrade(&folder);
        assert_eq!(write_now(&weak, &context(), &garden), None);
        let after = store::open(folder.report_root(), &garden)
            .expect("open")
            .text;
        assert_eq!(after, text, "nothing written");
        // The control (needs hledger): the inside report is written.
        if std::env::var("LEDGELINE_HLEDGER").is_ok_and(|v| !v.is_empty()) {
            assert!(write_now(&weak, &context(), &inside).is_some());
            let written = store::open(folder.report_root(), &inside)
                .expect("open")
                .text;
            assert!(written.contains("ledgeline-report:begin"), "{written}");
        }
    }

    // Code review 24: a write that panics still releases its claim, so the
    // report isn't marked busy (and never written again) for good.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_panicking_write_releases_the_report() {
        let (_dir, folder) = outside_books();
        let path = vp("reports/inside.md");
        let now = Instant::now();
        assert_eq!(
            folder.auto_snapshots().claim(&path, now, AUTO_INTERVAL),
            Decision::Now
        );
        let claim = Claim::new(Arc::downgrade(&folder), path.clone());
        let task = tokio::task::spawn_blocking(move || {
            let _claim = claim;
            panic!("a write that panics");
        });
        assert!(task.await.is_err());
        assert_eq!(
            folder.auto_snapshots().claim(&path, now, AUTO_INTERVAL),
            Decision::Now,
            "released, not Queued forever"
        );
    }

    // A change that lands while a write runs, after it has read the journals,
    // is written by another one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_during_a_write_is_written_after_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (_dir, folder) = outside_books();
        let path = vp("reports/inside.md");
        let journal = folder.root().join("inside.journal");
        let snapshot =
            |folder: &OpenFolder| store::open(folder.report_root(), &path).expect("open").text;
        assert!(write_now(&Arc::downgrade(&folder), &context(), &path).is_some());
        assert!(snapshot(&folder).contains("20.00"));

        let runtime = tokio::runtime::Handle::current();
        let asked = Arc::new(AtomicUsize::new(0));
        let ctx = AutoContext {
            engines: Arc::new(Engines::default()),
            prefs: {
                let (weak, journal) = (Arc::downgrade(&folder), journal.clone());
                let runtime = runtime.clone();
                Arc::new(move || {
                    let folder = weak.upgrade().expect("open");
                    // 0: the first change; 1: its write, with the journals
                    // already pre-flighted, while a second change lands;
                    // 2: that write finds the pre-flights forgotten.
                    match asked.fetch_add(1, Ordering::SeqCst) {
                        1 => {
                            let text = std::fs::read_to_string(&journal).expect("read");
                            std::fs::write(&journal, text.replace("20.00", "35.00"))
                                .expect("write");
                            after_change(
                                &runtime,
                                &folder,
                                &context(),
                                std::slice::from_ref(&journal),
                            );
                        }
                        2 => folder.forget_inputs(),
                        _ => {}
                    }
                    SnapshotPrefs::default()
                })
            },
        };
        after_change(&runtime, &folder, &ctx, std::slice::from_ref(&journal));
        for _ in 0..100 {
            if snapshot(&folder).contains("35.00") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the second change was never written");
    }

    #[test]
    fn auto_is_the_frontmatter_else_the_pref() {
        let auto = "---\ntype: report\nsnapshots: auto\n---\n";
        let on_save = "---\ntype: report\nsnapshots: on-save\n---\n";
        let none = "---\ntype: report\n---\n";
        assert!(is_auto(auto, None));
        assert!(is_auto(auto, Some("off")));
        assert!(!is_auto(on_save, Some("auto")));
        assert!(is_auto(none, Some("auto")));
        assert!(!is_auto(none, Some("on-save")));
        assert!(!is_auto(none, None));
    }
}
