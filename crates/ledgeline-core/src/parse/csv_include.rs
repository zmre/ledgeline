//! `include x.csv`: CSV data read as part of a journal, as hledger 2 reads
//! it.
//!
//! The conversion is the native rules engine's ([`crate::rules::exec`]), the
//! one an import uses. What is here is hledger's reading of the `include`
//! around it, settled on hledger 2.0.99 with invented files, 2026-12-23:
//!
//! - **Which rules.** `include x.csv` is converted by `x.csv.rules`, beside
//!   the name the journal gives (beside the link, for a link). Without one
//!   hledger refuses the journal. A `source` rule in it is not followed: the
//!   data is the file the `include` names.
//! - **A rules file.** `include bank.rules` reads the data its `source` rule
//!   names: `./x` and `../x` beside the rules file, `~/x` at home, an absolute
//!   path as it is, and anything else (`x.csv`, `sub/x.csv`) in `~/Downloads`.
//!   The newest match of a glob; nothing at all, silently, when no file
//!   matches. A rules file with no `source` is refused.
//! - **Separator.** The rules' `separator`, else the extension's (`.ssv`,
//!   `.tsv`), else the `include`'s `ssv:`/`tsv:` prefix, else a comma.
//! - **What reaches the entries.** The account aliases in force at the
//!   `include`, and the journal's commodity styles for display. Not its
//!   `decimal-mark`, `commodity` or `D` for *reading* numbers, not its `Y`,
//!   not `apply account`.
//! - **Order.** The entries come in the converter's order (sorted by date;
//!   `newest-first`), where the `include` stands. Balance assertions and
//!   assignments see the whole journal, before and after.
//! - **State.** `.latest` and `.seen` files play no part, and nothing is
//!   written; `archive` does nothing.
//! - **Where an entry is.** The CSV file, from its record's first line to
//!   the line after its last.
//!
//! # What Ledgeline does differently
//!
//! - A `source` with a command (`source … |`) is never run. Rules holding one
//!   are refused, even beside data named directly, where hledger would not
//!   run it either.
//! - Every file is reached and read as an `include`d journal is — through
//!   the vault, never a hidden or system location, never a device — and a
//!   wildcard matches no link.
//! - Data that can't be converted is a [`ParseFinding`] and the rest of the
//!   journal reads, where hledger refuses the whole journal. What would be
//!   refused there too ([`FindingKind::CsvInclude`]) is kept apart from what
//!   only Ledgeline refuses ([`FindingKind::CsvUnread`]).
//!
//! Two failures still refuse the journal, as they do for any include, since
//! the host can put them right and read again: a file not downloaded to this
//! device yet, and one outside the folder a phone was given.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::directives::DataFormat;
use super::{
    Ctx, IncludeRefusal, MAX_INCLUDE_DEPTH, MAX_INCLUDE_FILES, ParseError, admissible_spelling,
    admit_placed, glob_segments_of, hidden_component, hidden_refused, is_glob, linked_out,
    network_refused, parse_journal_source, place_include, place_written, read_failure,
    resolve_placed, to_u32, unplaceable, walk_glob,
};
use crate::model::{DataFile, FindingKind, ParseFinding, SourcePos};
use crate::rules::exec::{self, ExecError, Generated, program};
use crate::vault::{MemVault, Revision, Vault, VaultError, VaultPath};

/// A file an `include` of CSV data read, or looked for: the data, its rules
/// file, and each rules file that one includes.
#[derive(Debug, Clone)]
pub struct DataSource {
    /// Where it is in the vault.
    pub path: VaultPath,
    /// The revision of the bytes read; `None` when it was not there.
    pub revision: Option<Revision>,
    /// For a rules file included itself, what its `source` rule chose.
    choice: Option<Choice>,
}

/// The data a `source` rule named when its rules file was read: a newer match
/// of a glob changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    /// The rules file, by the name it was reached by.
    rules: VaultPath,
    source: String,
    file: Option<VaultPath>,
}

impl Choice {
    /// What the rule names now.
    fn now(&self, vault: &dyn Vault) -> Option<VaultPath> {
        find_source(vault, &self.rules, &self.source)
            .ok()
            .flatten()
            .map(|(path, _)| path)
    }
}

impl DataSource {
    /// Whether reading it again now could give something else: its contents
    /// changed, it appeared or vanished, or a `source` glob now names another
    /// file. Content only, as for a journal.
    #[must_use]
    pub fn changed(&self, vault: &dyn Vault) -> bool {
        let chosen_elsewhere = self
            .choice
            .as_ref()
            .is_some_and(|choice| choice.now(vault) != choice.file);
        let now = || vault.read_pinned(&self.path, None).ok().map(|(_, r)| r);
        chosen_elsewhere
            || match (&self.revision, now()) {
                (None, None) => false,
                (Some(known), Some(now)) => !known.fingerprint.content_matches(&now.fingerprint),
                _ => true,
            }
    }

    /// The data this rules file's `source` rule names now, for a watcher:
    /// the file, or while there is none, the rule's own pattern in the folder
    /// one would appear in. `None` for any other file.
    #[must_use]
    pub fn chosen_now(&self, vault: &dyn Vault) -> Option<VaultPath> {
        let choice = self.choice.as_ref()?;
        choice
            .now(vault)
            .or_else(|| source_place(vault, &choice.rules, &choice.source))
    }
}

/// What an `include` named, once placed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Request {
    /// The name it was reached by, which its rules file sits beside.
    named: VaultPath,
    /// The file, links resolved, as an `include`d journal is recorded.
    file: VaultPath,
    format: DataFormat,
}

/// The CSV data converted in one parse, so a file included twice, or read
/// again to check an edit of the journal, is converted once.
#[derive(Debug, Clone, Default)]
pub(crate) struct CsvConversions(HashMap<Request, Arc<Converted>>);

/// One `include`'s data, converted.
struct Converted {
    /// Every file read or looked for, the data first where there is any.
    files: Vec<DataSource>,
    outcome: Result<Option<Data>, Problem>,
}

impl std::fmt::Debug for Converted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Converted")
            .field("files", &self.files)
            .field("problem", &self.outcome.as_ref().err())
            .finish_non_exhaustive()
    }
}

/// Entries made from a data file.
struct Data {
    file: VaultPath,
    rules: VaultPath,
    generated: Generated,
}

/// Why an `include`'s data could not be read.
#[derive(Debug, Clone)]
struct Problem {
    /// Where, when it is in the data or its rules rather than at the
    /// `include`.
    at: Option<(VaultPath, usize)>,
    kind: FindingKind,
    message: String,
}

impl Problem {
    /// hledger refuses the journal over it too.
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            at: None,
            kind: FindingKind::CsvInclude,
            message: message.into(),
        }
    }

    /// Only Ledgeline doesn't read it.
    fn unread(message: impl Into<String>) -> Self {
        Self {
            kind: FindingKind::CsvUnread,
            ..Self::invalid(message)
        }
    }

    fn at(self, file: &VaultPath, line: usize) -> Self {
        Self {
            at: Some((file.clone(), line)),
            ..self
        }
    }
}

/// Why converting stopped.
enum Stop {
    /// The whole parse fails, as it does for a journal in the same state.
    Fatal(ParseError),
    Problem(Problem),
}

impl From<Problem> for Stop {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

impl Stop {
    /// An `include` error that is the journal's own only when the host can
    /// put it right ([`IncludeRefusal::NotFollowed`]).
    fn of(error: ParseError) -> Self {
        match error.include_refusal() {
            Some(IncludeRefusal::NotFollowed) => Self::Fatal(error),
            Some(_) => Problem::unread(without_prefix(&error)).into(),
            None => Problem::invalid(without_prefix(&error)).into(),
        }
    }
}

/// An include error's message without the `include error: ` in front.
fn without_prefix(error: &ParseError) -> String {
    let text = error.to_string();
    text.strip_prefix("include error: ")
        .map_or(text.clone(), str::to_string)
}

/// Where an `include` line is.
pub(super) struct At<'a> {
    pub source: &'a VaultPath,
    pub source_file: &'a Path,
    pub line: u32,
}

/// Read the data `target` names (one file, no glob) into `ctx`.
///
/// # Errors
/// As the [module docs](self): only for a file the host can fetch or locate.
pub(super) fn include_named(
    target: &str,
    format: DataFormat,
    at: &At<'_>,
    ctx: &mut Ctx,
) -> Result<(), ParseError> {
    let placed = admissible_spelling(target, ctx.vault)
        .and_then(|written| place_include(&written, target, at.source, ctx))
        .and_then(|named| {
            let file = admit_placed(named.clone(), target, at.source, ctx)?;
            Ok(Request {
                named,
                file,
                format,
            })
        });
    match placed {
        Ok(request) => include(request, at, ctx),
        Err(error) => refused(error, at, ctx),
    }
}

/// Read the data file a glob matched, already admitted, into `ctx`.
///
/// # Errors
/// As [`include_named`].
pub(super) fn include_matched(
    file: VaultPath,
    format: DataFormat,
    at: &At<'_>,
    ctx: &mut Ctx,
) -> Result<(), ParseError> {
    let request = Request {
        named: file.clone(),
        file,
        format,
    };
    include(request, at, ctx)
}

/// Record why an `include` of data was refused before anything was read.
///
/// # Errors
/// `error` itself, when the host can put it right.
pub(super) fn refused(error: ParseError, at: &At<'_>, ctx: &mut Ctx) -> Result<(), ParseError> {
    match Stop::of(error) {
        Stop::Fatal(error) => Err(error),
        Stop::Problem(problem) => {
            report(problem, at, ctx);
            Ok(())
        }
    }
}

/// Record that a glob `include` passed over `name`, which hledger would (or,
/// for a folder, may) read as CSV data or rules.
pub(super) fn passed_over(name: &str, at: &At<'_>, ctx: &mut Ctx) {
    report(
        Problem::unread(format!(
            "this wildcard also matches {name}, where hledger may find CSV data or rules. \
             Ledgeline doesn't follow links for a wildcard, or read a name it can't write on \
             every system. Include the files by name instead"
        )),
        at,
        ctx,
    );
}

/// Record an `include` prefix hledger reads as part of the file's name.
pub(super) fn foreign_prefix(at: &At<'_>, ctx: &mut Ctx) {
    report(
        Problem::invalid(
            "hledger reads no such prefix in an include (only csv:, ssv: and tsv:, in lower \
             case) and takes it as part of the file's name; write the file's name alone",
        ),
        at,
        ctx,
    );
}

fn include(request: Request, at: &At<'_>, ctx: &mut Ctx) -> Result<(), ParseError> {
    // A time roll-up's own read wants its time files and no transactions.
    if !ctx.build_time {
        return Ok(());
    }
    let converted = match ctx.csv.0.get(&request) {
        Some(converted) => Arc::clone(converted),
        None => {
            let converted = Arc::new(convert(&request, ctx)?);
            ctx.csv.0.insert(request.clone(), Arc::clone(&converted));
            converted
        }
    };
    for file in &converted.files {
        match ctx.data.iter_mut().find(|known| known.path == file.path) {
            Some(known) => known.choice = known.choice.take().or_else(|| file.choice.clone()),
            None => {
                ctx.data.push(file.clone());
                ctx.data_files.push(DataFile {
                    path: ctx.vault.key(&file.path),
                    rules: None,
                });
            }
        }
    }
    let problem = match &converted.outcome {
        Ok(None) => None,
        Ok(Some(data)) => splice(data, ctx).err(),
        Err(problem) => Some(problem.clone()),
    };
    if let Some(problem) = problem {
        report(problem, at, ctx);
    }
    Ok(())
}

/// Record `problem` as a finding: at its own line of the data or rules, or
/// at the `include`. Text from a file outside the journal's folder stays out
/// of it, as it stays out of every parse error.
fn report(problem: Problem, at: &At<'_>, ctx: &mut Ctx) {
    let is_outside =
        |path: &VaultPath| !path.starts_with(&ctx.include_root) || linked_out(path, ctx).is_some();
    let text_from_outside = is_outside(at.source)
        || problem.at.as_ref().is_some_and(|(file, _)| {
            // A rule's error can quote the data and a row's the rules.
            is_outside(file) || ctx.data.iter().any(|data| is_outside(&data.path))
        });
    let message = if text_from_outside {
        "CSV data included here can't be read as hledger 2 reads it; why is not shown, because a \
         file outside the journal folder is part of it"
            .to_string()
    } else {
        problem.message
    };
    let (source_file, line) = match problem.at {
        Some((file, line)) => (ctx.vault.key(&file), to_u32(line)),
        None => (at.source_file.to_path_buf(), at.line),
    };
    ctx.findings.push(ParseFinding {
        kind: problem.kind,
        source_file,
        line,
        transaction: None,
        account: None,
        message: format!("{message}. Its transactions are missing here"),
    });
}

// ---------------------------------------------------------------------------
// Reading and converting
// ---------------------------------------------------------------------------

/// The files one conversion reads, through the vault.
struct Reader<'c, 'v> {
    ctx: &'c Ctx<'v>,
    files: Vec<DataSource>,
}

impl Reader<'_, '_> {
    /// `path`'s bytes, or `None` when there is no such file, which is
    /// recorded too.
    fn read(&mut self, path: &VaultPath) -> Result<Option<Vec<u8>>, Stop> {
        let mut record = |revision| {
            if !self.files.iter().any(|file| file.path == *path) {
                self.files.push(DataSource {
                    path: path.clone(),
                    revision,
                    choice: None,
                });
            }
        };
        if let Some(text) = self.ctx.overrides.and_then(|map| map.get(path)) {
            record(Some(Revision::of_bytes(text.as_bytes())));
            return Ok(Some(text.clone().into_bytes()));
        }
        match self.ctx.vault.read_pinned(path, None) {
            Ok((bytes, revision)) => {
                record(Some(revision));
                Ok(Some(bytes))
            }
            Err(error) if error.is_not_found() => {
                record(None);
                Ok(None)
            }
            Err(error @ VaultError::NotDownloaded { .. }) => {
                Err(Stop::Fatal(ParseError::Include(format!(
                    "{}: {}",
                    self.ctx.vault.key(path).display(),
                    read_failure(&error)
                ))))
            }
            Err(error) => {
                record(None);
                Err(
                    Problem::unread(format!("{path} can't be read: {}", read_failure(&error)))
                        .into(),
                )
            }
        }
    }

    /// The file `named` is, under the guards every include has, or why it
    /// may not be read.
    fn admit(&self, named: &VaultPath, as_written: &str) -> Result<VaultPath, ParseError> {
        let (path, target) = resolve_placed(self.ctx.vault, named.clone(), as_written)?;
        match hidden_component(&path, &self.ctx.include_root) {
            Some(hidden) if target.is_none() => Err(hidden_refused(as_written, hidden)),
            _ => Ok(path),
        }
    }
}

fn convert(request: &Request, ctx: &Ctx) -> Result<Converted, ParseError> {
    let mut reader = Reader {
        ctx,
        files: Vec::new(),
    };
    let outcome = match converted(request, &mut reader) {
        Ok(data) => Ok(data),
        Err(Stop::Fatal(error)) => return Err(error),
        Err(Stop::Problem(problem)) => Err(problem),
    };
    Ok(Converted {
        files: reader.files,
        outcome,
    })
}

fn converted(request: &Request, reader: &mut Reader) -> Result<Option<Data>, Stop> {
    let missing = |path: &VaultPath| Problem::invalid(format!("{path} was not found"));
    let (file, bytes, rules, program, separator) = match request.format {
        DataFormat::Csv { separator } => {
            let bytes = reader
                .read(&request.file)?
                .ok_or_else(|| missing(&request.file))?;
            let beside = VaultPath::from_spelling(&format!("{}.rules", request.named))
                .map_err(|_| Stop::of(unplaceable(request.named.as_str())))?;
            let (rules, program) = load_rules(&beside, reader)?.ok_or_else(|| {
                Problem::invalid(format!(
                    "{} has no rules file: hledger converts it with {beside}, which was not found",
                    request.file
                ))
            })?;
            refuse_command(&program, &rules)?;
            (request.file.clone(), bytes, rules, program, separator)
        }
        DataFormat::Rules => {
            let (rules, program) =
                load_rules(&request.named, reader)?.ok_or_else(|| missing(&request.named))?;
            let source = refuse_command(&program, &rules)?
                .filter(|source| !source.is_empty())
                .ok_or_else(|| {
                    Problem::invalid(format!(
                        "{rules} names no data: hledger needs a `source` rule in a rules file \
                         that is included directly"
                    ))
                })?;
            let found = find_source(reader.ctx.vault, &request.named, &source);
            // The rules file itself is the first one read.
            if let Some(read) = reader.files.first_mut() {
                read.choice = Some(Choice {
                    rules: request.named.clone(),
                    file: found
                        .as_ref()
                        .ok()
                        .and_then(|found| found.as_ref().map(|(file, _)| file.clone())),
                    source,
                });
            }
            let found = found.map_err(|error| {
                // A phone can't be shown a file in ~/Downloads, so this is
                // never worth refusing the whole journal over.
                let problem = Problem::unread(format!(
                    "the data its `source` rule names can't be read: {}",
                    without_prefix(&error)
                ));
                match source_line(&program) {
                    Some(line) => problem.at(&rules, line),
                    None => problem,
                }
            })?;
            let Some((file, _)) = found else {
                return Ok(None);
            };
            let Some(bytes) = reader.read(&file)? else {
                return Ok(None);
            };
            (file, bytes, rules, program, ',')
        }
    };
    let generated = exec::generate(&program, Path::new(file.as_str()), &bytes, separator)
        .map_err(|error| explained(&error, &file))?;
    Ok(Some(Data {
        file,
        rules,
        generated,
    }))
}

fn source_line(program: &program::Program) -> Option<usize> {
    program
        .settings
        .source
        .as_ref()
        .map(|(_, at)| at.line as usize)
}

const COMMAND_REFUSED: &str = "these rules hold a command (`source … |`), and Ledgeline never runs \
     a command named in a rules file. Run it yourself, and name the file it writes instead";

/// The rules' `source`, or the refusal of one that runs a command.
fn refuse_command(
    program: &program::Program,
    rules: &VaultPath,
) -> Result<Option<String>, Problem> {
    exec::source_pattern(program).map_err(|error| {
        let at = error.at.as_ref();
        let file = at
            .and_then(|at| VaultPath::from_spelling(&at.file.to_string_lossy()).ok())
            .unwrap_or_else(|| rules.clone());
        Problem::unread(COMMAND_REFUSED).at(&file, at.map_or(1, |at| at.line as usize))
    })
}

/// The rules engine's error as a problem at its row of `data`, or its rule.
fn explained(error: &ExecError, data: &VaultPath) -> Problem {
    let problem = if error.unsupported {
        Problem::unread(error.message.clone())
    } else {
        Problem::invalid(error.message.clone())
    };
    let row = error.record.map(|(_, line)| line).or(error.data_line);
    let rule = error.at.as_ref().and_then(|at| {
        let file = VaultPath::from_spelling(&at.file.to_string_lossy()).ok()?;
        Some((file, at.line as usize))
    });
    match (row, rule) {
        (Some(line), Some((rules, rule))) => Problem {
            message: format!("{} (the rule is at {rules}:{rule})", problem.message),
            ..problem
        }
        .at(data, line),
        (Some(line), None) => problem.at(data, line),
        (None, Some((rules, line))) => problem.at(&rules, line),
        (None, None) => Problem {
            message: format!("{data} can't be converted: {}", problem.message),
            ..problem
        },
    }
}

/// The rules file `named` and everything it includes, or `None` when it is
/// not there. Each file is named by its vault path in locations.
fn load_rules(
    named: &VaultPath,
    reader: &mut Reader,
) -> Result<Option<(VaultPath, program::Program)>, Stop> {
    let path = reader.admit(named, named.as_str()).map_err(Stop::of)?;
    let Some(bytes) = reader.read(&path)? else {
        return Ok(None);
    };
    let text = utf8(bytes).map_err(|message| Problem::invalid(format!("{path}: {message}")))?;
    let mut files = IncludedRules {
        reader,
        resolved: HashMap::from([(PathBuf::from(named.as_str()), path.clone())]),
        read: 0,
        stopped: None,
        guarded: false,
        command: None,
    };
    let loaded = program::load_text(Path::new(named.as_str()), &text, &mut files);
    let IncludedRules {
        stopped,
        guarded,
        command,
        ..
    } = files;
    if let Some(stop) = stopped {
        return Err(stop);
    }
    let program = loaded.map_err(|error| {
        // hledger may read rules this parser finds fault with, so a command
        // in them is refused as one: what is refused so is never handed to
        // hledger ([`Journal::unread_data`]).
        command
            .or_else(|| command_line(&text).map(|line| (path.clone(), line)))
            .map_or_else(
                || explained(&error.unsupported_if(guarded), &path),
                |(file, line)| Problem::unread(COMMAND_REFUSED).at(&file, line),
            )
    })?;
    Ok(Some((path, program)))
}

/// The 1-based line of the first `source` rule in `text` with a command.
fn command_line(text: &str) -> Option<usize> {
    text.lines()
        .position(|line| {
            line.trim_start()
                .strip_prefix("source")
                .is_some_and(|rest| rest.starts_with([' ', '\t', '|']) && rest.contains('|'))
        })
        .map(|at| at + 1)
}

fn utf8(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| "it is not valid UTF-8".to_string())
}

/// The rules files a rules file includes: beside the including file's name
/// (hledger resolves no link first, and expands neither `~` nor a glob).
struct IncludedRules<'r, 'c, 'v> {
    reader: &'r mut Reader<'c, 'v>,
    /// Each file's name to the file it is.
    resolved: HashMap<PathBuf, VaultPath>,
    read: usize,
    /// Why the whole conversion stops, when that is more than one bad line.
    stopped: Option<Stop>,
    /// A guard refused a file hledger would have read.
    guarded: bool,
    /// The first `source … |` in a file read.
    command: Option<(VaultPath, usize)>,
}

impl program::RulesFiles for IncludedRules<'_, '_, '_> {
    fn include(
        &mut self,
        from: &Path,
        target: &str,
        depth: usize,
    ) -> Result<(PathBuf, String), String> {
        self.read += 1;
        if depth > MAX_INCLUDE_DEPTH || self.read > MAX_INCLUDE_FILES {
            self.guarded = true;
            return Err("too many rules files include each other".to_string());
        }
        if target.starts_with('~') {
            return Err("hledger doesn't read ~ as your home folder here".to_string());
        }
        let vault = self.reader.ctx.vault;
        let admitted = (|| {
            if crate::vault::network_or_device(target) {
                return Err(network_refused(target));
            }
            let folder = VaultPath::from_spelling(&from.to_string_lossy())
                .ok()
                .and_then(|from| from.parent())
                .unwrap_or_default();
            let named = place_written(vault, &folder, target).ok_or_else(|| unplaceable(target))?;
            let file = self.reader.admit(&named, target)?;
            Ok((named, file))
        })();
        let (named, file) = admitted.map_err(|error| match Stop::of(error) {
            fatal @ Stop::Fatal(_) => {
                self.stopped = Some(fatal);
                "it is outside the folder".to_string()
            }
            Stop::Problem(problem) => {
                self.guarded |= problem.kind == FindingKind::CsvUnread;
                problem.message
            }
        })?;
        let bytes = match self.reader.read(&file) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Err("it was not found".to_string()),
            Err(Stop::Problem(problem)) => return Err(problem.message),
            Err(fatal) => {
                self.stopped = Some(fatal);
                return Err("it is not downloaded".to_string());
            }
        };
        let name = PathBuf::from(named.as_str());
        let text = utf8(bytes)?;
        self.command = self
            .command
            .take()
            .or_else(|| command_line(&text).map(|line| (file.clone(), line)));
        self.resolved.insert(name.clone(), file);
        Ok((name, text))
    }

    fn same_file(&self, a: &Path, b: &Path) -> bool {
        a == b || (self.resolved.contains_key(a) && self.resolved.get(a) == self.resolved.get(b))
    }
}

/// `source` as a path: hledger looks for a bare name in `~/Downloads`.
fn source_spelling(source: &str) -> String {
    let from_rules = source.starts_with("./") || source.starts_with("../");
    let rooted = source.starts_with('~') || Path::new(source).is_absolute();
    if from_rules || rooted {
        source.to_string()
    } else {
        format!("~/Downloads/{source}")
    }
}

/// Where `source` points, its pattern unexpanded.
fn source_place(vault: &dyn Vault, rules: &VaultPath, source: &str) -> Option<VaultPath> {
    let written = admissible_spelling(&source_spelling(source), vault).ok()?;
    place_written(vault, &rules.parent().unwrap_or_default(), &written)
}

/// The file `source` names in the rules file `rules` (by the name it was
/// reached by), and when it was last changed: the newest match of a glob, a
/// tie going to the last name. `None` when nothing matches.
///
/// # Errors
/// A [`ParseError`] for a file the include guards refuse.
fn find_source(
    vault: &dyn Vault,
    rules: &VaultPath,
    source: &str,
) -> Result<Option<(VaultPath, Option<std::time::SystemTime>)>, ParseError> {
    let written = admissible_spelling(&source_spelling(source), vault)?;
    let folder = rules.parent().unwrap_or_default();
    let place =
        |written: &str| place_written(vault, &folder, written).ok_or_else(|| unplaceable(source));
    // No hidden check of its own below: a glob matches no hidden name, and
    // the guards follow for the file that wins.
    let candidates = if is_glob(&written) {
        let segments = glob_segments_of(&written, cfg!(windows));
        let literal = segments
            .iter()
            .position(|segment| is_glob(segment))
            .unwrap_or(segments.len());
        let mut base = segments[..literal].join("/");
        if written.starts_with(['/', '\\']) {
            base.insert(0, '/');
        }
        let base = place(&base)?;
        if base.is_outside() {
            resolve_placed(vault, base.clone(), source)?;
        }
        walk_glob(vault, base, &segments[literal..], false)?.0
    } else {
        vec![place(&written)?]
    };
    let changed = |path: &VaultPath| {
        vault
            .stat(path)
            .ok()
            .flatten()
            .and_then(|entry| entry.modified_time())
    };
    let Some((modified, named)) = candidates
        .into_iter()
        .map(|path| (changed(&path), path))
        .max()
    else {
        return Ok(None);
    };
    let (path, target) = resolve_placed(vault, named, source)?;
    match hidden_component(&path, &folder) {
        Some(hidden) if target.is_none() => Err(hidden_refused(source, hidden)),
        _ => Ok(Some((path, modified))),
    }
}

// ---------------------------------------------------------------------------
// Joining the journal
// ---------------------------------------------------------------------------

/// Read `data`'s entries into `ctx`, each at its CSV record's lines.
fn splice(data: &Data, ctx: &mut Ctx) -> Result<(), Problem> {
    let entries = &data.generated.entries;
    // The entries are read with no vault to include from and none of the
    // journal's directives but the aliases, as hledger reads them.
    let vault = MemVault::with_root("");
    let main = VaultPath::default();
    let mut own = Ctx::new(&vault, &main, PathBuf::new(), None);
    own.alias_rules.clone_from(&ctx.alias_rules);
    // The journal's `type: G` accounts say how a lot sale balances.
    let gains = ctx.declared_gain_accounts();
    own.accounts = ctx
        .accounts
        .iter()
        .filter(|declared| gains.contains(&declared.name.0))
        .cloned()
        .collect();
    let invalid = |error: &ExecError| explained(error, &data.file);
    let read = parse_journal_source(&data.generated.text(), "", &main, &mut own);
    if let Err(error) = read {
        let error = data
            .generated
            .locate(data.file.as_str(), &error.to_string());
        return Err(invalid(&error));
    }
    if own.transactions.len() != entries.len() {
        return Err(Problem::unread(format!(
            "{} makes entries that can't be told apart",
            data.file
        )));
    }
    // An assignment on a posting with a date of its own is one hledger
    // refuses, and the whole journal's assignments are worked out together.
    let undatable = own.transactions.iter().position(|txn| {
        txn.postings
            .iter()
            .any(|posting| posting.is_balance_assignment() && posting.date.is_some())
    });
    if let Some(at) = undatable {
        return Err(Problem::invalid(
            "a balance with no amount can't be on a posting with a date of its own",
        )
        .at(&data.file, entries[at].1.line));
    }

    let source_file = ctx.vault.key(&data.file);
    let rules = ctx.vault.key(&data.rules);
    if let Some(known) = ctx.data_files.iter_mut().find(|f| f.path == source_file) {
        known.rules = Some(rules);
    }
    let first = ctx.transactions.len();
    let findings = own.findings.into_iter().map(|finding| ParseFinding {
        source_file: source_file.clone(),
        line: finding
            .transaction
            .and_then(|at| entries.get(at))
            .map_or(1, |(_, origin)| to_u32(origin.line)),
        transaction: finding.transaction.map(|at| first + at),
        ..finding
    });
    ctx.findings.extend(findings);
    for (mut txn, (_, origin)) in own.transactions.into_iter().zip(entries) {
        let line = |line: usize| SourcePos {
            line: to_u32(line),
            column: 1,
        };
        ctx.tindex += 1;
        txn.index = crate::model::Tindex(ctx.tindex);
        txn.source_file.clone_from(&source_file);
        txn.source_span = (line(origin.line), line(origin.end));
        for posting in &mut txn.postings {
            if let Some(assertion) = &mut posting.balance_assertion {
                assertion.position = line(origin.line);
            }
        }
        ctx.transactions.push(txn);
    }
    Ok(())
}
