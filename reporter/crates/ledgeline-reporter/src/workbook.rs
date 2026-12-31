//! `export FILE.md --xlsx OUT.xlsx [--block ID]`: the report, or one block of
//! it, as the Excel workbook the app exports.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use reporter_core::show::{Export, Selector, Show, Sizes};

use crate::render::is_iso_date;
use crate::session::{Session, find_root, local_now, local_today};
use crate::{ExportArgs, PROBLEMS, usage};

pub fn run(args: &ExportArgs, output: &Path) -> ExitCode {
    let file = match std::fs::canonicalize(&args.file) {
        Ok(file) if file.is_file() => file,
        Ok(_) => return usage(&format!("{} is not a file", args.file.display())),
        Err(error) => return usage(&format!("{}: {error}", args.file.display())),
    };
    let dir = match &args.root {
        Some(root) => match std::fs::canonicalize(root) {
            Ok(dir) if dir.is_dir() => dir,
            _ => return usage(&format!("{} is not a folder", root.display())),
        },
        None => find_root(file.parent().unwrap_or(Path::new("."))),
    };
    let today = match &args.today {
        Some(day) if is_iso_date(day) => day.clone(),
        Some(day) => return usage(&format!("--today {day}: expected YYYY-MM-DD")),
        None => local_today(),
    };
    let session = Session::new(dir).with_today(args.today.as_deref());
    let Some(path) = session.vault_path(&file) else {
        return usage("the report is not inside --root");
    };
    let report = match session.root().load(&path) {
        Ok(report) => report,
        Err(error) => return usage(&error.to_string()),
    };
    let selector = match &args.block {
        Some(id) => Selector::Id(id.clone()),
        None => Selector::All,
    };
    let exported = Show {
        root: session.root(),
        path: &path,
        report: &report,
        run: &|spec, inputs| session.run(spec, inputs),
        today: &today,
        width: None,
        sizes: &Sizes::default(),
    }
    .workbook(
        &selector,
        || {
            let journals = session
                .root()
                .resolve_journals(&path, &report.frontmatter)?;
            session.root().preflight(&journals.paths).map(Arc::new)
        },
        Export {
            file: path.as_str(),
            now: &local_now(),
            charts: true,
        },
    );
    let exported = match exported {
        Ok(exported) => exported,
        Err(error) => return usage(&error.to_string()),
    };
    if let Err(error) = std::fs::write(output, &exported.bytes) {
        return usage(&format!("{}: {error}", output.display()));
    }
    for (title, why) in &exported.failed {
        eprintln!("error: {path}: {title}: {why}");
    }
    eprintln!(
        "wrote {} ({} sheets)",
        output.display(),
        exported.sheets + 1
    );
    if exported.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(PROBLEMS)
    }
}
