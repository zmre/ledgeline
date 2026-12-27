//! `render FILE.md [--block ID] [-o OUT.svg | --dir DIR] [--width N]`:
//! each block's chart as an SVG file.
//!
//! A block's displays are stacked into one SVG, as a snapshot embeds them.
//! A block with no chart (a table, a template) writes nothing and says so;
//! template blocks are still read and rendered, as `embed` does, so a broken
//! one warns. With `-o`
//! there must be one SVG (choose a block with `--block`); with `--dir` each
//! chart is `DIR/<block id>.svg`; with neither, one SVG goes to stdout.
//! Colours are built in (light, with a dark-mode block) unless `--live`
//! asks for the theme's CSS variables.

use std::path::Path;
use std::process::ExitCode;

use reporter_core::{Block, KindId, RenderContext, Report, ThemeMode, render_block};

use crate::session::{Session, find_root, source_line};
use crate::{PROBLEMS, RenderArgs, out, usage};

pub fn run(args: &RenderArgs) -> ExitCode {
    let file = match std::fs::canonicalize(&args.file) {
        Ok(file) if file.is_file() => file,
        Ok(_) => return usage(&format!("{} is not a file", args.file.display())),
        Err(error) => return usage(&format!("{}: {error}", args.file.display())),
    };
    let start = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let dir = match &args.root {
        Some(root) => match std::fs::canonicalize(root) {
            Ok(dir) if dir.is_dir() => dir,
            _ => return usage(&format!("{} is not a folder", root.display())),
        },
        None => find_root(&start),
    };
    let today = match &args.today {
        Some(day) if is_iso_date(day) => day.clone(),
        Some(day) => return usage(&format!("--today {day}: expected YYYY-MM-DD")),
        None => chrono::Local::now().date_naive().to_string(),
    };
    let session = Session::new(dir);
    let Some(path) = session.vault_path(&file) else {
        return usage("the report is not inside --root");
    };
    let report = match session.root().load(&path) {
        Ok(report) => report,
        Err(error) => return usage(&error.to_string()),
    };
    let blocks: Vec<&Block> = match &args.block {
        Some(id) => match report.block(id) {
            Some(block) => vec![block],
            None => return usage(&format!("no block `{id}`; the report has {}", ids(&report))),
        },
        None => report.blocks.iter().collect(),
    };
    if blocks.is_empty() {
        return usage(&format!("{path} has no ledgeline-report blocks"));
    }
    let inputs = match session
        .root()
        .resolve_journals(&path, &report.frontmatter)
        .and_then(|journals| session.root().preflight(&journals.paths))
    {
        Ok(inputs) => inputs,
        Err(error) => {
            eprintln!("error: {path}: {error}");
            return ExitCode::from(PROBLEMS);
        }
    };
    let (hints, hint_warnings) = inputs.account_hints();
    for warning in &hint_warnings {
        eprintln!("warning: {path}: {warning}");
    }
    let specs: Vec<_> = blocks
        .iter()
        .map(|&b| (b, session.spec(&path, b)))
        .collect();
    if specs
        .iter()
        .any(|(_, s)| s.as_ref().is_ok_and(|spec| session.needs_hledger(spec)))
        && let Err(error) = session.engine()
    {
        return usage(&error.to_string());
    }

    let mut failed = false;
    let mut charts: Vec<(String, String)> = Vec::new();
    for (block, spec) in specs {
        let table = match spec
            .map_err(|e| e.to_string())
            .and_then(|spec| session.run(&spec, &inputs))
        {
            Ok(table) => table,
            Err(error) => {
                eprintln!(
                    "error: {path}:{}: {}: {error}",
                    source_line(block),
                    block.id
                );
                failed = true;
                continue;
            }
        };
        let ctx = RenderContext {
            width: args.width,
            theme: if args.live {
                ThemeMode::Live
            } else {
                ThemeMode::Snapshot
            },
            today: Some(today.clone()),
            hints: hints.clone(),
            // Template blocks (`file=blocks/x.html`) read as `embed` and the
            // app read them, so a template renders rather than the table.
            templates: session.root().block_templates(&path, &block.body),
            ..RenderContext::new(block.id.clone())
        };
        let rendered = render_block(&block.body, &table, &ctx);
        for warning in rendered.parts.iter().flat_map(|p| &p.warnings) {
            eprintln!("warning: {path}: {}: {warning}", block.id);
        }
        for note in rendered.notes() {
            eprintln!("note: {}: {note}", block.id);
        }
        match rendered.svg {
            Some(svg) => charts.push((block.id.clone(), svg)),
            None if rendered
                .parts
                .iter()
                .any(|p| p.kind == KindId::Template && p.html.is_some()) =>
            {
                eprintln!("note: {}: a template (HTML), no SVG", block.id);
            }
            None => eprintln!("note: {}: a table, no SVG", block.id),
        }
    }

    let written = match (&args.output, &args.dir) {
        (Some(output), _) => match charts.as_slice() {
            [(_, svg)] => write(output, svg),
            [] => Err("no chart to write".to_string()),
            _ => Err(format!(
                "{} blocks have charts; choose one with --block or use --dir",
                charts.len()
            )),
        },
        (None, Some(dir)) => std::fs::create_dir_all(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))
            .and_then(|()| {
                charts.iter().try_for_each(|(id, svg)| {
                    let file = dir.join(format!("{id}.svg"));
                    write(&file, svg).map(|()| eprintln!("wrote {}", file.display()))
                })
            }),
        (None, None) => match charts.as_slice() {
            [(_, svg)] => {
                out(svg);
                out("\n");
                Ok(())
            }
            [] => Ok(()),
            _ => Err(format!(
                "{} blocks have charts; choose one with --block, or write them with --dir",
                charts.len()
            )),
        },
    };
    if let Err(error) = written {
        return usage(&error);
    }
    if failed {
        ExitCode::from(PROBLEMS)
    } else {
        ExitCode::SUCCESS
    }
}

fn write(file: &Path, svg: &str) -> Result<(), String> {
    std::fs::write(file, format!("{svg}\n")).map_err(|e| format!("{}: {e}", file.display()))
}

/// Whether `text` is a day that exists, as `YYYY-MM-DD`.
pub(crate) fn is_iso_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
        && text.parse::<chrono::NaiveDate>().is_ok()
}

fn ids(report: &Report) -> String {
    report
        .blocks
        .iter()
        .map(|b| b.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
