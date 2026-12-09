//! `embed FILE.md… [--check] [--prune] [--images inline|files] [--today D]`:
//! run each report's blocks and write their snapshots into it (plan 57 §5,
//! §4.3).
//!
//! Each block runs on hledger, renders with snapshot colours (template
//! blocks read their `file=` through the root's vault) and lands in its
//! region; a block that fails gets a `[!CAUTION]` callout. The report is
//! written only if it changed, and only if nobody changed it meanwhile.
//! `files` mode writes `<stem>.snapshots/<id>.svg` and removes the SVGs no
//! longer linked. A report whose journal can't be resolved or passes no
//! pre-flight is left as it is; any failed block makes the run exit 1.
//! `--check` writes nothing and exits 1 when anything would
//! change (CI). `--prune` also removes orphan `.snapshots/` folders (no
//! report beside them) under each root, `lr-*.svg` files only.
//!
//! Lines on stdout: `path: updated (…)`, `path: unchanged`, `path: stale
//! (…)` with `--check`; problems on stderr. Exit 0, 1 (problems, or stale
//! under `--check`), 2 (usage, no hledger).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ledgeline_core::vault::VaultPath;
use reporter_core::blocks::KindId;
use reporter_core::report::SnapshotImages;
use reporter_core::snapshot::{
    self, Changes, Outcome, Request, StoreError, orphan_folders, prune_folder, resolve_images,
};
use reporter_core::{Block, DataSpec, Inputs, RenderContext, Report, ThemeMode, render_block};

use crate::render::is_iso_date;
use crate::session::{Session, find_root, source_line};
use crate::{EmbedArgs, ImageMode, PROBLEMS, out, usage};

/// How one report went.
enum Done {
    Unchanged,
    Changed(Changes),
}

pub fn run(args: &EmbedArgs) -> ExitCode {
    let today = match &args.today {
        Some(day) if is_iso_date(day) => day.clone(),
        Some(day) => return usage(&format!("--today {day}: expected YYYY-MM-DD")),
        None => chrono::Local::now().date_naive().to_string(),
    };
    let root_arg = match &args.root {
        Some(root) => match std::fs::canonicalize(root) {
            Ok(dir) if dir.is_dir() => Some(dir),
            _ => return usage(&format!("{} is not a folder", root.display())),
        },
        None => None,
    };
    let mut files = Vec::new();
    for file in &args.files {
        match std::fs::canonicalize(file) {
            Ok(path) if path.is_file() => files.push(path),
            Ok(_) => return usage(&format!("{} is not a file", file.display())),
            Err(error) => return usage(&format!("{}: {error}", file.display())),
        }
    }
    // One session per root, so the engine's cache and the root's scans are
    // shared by the reports in it.
    let mut sessions: BTreeMap<PathBuf, Session> = BTreeMap::new();
    let mut problems = 0usize;
    let mut stale = 0usize;
    let mut lines = String::new();
    for file in &files {
        let dir = root_arg.clone().unwrap_or_else(|| {
            find_root(&file.parent().map(Path::to_path_buf).unwrap_or_default())
        });
        let session = sessions
            .entry(dir.clone())
            .or_insert_with(|| Session::new(dir));
        let Some(path) = session.vault_path(file) else {
            return usage(&format!("{} is not inside --root", file.display()));
        };
        let result = embed_one(session, &path, args, &today).map(|(done, failed)| {
            // A failed block makes the run fail (exit 1), even when its
            // caution was written: CI should notice (Patrick's review).
            if failed {
                problems += 1;
            }
            done
        });
        match result {
            Ok(Done::Unchanged) => lines.push_str(&format!("{path}: unchanged\n")),
            Ok(Done::Changed(changes)) => {
                let verb = if args.check {
                    stale += 1;
                    "stale"
                } else {
                    "updated"
                };
                lines.push_str(&format!("{path}: {verb} ({})\n", describe(&changes)));
            }
            Err(Failure::Usage(message)) => return usage(&message),
            Err(Failure::Problem(message)) => {
                problems += 1;
                eprintln!("error: {path}: {message}");
            }
        }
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
                match prune_folder(session.root(), &folder, args.check) {
                    Ok(changes) if changes.is_empty() => {}
                    Ok(changes) => {
                        let verb = if args.check {
                            stale += 1;
                            "would prune"
                        } else {
                            "pruned"
                        };
                        lines.push_str(&format!("{folder}: {verb} ({})\n", describe(&changes)));
                    }
                    Err(error) => {
                        problems += 1;
                        eprintln!("error: {folder}: {error}");
                    }
                }
            }
        }
    }
    out(&lines);
    if problems > 0 || stale > 0 {
        ExitCode::from(PROBLEMS)
    } else {
        ExitCode::SUCCESS
    }
}

enum Failure {
    /// Stop everything, exit 2.
    Usage(String),
    /// This report failed, exit 1.
    Problem(String),
}

fn embed_one(
    session: &Session,
    path: &VaultPath,
    args: &EmbedArgs,
    today: &str,
) -> Result<(Done, bool), Failure> {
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
    // No journal, or one the pre-flight refuses: every block would fail the
    // same way, so keep the snapshots already there rather than overwrite
    // them all with one error (Patrick's review, 2026-12-07).
    let inputs = root
        .resolve_journals(path, &report.frontmatter)
        .and_then(|journals| root.preflight(&journals.paths))
        .map_err(|error| Failure::Problem(format!("{error}; nothing written")))?;
    let (hints, hint_warnings) = inputs.account_hints();
    for warning in &hint_warnings {
        eprintln!("warning: {path}: {warning}");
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
    if specs.iter().any(|s| matches!(s, Ok(DataSpec::Hledger(_))))
        && let Err(error) = session.engine()
    {
        return Err(Failure::Usage(error.to_string()));
    }
    let mut failed = false;
    let mut outcomes = BTreeMap::new();
    for (block, spec) in report.blocks.iter().zip(specs) {
        let outcome = match spec {
            Err(error) => Outcome::Failed(error.to_string()),
            Ok(spec) => run_block(session, path, block, &spec, &inputs, &base),
        };
        if let Outcome::Failed(message) = &outcome {
            failed = true;
            eprintln!(
                "error: {path}:{}: {}: {}",
                source_line(block),
                block.id,
                message.lines().next().unwrap_or_default()
            );
        }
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
    }
    // A concurrent edit (StoreError::Changed) says "try again" itself.
    let changes = snapshot::write(root, path, &revision, &embedded, args.check)
        .map_err(|e: StoreError| Failure::Problem(e.to_string()))?;
    if failed && !args.check {
        // The callouts are written; the run still fails, so CI notices.
        eprintln!("note: {path}: failed blocks were embedded as cautions");
    }
    let done = if changes.is_empty() {
        Done::Unchanged
    } else {
        Done::Changed(changes)
    };
    Ok((done, failed))
}

/// One block run and rendered for a snapshot.
fn run_block(
    session: &Session,
    path: &VaultPath,
    block: &Block,
    spec: &DataSpec,
    inputs: &Inputs,
    base: &RenderContext,
) -> Outcome {
    let table = match session.run(spec, inputs) {
        Ok(table) => table,
        Err(error) => return Outcome::Failed(error),
    };
    let mut ctx = RenderContext {
        id: block.id.clone(),
        ..base.clone()
    };
    for display in &block.body.displays {
        if display.kind.is_some_and(|k| k.id == KindId::Template)
            && let Some(file) = display.option("file")
        {
            let source = session
                .root()
                .template_source(path, file)
                .map_err(|e| e.to_string());
            ctx.templates.insert(file.to_string(), source);
        }
    }
    let render = render_block(&block.body, &table, &ctx);
    for warning in render.parts.iter().flat_map(|p| &p.warnings) {
        eprintln!("warning: {path}: {}: {warning}", block.id);
    }
    Outcome::rendered(render, table)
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
