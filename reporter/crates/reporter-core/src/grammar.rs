//! The body of a `ledgeline-report` block.
//!
//! ```text
//! bal fitness:run -W -b "12 weeks ago" --budget     ← source (up to a blank line)
//! # a comment line                                  ← dropped
//!
//! ActualVsGoal                                      ← a display block: a type…
//!
//! Streak
//!   of=goal show=both                               ← …and indented options
//! ```
//!
//! - **Source.** The first non-blank lines up to a blank line. Lines starting
//!   with `#` are dropped; the rest are joined with newlines and split
//!   shell-style by shlex. A `#` that starts a word mid-line still comments
//!   out the rest of that line, as in a shell (quote it to keep it).
//! - **Display blocks.** A `TypeName` line, then indented lines of
//!   `key=value` pairs (several per line, values may be quoted, a bare `key`
//!   means `key=yes`). Options may also follow the type name on its own line
//!   (`Value goal=60`). Type names and keys are case-insensitive. An unknown
//!   type, option or value is a [`Warning`], never an error.
//! - **`@path.args`** words are expanded through an [`ArgsResolver`], one
//!   argument per line, before validation; see [`ArgsPath`] for the rules.
//! - **Block id.** `lr-` and the first 8 hex digits of the SHA-256 of the
//!   [normalised](normalise) body, unless an `id=` option pins it (see
//!   [`explicit_id`]). The report gives identical blocks `-2`, `-3`… suffixes.
//!
//! Parsing a body ([`BlockBody::parse`]) needs nothing but the text, so a
//! report's ids and warnings are known without reading any other file. The
//! source is validated separately ([`BlockBody::data_spec`]), because only
//! that step reads args files.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::Warning;
use crate::blocks::{self, BlockKind, ID_OPTION};
use crate::spec::{DataSpec, MAX_WORDS, SpecError};
use crate::text::has_control;

/// A block body, parsed. The source is kept as text until
/// [`BlockBody::data_spec`] validates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockBody {
    /// The source lines, comments dropped, joined with `\n`.
    pub source: String,
    /// The 1-based body line the source starts on (0 when there is none).
    pub source_line: usize,
    /// The display blocks, in order. Empty means a table.
    pub displays: Vec<Display>,
    /// The id an `id=` option pins, validated and `lr-`-prefixed.
    pub explicit_id: Option<String>,
    /// Lenient-parse warnings, with 1-based body lines.
    pub warnings: Vec<Warning>,
}

/// One display block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// The type name as written.
    pub type_name: String,
    /// The registered type, `None` when unknown (shown as a table).
    pub kind: Option<&'static BlockKind>,
    /// Its options in order, keys lower-cased.
    pub options: Vec<DisplayOption>,
    /// The 1-based body line of the type name.
    pub line: usize,
}

impl Display {
    /// The last value given for `key` (lower case).
    #[must_use]
    pub fn option(&self, key: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|o| o.key == key)
            .map(|o| o.value.as_str())
    }
}

/// One `key=value` option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayOption {
    /// The key, lower-cased.
    pub key: String,
    /// The value as written (`yes` for a bare key).
    pub value: String,
    /// The 1-based body line.
    pub line: usize,
}

/// Why a block's source can't be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SourceError {
    /// shlex couldn't split it.
    #[error("the source has an unbalanced quote (or ends with a backslash)")]
    Unbalanced,
    /// An `@file.args` word failed.
    #[error(transparent)]
    Args(#[from] ArgsError),
    /// The validator refused it.
    #[error(transparent)]
    Spec(#[from] SpecError),
}

impl BlockBody {
    /// Parse a block body. Never fails: problems in display blocks are
    /// warnings, and the source is only validated by [`Self::data_spec`].
    #[must_use]
    pub fn parse(body: &str) -> Self {
        let lines: Vec<&str> = body
            .lines()
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        let blank = |l: &str| l.trim().is_empty();
        let start = lines.iter().position(|l| !blank(l)).unwrap_or(lines.len());
        let end = lines[start..]
            .iter()
            .position(|l| blank(l))
            .map_or(lines.len(), |n| start + n);
        let source = lines[start..end]
            .iter()
            .filter(|l| !l.trim_start().starts_with('#'))
            .copied()
            .collect::<Vec<_>>()
            .join("\n");
        let mut warnings = Vec::new();
        let displays = parse_displays(&lines, end, &mut warnings);
        let explicit_id = explicit_id(&displays, &mut warnings);
        Self {
            source,
            source_line: if start < end { start + 1 } else { 0 },
            displays,
            explicit_id,
            warnings,
        }
    }

    /// The source's words: shell-split, with `@file.args` words expanded.
    ///
    /// # Errors
    /// [`SourceError::Unbalanced`] or [`SourceError::Args`].
    pub fn words(&self, resolver: &dyn ArgsResolver) -> Result<Vec<String>, SourceError> {
        let split = shlex::split(&self.source).ok_or(SourceError::Unbalanced)?;
        expand_args_files(split, resolver)
    }

    /// The validated data source.
    ///
    /// # Errors
    /// [`SourceError`] when the source doesn't split, an args file fails, or
    /// the validator refuses a word.
    pub fn data_spec(&self, resolver: &dyn ArgsResolver) -> Result<DataSpec, SourceError> {
        Ok(DataSpec::from_words(&self.words(resolver)?)?)
    }
}

/// Parse the display blocks in `lines[from..]`.
fn parse_displays(lines: &[&str], from: usize, warnings: &mut Vec<Warning>) -> Vec<Display> {
    let mut displays: Vec<Display> = Vec::new();
    for (index, raw) in lines.iter().enumerate().skip(from) {
        let line = index + 1;
        if raw.trim().is_empty() || raw.trim_start().starts_with('#') {
            continue;
        }
        let indented = raw.starts_with([' ', '\t']);
        let Some(words) = shlex::split(raw) else {
            warnings.push(Warning::new(
                Some(line),
                "unbalanced quote; the line is ignored",
            ));
            continue;
        };
        let (type_word, option_words) = if indented {
            (None, &words[..])
        } else {
            match words.split_first() {
                Some((first, rest)) => (Some(first.as_str()), rest),
                None => continue,
            }
        };
        if let Some(type_name) = type_word {
            if type_name.contains('=') {
                warnings.push(Warning::new(
                    Some(line),
                    format!("`{type_name}` looks like an option: indent it under a display type"),
                ));
                continue;
            }
            let kind = blocks::lookup(type_name);
            if kind.is_none() {
                warnings.push(Warning::new(
                    Some(line),
                    format!("unknown display type `{type_name}`; showing a table"),
                ));
            }
            displays.push(Display {
                type_name: type_name.to_string(),
                kind,
                options: Vec::new(),
                line,
            });
        }
        let Some(display) = displays.last_mut() else {
            warnings.push(Warning::new(
                Some(line),
                "options before any display type are ignored",
            ));
            continue;
        };
        for word in option_words {
            let (key, value) = word.split_once('=').unwrap_or((word, "yes"));
            let option = DisplayOption {
                key: key.to_ascii_lowercase(),
                value: value.to_string(),
                line,
            };
            check_option(display, &option, warnings);
            display.options.push(option);
        }
    }
    displays
}

/// Warn about an option the display's type doesn't have, or a value that
/// doesn't fit.
fn check_option(display: &Display, option: &DisplayOption, warnings: &mut Vec<Warning>) {
    let Some(kind) = display.kind else {
        return;
    };
    match kind.option(&option.key) {
        Some(def) => {
            if let Err(expected) = def.kind.check(&option.value) {
                warnings.push(Warning::new(
                    Some(option.line),
                    format!(
                        "`{}={}` on {}: {expected}",
                        option.key, option.value, kind.name
                    ),
                ));
            }
        }
        None if kind.open_options => {}
        None => warnings.push(Warning::new(
            Some(option.line),
            format!("{} has no option `{}`", kind.name, option.key),
        )),
    }
    if display.options.iter().any(|o| o.key == option.key) {
        warnings.push(Warning::new(
            Some(option.line),
            format!("`{}` is given twice; the last one is used", option.key),
        ));
    }
}

/// The most characters in an explicit id (before the `lr-` prefix).
pub const MAX_ID_CHARS: usize = 48;

/// The block id an `id=` option pins: the first valid one in any display
/// block. Later different ones and invalid ones are warnings.
///
/// An id is lower-case ASCII letters, digits and inner hyphens, up to
/// [`MAX_ID_CHARS`]. It gets an `lr-` prefix unless it has one, so every
/// block id (and every snapshot file, `lr-*.svg`) has the same shape.
fn explicit_id(displays: &[Display], warnings: &mut Vec<Warning>) -> Option<String> {
    let mut chosen: Option<String> = None;
    for option in displays
        .iter()
        .flat_map(|d| &d.options)
        .filter(|o| o.key == ID_OPTION)
    {
        match validate_id(&option.value) {
            Err(why) => warnings.push(Warning::new(Some(option.line), why)),
            Ok(id) => match &chosen {
                None => chosen = Some(id),
                Some(first) if *first == id => {}
                Some(first) => warnings.push(Warning::new(
                    Some(option.line),
                    format!("the block already has id `{first}`; `{id}` is ignored"),
                )),
            },
        }
    }
    chosen
}

/// Check an explicit id and give it its `lr-` prefix.
///
/// # Errors
/// What's wrong with it, for a warning.
pub fn validate_id(value: &str) -> Result<String, String> {
    let ok_chars = value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if value.is_empty()
        || value.len() > MAX_ID_CHARS
        || !ok_chars
        || value.starts_with('-')
        || value.ends_with('-')
        || value.contains("--")
    {
        return Err(format!(
            "`id={value}` must be 1–{MAX_ID_CHARS} lower-case letters, digits and single inner hyphens"
        ));
    }
    Ok(if value.starts_with("lr-") {
        value.to_string()
    } else {
        format!("lr-{value}")
    })
}

/// A body as hashed for its id: line endings as `\n`, trailing whitespace
/// off every line, blank lines at either end dropped and inner runs of them
/// collapsed to one. Edits that change none of that keep the id (and so the
/// snapshot) stable.
#[must_use]
pub fn normalise(body: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for line in body.lines().map(str::trim_end) {
        if !(line.is_empty() && out.last().is_none_or(|l| l.is_empty())) {
            out.push(line);
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// `lr-` and the first 8 hex digits of the SHA-256 of `normalised`.
#[must_use]
pub fn hashed_id(normalised: &str) -> String {
    let digest = Sha256::digest(normalised.as_bytes());
    digest[..4]
        .iter()
        .fold(String::from("lr-"), |mut id, byte| {
            let _ = write!(id, "{byte:02x}");
            id
        })
}

// ---------------------------------------------------------------------------
// Args files
// ---------------------------------------------------------------------------

/// Reads `@path.args` files. The report's host implements it over its
/// vault (so symlinks and outside-folder rules are the vault's), and tests
/// over a map. Core never opens a file itself.
pub trait ArgsResolver {
    /// The folder of the report being parsed, relative to the report root,
    /// `/`-separated (`""` for the root). A relative `@path` resolves from
    /// here, like the report's `journal:` frontmatter (Patrick, 2026-12-07).
    fn report_dir(&self) -> &str {
        ""
    }

    /// The text of the args file at `path`, relative to the report root.
    ///
    /// # Errors
    /// A message for the author (not found, not readable, too big).
    fn read_args(&self, path: &ArgsPath) -> Result<String, String>;
}

/// A resolver for where there are no args files (or none may be read).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoArgsFiles;

impl ArgsResolver for NoArgsFiles {
    fn read_args(&self, path: &ArgsPath) -> Result<String, String> {
        Err(format!("`@{path}`: args files can't be read here"))
    }
}

/// The largest args file read, in bytes: [`crate::root::MAX_ARGS_BYTES`],
/// for a resolver that read more.
pub const MAX_ARGS_FILE_BYTES: usize = crate::root::MAX_ARGS_BYTES as usize;

/// An args file's path, resolved and normalised: relative to the report
/// root, `/`-separated, inside the root, ending in `.args`.
///
/// As written, `@x.args` is relative to the report's own folder and
/// `@/x.args` to the root, the same rule as `journal:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgsPath(String);

impl ArgsPath {
    /// Resolve the path in an `@path` word (without the `@`) written in a
    /// report whose folder is `report_dir` (root-relative, `/`-separated).
    /// `\` counts as a separator too, so a Windows-style path can't hide a
    /// `..`.
    ///
    /// # Errors
    /// [`ArgsError`] for a home, drive or network path, one that leaves the
    /// root, one that isn't `*.args`, or one with control characters.
    pub fn resolve(raw: &str, report_dir: &str) -> Result<Self, ArgsError> {
        confined_path(raw, report_dir, ".args", "args files must end in `.args`")
            .map(Self)
            .map_err(|why| ArgsError::BadPath {
                path: raw.escape_debug().to_string(),
                why,
            })
    }

    /// The normalised path, `/`-separated.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A file named in a report (`@x.args`, `file=blocks/x.html`), resolved
/// as args files are resolved: relative to the report's folder
/// (`report_dir`, root-relative, `/`-separated), or to the root with a
/// leading `/`; never a home, drive or network path, never out of the root
/// (`..` is folded lexically and may not climb past it; `\` counts as a
/// separator so a Windows spelling can't hide one), no control characters,
/// and the last part must end in `extension` (`wrong_extension` says so).
/// Returns the root-relative path. The vault still refuses symlinks when
/// the file is read.
pub(crate) fn confined_path(
    raw: &str,
    report_dir: &str,
    extension: &str,
    wrong_extension: &'static str,
) -> Result<String, &'static str> {
    if raw.is_empty() {
        return Err("it is empty");
    }
    if has_control(raw) {
        return Err("it contains a control character");
    }
    let bytes = raw.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if raw.ends_with(['/', '\\']) {
        return Err(wrong_extension);
    }
    // `/x` is from the root; `//x`, `\\x`, `~`, `C:` are never ours.
    let network = raw.starts_with("//") || raw.starts_with('\\');
    if network || raw.starts_with('~') || drive {
        return Err("it must be inside the report folder");
    }
    let (base, rest) = match raw.strip_prefix('/') {
        Some(rest) => ("", rest),
        None => (report_dir, raw),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in base.split('/').chain(rest.split(['/', '\\'])) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("it leaves the report folder");
                }
            }
            part => parts.push(part),
        }
    }
    let file = parts.last().copied().unwrap_or("");
    if !file.ends_with(extension) || file == extension {
        return Err(wrong_extension);
    }
    Ok(parts.join("/"))
}

impl std::fmt::Display for ArgsPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why an `@file.args` word can't be expanded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ArgsError {
    /// The path is refused.
    #[error("`@{path}`: {why}")]
    BadPath {
        /// As written (escaped).
        path: String,
        /// Why.
        why: &'static str,
    },
    /// The resolver couldn't read it.
    #[error("`@{path}`: {message}")]
    Read {
        /// The normalised path.
        path: String,
        /// The resolver's message.
        message: String,
    },
    /// Over [`MAX_ARGS_FILE_BYTES`].
    #[error("`@{0}` is larger than 64 KB")]
    TooBig(String),
    /// An `@` line inside an args file.
    #[error("`@{0}` names another args file; args files can't include others")]
    Nested(String),
    /// The expansion has more than [`MAX_WORDS`] words.
    #[error("the source has more than {MAX_WORDS} words once args files are expanded")]
    TooManyWords,
}

/// Replace every `@path` word with its args file's lines.
///
/// Every word starting with `@` is expanded, wherever it is, as hledger
/// would: hledger expands `@` words before it parses flags, so a word left
/// alone here would reach hledger as an args file. One argument per line,
/// verbatim, as hledger reads them (no quoting, and `-b this month` on one
/// line is `-b` with the value ` this month`). Two leniencies over hledger:
/// surrounding whitespace and a `\r` are trimmed, and blank lines and lines
/// starting with `#` are skipped. A line starting with `@` is refused (one
/// level only).
fn expand_args_files(
    words: Vec<String>,
    resolver: &dyn ArgsResolver,
) -> Result<Vec<String>, SourceError> {
    let mut out = Vec::with_capacity(words.len());
    for word in words {
        let Some(raw) = word.strip_prefix('@') else {
            out.push(word);
            continue;
        };
        let path = ArgsPath::resolve(raw, resolver.report_dir())?;
        let text = resolver
            .read_args(&path)
            .map_err(|message| ArgsError::Read {
                path: path.to_string(),
                message,
            })?;
        if text.len() > MAX_ARGS_FILE_BYTES {
            return Err(ArgsError::TooBig(path.to_string()).into());
        }
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('@') {
                return Err(ArgsError::Nested(path.to_string()).into());
            }
            out.push(line.to_string());
        }
        if out.len() > MAX_WORDS {
            return Err(ArgsError::TooManyWords.into());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
