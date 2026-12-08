//! Reporter's own MBR page templates (plan 58 U6): a report page is its
//! content, MBR's components and our widget; the app draws every piece of
//! chrome. They are compiled into the binary and handed to MBR through
//! `ServerConfig::template_folder`, which MBR reads from a directory: the
//! files are written once per content hash into the app's cache folder
//! (else a private folder under the temp directory) and MBR's compiled-in
//! defaults fill in every template not listed here.
//!
//! A folder's own `.mbr/*.html` templates are not read while this is in
//! place (MBR reads one template folder); its `.mbr/` assets (`user.css`)
//! still are.

use std::path::{Path, PathBuf};

use ledgeline_shell::AppDirs;
use sha2::{Digest as _, Sha256};

/// Every template Reporter replaces, by MBR's name for it.
pub(crate) const TEMPLATES: &[(&str, &str)] =
    &[("index.html", include_str!("page_templates/index.html"))];

/// The folder name: the templates' hash, so two builds never share one.
fn folder_name() -> String {
    let mut hash = Sha256::new();
    for (name, text) in TEMPLATES {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(text.as_bytes());
        hash.update([0]);
    }
    let digest = hash.finalize();
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("reporter-page-templates-{hex}")
}

/// Write the templates for MBR and return their folder. `None` (logged by
/// the caller) when nothing could be written: MBR then uses its defaults,
/// chrome and all.
///
/// # Errors
/// The folder or a file could not be written.
pub(crate) fn install(app_dirs: &AppDirs) -> Result<PathBuf, String> {
    let base = match &app_dirs.cache_dir {
        Some(cache) => cache.clone(),
        None => app_dirs.temp_dir.join("ledgeline-reporter-cache"),
    };
    let dir = base.join(folder_name());
    install_into(&dir)?;
    Ok(dir)
}

/// Write every template into `dir` (created, private on Unix), leaving a
/// file alone when it already holds the same text.
fn install_into(dir: &Path) -> Result<(), String> {
    create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, text) in TEMPLATES {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|current| current == *text) {
            continue;
        }
        // Written beside and renamed over, so a second process never reads half a file.
        let partial = dir.join(format!(".{name}.{}.partial", std::process::id()));
        std::fs::write(&partial, text).map_err(|e| format!("{}: {e}", partial.display()))?;
        std::fs::rename(&partial, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_templates_are_written_once_per_hash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dirs = AppDirs::under(dir.path());
        let first = install(&dirs).expect("installed");
        assert!(first.join("index.html").is_file());
        assert!(
            first
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("reporter-page-templates-"))
        );
        // A tampered copy is put back.
        std::fs::write(first.join("index.html"), "x").expect("write");
        let again = install(&dirs).expect("installed again");
        assert_eq!(first, again);
        assert_eq!(
            std::fs::read_to_string(again.join("index.html")).expect("read"),
            TEMPLATES[0].1
        );
    }

    #[test]
    fn the_page_template_leaves_mbr_chrome_out() {
        let (_, index) = TEMPLATES[0];
        for chrome in [
            "_nav.html",
            "_breadcrumbs.html",
            "_footer.html",
            "<mbr-nav",
            "<mbr-search",
            "<mbr-browse",
            "<header",
            "<footer",
        ] {
            assert!(!index.contains(chrome), "{chrome} is in the page template");
        }
        assert!(index.contains("<mbr-slides>"), "the slides runtime stays");
        assert!(
            index.contains("_head_markdown.html"),
            "MBR's head (and the host head) stays"
        );
    }
}
