//! Ledgeline Reporter's core (plan 57): the report model, the
//! `ledgeline-report` block grammar, the hledger allowlist, the normalised
//! [`DataTable`], journal resolution with its pre-flight gate, and engines.
//!
//! iOS-safe by default: files are read only through a
//! `ledgeline_core::vault::Vault`, and nothing spawns a process. The
//! `hledger` feature adds `engine::HledgerEngine` (desktop).
//!
//! | Module | Plan 57 | What it does |
//! | --- | --- | --- |
//! | [`report`] | §1, §2, §5 | a report file: frontmatter, `---` sections, `ledgeline-report` blocks, snapshot regions |
//! | [`grammar`] | §2 | a block's body: source lines, display blocks, block ids, `@file.args` expansion |
//! | [`spec`] | §3, §3.1 | the allowlist validator that turns source words into a [`spec::DataSpec`] |
//! | [`blocks`] | §2, §11 | the registry of display types and their options |
//! | [`table`] | §4 | [`DataTable`], the one shape every display reads, built from hledger's JSON |
//! | [`root`] | §1, §3 | a report folder: finding reports, resolving `journal:`, the pre-flight gate, args files |
//! | [`engine`] | §3, §4 | the [`Engine`] trait, the result cache and concurrency limit, `HledgerEngine` |
//! | [`native`] | §3.1, §9 | [`native::NativeEngine`]: Reporter's own report commands (aging, balances, statement, ledger, trial balance, …) computed by core |
//! | [`redact`] | §3, §5 | absolute paths out of hledger's stderr and parse errors |
//! | [`render`] | §4.2, §11 | display blocks → SVG (charts, tiles) or HTML (tables), deterministic, no fonts |
//! | [`template`] | §11 | template blocks: sandboxed Tera over a block's table, sanitised HTML |
//! | [`snapshot`] | §5 | snapshots embedded in a report: the text edit, image files, cleanup, orphans |
//! | [`edit`] | §7 | the editor's writers: rewrite, insert, delete and move blocks and sections, presets, gallery copies, duplicates, the source builder |
//! | [`samples`] | §12 | the sample folders (journals generated back from a day, hand-written reports) and the gallery |
//! | [`track`] | §6 | trackers from account tags (or inferred), the entry each kind writes, the tag index, goals as budgets, quick log |
//!
//! Reports travel in repos, so everything that reads one treats it as
//! untrusted: the validator is an allowlist, the YAML loader is guarded
//! against alias bombs, and malformed snapshot markers never cost the user
//! text.

pub mod blocks;
pub mod edit;
pub mod engine;
pub mod grammar;
// MERGE SEAM (E): plan 58 E, the dashboard layout editor's model.
pub mod layout;
pub mod native;
pub mod redact;
pub mod render;
pub mod report;
pub mod root;
// Plan 57 §12 (phase 9): the sample folders and the gallery.
pub mod samples;
pub mod snapshot;
pub mod spec;
pub mod table;
pub mod template;
mod text;
pub mod track;

pub use blocks::{BlockKind, KindId, OptionDef, ValueKind};
#[cfg(feature = "hledger")]
pub use engine::HledgerEngine;
pub use engine::{Engine, EngineError};
pub use grammar::{
    ArgsError, ArgsPath, ArgsResolver, BlockBody, Display, NoArgsFiles, SourceError,
};
pub use native::NativeEngine;
pub use render::{BlockRender, RenderContext, Rendered, ThemeMode, render, render_block};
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
