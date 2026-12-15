//! Ledgeline's own docs for the assistant's `search_docs` and `read_doc`,
//! embedded at build time (`build.rs` mirrors the Markdown into
//! `docs-embed/`). The index and the hledger manual are the shared
//! assistant's ([`ledgeline_assistant::docs`]).

use ledgeline_assistant::docs::{Section, split_markdown};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/docs-embed"]
struct LedgelineDocs;

/// Every section of Ledgeline's embedded docs, in path order.
pub(crate) fn ledgeline_sections() -> Vec<Section> {
    let mut paths: Vec<String> = LedgelineDocs::iter()
        .map(|path| path.into_owned())
        .filter(|path| path.ends_with(".md"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let file = LedgelineDocs::get(path)?;
            let text = std::str::from_utf8(&file.data).ok()?;
            Some(split_markdown(path, text))
        })
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_assistant::docs::{DocIndex, Source};

    #[test]
    fn the_embedded_docs_are_indexed() {
        // Built from the workspace's docs/ (build.rs). A published crate
        // ships its own copy; neither is empty.
        let sections = ledgeline_sections();
        if sections.is_empty() {
            return; // a build with no docs at all (case 3 in build.rs)
        }
        assert!(sections.iter().all(|s| s.source == Source::Ledgeline));
        assert!(
            !sections.iter().any(|s| s.id.contains("development/")),
            "contributor docs are left out"
        );
        let index = DocIndex::new(sections);
        assert!(!index.search("budget", None, 5).is_empty());
    }

    #[test]
    fn the_fetcher_and_watched_files_pages_are_found() {
        let sections = ledgeline_sections();
        if sections.is_empty() {
            return; // a build with no docs at all (case 3 in build.rs)
        }
        let index = DocIndex::new(sections);
        // What the propose tier's prompt tells the model to search for.
        let hits = index.search("fetcher largs", None, 3);
        assert!(
            hits.first()
                .is_some_and(|hit| hit.id.contains("imports/fetcher.md")),
            "{hits:?}"
        );
        let hits = index.search("largs rules dedup uid source command", None, 5);
        assert!(
            hits.iter().any(|hit| hit.id.contains("imports/fetcher.md")),
            "{hits:?}"
        );
        let hits = index.search("watch for files apple receipts eml", None, 3);
        assert!(
            hits.iter()
                .any(|hit| hit.id.contains("imports/watched-files.md")),
            "{hits:?}"
        );
    }
}
