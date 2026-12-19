//! The Rust half of `scripts/extract-upstream-report-tests.sh`, which seeds
//! the report oracle from hledger's own functional tests. Reads one
//! tab-separated job per line on stdin and answers one line per job:
//!
//! ```text
//! cargo run -q -p ledgeline-reporter-core --example oracle_upstream -- split
//!     in:  ID <TAB> COMMAND LINE (as the test wrote it, without the `$ `)
//!     out: ID <TAB> ok <TAB> FILES <TAB> SOURCE <TAB> DROPPED
//!          or   ID <TAB> skip <TAB> REASON
//!
//! cargo run -q -p ledgeline-reporter-core --example oracle_upstream -- decode ROOT
//!     in:  ID <TAB> SOURCE <TAB> GOLDEN JSON <TAB> JOURNAL...
//!     out: ID <TAB> ok <TAB> ROWS   or   ID <TAB> skip <TAB> REASON
//! ```
//!
//! `split` takes the `-f` files out of an `hledger …` command line (`-` is
//! the test's stdin journal), moves any flags written before the command to
//! after it, drops flags that only change how the report is printed (`-O csv`,
//! `--pretty`, `-w 80`: DROPPED lists them), and runs what is left through
//! Reporter's allowlist validator. SOURCE is the validated spec's canonical
//! source line, which a Reporter block would carry, with any word that needs
//! it in single quotes. Reasons are short, stable and on one line, so the
//! script can count them.
//!
//! `decode` turns hledger's `-O json` answer into a [`DataTable`] the way the
//! report suite does, and pre-flights the journals (ROOT-relative) the way
//! the native engine does, so a case the suite could not read never lands in
//! the manifest without being listed.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ledgeline_core::vault::VaultPath;
use reporter_core::spec::SpecError;
use reporter_core::{BlockBody, DataSpec, DataTable, NoArgsFiles, ReportRoot, SourceError};

/// Characters the oracle manifest (flat TOML, no escapes, words in single
/// quotes) can't carry.
const UNCARRIABLE: &[char] = &['"', '\'', '\\'];

/// Flags that change only how hledger prints a report, never what is in it,
/// and that mean nothing next to Reporter's own `-O json`. The tests use them
/// to check text, CSV or HTML output; dropping them leaves the report.
/// Each with whether it takes the next word as its value.
const DISPLAY_FLAGS: &[(&str, bool)] = &[
    ("-O", true),
    ("--output-format", true),
    ("-w", true),
    ("--width", true),
    ("--pretty", false),
    ("--pretty-tables", false),
    ("--color", false),
    ("--colour", false),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str);
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            return ExitCode::FAILURE;
        };
        let mut parts = line.split('\t');
        let id = parts.next().unwrap_or_default();
        let rest: Vec<&str> = parts.collect();
        let answer = match (mode, args.get(1)) {
            (Some("split"), _) => split(rest.first().copied().unwrap_or_default()),
            (Some("decode"), Some(root)) => decode(Path::new(root), &rest),
            _ => {
                eprintln!("usage: oracle_upstream split | decode ROOT  (jobs on stdin)");
                return ExitCode::from(2);
            }
        };
        match answer {
            Ok(fields) => println!("{id}\tok\t{}", fields.join("\t")),
            Err(reason) => println!("{id}\tskip\t{}", one_line(&reason)),
        }
    }
    ExitCode::SUCCESS
}

/// `text` on one line, so it fits the line protocol.
fn one_line(text: &str) -> String {
    text.split(['\n', '\r', '\t'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// Whether `word` is one of [`DISPLAY_FLAGS`]: `Some(true)` when the next word
/// is its value too.
fn display_flag(word: &str) -> Option<bool> {
    DISPLAY_FLAGS.iter().find_map(|&(flag, takes_next)| {
        if word == flag {
            Some(takes_next)
        } else if word.starts_with(flag)
            && (word[flag.len()..].starts_with('=') || (takes_next && !flag.starts_with("--")))
        {
            // `--width=80`, `-Ocsv`, `-O=csv`.
            Some(false)
        } else {
            None
        }
    })
}

/// A word as written in the manifest: as it is when it needs no quoting,
/// else in single quotes.
fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.,:=/@%+^".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{word}'")
    }
}

/// Whether a word is a shell operator the tests use to post-process output.
fn is_shell_operator(word: &str) -> bool {
    matches!(word, "|" | "||" | "&&" | ";" | "<" | "2>&1")
        || word.starts_with('>')
        || word.starts_with("2>")
}

fn split(command: &str) -> Result<Vec<String>, String> {
    let words = shlex::split(command).ok_or("unbalanced quotes")?;
    let Some((first, rest)) = words.split_first() else {
        return Err("empty command".into());
    };
    if first != "hledger" {
        return Err(if first.contains('=') {
            "sets environment variables".into()
        } else {
            format!("runs `{first}`, not hledger")
        });
    }
    if rest.iter().any(|w| is_shell_operator(w)) {
        return Err("pipes or redirects its output".into());
    }
    let mut files = Vec::new();
    let mut others = Vec::new();
    let mut dropped = Vec::new();
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        if let Some(takes_next) = display_flag(word) {
            dropped.push(word.clone());
            if takes_next {
                dropped.push(
                    words
                        .next()
                        .ok_or("a display flag without a value")?
                        .clone(),
                );
            }
            continue;
        }
        let file = match word.as_str() {
            "-f" | "--file" => Some(words.next().ok_or("`-f` without a file")?.clone()),
            w if w.starts_with("--file=") => Some(w["--file=".len()..].to_string()),
            w if w.starts_with("-f") && !w.starts_with("--") => Some(w[2..].to_string()),
            _ => None,
        };
        match file {
            Some(file) => files.push(file),
            None => others.push(word.clone()),
        }
    }
    if files.is_empty() {
        return Err("no -f (would read LEDGER_FILE)".into());
    }
    for file in &files {
        let format = file.split_once(':').map(|(prefix, _)| prefix);
        let extension = Path::new(file).extension().and_then(|e| e.to_str());
        let other_format = matches!(format, Some(p) if p != "journal")
            || matches!(
                extension,
                Some("csv" | "ssv" | "tsv" | "timeclock" | "timedot" | "rules")
            );
        if other_format {
            return Err("reads a non-journal format".into());
        }
    }
    // The command is the first allowed command word; anything before it
    // (global flags) moves after it, as hledger reads either order.
    let position = others
        .iter()
        .position(|w| reporter_core::HledgerCommand::from_word(w).is_some())
        .or_else(|| others.iter().position(|w| !w.starts_with('-')))
        .ok_or("no command")?;
    let mut ordered = vec![others[position].clone()];
    ordered.extend(others[..position].iter().cloned());
    ordered.extend(others[position + 1..].iter().cloned());
    let spec = DataSpec::from_words(&ordered).map_err(|e| refusal(&e))?;
    let DataSpec::Hledger(hledger) = &spec else {
        return Err("a Reporter command".into());
    };
    let words: Vec<String> = std::iter::once(hledger.command.name().to_string())
        .chain(
            hledger
                .flags
                .iter()
                .map(reporter_core::spec::FlagUse::canonical),
        )
        .chain(hledger.query.iter().cloned())
        .collect();
    if words
        .iter()
        .any(|w| w.contains(UNCARRIABLE) || w.chars().any(char::is_control))
    {
        return Err("characters the manifest can't carry".into());
    }
    let source = words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ");
    // The canonical line must read back as the same spec.
    match BlockBody::parse(&source).data_spec(&NoArgsFiles) {
        Ok(again) if again == spec => {}
        _ => return Err("canonical source does not read back".into()),
    }
    let files = files
        .iter()
        .map(|f| f.strip_prefix("journal:").unwrap_or(f).to_string())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(vec![files, source, dropped.join(" ")])
}

/// A short, countable reason for a validator refusal.
fn refusal(error: &SpecError) -> String {
    match error {
        SpecError::RefusedCommand { word, .. }
        | SpecError::AddOn(word)
        | SpecError::UnknownCommand(word) => format!("command `{word}` is not allowed"),
        SpecError::RefusedFlag { flag, .. } | SpecError::UnknownFlag(flag) => {
            let name = flag.split('=').next().unwrap_or(flag);
            format!("flag `{name}` is not allowed")
        }
        SpecError::NotForCommand { flag, command } => {
            format!("flag `{flag}` doesn't apply to `{command}`")
        }
        SpecError::Abbreviated { .. } => "abbreviated flag".into(),
        SpecError::BadQueryTerm { .. } => "query term refused".into(),
        SpecError::ValueLooksLikeFlag { .. } | SpecError::MissingValue { .. } => {
            "ambiguous flag value".into()
        }
        other => format!("refused: {other}"),
    }
}

fn decode(root: &Path, job: &[&str]) -> Result<Vec<String>, String> {
    let [source, golden, journals @ ..] = job else {
        return Err("malformed job".into());
    };
    let spec = match BlockBody::parse(source).data_spec(&NoArgsFiles) {
        Ok(DataSpec::Hledger(spec)) => spec,
        Ok(DataSpec::Native(_)) => return Err("a Reporter command".into()),
        Err(SourceError::Spec(e)) => return Err(refusal(&e)),
        Err(e) => return Err(format!("source: {e}")),
    };
    let bytes = std::fs::read(golden).map_err(|e| format!("{golden}: {e}"))?;
    let table = DataTable::from_hledger_json(&spec, &bytes)
        .map_err(|e| format!("DataTable decode failed: {e}"))?;
    let journals: Vec<PathBuf> = journals.iter().map(|j| root.join(j)).collect();
    let folder = journals
        .first()
        .and_then(|j| j.parent())
        .ok_or("no journal")?;
    let paths = journals
        .iter()
        .map(|j| {
            let relative = j
                .strip_prefix(folder)
                .map_err(|_| "journals in two folders")?;
            VaultPath::new(&relative.to_string_lossy()).map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    ReportRoot::local(folder)
        .preflight(&paths)
        .map_err(|e| format!("core can't read the journal: {e}"))?;
    Ok(vec![table.rows.len().to_string()])
}
