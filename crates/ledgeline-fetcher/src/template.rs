//! `${...}` placeholders. `${name}` and `${name:FORMAT}` are looked up whole
//! (the lookup sees `since:%Y-%m-%d`), `$$` is a literal `$`, and a `$` not
//! followed by `{` or `$` is kept as is. Values come from the date range,
//! `--var`s, and record fields.
//!
//! A placeholder that comes out empty takes one neighbouring space with it,
//! so `q=author:${user} ${extra} is:pr` stays well-formed when `extra` is
//! empty.

use std::fmt::Write as _;

use chrono::NaiveDate;
use chrono::format::{Item, StrftimeItems};
use serde_json::Value;

use crate::config::{JsonPath, Template};
use crate::error::{Error, Result};
use crate::jsonpath;

/// One parsed piece of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Dollar,
    /// The whole key between the braces, format included.
    Placeholder(&'a str),
}

impl Template {
    /// Substitute every placeholder; an unknown one is an error naming it.
    pub fn render(&self, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String> {
        let parts = pieces(&self.0)?
            .into_iter()
            .map(|piece| match piece {
                Piece::Text(t) => Ok(Part::Text(t.to_string())),
                Piece::Dollar => Ok(Part::Text("$".to_string())),
                Piece::Placeholder(key) => lookup(key)
                    .map(|v| {
                        if v.is_empty() {
                            Part::Empty
                        } else {
                            Part::Text(v)
                        }
                    })
                    .ok_or_else(|| {
                        Error::Recipe(format!(
                            "unknown placeholder ${{{key}}} (or a format it doesn't support) in `{}`",
                            self.0
                        ))
                    }),
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(join(&parts))
    }

    /// Placeholder names (the part before any `:FORMAT`), first-seen order,
    /// without repeats.
    pub fn placeholders(&self) -> Result<Vec<String>> {
        Ok(self
            .keys()?
            .into_iter()
            .map(|k| name_of(&k).to_string())
            .fold(Vec::new(), |acc, name| {
                if acc.contains(&name) {
                    acc
                } else {
                    acc.into_iter().chain([name]).collect()
                }
            }))
    }

    /// Whole placeholder keys, formats included, in order.
    pub fn keys(&self) -> Result<Vec<String>> {
        Ok(pieces(&self.0)?
            .into_iter()
            .filter_map(|p| match p {
                Piece::Placeholder(k) => Some(k.to_string()),
                _ => None,
            })
            .collect())
    }

    /// True when the text has no placeholders at all.
    pub fn is_plain(&self) -> Result<bool> {
        Ok(self.keys()?.is_empty())
    }
}

/// A rendered piece: text, or a placeholder whose value was empty.
enum Part {
    Text(String),
    Empty,
}

/// The parts as one string, each empty placeholder dropping one space
/// beside it: the one before it when a space or the end follows, else the
/// one after it at the very start.
fn join(parts: &[Part]) -> String {
    let next_text = |i: usize| match parts.get(i + 1) {
        Some(Part::Text(t)) => Some(t.as_str()),
        _ => None,
    };
    let (out, _) = parts.iter().enumerate().fold(
        (String::new(), false),
        |(mut out, skip_space), (i, part)| match part {
            Part::Text(t) if skip_space => (out + t.strip_prefix(' ').unwrap_or(t), false),
            Part::Text(t) => (out + t, false),
            Part::Empty => {
                let next = next_text(i);
                if out.ends_with(' ') && next.is_none_or(|t| t.starts_with(' ')) {
                    out.pop();
                    (out, false)
                } else {
                    let at_start = out.is_empty() && next.is_some_and(|t| t.starts_with(' '));
                    (out, at_start)
                }
            }
        },
    );
    out
}

/// Render a template that can read `record`'s fields, with `extra` (values
/// the engine computed, such as `id`) and the recipe's `vars` ahead of
/// them.
///
/// # Errors
/// An unknown placeholder, or a var the template names that is also a
/// field of the record: which one it means would depend on the data.
pub fn render_record(
    t: &Template,
    extra: &[(String, String)],
    vars: &[(String, String)],
    record: &Value,
) -> Result<String> {
    check_shadowing(t, vars, record)?;
    let named: Vec<(String, String)> = extra.iter().chain(vars).cloned().collect();
    t.render(&lookup(None, &named, Some(record)))
}

/// Fail when `t` names a var that `record` also has as a field.
pub fn check_shadowing(t: &Template, vars: &[(String, String)], record: &Value) -> Result<()> {
    t.placeholders()?
        .into_iter()
        .find(|p| {
            vars.iter().any(|(n, _)| n == p)
                && jsonpath::get(record, &JsonPath(p.clone())).is_some()
        })
        .map_or(Ok(()), |p| {
            Err(Error::Recipe(format!(
                "`{}`: ${{{p}}} is both --var={p} and a field of the record; rename the var",
                t.0
            )))
        })
}

fn name_of(key: &str) -> &str {
    key.split_once(':').map_or(key, |(n, _)| n)
}

fn pieces(text: &str) -> Result<Vec<Piece<'_>>> {
    let unclosed = || Error::Recipe(format!("unclosed `${{` in `{text}`"));
    let empty = || Error::Recipe(format!("empty `${{}}` in `{text}`"));
    let mut out = Vec::new();
    let mut rest = text;
    // A scanner: each step consumes literal text up to the next `$`, then
    // the `$` construct itself.
    while let Some(i) = rest.find('$') {
        if i > 0 {
            out.push(Piece::Text(&rest[..i]));
        }
        let after = &rest[i + 1..];
        rest = if let Some(tail) = after.strip_prefix('$') {
            out.push(Piece::Dollar);
            tail
        } else if let Some(body) = after.strip_prefix('{') {
            let close = body.find('}').ok_or_else(unclosed)?;
            let key = body[..close].trim();
            if key.is_empty() {
                return Err(empty());
            }
            out.push(Piece::Placeholder(key));
            &body[close + 1..]
        } else {
            out.push(Piece::Dollar);
            after
        };
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
    Ok(out)
}

/// The fetch's date range as placeholder values: `since` and `until`, bare
/// (`%Y-%m-%d`) or with a format: chrono strftime (`%…`), `unix`,
/// `unix_ms`, or `iso` (RFC 3339 at midnight UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateVars {
    pub since: NaiveDate,
    pub until: NaiveDate,
}

impl DateVars {
    pub fn new(since: NaiveDate, until: NaiveDate) -> Self {
        Self { since, until }
    }

    pub fn lookup(&self, key: &str) -> Option<String> {
        let (name, format) = key.split_once(':').unwrap_or((key, "%Y-%m-%d"));
        let date = match name {
            "since" => self.since,
            "until" => self.until,
            _ => return None,
        };
        format_date(date, format)
    }
}

fn format_date(date: NaiveDate, format: &str) -> Option<String> {
    let midnight = date.and_hms_opt(0, 0, 0)?.and_utc();
    match format {
        "unix" => Some(midnight.timestamp().to_string()),
        "unix_ms" => Some(midnight.timestamp_millis().to_string()),
        "iso" => Some(midnight.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        f if f.contains('%') => strftime(date, f),
        _ => None,
    }
}

/// chrono panics when displaying a bad format, so check the items first and
/// write fallibly.
fn strftime(date: NaiveDate, format: &str) -> Option<String> {
    let items: Vec<Item> = StrftimeItems::new(format).collect();
    if items.iter().any(|i| matches!(i, Item::Error)) {
        return None;
    }
    let mut out = String::new();
    write!(out, "{}", date.format_with_items(items.into_iter())).ok()?;
    Some(out)
}

/// A record field as placeholder text: strings raw, numbers as JSON prints
/// them, `null` empty, lists and objects as compact JSON.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// A lookup over the date variables (when given), then extra named values,
/// then fields of `record` by path. Formats only apply to date variables,
/// so a record placeholder with a `:` is unknown.
pub fn lookup<'a>(
    dates: Option<&'a DateVars>,
    extra: &'a [(String, String)],
    record: Option<&'a Value>,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |key: &str| {
        dates
            .and_then(|d| d.lookup(key))
            .or_else(|| {
                extra
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, v)| v.clone())
            })
            .or_else(|| {
                record
                    .filter(|_| !key.contains(':'))
                    .and_then(|r| jsonpath::get(r, &JsonPath(key.to_string())))
                    .map(value_text)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t(s: &str) -> Template {
        Template(s.to_string())
    }

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn vars() -> DateVars {
        DateVars::new(d(2026, 1, 2), d(2026, 2, 3))
    }

    #[test]
    fn renders_dates_and_formats() {
        let v = vars();
        let f = |k: &str| v.lookup(k);
        assert_eq!(
            t("q=committer-date:${since}..${until}").render(&f).unwrap(),
            "q=committer-date:2026-01-02..2026-02-03"
        );
        assert_eq!(t("${since:%Y%m%d}").render(&f).unwrap(), "20260102");
        assert_eq!(t("${since:unix}").render(&f).unwrap(), "1767312000");
        assert_eq!(t("${since:unix_ms}").render(&f).unwrap(), "1767312000000");
        assert_eq!(
            t("${until:iso}").render(&f).unwrap(),
            "2026-02-03T00:00:00Z"
        );
        assert_eq!(t("${ since }").render(&f).unwrap(), "2026-01-02");
    }

    #[test]
    fn dollars() {
        let f = |_: &str| None;
        assert_eq!(t("a$$b").render(&f).unwrap(), "a$b");
        assert_eq!(t("$.items $x $").render(&f).unwrap(), "$.items $x $");
        assert_eq!(t("$${since}").render(&f).unwrap(), "${since}");
        assert_eq!(t("{\"a\": {}}").render(&f).unwrap(), "{\"a\": {}}");
    }

    #[test]
    fn errors_name_the_placeholder() {
        let v = vars();
        let f = |k: &str| v.lookup(k);
        let err = t("x ${nope} y").render(&f).unwrap_err().to_string();
        assert!(err.contains("${nope}"), "{err}");
        let err = t("${since:%Q}").render(&f).unwrap_err().to_string();
        assert!(err.contains("${since:%Q}"), "{err}");
        assert!(t("${since").render(&f).is_err());
        assert!(t("${}").render(&f).is_err());
        assert!(t("${since:weird}").render(&f).is_err());
    }

    #[test]
    fn lists_placeholders() {
        let tpl = t("${since:unix}/${a.b}/${since}/$${not}/${c}");
        assert_eq!(tpl.placeholders().unwrap(), vec!["since", "a.b", "c"]);
        assert_eq!(tpl.keys().unwrap(), vec!["since:unix", "a.b", "since", "c"]);
        assert!(t("plain $$").is_plain().unwrap());
        assert!(!tpl.is_plain().unwrap());
    }

    #[test]
    fn record_fields() {
        let record = json!({
            "sha": "abc",
            "repository": {"owner": {"login": "zmre"}, "name": "ledgeline"},
            "n": 1.50, "flag": true, "gone": null, "tags": ["a", "b"]
        });
        let v = vars();
        let extra = vec![("id".to_string(), "X1".to_string())];
        let f = lookup(Some(&v), &extra, Some(&record));
        assert_eq!(
            t("/repos/${repository.owner.login}/${repository.name}/commits/${sha}")
                .render(&f)
                .unwrap(),
            "/repos/zmre/ledgeline/commits/abc"
        );
        assert_eq!(
            t("${n}|${flag}|${gone}|${tags}|${id}|${since}")
                .render(&f)
                .unwrap(),
            "1.5|true||[\"a\",\"b\"]|X1|2026-01-02"
        );
        assert!(t("${missing}").render(&f).is_err());
        assert!(t("${sha:%Y}").render(&f).is_err());
    }

    #[test]
    fn empty_values_take_one_space_with_them() {
        let vars = vec![
            ("user".to_string(), "ann".to_string()),
            ("none".to_string(), String::new()),
        ];
        let f = lookup(None, &vars, None);
        let r = |s: &str| t(s).render(&f).unwrap();
        assert_eq!(r("author:${user} ${none} is:pr"), "author:ann is:pr");
        assert_eq!(r("author:${user} ${none}"), "author:ann");
        assert_eq!(r("${none} is:pr"), "is:pr");
        assert_eq!(r("a ${none} ${none} b"), "a b");
        assert_eq!(r("a ${none}b"), "a b");
        assert_eq!(r("a${none} b"), "a b");
        assert_eq!(r("${none}"), "");
        assert_eq!(r("{\"q\": \"${none}\"}"), "{\"q\": \"\"}");
        // Only empty values move spaces.
        assert_eq!(r("a  ${user}  b"), "a  ann  b");
    }

    #[test]
    fn vars_may_not_shadow_record_fields() {
        let record = json!({"user": {"login": "ann"}, "number": 5});
        let vars = vec![("owner".to_string(), "acme".to_string())];
        assert_eq!(
            render_record(&t("${owner}/${number}"), &[], &vars, &record).unwrap(),
            "acme/5"
        );
        let shadow = vec![("number".to_string(), "9".to_string())];
        let err = render_record(&t("#${number}"), &[], &shadow, &record)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--var=number"), "{err}");
        // Not named by this template: no conflict.
        assert_eq!(
            render_record(&t("${user.login}"), &[], &shadow, &record).unwrap(),
            "ann"
        );
        // Engine values come first.
        let extra = vec![("id".to_string(), "X".to_string())];
        assert_eq!(
            render_record(&t("${id}-${owner}"), &extra, &vars, &record).unwrap(),
            "X-acme"
        );
    }

    #[test]
    fn lookup_without_dates_or_record() {
        let f = lookup(None, &[], None);
        assert!(t("${since}").render(&f).is_err());
        assert_eq!(t("plain").render(&f).unwrap(), "plain");
    }
}
