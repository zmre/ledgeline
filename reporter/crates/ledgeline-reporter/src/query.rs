//! `query FILE.md [--block ID] [-O md|csv|json]`.

use std::process::ExitCode;

use reporter_core::{Block, Report};
use serde_json::{Value, json};

use crate::session::{Session, find_root, outside_notice, source_line};
use crate::{Format, PROBLEMS, QueryArgs, out, usage};

/// One block's outcome.
struct Answer<'a> {
    block: &'a Block,
    source: Option<String>,
    result: Result<reporter_core::DataTable, String>,
}

pub fn run(args: &QueryArgs) -> ExitCode {
    let file = match std::fs::canonicalize(&args.file) {
        Ok(file) if file.is_file() => file,
        Ok(_) => return usage(&format!("{} is not a file", args.file.display())),
        Err(error) => return usage(&format!("{}: {error}", args.file.display())),
    };
    let start = file
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let dir = match &args.root {
        Some(root) => match std::fs::canonicalize(root) {
            Ok(dir) if dir.is_dir() => dir,
            _ => return usage(&format!("{} is not a folder", root.display())),
        },
        None => find_root(&start),
    };
    let session = Session::new(dir);
    let Some(path) = session.vault_path(&file) else {
        return usage("the report is not inside --root");
    };
    let report = match session.root().load(&path) {
        Ok(report) => report,
        Err(error) => return usage(&error.to_string()),
    };
    if !report.is_report() {
        eprintln!("warning: {path} has no `type: report` in its frontmatter");
    }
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
    if args.format == Format::Csv && blocks.len() > 1 {
        return usage(&format!(
            "CSV is one table: choose a block with --block ({})",
            ids(&report)
        ));
    }
    for warning in report
        .warnings
        .iter()
        .chain(blocks.iter().flat_map(|b| &b.body.warnings))
    {
        eprintln!("warning: {path}: {warning}");
    }

    let inputs = session
        .root()
        .resolve_journals(&path, &report.frontmatter)
        .and_then(|journals| session.root().preflight(&journals.paths));
    let inputs = match inputs {
        Ok(inputs) => inputs,
        Err(error) => {
            eprintln!("error: {path}: {error}");
            return ExitCode::from(PROBLEMS);
        }
    };
    if let Some(notice) = outside_notice(&inputs) {
        eprintln!("note: {path}: {notice}");
    }
    let specs: Vec<(&Block, _)> = blocks
        .iter()
        .map(|&block| (block, session.spec(&path, block)))
        .collect();
    // A missing hledger is the machine's problem, not the report's.
    let needs_hledger = specs
        .iter()
        .any(|(_, spec)| spec.as_ref().is_ok_and(|spec| session.needs_hledger(spec)));
    if needs_hledger && let Err(error) = session.engine() {
        return usage(&error.to_string());
    }

    let answers: Vec<Answer<'_>> = specs
        .into_iter()
        .map(|(block, spec)| match spec {
            Ok(spec) => Answer {
                block,
                source: Some(spec.to_source_string()),
                result: session.run(&spec, &inputs),
            },
            Err(error) => Answer {
                block,
                source: None,
                result: Err(error.to_string()),
            },
        })
        .collect();
    let single = args.block.is_some();
    out(&match args.format {
        Format::Md => markdown(&answers, single),
        Format::Csv => answers
            .first()
            .and_then(|a| a.result.as_ref().ok())
            .map(reporter_core::DataTable::to_csv)
            .unwrap_or_default(),
        Format::Json => {
            let mut values: Vec<Value> = answers.iter().map(answer_json).collect();
            let value = if single {
                values.pop().unwrap_or(Value::Null)
            } else {
                Value::Array(values)
            };
            format!("{value:#}\n")
        }
    });
    let failed: Vec<&Answer<'_>> = answers.iter().filter(|a| a.result.is_err()).collect();
    for answer in &failed {
        if let Err(error) = &answer.result {
            eprintln!(
                "error: {path}:{}: {}: {error}",
                source_line(answer.block),
                answer.block.id
            );
        }
    }
    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(PROBLEMS)
    }
}

fn ids(report: &Report) -> String {
    report
        .blocks
        .iter()
        .map(|b| b.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Each block's table; with several, each under a heading naming the block
/// and its canonical source. A failed block shows its error as a callout.
fn markdown(answers: &[Answer<'_>], single: bool) -> String {
    answers
        .iter()
        .map(|answer| {
            let body = match &answer.result {
                Ok(table) => table.to_markdown(),
                Err(error) => format!("> [!CAUTION]\n> {}\n", error.replace('\n', "\n> ")),
            };
            if single {
                return body;
            }
            let source = answer
                .source
                .as_ref()
                .map(|s| format!("`{s}`\n\n"))
                .unwrap_or_default();
            format!("## {}\n\n{source}{body}", answer.block.id)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn answer_json(answer: &Answer<'_>) -> Value {
    let mut value = json!({
        "id": answer.block.id,
        "line": answer.block.line,
        "source": answer.source,
    });
    match &answer.result {
        Ok(table) => value["table"] = table.to_json(),
        Err(error) => value["error"] = Value::String(error.clone()),
    }
    value
}
