//! The folder a user opens (plan 57 §1): finding its reports, deciding which
//! journals a report reads, and the pre-flight gate (§3) that must pass
//! before hledger may read them.
//!
//! Everything goes through a [`Vault`], so this module is iOS-safe; the
//! desktop hands in a [`LocalVault`] ([`ReportRoot::local`]).
//!
//! # Which journals a report reads
//!
//! 1. Frontmatter `journal:` (a string or a list). Each entry is relative to
//!    the report's own folder, or to the root when it starts with `/`; it
//!    must stay inside the root, name an existing file with a journal
//!    extension ([`JOURNAL_EXTENSIONS`]), and may be a link only to a file
//!    inside the root.
//! 2. Otherwise a hand-made `ledgeline.toml` at the root with
//!    `[reporter] journal = "…"` (a string or a list, root-relative). It is
//!    only read, never created or written. An explicit setting wins over a
//!    guess (Patrick, 2026-12-07).
//! 3. Otherwise the root's **only standalone journal**: a journal file under
//!    the root that no other journal under the root includes (the native
//!    parse decides, so it is the include graph hledger would follow).
//! 4. Otherwise an error asking the author to choose ([`InputsError::NoJournal`]).
//!
//! # The pre-flight gate
//!
//! hledger follows every `include`, wherever it points. So before it runs,
//! each journal is parsed natively ([`parse_journal_in`]) through this
//! root's vault, which applies Ledgeline's outside-folder guards: an include
//! that leaves the root (`../../etc/x`, `/etc/x`, `~/x`, a symlink out), one
//! into a hidden folder, or anything else the parser refuses stops the
//! report with [`InputsError::Refused`], and hledger never runs. A
//! [`ReportRoot::local`] vault **does not follow links out of the root** —
//! stricter than Ledgeline's desktop, because reports and their books arrive
//! in repositories, and a snapshot could carry what an outside file holds
//! into one. Every file the parse read comes back with its content
//! fingerprint ([`Inputs::sources`]), which is what the engine's cache keys on.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ledgeline_core::dirscan::list_books_files;
use ledgeline_core::ledger_file::{self, LEDGER_FILE, LedgerFile};
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::vault::{LocalVault, Vault, VaultError, VaultPath, VaultPathError};
use thiserror::Error;

use crate::grammar::{ArgsPath, ArgsResolver};
use crate::redact::Redactor;
use crate::report::{Frontmatter, Report};
use crate::text::has_control;

/// The file extensions hledger reads as journals (plan 57 §1).
pub const JOURNAL_EXTENSIONS: [&str; 6] =
    ["journal", "j", "hledger", "ledger", "timedot", "timeclock"];

/// The largest report file read.
pub const MAX_REPORT_BYTES: u64 = 4 << 20;

/// The largest args file read.
pub const MAX_ARGS_BYTES: u64 = 64 << 10;

/// How deep, and over how many files, the root is scanned for reports and
/// journals. The scan skips dot-folders, `node_modules`, `target`, `build`
/// and `dist`, and never follows a symlink.
const SCAN_DEPTH: usize = 16;
const SCAN_FILES: usize = 20_000;

/// Whether `name` has a journal extension.
#[must_use]
pub fn is_journal_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| JOURNAL_EXTENSIONS.contains(&ext))
}

fn is_markdown_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// Why a report can't get its inputs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InputsError {
    /// A `journal:` (or `[reporter] journal`) entry that can't be used.
    #[error("journal `{entry}`: {why}")]
    BadEntry {
        /// The entry as written.
        entry: String,
        /// Why.
        why: String,
    },
    /// No journal was named and none could be chosen.
    #[error("{}", no_journal_message(candidates))]
    NoJournal {
        /// The root's standalone journals (none, or more than one).
        candidates: Vec<String>,
    },
    /// `ledgeline.toml` exists but can't be read.
    #[error("ledgeline.toml {0}")]
    Settings(String),
    /// The pre-flight parse refused a journal; hledger did not run.
    #[error("{journal} was refused before hledger ran (hledger did not run): {message}")]
    Refused {
        /// The journal, root-relative.
        journal: String,
        /// The parser's reason, with absolute paths redacted.
        message: String,
    },
    /// A file (a report) couldn't be read.
    #[error("{path}: {message}")]
    Unreadable {
        /// Root-relative.
        path: String,
        /// Why.
        message: String,
    },
    /// The vault has no local files to hand hledger (a phone's folder).
    #[error("these books have no local files for hledger to read")]
    NoLocalFiles,
}

fn no_journal_message(candidates: &[String]) -> String {
    match candidates {
        [] => "no journal for this report: none was found under the folder; name one with \
               `journal:` in the frontmatter"
            .to_string(),
        many => format!(
            "no journal for this report: the folder has {} standalone journals ({}); choose one \
             with `journal:` in the frontmatter, or set `[reporter] journal` in ledgeline.toml",
            many.len(),
            many.join(", ")
        ),
    }
}

/// How a report's journals were chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalSource {
    /// Its own `journal:`.
    Frontmatter,
    /// The root's only standalone journal.
    OnlyStandalone,
    /// `ledgeline.toml [reporter] journal`.
    Settings,
}

/// A report's journals, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journals {
    /// The journals, one `-f` each, in order.
    pub paths: Vec<VaultPath>,
    /// How they were chosen.
    pub source: JournalSource,
}

/// One file the pre-flight parse read, and its content fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceStamp {
    /// Where it is.
    pub path: VaultPath,
    /// [`ledgeline_core::vault::Revision::token`] of the bytes parsed.
    pub revision: String,
}

/// What an engine needs to run a report's blocks: journals that passed
/// pre-flight. Only [`ReportRoot::preflight`] makes one.
#[derive(Debug, Clone)]
pub struct Inputs {
    root: PathBuf,
    journals: Vec<VaultPath>,
    local_files: Option<Vec<PathBuf>>,
    sources: Vec<SourceStamp>,
    redactor: Redactor,
}

impl Inputs {
    /// The root's local path (hledger's working directory). For a vault
    /// with no local files, the vault's opaque root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The journals, root-relative.
    #[must_use]
    pub fn journals(&self) -> &[VaultPath] {
        &self.journals
    }

    /// The journals' local paths (hledger's `-f`s), when the vault has them.
    #[must_use]
    pub fn local_files(&self) -> Option<&[PathBuf]> {
        self.local_files.as_deref()
    }

    /// Every file the pre-flight read (journals and their includes) with its
    /// fingerprint: if any changes, a cached result is stale.
    #[must_use]
    pub fn sources(&self) -> &[SourceStamp] {
        &self.sources
    }

    /// Rewrites the root (to relative paths) and the home folder (to `~`)
    /// out of messages.
    #[must_use]
    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }
}

/// The folder a user opened: its vault, and what's worth computing once.
#[derive(Debug)]
pub struct ReportRoot {
    vault: Box<dyn Vault>,
    standalone: OnceLock<Vec<VaultPath>>,
}

impl ReportRoot {
    /// A root over any vault.
    #[must_use]
    pub fn new(vault: Box<dyn Vault>) -> Self {
        Self {
            vault,
            standalone: OnceLock::new(),
        }
    }

    /// A root over a local folder. The vault does **not** follow links out
    /// of it (see the [module docs](self)).
    #[must_use]
    pub fn local(root: &Path) -> Self {
        Self::new(Box::new(LocalVault::new(root)))
    }

    /// The vault.
    #[must_use]
    pub fn vault(&self) -> &dyn Vault {
        self.vault.as_ref()
    }

    /// Every `*.md` under the root whose frontmatter says `type: report`,
    /// sorted, and whether the scan's budget cut the list short.
    #[must_use]
    pub fn report_paths(&self) -> (Vec<VaultPath>, bool) {
        let (files, truncated) = list_books_files(
            self.vault(),
            VaultPath::root(),
            is_markdown_name,
            SCAN_DEPTH,
            SCAN_FILES,
        );
        let reports = files
            .into_iter()
            .filter_map(|(id, _)| VaultPath::new(&id).ok())
            .filter(|path| {
                self.read_text(path, MAX_REPORT_BYTES)
                    .is_ok_and(|text| Frontmatter::parse(&text, &mut Vec::new()).is_report())
            })
            .collect();
        (reports, truncated)
    }

    /// Read and parse the report at `path`.
    ///
    /// # Errors
    /// [`InputsError::Unreadable`] when it can't be read as UTF-8 text.
    pub fn load(&self, path: &VaultPath) -> Result<Report, InputsError> {
        let text =
            self.read_text(path, MAX_REPORT_BYTES)
                .map_err(|message| InputsError::Unreadable {
                    path: path.to_string(),
                    message,
                })?;
        Ok(Report::parse(&text))
    }

    /// The args resolver for blocks of the report at `report`: `@x.args`
    /// relative to its folder, `@/x.args` from the root.
    #[must_use]
    pub fn args(&self, report: &VaultPath) -> VaultArgs<'_> {
        VaultArgs {
            vault: self.vault(),
            report_dir: report.parent().unwrap_or_default().to_string(),
        }
    }

    /// The journals the report at `report` reads (see the [module
    /// docs](self) for the order of fallbacks).
    ///
    /// # Errors
    /// [`InputsError::BadEntry`] for an entry that can't be used,
    /// [`InputsError::NoJournal`] when none is named and none can be chosen,
    /// [`InputsError::Settings`] when `ledgeline.toml` is needed and broken.
    pub fn resolve_journals(
        &self,
        report: &VaultPath,
        frontmatter: &Frontmatter,
    ) -> Result<Journals, InputsError> {
        let report_dir = report.parent().unwrap_or_default();
        if !frontmatter.journals.is_empty() {
            return Ok(Journals {
                paths: self.resolve_entries(&report_dir, &frontmatter.journals)?,
                source: JournalSource::Frontmatter,
            });
        }
        if let Some(entries) = self.settings_journals()? {
            return Ok(Journals {
                paths: self.resolve_entries(&VaultPath::root(), &entries)?,
                source: JournalSource::Settings,
            });
        }
        if let [only] = self.standalone_journals() {
            return Ok(Journals {
                paths: vec![only.clone()],
                source: JournalSource::OnlyStandalone,
            });
        }
        Err(InputsError::NoJournal {
            candidates: self
                .standalone_journals()
                .iter()
                .map(ToString::to_string)
                .collect(),
        })
    }

    /// The journal files under the root that no other journal under the root
    /// includes, sorted. Computed once per root.
    pub fn standalone_journals(&self) -> &[VaultPath] {
        self.standalone.get_or_init(|| {
            let (files, _) = list_books_files(
                self.vault(),
                VaultPath::root(),
                is_journal_name,
                SCAN_DEPTH,
                SCAN_FILES,
            );
            let journals: Vec<VaultPath> = files
                .into_iter()
                .filter_map(|(id, _)| VaultPath::new(&id).ok())
                .collect();
            // A file already seen as included needs no parse of its own: its
            // includes were read as part of its includer's.
            let included = journals.iter().fold(HashSet::new(), |mut included, path| {
                if !included.contains(path)
                    && let Ok(parsed) = parse_journal_in(self.vault(), path, &HashMap::new())
                {
                    included.extend(parsed.sources.into_iter().skip(1).map(|s| s.path));
                }
                included
            });
            journals
                .into_iter()
                .filter(|path| !included.contains(path))
                .collect()
        })
    }

    /// The pre-flight gate: parse each journal natively through the vault;
    /// any refusal stops here, before hledger.
    ///
    /// # Errors
    /// [`InputsError::Refused`] with the parser's (redacted) reason.
    pub fn preflight(&self, journals: &[VaultPath]) -> Result<Inputs, InputsError> {
        let root = self.vault().root().to_path_buf();
        let redactor = std::env::home_dir()
            .filter(|home| home.is_absolute())
            .map_or_else(Redactor::default, |home| {
                Redactor::default().hide_home(&home)
            })
            .hide_prefix(&root);
        let sources = journals
            .iter()
            .map(|journal| {
                parse_journal_in(self.vault(), journal, &HashMap::new())
                    .map(|parsed| {
                        parsed
                            .sources
                            .into_iter()
                            .map(|source| SourceStamp {
                                revision: source
                                    .read
                                    .as_ref()
                                    .map(|(_, revision)| revision.token())
                                    .unwrap_or_default(),
                                path: source.path,
                            })
                            .collect::<Vec<_>>()
                    })
                    .map_err(|error| InputsError::Refused {
                        journal: journal.to_string(),
                        message: redactor.apply(&error.to_string()),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect();
        let local_files = journals
            .iter()
            .map(|journal| self.vault().local_path(journal))
            .collect();
        Ok(Inputs {
            root,
            journals: journals.to_vec(),
            local_files,
            sources,
            redactor,
        })
    }

    /// `[reporter] journal` from a hand-made `ledgeline.toml` at the root:
    /// `None` when there is no file or no such key.
    fn settings_journals(&self) -> Result<Option<Vec<String>>, InputsError> {
        let path = VaultPath::root()
            .child(LEDGER_FILE)
            .map_err(|e| InputsError::Settings(e.to_string()))?;
        match ledger_file::read(self.vault(), &path) {
            LedgerFile::Missing => Ok(None),
            LedgerFile::Unusable(why) => Err(InputsError::Settings(why.to_string())),
            LedgerFile::Present { document, .. } => {
                let Some(item) = document.get("reporter").and_then(|t| t.get("journal")) else {
                    return Ok(None);
                };
                if let Some(one) = item.as_str() {
                    return Ok(Some(vec![one.to_string()]));
                }
                item.as_array()
                    .and_then(|list| {
                        list.iter()
                            .map(|v| v.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    })
                    .filter(|list| !list.is_empty())
                    .map(Some)
                    .ok_or_else(|| {
                        InputsError::Settings(
                            "`[reporter] journal` should be a path or a list of paths".to_string(),
                        )
                    })
            }
        }
    }

    fn resolve_entries(
        &self,
        base: &VaultPath,
        entries: &[String],
    ) -> Result<Vec<VaultPath>, InputsError> {
        entries
            .iter()
            .map(|entry| {
                self.resolve_entry(base, entry)
                    .map_err(|why| InputsError::BadEntry {
                        entry: entry.escape_debug().to_string(),
                        why,
                    })
            })
            .collect()
    }

    /// One journal entry: lexically inside the root, a journal extension, an
    /// existing file (a link only to a file inside the root).
    fn resolve_entry(&self, base: &VaultPath, raw: &str) -> Result<VaultPath, String> {
        let outside = || "it must be inside the report folder".to_string();
        if raw.trim().is_empty() {
            return Err("it is empty".to_string());
        }
        if has_control(raw) {
            return Err("it contains a control character".to_string());
        }
        let bytes = raw.as_bytes();
        let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if raw.starts_with("//") || raw.starts_with('\\') || raw.starts_with('~') || drive {
            return Err(outside());
        }
        let lexical = match raw.strip_prefix('/') {
            Some(rest) => VaultPath::new(rest),
            None => base.join(raw),
        }
        .map_err(|error| match error {
            VaultPathError::Escapes(_) | VaultPathError::Absolute(_) => outside(),
            other => other.to_string(),
        })?;
        if !lexical.file_name().is_some_and(is_journal_name) {
            return Err(format!(
                "a journal must end in one of .{}",
                JOURNAL_EXTENSIONS.join(", .")
            ));
        }
        let path = self
            .vault()
            .canonicalize(&lexical)
            .map_err(|error| match error {
                VaultError::NotFound { .. } => format!("{lexical} was not found"),
                VaultError::OutsideRoot { .. }
                | VaultError::HiddenTarget { .. }
                | VaultError::SystemTarget { .. }
                | VaultError::NetworkTarget { .. } => {
                    "it leads outside the report folder".to_string()
                }
                other => other.to_string(),
            })?;
        if self.vault().is_file(&path) {
            Ok(path)
        } else {
            Err(format!("{lexical} is not a regular file"))
        }
    }

    /// A file as UTF-8, capped, never through a symlink.
    fn read_text(&self, path: &VaultPath, cap: u64) -> Result<String, String> {
        let (bytes, _) = self
            .vault()
            .read_pinned(path, Some(cap))
            .map_err(|error| read_failure(&error, cap))?;
        String::from_utf8(bytes).map_err(|_| "it is not UTF-8 text".to_string())
    }
}

fn read_failure(error: &VaultError, cap: u64) -> String {
    match error {
        VaultError::NotFound { .. } => "not found".to_string(),
        error if error.kind() == std::io::ErrorKind::FileTooLarge => {
            format!("it is larger than {} KiB", cap / 1024)
        }
        error if error.is_not_regular_file() => {
            "it is not a regular file (a symbolic link is never followed)".to_string()
        }
        _ => std::io::Error::from(error.kind()).to_string(),
    }
}

/// `@path.args` files read from a [`ReportRoot`]'s vault: capped, UTF-8,
/// never through a symlink.
#[derive(Debug)]
pub struct VaultArgs<'a> {
    vault: &'a dyn Vault,
    report_dir: String,
}

impl ArgsResolver for VaultArgs<'_> {
    fn report_dir(&self) -> &str {
        &self.report_dir
    }

    fn read_args(&self, path: &ArgsPath) -> Result<String, String> {
        let path = VaultPath::new(path.as_str()).map_err(|e| e.to_string())?;
        let (bytes, _) = self
            .vault
            .read_pinned(&path, Some(MAX_ARGS_BYTES))
            .map_err(|error| read_failure(&error, MAX_ARGS_BYTES))?;
        String::from_utf8(bytes).map_err(|_| "it is not UTF-8 text".to_string())
    }
}

#[cfg(test)]
mod tests;
