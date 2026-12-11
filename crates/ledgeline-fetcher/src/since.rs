//! Where a fetch starts. With `--since=latest` this is hledger's own import
//! progress for the rules file, read (never written) from the files hledger
//! keeps next to it:
//!
//! - `.seen.<rules file name>`: one `DATE KEY` line per imported record
//!   (`dedup uid`/`dedup record`); the newest date wins.
//! - `.latest.<rules file name>`: one date per line, repeated once per record
//!   imported on the newest date (`dedup date`, the default).
//!
//! Both are hledger's state: the fetcher must never create or change them,
//! because hledger re-runs it on every dry run.

use std::path::{Path, PathBuf};

use chrono::{Days, NaiveDate};

use crate::config::Since;
use crate::error::Result;

/// The start date, plus anything odd found on the way (malformed lines),
/// for the caller to show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Resolved {
    /// `None` means fetch everything.
    pub start: Option<NaiveDate>,
    pub warnings: Vec<String>,
}

/// The rules file an args file belongs to: `x.largs` → `x.rules`, in the
/// same directory. Any other extension is swapped the same way (`x.args` →
/// `x.rules`), and a name without one gets `.rules` appended.
#[must_use]
pub fn rules_file_for(args_file: &Path) -> PathBuf {
    args_file.with_extension("rules")
}

/// The rules file for a command line's recipe: the first `@file`
/// argument's (resolved against `cwd`), as [`rules_file_for`].
#[must_use]
pub fn rules_file_for_args(args: &[String], cwd: &Path) -> Option<PathBuf> {
    args.iter()
        .find_map(|a| a.strip_prefix('@'))
        .filter(|p| !p.is_empty())
        .map(|p| rules_file_for(&cwd.join(p)))
}

/// hledger's `.seen` file for `rules_file` (`dir/.seen.NAME`).
#[must_use]
pub fn seen_file(rules_file: &Path) -> Option<PathBuf> {
    state_file(rules_file, ".seen.")
}

/// hledger's `.latest` file for `rules_file` (`dir/.latest.NAME`).
#[must_use]
pub fn latest_file(rules_file: &Path) -> Option<PathBuf> {
    state_file(rules_file, ".latest.")
}

fn state_file(rules_file: &Path, prefix: &str) -> Option<PathBuf> {
    rules_file.file_name().map(|name| {
        let mut file = std::ffi::OsString::from(prefix);
        file.push(name);
        rules_file.with_file_name(file)
    })
}

/// Resolve `since` to a start date.
///
/// `rules_file` is the rules file `Since::Latest` reads progress for (the
/// engine derives it from the args file, see [`rules_file_for`]); relative
/// `Since::LatestOf` paths resolve against `base_dir`. `lookback_days` moves
/// a found progress date earlier, so records that arrive late are fetched
/// again; hledger's dedup drops the ones it already has. An explicit date is
/// used as given.
///
/// # Errors
/// [`crate::Error::Io`] when a state file exists but can't be read.
pub async fn resolve(
    since: &Since,
    rules_file: Option<&Path>,
    base_dir: &Path,
    lookback_days: u32,
) -> Result<Resolved> {
    let rules = match since {
        Since::All => return Ok(Resolved::default()),
        Since::Date(d) => {
            return Ok(Resolved {
                start: Some(*d),
                warnings: Vec::new(),
            });
        }
        Since::Latest => rules_file.map(Path::to_path_buf),
        Since::LatestOf(path) => Some(base_dir.join(path)),
    };
    let Some(rules) = rules else {
        return Ok(Resolved {
            start: None,
            warnings: vec![
                "--since=latest: no rules file to read progress for; fetching everything"
                    .to_string(),
            ],
        });
    };
    let progress = progress_for(&rules).await?;
    Ok(Resolved {
        start: progress.start.map(|d| {
            d.checked_sub_days(Days::new(u64::from(lookback_days)))
                .unwrap_or(d)
        }),
        warnings: progress.warnings,
    })
}

/// The newest imported date for `rules_file`: from `.seen` when it has one,
/// else from `.latest`.
///
/// # Errors
/// [`crate::Error::Io`] when a state file exists but can't be read.
pub async fn progress_for(rules_file: &Path) -> Result<Resolved> {
    let seen = match seen_file(rules_file) {
        Some(path) => read_optional(&path)
            .await?
            .map(|text| newest(&path, &text, seen_line_date)),
        None => None,
    };
    if let Some(found) = seen.as_ref().filter(|r| r.start.is_some()) {
        return Ok(found.clone());
    }
    let latest = match latest_file(rules_file) {
        Some(path) => read_optional(&path)
            .await?
            .map(|text| newest(&path, &text, latest_line_date)),
        None => None,
    };
    let warnings = seen
        .into_iter()
        .chain(latest.iter().cloned())
        .flat_map(|r| r.warnings)
        .collect();
    Ok(Resolved {
        start: latest.and_then(|r| r.start),
        warnings,
    })
}

async fn read_optional(path: &Path) -> Result<Option<String>> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The max date over non-blank lines; lines that don't parse become
/// warnings (hledger itself would refuse them, but the fetcher can still do
/// something useful).
fn newest(path: &Path, text: &str, parse: fn(&str) -> Option<NaiveDate>) -> Resolved {
    let (dates, warnings): (Vec<_>, Vec<_>) = text
        .lines()
        .enumerate()
        .map(|(i, line)| (i, line.trim()))
        .filter(|(_, line)| !line.is_empty())
        .map(|(i, line)| {
            parse(line).ok_or_else(|| {
                format!(
                    "{}:{}: skipping a line that isn't a date",
                    path.display(),
                    i + 1
                )
            })
        })
        .partition(std::result::Result::is_ok);
    Resolved {
        start: dates.into_iter().filter_map(std::result::Result::ok).max(),
        warnings: warnings
            .into_iter()
            .filter_map(std::result::Result::err)
            .collect(),
    }
}

/// `DATE KEY`: hledger splits at the first space and needs a key after it.
fn seen_line_date(line: &str) -> Option<NaiveDate> {
    line.split_once(' ')
        .filter(|(_, key)| !key.trim().is_empty())
        .and_then(|(date, _)| parse_date(date))
}

fn latest_line_date(line: &str) -> Option<NaiveDate> {
    parse_date(line)
}

/// hledger writes ISO dates; it also reads `/` and `.` separators.
fn parse_date(s: &str) -> Option<NaiveDate> {
    ["%Y-%m-%d", "%Y/%m/%d", "%Y.%m.%d"]
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(s, f).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_hledger() {
        let rules = Path::new("/books/import/github-commits.rules");
        assert_eq!(
            seen_file(rules),
            Some(PathBuf::from("/books/import/.seen.github-commits.rules"))
        );
        assert_eq!(
            latest_file(rules),
            Some(PathBuf::from("/books/import/.latest.github-commits.rules"))
        );
        assert_eq!(
            rules_file_for(Path::new("/books/import/github-commits.largs")),
            PathBuf::from("/books/import/github-commits.rules")
        );
        assert_eq!(
            rules_file_for(Path::new("/books/import/github-commits.args")),
            PathBuf::from("/books/import/github-commits.rules")
        );
    }

    #[test]
    fn parses_lines() {
        assert_eq!(
            seen_line_date("2026-03-04 abc 1"),
            NaiveDate::from_ymd_opt(2026, 3, 4)
        );
        assert_eq!(seen_line_date("2026-03-04"), None);
        assert_eq!(seen_line_date("nope key"), None);
        assert_eq!(
            latest_line_date("2026/03/04"),
            NaiveDate::from_ymd_opt(2026, 3, 4)
        );
        assert_eq!(latest_line_date("2026-03-04 x"), None);
    }
}
