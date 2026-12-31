//! Ledgeline Reporter's core: the report model, the
//! `ledgeline-report` block grammar, the hledger allowlist, the normalised
//! [`DataTable`], journal resolution with its pre-flight gate, and engines.
//!
//! iOS-safe by default: files are read only through a
//! `ledgeline_core::vault::Vault`, and nothing spawns a process. The
//! `hledger` feature adds `engine::HledgerEngine` (desktop).
//!
//! | Module | What it does |
//! | --- | --- |
//! | [`report`] | a report file: frontmatter, `---` sections, `ledgeline-report` blocks, snapshot regions |
//! | [`grammar`] | a block's body: source lines, display blocks, block ids, `@file.args` expansion |
//! | [`spec`] | the allowlist validator that turns source words into a [`spec::DataSpec`] |
//! | [`blocks`] | the registry of display types and their options |
//! | [`table`] | [`DataTable`], the one shape every display reads, built from hledger's JSON |
//! | [`root`] | a report folder: finding reports, resolving `journal:`, the pre-flight gate, args files |
//! | [`health`] | Apple Health data in the books: the files the iPhone app keeps, their rules, trackers and dashboard |
//! | [`engine`] | the [`Engine`] trait, the result cache and concurrency limit, `HledgerEngine` |
//! | [`native`] | [`native::NativeEngine`]: Reporter's own report commands (aging, balances, statement, ledger, trial balance, …) computed by core |
//! | [`redact`] | absolute paths out of hledger's stderr and parse errors |
//! | [`render`] | display blocks → SVG (charts, tiles) or HTML (tables), deterministic, no fonts |
//! | [`template`] | template blocks: sandboxed Tera over a block's table, sanitised HTML |
//! | [`snapshot`] | snapshots embedded in a report: the text edit, image files, cleanup, orphans |
//! | [`edit`] | the editor's writers: rewrite, insert, delete and move blocks and sections, presets, gallery copies, duplicates, the source builder |
//! | [`show`] | a report's blocks run and drawn, with what a page says beside each; the folder's reports |
//! | [`samples`] | the sample folders (journals generated back from a day, hand-written reports) and the gallery |
//! | [`workbook`] | a report as an Excel workbook: its tables as numbers and dates, its charts as Excel's own |
//! | [`track`] | trackers from account tags (or inferred), the entry each kind writes, the tag index, goals as budgets, quick log |
//!
//! Reports travel in repos, so everything that reads one treats it as
//! untrusted: the validator is an allowlist, the YAML loader is guarded
//! against alias bombs, and malformed snapshot markers never cost the user
//! text.

pub mod blocks;
pub mod edit;
pub mod engine;
pub mod grammar;
pub mod health;
pub mod layout;
pub mod native;
pub mod redact;
pub mod render;
pub mod report;
pub mod root;
// The sample folders and the gallery.
pub mod samples;
pub mod show;
pub mod snapshot;
pub mod spec;
pub mod table;
pub mod template;
mod text;
pub mod track;
pub mod workbook;

pub use blocks::{BlockKind, KindId, OptionDef, ValueKind};
#[cfg(feature = "hledger")]
pub use engine::HledgerEngine;
pub use engine::{Engine, EngineError};
pub use grammar::{
    ArgsError, ArgsPath, ArgsResolver, BlockBody, Display, NoArgsFiles, SourceError,
};
pub use native::NativeEngine;
pub use render::{BlockRender, Figure, RenderContext, Rendered, ThemeMode, render, render_block};
pub use report::{Block, Report, Section, strip_snapshots};
pub use root::{Inputs, InputsError, JournalSource, Journals, ReportRoot, WriteRefused};
pub use spec::{DataSpec, HledgerCommand, HledgerSpec, NativeCommand, NativeSpec, SpecError};
pub use table::{DataTable, TableKind};

/// Something worth telling the author that doesn't stop the report: an
/// unknown display type, an option the type doesn't have, a stray snapshot
/// marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// The 1-based line it is about: in the file for report warnings, in the
    /// block body for a block's own warnings. `None` when it has no one line.
    pub line: Option<usize>,
    /// What to tell the author.
    pub message: String,
}

impl Warning {
    pub(crate) fn new(line: Option<usize>, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}
