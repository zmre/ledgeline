//! The directives hledger 2.0 added or changed, and the Ledger ones it reads
//! and ignores: `apply account`/`apply year` blocks, `assert` rules, account
//! alias subdirectives, commodity `alias:` tags, `include` of CSV data, and the
//! `end …` forms. Each rule below was checked against the 2.0 binary on
//! invented snippets (2026-12-04).

use super::{ParseError, parse_period_spec, split_account_amount, split_commodity_number, to_u32};
use crate::decimal::Dec;
use crate::model::{AssertMode, AssertRule, AssertSkip, Commodity, CommodityAlias, SourcePos};
use std::path::Path;

/// What an `apply …` directive opens.
pub(super) enum Apply {
    /// `apply year YEAR`: the default year until `end apply year`.
    Year(i32),
    /// `apply account PARENT`: prepended to every account until
    /// `end apply account`, after the aliases in force apply (hledger 2's
    /// order; `super::AccountNaming`).
    Account(String),
    /// `apply fixed …` / `apply tag …`: read and ignored, as hledger does.
    Ignored,
}

/// Read an `apply …` directive.
///
/// # Errors
/// [`ParseError::MalformedDirective`] for a missing or bad argument;
/// [`ParseError::UnsupportedDirective`] for any other `apply` form.
pub(super) fn apply_directive(line: &str) -> Result<Apply, ParseError> {
    let malformed = || ParseError::MalformedDirective(line.to_string());
    let (main, _comment) = super::split_comment(line);
    let mut words = main.split_whitespace();
    let _apply = words.next();
    match words.next() {
        Some("year") => {
            let year = words
                .next()
                .and_then(|year| year.parse::<i32>().ok())
                .ok_or_else(malformed)?;
            if words.next().is_some() {
                return Err(malformed());
            }
            Ok(Apply::Year(year))
        }
        Some("account") => {
            let parent = main
                .trim()
                .strip_prefix("apply")
                .map(str::trim_start)
                .and_then(|rest| rest.strip_prefix("account"))
                .map(str::trim)
                .unwrap_or_default();
            // `apply account home:` means `home`, as in Ledger.
            let parent = parent.trim_end_matches(':');
            if parent.is_empty() {
                return Err(malformed());
            }
            Ok(Apply::Account(parent.to_string()))
        }
        Some("fixed" | "tag") => Ok(Apply::Ignored),
        _ => Err(ParseError::UnsupportedDirective(main.trim().to_string())),
    }
}

/// What an `end …` directive closes.
pub(super) enum End {
    /// `end aliases`.
    Aliases,
    /// `end apply year`.
    ApplyYear,
    /// `end apply account`.
    ApplyAccount,
    /// `end apply fixed`, `end apply tag`, `end tag`: Ledger's, ignored.
    Ignored,
}

/// Read an `end …` directive, with an optional trailing comment.
///
/// hledger 1.52 rejects the singular `end alias`, and hledger 2 rejects a bare
/// `end` and `end apply` ("hledger needs the kind of apply block here").
///
/// # Errors
/// [`ParseError::UnsupportedDirective`] for any other form.
pub(super) fn end_directive(line: &str) -> Result<End, ParseError> {
    let (main, _comment) = super::split_comment(line);
    let words: Vec<&str> = main.split_whitespace().collect();
    match words.as_slice() {
        ["end", "aliases"] => Ok(End::Aliases),
        ["end", "apply", "year"] => Ok(End::ApplyYear),
        ["end", "apply", "account"] => Ok(End::ApplyAccount),
        ["end", "apply", "fixed" | "tag"] | ["end", "tag"] => Ok(End::Ignored),
        _ => Err(ParseError::UnsupportedDirective(main.trim().to_string())),
    }
}

/// Whether `keyword` opens one of the Ledger directives hledger reads and
/// ignores (the manual's "Other Ledger directives"): `bucket`/`A`, `capture`,
/// `check`, `define`, `eval`/`expr`, `python` (with its indented block),
/// `value`, and `--command-line-flags`.
pub(super) fn is_ignored_ledger_directive(keyword: &str) -> bool {
    matches!(
        keyword,
        "bucket" | "A" | "capture" | "check" | "define" | "eval" | "expr" | "python" | "value"
    ) || keyword.starts_with("--")
}

/// The index of the first line after `start` that is not indented (or is
/// blank): skips a directive's indented block, such as `python`'s code.
pub(super) fn skip_indented_block(lines: &[&str], start: usize) -> usize {
    let mut j = start + 1;
    while j < lines.len() && lines[j].starts_with([' ', '\t']) && !lines[j].trim().is_empty() {
        j += 1;
    }
    j
}

/// The indented lines under an `account` directive, as hledger 2.0 reads them.
///
/// Checked against the hledger 2.0 binary on invented journals (`hledger tags
/// --values`, `accounts --declared tag:NAME=VALUE`, `accounts --types`,
/// `print -O json` for the comment text), 2026-12-09:
///
/// - **Comment lines.** The `;` lines DIRECTLY under the directive continue
///   its comment, exactly as a transaction's or posting's next-line comments
///   do (hledger's `followingcommentp`): any indentation, one space or a tab
///   is enough. Their tags are the account's tags, as if written on the
///   directive's own line, and `type:`, `alias:` and every other tag apply.
/// - **What ends them.** The first line that is not an indented `;` line: a
///   blank or whitespace-only line, a line at column 0 (even a `;` comment), an
///   indented `#` or `*` comment, or a subdirective (`alias NAME`, `note …`).
///   A tag on any line after that is NOT the account's: hledger reads the rest
///   of the indented block as subdirectives and ignores all but `alias NAME`.
/// - **Comment text.** Each line's text after the `;`, whitespace-stripped, in
///   order, each ending in `\n`; when the directive has no same-line comment
///   the text starts with an empty line (`"\nbudget: monthly\n"`).
/// - **Tag values** run to the next comma or the end of the line, per line.
/// - **A repeated tag** is kept every time it is written, in file order: each
///   value matches `tag:NAME=VALUE`, and where one value is needed (`type:`,
///   `--pivot`) the FIRST wins.
#[must_use]
pub(crate) fn account_comment_line(line: &str) -> Option<&str> {
    line.starts_with([' ', '\t'])
        .then(|| line.trim_start().strip_prefix(';'))
        .flatten()
        .map(str::trim)
}

/// Whether `line` is one of an `account` directive's indented lines: any
/// indented line that is not blank, as [`skip_indented_block`] reads them.
#[must_use]
pub(crate) fn account_block_line(line: &str) -> bool {
    line.starts_with([' ', '\t']) && !line.trim().is_empty()
}

/// An `account` directive's indented lines after the directive at `start`:
/// how many continue its comment ([`account_comment_line`]), and the rest of
/// the block — its subdirectives — each trimmed. Lines end at the first that
/// is not indented, or is blank.
pub(super) fn account_block(lines: &[&str], start: usize) -> (usize, Vec<String>) {
    let block = &lines[start + 1..skip_indented_block(lines, start)];
    let comments = block
        .iter()
        .take_while(|line| account_comment_line(line).is_some())
        .count();
    let rest = block[comments..]
        .iter()
        .map(|line| line.trim().to_string())
        .collect();
    (comments, rest)
}

/// The amount spec of a `commodity` directive's `format AMOUNT`
/// subdirective (`format 1,000.00 EUR`), without any trailing comment.
pub(super) fn format_subdirective(line: &str) -> Option<&str> {
    let (main, _comment) = super::split_comment(line);
    let rest = main.trim_start().strip_prefix("format")?;
    rest.starts_with([' ', '\t'])
        .then(|| rest.trim())
        .filter(|spec| !spec.is_empty())
}

/// The names an account's `alias NAME` subdirectives give it: hledger 2
/// reads each as an `alias:` tag; it reads and ignores Ledger's other
/// subdirectives (`note`, `default`, `check`, …) and comment lines.
pub(super) fn subdirective_aliases(subdirectives: &[String]) -> Vec<String> {
    subdirectives
        .iter()
        .filter_map(|line| {
            let (main, _comment) = super::split_comment(line);
            let rest = main.trim_start().strip_prefix("alias")?;
            rest.starts_with([' ', '\t'])
                .then(|| rest.trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .collect()
}

/// The `alias:` tags on a `commodity` directive, as [`CommodityAlias`]es:
/// `alias: $`, `alias: "us dollars"`, or a sized unit, `alias: 60 min`.
pub(super) fn commodity_aliases(
    commodity: &Commodity,
    tags: &[(String, String)],
) -> Vec<CommodityAlias> {
    tags.iter()
        .filter(|(name, _)| name == "alias")
        .filter_map(|(_, value)| {
            let value = value.trim();
            let (symbol, quantity) = match split_commodity_number(value) {
                Ok((symbol, number, _, _)) if !symbol.is_empty() => {
                    (symbol, Dec::parse(&number, '.').ok())
                }
                _ => (unquoted(value).to_string(), None),
            };
            (!symbol.is_empty()).then(|| CommodityAlias {
                commodity: commodity.clone(),
                symbol,
                quantity,
            })
        })
        .collect()
}

fn unquoted(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(text)
}

/// What an `include` names that is not a journal (hledger 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum DataFormat {
    /// CSV data, converted by the rules file beside it. The separator is what
    /// the `include`'s prefix implies; the rules and the file's own extension
    /// both come before it.
    Csv { separator: char },
    /// A rules file, whose `source` rule names the data.
    Rules,
}

/// The formats, by `FORMAT:` prefix or extension.
const DATA_FORMATS: [(&str, DataFormat); 4] = [
    ("csv", DataFormat::Csv { separator: ',' }),
    ("ssv", DataFormat::Csv { separator: ';' }),
    ("tsv", DataFormat::Csv { separator: '\t' }),
    ("rules", DataFormat::Rules),
];

/// The format `path`'s extension names, in any case. (For CSV data, the
/// separator is left to the converter, which reads the extension itself.)
pub(super) fn data_extension(path: &str) -> Option<DataFormat> {
    let lower = path.to_ascii_lowercase();
    let extension = Path::new(&lower).extension()?.to_str()?;
    DATA_FORMATS
        .iter()
        .find(|(name, _)| *name == extension)
        .map(|(_, format)| match format {
            DataFormat::Csv { .. } => DataFormat::Csv { separator: ',' },
            DataFormat::Rules => DataFormat::Rules,
        })
}

/// Whether an `include` target holds the glob syntax `<1-9>`, a number in a
/// range with either end optional (hledger 2.0.99 reads `day<1-9>.journal`
/// as day1.journal to day9.journal).
pub(super) fn has_number_range(target: &str) -> bool {
    target.split('<').skip(1).any(|rest| {
        rest.split_once('>').is_some_and(|(range, _)| {
            range.contains('-') && range.chars().all(|c| c.is_ascii_digit() || c == '-')
        })
    })
}

/// Whether a name ending in `tail` (what follows a glob's last wildcard) may
/// have a data extension.
pub(super) fn may_end_as_data(tail: &str) -> bool {
    let tail = tail.to_ascii_lowercase();
    DATA_FORMATS.iter().any(|(name, _)| {
        let extension = format!(".{name}");
        tail.ends_with(&extension) || extension.ends_with(&tail)
    })
}

/// `target` (an `include`'s, as written) split at a data prefix hledger 2
/// reads there: `csv:`, `ssv:` or `tsv:`, in lower case.
pub(super) fn data_prefix(target: &str) -> Option<(DataFormat, &str)> {
    DATA_FORMATS
        .iter()
        .filter(|(_, format)| *format != DataFormat::Rules)
        .find_map(|(name, format)| Some((*format, target.strip_prefix(name)?.strip_prefix(':')?)))
}

/// Whether `target` starts with a data prefix hledger does NOT read in an
/// `include`, and takes as part of a file's name: `rules:`, or one of the
/// others in capitals (hledger 2.0.99: "No files were matched by:
/// rules:bank.rules").
pub(super) fn foreign_data_prefix(target: &str) -> bool {
    data_prefix(target).is_none()
        && target.split_once(':').is_some_and(|(prefix, _)| {
            DATA_FORMATS
                .iter()
                .any(|(name, _)| prefix.eq_ignore_ascii_case(name))
        })
}

/// Read an `assert (none|some)[ PERIODEXPR][  QUERY]  [; COMMENT]` directive
/// and its indented `skip` lines, returning the rule and the index of the
/// first line after it.
///
/// A Ledger-style `assert EXPR` is an error in hledger 2 and here.
///
/// # Errors
/// [`ParseError::MalformedDirective`] for a mode other than `none`/`some`, or
/// an indented line that is not a `skip` line or a comment.
pub(super) fn assert_rule(
    lines: &[&str],
    start: usize,
    source_file: &Path,
) -> Result<(AssertRule, usize), ParseError> {
    let line = lines[start];
    let malformed = || ParseError::MalformedDirective(line.trim().to_string());
    let (main, comment) = split_unquoted_comment(line.trim_start());
    let rest = main.strip_prefix("assert").ok_or_else(malformed)?;
    let rest = rest.trim_start();
    let (mode, after_mode) = if let Some(after) = rest.strip_prefix("none") {
        (AssertMode::None, after)
    } else if let Some(after) = rest.strip_prefix("some") {
        (AssertMode::Some, after)
    } else {
        return Err(malformed());
    };
    if !(after_mode.is_empty() || after_mode.starts_with([' ', '\t'])) {
        return Err(malformed());
    }
    // One space before a period expression; two or more before the query.
    let (period, query) = match after_mode.strip_prefix(' ') {
        Some(after) if !after.starts_with([' ', '\t']) && !after.trim().is_empty() => {
            let (period, query) = split_account_amount(after);
            (Some(parse_period_spec(period.trim())), query.trim())
        }
        _ => (None, after_mode.trim()),
    };
    let mut skips = Vec::new();
    let end = skip_indented_block(lines, start);
    for body in &lines[start + 1..end] {
        let (main, comment) = split_unquoted_comment(body.trim_start());
        if main.trim().is_empty() {
            continue;
        }
        let period = main
            .strip_prefix("skip")
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map(str::trim)
            .filter(|period| !period.is_empty())
            .ok_or_else(|| ParseError::MalformedDirective(body.trim().to_string()))?;
        skips.push(AssertSkip {
            period: period.to_string(),
            comment: comment.unwrap_or_default().trim().to_string(),
        });
    }
    let rule = AssertRule {
        mode,
        period,
        query: query.to_string(),
        comment: comment.unwrap_or_default().trim().to_string(),
        skips,
        position: SourcePos {
            line: to_u32(start + 1),
            column: 1,
        },
        source_file: source_file.to_path_buf(),
    };
    Ok((rule, end))
}

/// Split at the first `;` outside double or single quotes: an assert rule's
/// query quotes terms with spaces (`desc:'opening balances'`).
fn split_unquoted_comment(text: &str) -> (&str, Option<&str>) {
    let mut quote: Option<char> = None;
    for (at, ch) in text.char_indices() {
        match (quote, ch) {
            (None, '"' | '\'') => quote = Some(ch),
            (Some(open), _) if open == ch => quote = None,
            (None, ';') => return (&text[..at], Some(&text[at + 1..])),
            _ => {}
        }
    }
    (text, None)
}
