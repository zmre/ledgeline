//! `snapshots: auto` (plan 57 §5): the app writes a report's snapshots on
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
//!   window ends (with the data as it is then).
//! - **How.** Exactly as **Refresh snapshots** does ([`embed_blocks`]): every
//!   block run, only changed regions rewritten, nothing written when the
//!   results are the same (and then the window doesn't start), the report
//!   replaced only if it is still the revision read. Snapshots go only where
//!   [`reporter_core::ReportRoot::may_write`] allows: never outside the
//!   folder, never through a link out of it.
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
    busy: HashSet<VaultPath>,
}

/// What to do about a report whose data changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Write now.
    Now,
    /// Write when the window ends, after this long.
    Later(Duration),
    /// A write is already queued or running; it will see this change.
    Queued,
}

impl AutoSnapshots {
    /// Decide for `path` at `now`, and mark it busy unless it already was.
    pub(crate) fn claim(&self, path: &VaultPath, now: Instant, interval: Duration) -> Decision {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.busy.contains(path) {
            return Decision::Queued;
        }
        state.busy.insert(path.clone());
        match state.last.get(path) {
            Some(last) if now.duration_since(*last) < interval => {
                Decision::Later(interval - now.duration_since(*last))
            }
            _ => Decision::Now,
        }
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
        .flat_map(|p| [p.clone(), super::watch::real_path(p)])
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
                    || changed_real.contains(&super::watch::real_path(&file))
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
        let delay = match folder.auto_snapshots().claim(&path, now, AUTO_INTERVAL) {
            Decision::Queued => continue,
            Decision::Now => Duration::ZERO,
            Decision::Later(wait) => wait,
        };
        let weak = Arc::downgrade(folder);
        let ctx = ctx.clone();
        runtime.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let _ = tokio::task::spawn_blocking(move || write_now(&weak, &ctx, &path)).await;
        });
    }
}

/// The write itself, if the folder is still open and the report still
/// wants it.
fn write_now(folder: &Weak<OpenFolder>, ctx: &AutoContext, path: &VaultPath) {
    let Some(folder) = folder.upgrade() else {
        return;
    };
    let prefs = (ctx.prefs)();
    let still_auto = store::open(folder.report_root(), path)
        .is_ok_and(|opened| is_auto(&opened.text, prefs.mode.as_deref()));
    let mut wrote_at = None;
    if still_auto {
        let mut saved = Saved::default();
        match embed_blocks(&folder, &ctx.engines, path, None, prefs.images, &mut saved) {
            Ok(true) => {
                wrote_at = Some(Instant::now());
                eprintln!("{}: snapshots updated in {path}", APP.log_prefix);
            }
            Ok(false) => {}
            Err(why) => eprintln!("{}: {path}: snapshots not updated: {why}", APP.log_prefix),
        }
    }
    folder.auto_snapshots().release(path, wrote_at);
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
        // A second change while the first write runs rides along with it.
        assert_eq!(auto.claim(&a, start, window), Decision::Queued);
        auto.release(&a, Some(start));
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
