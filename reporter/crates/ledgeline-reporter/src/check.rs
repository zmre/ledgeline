//! `check [ROOT] [--run]`: every report under a folder, validated without
//! writing anything.
//!
//! For each `type: report` markdown file (dot-folders, `node_modules`,
//! `target`, `build` and `dist` are skipped, and no symlink is followed):
//! frontmatter and block warnings are listed (and a `journal:` entry that
//! starts with `/`, which depends on the folder opened; plan 58 B); a block
//! source that doesn't
//! validate, journals that can't be resolved and a pre-flight refusal are
//! problems. With `--run` every valid block also runs, and a failure is a
//! problem. A report whose journals read files from outside the folder gets
//! a `note` naming them (plan 57 §1: read as Ledgeline reads them, never
//! silently); a note is not a problem. So is an orphan `<name>.snapshots/`
//! folder (no `<name>.md` beside it; `embed --prune` removes it). Lines read
//! `path:line: error|warning|note: message`, then a summary.

use std::process::ExitCode;

use ledgeline_core::vault::VaultPath;
use reporter_core::{DataSpec, Inputs, Report};

use crate::session::{Session, outside_notice, source_line};
use crate::{CheckArgs, PROBLEMS, out, usage};

#[derive(Default)]
struct Tally {
    reports: usize,
    blocks: usize,
    problems: usize,
    warnings: usize,
    lines: String,
}

impl Tally {
    fn problem(&mut self, path: &VaultPath, line: Option<usize>, message: &str) {
        self.problems += 1;
        self.say(path, line, "error", message);
    }

    fn warning(&mut self, path: &VaultPath, line: Option<usize>, message: &str) {
        self.warnings += 1;
        self.say(path, line, "warning", message);
    }

    fn note(&mut self, path: &VaultPath, message: &str) {
        self.say(path, None, "note", message);
    }

    fn say(&mut self, path: &VaultPath, line: Option<usize>, level: &str, message: &str) {
        let at = line.map(|l| format!(":{l}")).unwrap_or_default();
        self.lines
            .push_str(&format!("{path}{at}: {level}: {message}\n"));
    }
}

pub fn run(args: &CheckArgs) -> ExitCode {
    let dir = match std::fs::canonicalize(&args.root) {
        Ok(dir) if dir.is_dir() => dir,
        _ => return usage(&format!("{} is not a folder", args.root.display())),
    };
    let session = Session::new(dir);
    let (paths, truncated) = session.root().report_paths();
    // A missing hledger is the machine's problem, but only when a block
    // needs it: Reporter's own commands run without one.
    if args.run
        && needs_hledger(&session, &paths)
        && let Err(error) = session.engine()
    {
        return usage(&error.to_string());
    }
    let mut tally = Tally::default();
    for path in &paths {
        tally.reports += 1;
        match session.root().load(path) {
            Ok(report) => check_report(&session, path, &report, args.run, &mut tally),
            Err(error) => tally.problem(path, None, &error.to_string()),
        }
    }
    let (orphans, orphans_truncated) = reporter_core::snapshot::orphan_folders(session.root());
    for folder in &orphans {
        tally.note(
            folder,
            "a snapshots folder with no report beside it (renamed or deleted?); `embed --prune` removes its snapshot files",
        );
    }
    let note = if truncated || orphans_truncated {
        " (the folder is larger than the scan's budget; some reports were not checked)"
    } else {
        ""
    };
    tally.lines.push_str(&format!(
        "checked {} report{} ({} block{}): {} problem{}, {} warning{}{note}\n",
        tally.reports,
        plural(tally.reports),
        tally.blocks,
        plural(tally.blocks),
        tally.problems,
        plural(tally.problems),
        tally.warnings,
        plural(tally.warnings),
    ));
    out(&tally.lines);
    if tally.problems == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(PROBLEMS)
    }
}

fn check_report(
    session: &Session,
    path: &VaultPath,
    report: &Report,
    run: bool,
    tally: &mut Tally,
) {
    for warning in &report.warnings {
        tally.warning(path, warning.line, &warning.message);
    }
    // Plan 58 B: `/x` is from whichever folder Reporter was opened on.
    for entry in reporter_core::edit::journal::root_based(&report.frontmatter) {
        tally.warning(
            path,
            None,
            &format!(
                "journal `{entry}` {}",
                reporter_core::edit::journal::ROOT_BASED_WARNING
            ),
        );
    }
    let specs: Vec<Option<DataSpec>> = report
        .blocks
        .iter()
        .map(|block| {
            tally.blocks += 1;
            for warning in &block.body.warnings {
                let line = warning.line.map(|l| block.line + l);
                tally.warning(path, line, &format!("{}: {}", block.id, warning.message));
            }
            session
                .spec(path, block)
                .map_err(|error| {
                    tally.problem(
                        path,
                        Some(source_line(block)),
                        &format!("{}: {error}", block.id),
                    );
                })
                .ok()
        })
        .collect();
    if report.blocks.is_empty() {
        return;
    }
    let inputs = session
        .root()
        .resolve_journals(path, &report.frontmatter)
        .and_then(|journals| session.root().preflight(&journals.paths));
    let inputs: Inputs = match inputs {
        Ok(inputs) => inputs,
        Err(error) => return tally.problem(path, None, &error.to_string()),
    };
    if let Some(notice) = outside_notice(&inputs) {
        tally.note(path, &notice);
    }
    if !run {
        return;
    }
    for (block, spec) in report.blocks.iter().zip(&specs) {
        if let Some(spec) = spec
            && let Err(error) = session.run(spec, &inputs)
        {
            tally.problem(
                path,
                Some(source_line(block)),
                &format!("{}: {error}", block.id),
            );
        }
    }
}

/// Whether any valid block of the reports at `paths` is an hledger report.
fn needs_hledger(session: &Session, paths: &[VaultPath]) -> bool {
    paths.iter().any(|path| {
        session.root().load(path).is_ok_and(|report| {
            report
                .blocks
                .iter()
                .any(|block| matches!(session.spec(path, block), Ok(DataSpec::Hledger(_))))
        })
    })
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
