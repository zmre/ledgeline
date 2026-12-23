//! MBR's vault in Reporter: MBR's own
//! `LocalVault` over the folder, with two changes to what MBR reads from a
//! report, and no writes to markdown at all.
//!
//! - **Snapshots are stripped.** A report's snapshot regions are Reporter's
//!   output for other viewers; in the app the widget renders the blocks live,
//!   so MBR reads the report without them ([`reporter_core::strip_snapshots`]).
//! - **The view the user picked** (document, dashboard, slides; in memory,
//!   [`Views`]) is applied to the frontmatter MBR reads: `grid-template` and
//!   `style: slides` are what MBR lays a page out by. The file is never
//!   touched.
//! - **MBR never writes markdown.** It would write back the stripped text and
//!   lose the snapshots, so `write_atomic`, `rename` and `remove_file` on a
//!   `.md` file are refused (MBR's editing and tasks are off too).
//!
//! Only `type: report` notes are changed; every other file reads as it is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use mbr_core::vault::{Availability, Entry, LocalVault, Mount, Vault, VaultError, VaultPath};
use reporter_core::report::frontmatter::{Frontmatter, locate};
use serde::{Deserialize, Serialize};

use super::storage::Storage;

/// The most a report may be for the rewrite (MBR reads bigger files as they
/// are).
const MAX_REWRITE_BYTES: usize = 4 << 20;

/// The grid a dashboard gets when its report names none: two columns.
pub(crate) const DEFAULT_DASHBOARD_GRID: &str = "none / repeat(2, minmax(0, 1fr))";

/// How a report is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum View {
    /// Sections stacked.
    Document,
    /// A CSS grid (`grid-template`).
    Dashboard,
    /// Reveal slides (`style: slides`).
    Slides,
}

impl View {
    /// The view a report's frontmatter picks: `grid-template` → dashboard,
    /// `style: slides` → slides, else document.
    pub(crate) fn default_of(frontmatter: &Frontmatter) -> Self {
        if frontmatter
            .style
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("slides"))
        {
            Self::Slides
        } else if frontmatter.grid_template.is_some() {
            Self::Dashboard
        } else {
            Self::Document
        }
    }
}

/// The views picked in the app, by report path (`reports/health.md`):
/// memory only, shared by the API (which sets them) and the vault (which
/// applies them). A PDF export prints in the document view without touching
/// the user's pick: it holds a print pin ([`Views::printing`]) that only the
/// vault sees, so the app's view and a change the user makes meanwhile stay
/// as they are.
#[derive(Debug, Default)]
pub(crate) struct Views {
    picked: RwLock<HashMap<String, View>>,
    /// Exports in progress, by path: the view each prints in, and how many.
    printing: RwLock<HashMap<String, (View, usize)>>,
}

impl Views {
    /// The view picked for `path`, if one was (never a print's).
    pub(crate) fn get(&self, path: &str) -> Option<View> {
        self.picked
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
            .copied()
    }

    /// Pick `view` for `path` (`None`: back to the report's own).
    pub(crate) fn set(&self, path: &str, view: Option<View>) {
        let mut views = self.picked.write().unwrap_or_else(PoisonError::into_inner);
        match view {
            Some(view) => views.insert(path.to_string(), view),
            None => views.remove(path),
        };
    }

    /// The view MBR reads `path` in: a print's while one is running, else
    /// the user's pick.
    pub(crate) fn shown(&self, path: &str) -> Option<View> {
        let printing = self
            .printing
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
            .map(|(view, _)| *view);
        printing.or_else(|| self.get(path))
    }

    /// Print `path` in `view` until the guard drops.
    pub(crate) fn printing(self: &Arc<Self>, path: &str, view: View) -> PrintPin {
        let mut printing = self
            .printing
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = printing.entry(path.to_string()).or_insert((view, 0));
        entry.0 = view;
        entry.1 += 1;
        PrintPin {
            views: Arc::clone(self),
            path: path.to_string(),
        }
    }
}

/// A print's hold on a report's view ([`Views::printing`]); released on drop.
#[derive(Debug)]
pub(crate) struct PrintPin {
    views: Arc<Views>,
    path: String,
}

impl Drop for PrintPin {
    fn drop(&mut self) {
        let mut printing = self
            .views
            .printing
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = printing.get_mut(&self.path) {
            entry.1 -= 1;
            if entry.1 == 0 {
                printing.remove(&self.path);
            }
        }
    }
}

/// MBR's vault over a Reporter folder. See the module docs.
#[derive(Debug)]
pub(crate) struct StripVault {
    local: LocalVault,
    views: Arc<Views>,
    /// Where requests for files not on the device go ([`Storage::downloads`]).
    downloads: Option<Arc<dyn ledgeline_core::vault::Vault>>,
}

impl StripVault {
    pub(crate) fn new(storage: &Storage, views: Arc<Views>) -> Self {
        Self {
            local: storage.mbr(),
            views,
            downloads: storage.downloads(),
        }
    }

    /// Refuse to read a file that isn't on the device, and ask for it: MBR
    /// scans on threads of its own, where the read would wait for the
    /// download and hold up every page.
    fn require_local(&self, path: &VaultPath) -> Result<(), VaultError> {
        if self.downloads.is_some() && self.availability(path) == Availability::NotDownloaded {
            self.request_download(std::slice::from_ref(path));
            return Err(VaultError::NotDownloaded {
                path: path.to_string(),
            });
        }
        Ok(())
    }

    /// `bytes` of the file at `path` as MBR should see them.
    fn shown(&self, path: &VaultPath, bytes: Vec<u8>) -> Vec<u8> {
        if !is_markdown(path.as_str()) || bytes.len() > MAX_REWRITE_BYTES {
            return bytes;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return bytes;
        };
        match rewrite(text, self.views.shown(path.as_str())) {
            Some(text) => text.into_bytes(),
            None => bytes,
        }
    }

    /// Refuse a write to markdown (see the module docs).
    fn writable(path: &VaultPath) -> Result<(), VaultError> {
        if is_markdown(path.as_str()) {
            Err(VaultError::ReadOnly {
                path: path.to_string(),
            })
        } else {
            Ok(())
        }
    }
}

/// `text` as MBR should read it when it is a report: snapshots stripped,
/// `view` applied. `None` when it is not a report, or nothing changes.
pub(crate) fn rewrite(text: &str, view: Option<View>) -> Option<String> {
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    if !frontmatter.is_report() {
        return None;
    }
    let stripped = reporter_core::strip_snapshots(text);
    let viewed = match view {
        Some(view) if view != View::default_of(&frontmatter) => {
            with_view(&stripped, view).unwrap_or_else(|| stripped.to_string())
        }
        _ => stripped.to_string(),
    };
    (viewed != text).then_some(viewed)
}

/// `text` (a report) with its frontmatter changed to show `view`: the
/// layout keys removed, then the one the view needs added before the closing
/// marker. `None` when the frontmatter's lines can't be matched to its keys
/// (an unusual layout: shown as written rather than guessed at).
fn with_view(text: &str, view: View) -> Option<String> {
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    let located = locate(text)?;
    if frontmatter.entries.is_empty() {
        return None;
    }
    let dropped: Vec<_> = frontmatter
        .entries
        .iter()
        .filter(|e| matches!(e.key.as_str(), "grid-template" | "grid-gap" | "style"))
        .map(|e| e.span.clone())
        .collect();
    let line_end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let added = match view {
        View::Document => String::new(),
        View::Dashboard => {
            let grid = frontmatter
                .grid_template
                .clone()
                .unwrap_or_else(|| DEFAULT_DASHBOARD_GRID.to_string());
            let gap = frontmatter
                .entries
                .iter()
                .find(|e| e.key == "grid-gap")
                .map(|e| text[e.span.clone()].to_string())
                .unwrap_or_default();
            format!("grid-template: {}{line_end}{gap}", yaml_quote(&grid))
        }
        View::Slides => format!("style: slides{line_end}"),
    };
    let mut out = String::with_capacity(text.len() + added.len());
    let mut at = 0;
    for span in &dropped {
        out.push_str(&text[at..span.start]);
        at = span.end;
    }
    // The closing marker line starts where the YAML content ends.
    let close = located.content.end;
    if at > close {
        return None;
    }
    out.push_str(&text[at..close]);
    if !out.ends_with('\n') && !added.is_empty() && close > located.content.start {
        out.push_str(line_end);
    }
    out.push_str(&added);
    out.push_str(&text[close..]);
    Some(out)
}

/// A YAML single-quoted scalar.
fn yaml_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Whether `path` is markdown (MBR's default extensions).
pub(crate) fn is_markdown(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

impl Vault for StripVault {
    fn root(&self) -> &Path {
        self.local.root()
    }

    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.local.stat(path)
    }

    fn list_dir(&self, dir: &VaultPath) -> Result<Vec<Entry>, VaultError> {
        self.local.list_dir(dir)
    }

    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.local.canonicalize(path)
    }

    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        self.require_local(path)?;
        let bytes = self.local.read(path)?;
        Ok(self.shown(path, bytes))
    }

    fn read_prefix(&self, path: &VaultPath, max_len: usize) -> Result<Vec<u8>, VaultError> {
        if !is_markdown(path.as_str()) {
            self.require_local(path)?;
            return self.local.read_prefix(path, max_len);
        }
        let mut bytes = self.read(path)?;
        bytes.truncate(max_len);
        Ok(bytes)
    }

    fn read_range(&self, path: &VaultPath, offset: u64, len: usize) -> Result<Vec<u8>, VaultError> {
        if !is_markdown(path.as_str()) {
            self.require_local(path)?;
            return self.local.read_range(path, offset, len);
        }
        let bytes = self.read(path)?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        let end = start.saturating_add(len).min(bytes.len());
        Ok(bytes[start..end].to_vec())
    }

    fn availability(&self, path: &VaultPath) -> Availability {
        self.local.availability(path)
    }

    fn request_download(&self, paths: &[VaultPath]) {
        if let Some(downloads) = &self.downloads {
            let paths: Vec<_> = paths
                .iter()
                .filter_map(|path| ledgeline_core::vault::VaultPath::new(path.as_str()).ok())
                .collect();
            downloads.request_download(&paths);
        }
    }

    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<(), VaultError> {
        Self::writable(path)?;
        self.local.write_atomic(path, bytes)
    }

    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.local.create_dir_all(path)
    }

    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        Self::writable(path)?;
        self.local.remove_file(path)
    }

    fn rename(&self, from: &VaultPath, to: &VaultPath) -> Result<(), VaultError> {
        Self::writable(from)?;
        Self::writable(to)?;
        self.local.rename(from, to)
    }

    fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
        self.local.local_path(path)
    }

    fn is_read_only(&self, path: &VaultPath) -> bool {
        is_markdown(path.as_str()) || self.local.is_read_only(path)
    }

    fn mounts(&self) -> Vec<Mount> {
        self.local.mounts()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "---\ntype: report\ntitle: Health\ngrid-template: '\"a b\"'\n---\n\n```ledgeline-report\nbal\n```\n<!-- ledgeline-report:begin lr-00000001 -->\n| a |\n| - |\n<!-- ledgeline-report:end lr-00000001 -->\n\nAfter.\n";

    #[test]
    fn a_print_pins_the_view_mbr_reads_but_not_the_users_pick() {
        let views = Arc::new(Views::default());
        views.set("r.md", Some(View::Slides));
        {
            let _one = views.printing("r.md", View::Document);
            let two = views.printing("r.md", View::Document);
            assert_eq!(views.shown("r.md"), Some(View::Document));
            assert_eq!(views.get("r.md"), Some(View::Slides), "the pick stays");
            // The user picks another view mid-print: kept.
            views.set("r.md", Some(View::Dashboard));
            drop(two);
            assert_eq!(
                views.shown("r.md"),
                Some(View::Document),
                "one still prints"
            );
        }
        assert_eq!(views.shown("r.md"), Some(View::Dashboard));
        assert_eq!(views.shown("other.md"), None);
    }

    #[test]
    fn a_report_reads_without_its_snapshots() {
        let shown = rewrite(REPORT, None).expect("changed");
        assert!(!shown.contains("ledgeline-report:begin"), "{shown}");
        assert!(shown.contains("```ledgeline-report\nbal\n```\n"));
        assert!(shown.contains("After."));
    }

    #[test]
    fn other_notes_read_as_written() {
        let note = "---\ntitle: x\n---\n<!-- ledgeline-report:begin lr-00000001 -->\n<!-- ledgeline-report:end lr-00000001 -->\n";
        assert_eq!(rewrite(note, None), None);
        assert_eq!(rewrite("plain text", Some(View::Slides)), None);
    }

    #[test]
    fn views_rewrite_the_layout_keys_only() {
        let document = rewrite(REPORT, Some(View::Document)).expect("changed");
        assert!(!document.contains("grid-template"), "{document}");
        assert!(
            document.starts_with("---\ntype: report\ntitle: Health\n---\n"),
            "{document}"
        );

        let slides = rewrite(REPORT, Some(View::Slides)).expect("changed");
        assert!(
            slides.starts_with("---\ntype: report\ntitle: Health\nstyle: slides\n---\n"),
            "{slides}"
        );
        let fm = Frontmatter::parse(&slides, &mut Vec::new());
        assert_eq!(View::default_of(&fm), View::Slides);

        // Its own view: only the snapshot strip.
        let dashboard = rewrite(REPORT, Some(View::Dashboard)).expect("stripped");
        assert!(
            dashboard.contains("grid-template: '\"a b\"'"),
            "{dashboard}"
        );
    }

    #[test]
    fn a_dashboard_without_a_grid_gets_two_columns() {
        let plain = "---\ntype: report\nstyle: slides\n---\nBody\n";
        let dashboard = rewrite(plain, Some(View::Dashboard)).expect("changed");
        let fm = Frontmatter::parse(&dashboard, &mut Vec::new());
        assert_eq!(fm.grid_template.as_deref(), Some(DEFAULT_DASHBOARD_GRID));
        assert_eq!(fm.style, None);
        assert!(dashboard.ends_with("---\nBody\n"));
    }

    #[test]
    fn markdown_is_never_written_through_mbr() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = StripVault::new(
            &Storage::Disk(dir.path().to_path_buf()),
            Arc::new(Views::default()),
        );
        let md = VaultPath::new("reports/a.md").expect("path");
        assert!(matches!(
            vault.write_atomic(&md, b"x"),
            Err(VaultError::ReadOnly { .. })
        ));
        assert!(vault.remove_file(&md).is_err());
        assert!(vault.is_read_only(&md));
        let other = VaultPath::new("notes.txt").expect("path");
        vault
            .write_atomic(&other, b"x")
            .expect("other files are MBR's");
    }

    #[test]
    fn reads_through_the_vault_are_stripped_and_ranged() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("r.md"), REPORT).expect("write");
        let views = Arc::new(Views::default());
        let vault = StripVault::new(&Storage::Disk(dir.path().to_path_buf()), Arc::clone(&views));
        let path = VaultPath::new("r.md").expect("path");
        let full = vault.read_to_string(&path).expect("read");
        assert!(!full.contains("begin lr-"));
        assert_eq!(vault.read_prefix(&path, 3).expect("prefix"), b"---");
        views.set("r.md", Some(View::Slides));
        assert!(
            vault
                .read_to_string(&path)
                .expect("read")
                .contains("style: slides")
        );
        views.set("r.md", None);
        assert!(
            !vault
                .read_to_string(&path)
                .expect("read")
                .contains("style: slides")
        );
    }
}
