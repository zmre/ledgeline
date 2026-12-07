//! Ledgeline Reporter's core (plan 57): the report model, the
//! `ledgeline-report` block grammar and the hledger allowlist.
//!
//! This first slice is pure parsing and validation. Nothing here runs hledger,
//! renders a chart or touches the filesystem, so it builds for iOS as it is.
//!
//! | Module | Plan 57 | What it does |
//! | --- | --- | --- |
//! | [`report`] | §1, §2, §5 | a report file: frontmatter, `---` sections, `ledgeline-report` blocks, snapshot regions |
//! | [`grammar`] | §2 | a block's body: source lines, display blocks, block ids, `@file.args` expansion |
//! | [`spec`] | §3, §3.1 | the allowlist validator that turns source words into a [`spec::DataSpec`] |
//! | [`blocks`] | §2, §11 | the registry of display types and their options |
//!
//! Reports travel in repos, so everything that reads one treats it as
//! untrusted: the validator is an allowlist, the YAML loader is guarded
//! against alias bombs, and malformed snapshot markers never cost the user
//! text.

pub mod blocks;
pub mod grammar;
pub mod report;
pub mod spec;
mod text;

pub use blocks::{BlockKind, OptionDef, ValueKind};
pub use grammar::{
    ArgsError, ArgsPath, ArgsResolver, BlockBody, Display, NoArgsFiles, SourceError,
};
pub use report::{Block, Report, Section, strip_snapshots};
pub use spec::{DataSpec, HledgerCommand, HledgerSpec, NativeCommand, NativeSpec, SpecError};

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
