//! `embed FILE.md… [--check] [--prune] [--images inline|files] [--today D]
//! [--inside-only] [--json]`: run each report's blocks and write their
//! snapshots into it.
//!
//! Each block runs on hledger, renders with snapshot colours (template
//! blocks read their `file=` through the root's vault) and lands in its
//! region; a block that fails gets a `[!CAUTION]` callout. The report is
//! written only if it changed, and only if nobody changed it meanwhile.
//! `files` mode writes `<stem>.snapshots/<id>.svg` and removes the SVGs no
//! longer linked. A report whose journal can't be resolved or passes no
//! pre-flight is left as it is; any failed block makes the run fail.
//! `--check` writes nothing and exits 1 when anything would
//! change (CI). `--prune` also removes orphan `.snapshots/` folders (no
//! report beside them) under each root, `lr-*.svg` files only.
//! `--inside-only` refuses a report that reads anything outside its folder,
//! before the file is opened.
//!
//! Lines on stdout: `path: updated (…)`, `path: unchanged`, `path: stale
//! (…)` with `--check`; problems and notes on stderr. With `--json`, stdout
//! is one JSON object instead ([`Run::to_json`]) and stderr is the same.
//!
//! Exit codes, the first that applies: 2 (usage, no hledger), 1 (a report or
//! folder that failed; under `--check` also stale or a failed block), 4 (a
//! report changed on disk while its blocks ran), 3 (all embedded, some with
//! failed blocks), 0.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ledgeline_core::parse::IncludeRefusal;
use ledgeline_core::vault::VaultPath;
use reporter_core::report::SnapshotImages;
use reporter_core::root::InputsError;
use reporter_core::snapshot::{
    self, Changes, Outcome, Request, StoreError, orphan_folders, prune_folder, resolve_images,
};
use reporter_core::{Block, DataSpec, Inputs, RenderContext, Report, ThemeMode, render_block};
use serde_json::{Value, json};

use crate::render::is_iso_date;
use crate::session::{Session, find_root, local_today, outside_notice, source_line};
use crate::{BLOCKS_FAILED, CHANGED_ON_DISK, EmbedArgs, ImageMode, PROBLEMS, out, usage};

/// How one report went.
enum Status {
    Unchanged,
    /// Written.
    Updated,
    /// Would be written (`--check`).
    Stale,
    /// It changed on disk meanwhile; not written.
    ChangedOnDisk(String),
    /// Stopped by an error, nearly always before anything was written
    /// ([`Details::changes`] says).
    Failed(String),
}

/// One block's part in it.
struct BlockResult {
    id: String,
    line: usize,
    error: Option<String>,
    warnings: Vec<String>,
}

/// What is known of a report before (and however) its embedding ends.
#[derive(Default)]
struct Details {
    blocks: Vec<BlockResult>,
    /// Files read from outside the folder, as [`Inputs::outside_files`]
    /// names them.
    outside: Vec<String>,
    warnings: Vec<String>,
    /// What was (with `--check`, would be) written and removed.
    changes: Changes,
}

struct ReportResult {
    path: VaultPath,
    status: Status,
    details: Details,
}

/// An orphan folder's cleanup.
struct Pruned {
    folder: VaultPath,
    changes: Changes,
    error: Option<String>,
}

/// Everything a run did, as far as it got.
#[derive(Default)]
struct Run {
    reports: Vec<ReportResult>,
    pruned: Vec<Pruned>,
}

pub fn run(args: &EmbedArgs) -> ExitCode {
    let mut run = Run::default();
    // What was done before a usage error is still reported.
    let error = embed_all(args, &mut run).err();
    out(&if args.json {
        format!("{:#}\n", run.to_json(args.check, error.as_deref()))
    } else {
        run.lines(args.check)
    });
    match error {
        Some(message) => usage(&message),
        None => ExitCode::from(run.exit_code(args.check)),
    }
}

/// Embed every report, then prune.
///
/// # Errors
/// A usage or I/O error that stops the run (exit 2).
fn embed_all(args: &EmbedArgs, run: &mut Run) -> Result<(), String> {
    let today = match &args.today {
        Some(day) if is_iso_date(day) => day.clone(),
        Some(day) => return Err(format!("--today {day}: expected YYYY-MM-DD")),
        None => local_today(),
    };
    let root_arg = match &args.root {
        Some(root) => match std::fs::canonicalize(root) {
            Ok(dir) if dir.is_dir() => Some(dir),
            _ => return Err(format!("{} is not a folder", root.display())),
        },
        None => None,
    };
    let files = args
        .files
        .iter()
        .map(|file| match std::fs::canonicalize(file) {
            Ok(path) if path.is_file() => Ok(path),
            Ok(_) => Err(format!("{} is not a file", file.display())),
            Err(error) => Err(format!("{}: {error}", file.display())),
        })
        .collect::<Result<Vec<_>, _>>()?;
    // One session per root, so the engine's cache and the root's scans are
    // shared by the reports in it.
    let mut sessions: BTreeMap<PathBuf, Session> = BTreeMap::new();
    for file in &files {
        let dir = root_arg.clone().unwrap_or_else(|| {
            find_root(&file.parent().map(Path::to_path_buf).unwrap_or_default())
        });
        let session = sessions.entry(dir.clone()).or_insert_with(|| {
            let session = if args.inside_only {
                Session::inside_only(dir)
            } else {
                Session::new(dir)
            };
            session.with_today(args.today.as_deref())
        });
        let Some(path) = session.vault_path(file) else {
            return Err(format!("{} is not inside --root", file.display()));
        };
        let mut details = Details::default();
        let status = match embed_one(session, &path, args, &today, &mut details) {
            Ok(()) if details.changes.is_empty() => Status::Unchanged,
            Ok(()) if args.check => Status::Stale,
            Ok(()) => Status::Updated,
            Err(Failure::Usage(message)) => return Err(message),
            Err(Failure::ChangedOnDisk(message)) => Status::ChangedOnDisk(message),
            Err(Failure::Problem(message)) => Status::Failed(message),
        };
        if let Status::ChangedOnDisk(message) | Status::Failed(message) = &status {
            eprintln!("error: {path}: {message}");
        }
        run.reports.push(ReportResult {
            path,
            status,
            details,
        });
    }
    if args.prune {
        for session in sessions.values() {
            let (orphans, truncated) = orphan_folders(session.root());
            if truncated {
                eprintln!(
                    "warning: the folder is larger than the scan's budget; some orphan folders may be missed"
                );
            }
            for folder in orphans {
                let mut changes = Changes::default();
                let error = prune_folder(session.root(), &folder, args.check, &mut changes)
                    .err()
                    .map(|error| error.to_string());
                if let Some(error) = &error {
                    eprintln!("error: {folder}: {error}");
                }
                if error.is_some() || !changes.is_empty() {
                    run.pruned.push(Pruned {
                        folder,
                        changes,
                        error,
                    });
                }
            }
        }
    }
    Ok(())
}

impl Run {
    fn exit_code(&self, check: bool) -> u8 {
        let failed = self.reports.iter().any(|r| match r.status {
            Status::Failed(_) | Status::Stale => true,
            Status::Unchanged | Status::Updated | Status::ChangedOnDisk(_) => false,
        }) || self.pruned.iter().any(|p| check || p.error.is_some());
        let changed = self
            .reports
            .iter()
            .any(|r| matches!(r.status, Status::ChangedOnDisk(_)));
        let block_failed = self
            .reports
            .iter()
            .flat_map(|r| &r.details.blocks)
            .any(|b| b.error.is_some());
        if failed || (check && block_failed) {
            PROBLEMS
        } else if changed {
            CHANGED_ON_DISK
        } else if block_failed {
            BLOCKS_FAILED
        } else {
            0
        }
    }

    /// A line per report and pruned folder; failures are on stderr.
    fn lines(&self, check: bool) -> String {
        let reports = self.reports.iter().filter_map(|report| {
            let path = &report.path;
            let changes = &report.details.changes;
            match &report.status {
                Status::Unchanged => Some(format!("{path}: unchanged\n")),
                Status::Updated => Some(format!("{path}: updated ({})\n", describe(changes))),
                Status::Stale => Some(format!("{path}: stale ({})\n", describe(changes))),
                Status::ChangedOnDisk(_) | Status::Failed(_) => None,
            }
        });
        let verb = if check { "would prune" } else { "pruned" };
        let pruned = self
            .pruned
            .iter()
            .filter(|p| p.error.is_none())
            .map(|p| format!("{}: {verb} ({})\n", p.folder, describe(&p.changes)));
        reports.chain(pruned).collect()
    }

    /// `--json`: `docs/reporter/cli.md` documents it, and other programs
    /// read it, so keys are only ever added.
    fn to_json(&self, check: bool, error: Option<&str>) -> Value {
        json!({
            "error": error,
            "reports": self
                .reports
                .iter()
                .map(|r| r.to_json(check))
                .collect::<Vec<_>>(),
            "pruned": self.pruned.iter().map(Pruned::to_json).collect::<Vec<_>>(),
        })
    }
}

impl ReportResult {
    fn to_json(&self, check: bool) -> Value {
        let (status, error) = match &self.status {
            Status::Unchanged => ("unchanged", None),
            Status::Updated => ("updated", None),
            Status::Stale => ("stale", None),
            Status::ChangedOnDisk(error) => ("changed-on-disk", Some(error)),
            Status::Failed(error) => ("failed", Some(error)),
        };
        let changes = &self.details.changes;
        json!({
            "path": self.path.to_string(),
            "status": status,
            "written": !check && changes.report,
            "images": {
                "written": names(&changes.written),
                "removed": names(&changes.removed),
            },
            "error": error,
            "blocks": self
                .details
                .blocks
                .iter()
                .map(BlockResult::to_json)
                .collect::<Vec<_>>(),
            "outside": self.details.outside,
            "warnings": self.details.warnings,
        })
    }
}

impl BlockResult {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "line": self.line,
            "error": self.error,
            "warnings": self.warnings,
        })
    }
}

impl Pruned {
    fn to_json(&self) -> Value {
        json!({
            "folder": self.folder.to_string(),
            "removed": names(&self.changes.removed),
            "error": self.error,
        })
    }
}

fn names(paths: &[VaultPath]) -> Vec<String> {
    paths.iter().map(ToString::to_string).collect()
}

enum Failure {
    /// Stop everything, exit 2.
    Usage(String),
    /// The report changed on disk while its blocks ran.
    ChangedOnDisk(String),
    /// This report failed.
    Problem(String),
}

/// Why a report's journals can't be used. What `--inside-only` refuses is
/// said in its own terms.
fn inputs_failure(error: &InputsError, args: &EmbedArgs) -> Failure {
    let why = match error {
        InputsError::BadEntry {
            entry,
            refusal: Some(IncludeRefusal::NotFollowed),
            ..
        } if args.inside_only => {
            format!("journal `{entry}`: it is outside the folder, which --inside-only refuses")
        }
        InputsError::Refused {
            journal,
            refusal: Some(IncludeRefusal::NotFollowed),
            ..
        } if args.inside_only => format!(
            "{journal} includes a file outside the folder, which --inside-only refuses \
             (`ledgeline-reporter check` lists such files)"
        ),
        // CSV data and its rules: the parser says why in a phone's words, and
        // no guard is named.
        InputsError::Refused { message, .. }
            if args.inside_only && message.contains("can't be read on this device") =>
        {
            format!("{error} (--inside-only refuses files outside the folder)")
        }
        // A journal it refuses has no includes to tell the standalone ones by.
        InputsError::NoJournal { candidates } if args.inside_only && candidates.len() > 1 => {
            format!(
                "{error}. With --inside-only, a journal that reads a file outside the folder \
                 can't be told from the ones it includes"
            )
        }
        other => other.to_string(),
    };
    Failure::Problem(format!("{why}; nothing written"))
}

fn embed_one(
    session: &Session,
    path: &VaultPath,
    args: &EmbedArgs,
    today: &str,
    details: &mut Details,
) -> Result<(), Failure> {
    let root = session.root();
    let (bytes, revision) = root
        .vault()
        .read_pinned(path, Some(reporter_core::root::MAX_REPORT_BYTES))
        .map_err(|e| Failure::Usage(format!("{path}: {e}")))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| Failure::Usage(format!("{path} is not UTF-8 text")))?;
    let report = Report::parse(&text);
    if !report.is_report() {
        return Err(Failure::Problem(
            "not a report (no `type: report` in its frontmatter); nothing written".to_string(),
        ));
    }
    for warning in &report.warnings {
        eprintln!("warning: {path}: {warning}");
        details.warnings.push(warning.to_string());
    }
    // No journal, or one the pre-flight refuses: every block would fail the
    // same way, so keep the snapshots already there rather than overwrite
    // them all with one error (Patrick's review, 2026-12-07).
    let inputs = root
        .resolve_journals(path, &report.frontmatter)
        .and_then(|journals| root.preflight(&journals.paths))
        .map_err(|error| inputs_failure(&error, args))?;
    details.outside = inputs.outside_files().to_vec();
    if let Some(notice) = outside_notice(&inputs) {
        eprintln!("note: {path}: {notice}");
    }
    let (hints, hint_warnings) = inputs.account_hints();
    for warning in &hint_warnings {
        eprintln!("warning: {path}: {warning}");
        details.warnings.push(warning.to_string());
    }
    // What every block's render shares; each gets its own id.
    let base = RenderContext {
        theme: ThemeMode::Snapshot,
        today: Some(today.to_string()),
        hints,
        ..RenderContext::new(String::new())
    };
    let specs: Vec<_> = report
        .blocks
        .iter()
        .map(|b| session.spec(path, b))
        .collect();
    if specs
        .iter()
        .any(|s| s.as_ref().is_ok_and(|spec| session.needs_hledger(spec)))
        && let Err(error) = session.engine()
    {
        return Err(Failure::Usage(error.to_string()));
    }
    let mut failed = false;
    let mut outcomes = BTreeMap::new();
    for (block, spec) in report.blocks.iter().zip(specs) {
        let (outcome, rendered) = match spec {
            Err(error) => (Outcome::Failed(error.to_string()), Vec::new()),
            Ok(spec) => run_block(session, path, block, &spec, &inputs, &base),
        };
        let written = block.body.warnings.iter().map(ToString::to_string);
        let warnings: Vec<String> = written.chain(rendered).collect();
        for warning in &warnings {
            eprintln!("warning: {path}: {}: {warning}", block.id);
        }
        let mut result = BlockResult {
            id: block.id.clone(),
            line: block.line,
            error: None,
            warnings,
        };
        if let Outcome::Failed(message) = &outcome {
            failed = true;
            eprintln!(
                "error: {path}:{}: {}: {}",
                source_line(block),
                block.id,
                message.lines().next().unwrap_or_default()
            );
            result.error = Some(message.clone());
        }
        details.blocks.push(result);
        outcomes.insert(block.id.clone(), outcome);
    }
    let images = match args.images {
        Some(ImageMode::Inline) => SnapshotImages::Inline,
        Some(ImageMode::Files) => SnapshotImages::Files,
        None => resolve_images(&report, root, None),
    };
    let stem = snapshot::store::report_stem(path).unwrap_or_default();
    let now = || {
        chrono::Local::now()
            .format("%Y-%m-%dT%H:%M:%S%:z")
            .to_string()
    };
    let embedded = snapshot::embed(
        &report,
        &outcomes,
        &Request {
            images,
            report_stem: &stem,
            now: &now,
        },
    )
    .map_err(|e| Failure::Problem(e.to_string()))?;
    for warning in &embedded.warnings {
        eprintln!("warning: {path}: {warning}");
        details.warnings.push(warning.to_string());
    }
    snapshot::write(
        root,
        path,
        &revision,
        &embedded,
        args.check,
        &mut details.changes,
    )
    .map_err(|e| match e {
        // It says "try again" itself.
        StoreError::Changed(_) => Failure::ChangedOnDisk(e.to_string()),
        _ => Failure::Problem(e.to_string()),
    })?;
    if failed && !args.check {
        // The callouts are written; the run still fails, so CI notices.
        eprintln!("note: {path}: failed blocks were embedded as cautions");
    }
    Ok(())
}

/// One block run and rendered for a snapshot, and its warnings.
fn run_block(
    session: &Session,
    path: &VaultPath,
    block: &Block,
    spec: &DataSpec,
    inputs: &Inputs,
    base: &RenderContext,
) -> (Outcome, Vec<String>) {
    let table = match session.run(spec, inputs) {
        Ok(table) => table,
        Err(error) => return (Outcome::Failed(error), Vec::new()),
    };
    let ctx = RenderContext {
        id: block.id.clone(),
        templates: session.root().block_templates(path, &block.body),
        ..base.clone()
    };
    let render = render_block(&block.body, &table, &ctx);
    let warnings = render
        .parts
        .iter()
        .flat_map(|p| &p.warnings)
        .map(ToString::to_string)
        .collect();
    (Outcome::rendered(render, table), warnings)
}

fn describe(changes: &Changes) -> String {
    let mut parts = Vec::new();
    if changes.report {
        parts.push("report".to_string());
    }
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    if !changes.written.is_empty() {
        parts.push(format!("{} written", count(changes.written.len(), "image")));
    }
    if !changes.removed.is_empty() {
        parts.push(format!("{} removed", count(changes.removed.len(), "image")));
    }
    if let Some(folder) = &changes.folder_removed {
        parts.push(format!("{folder} removed"));
    }
    parts.join(", ")
}
