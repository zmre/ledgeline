//! Arguments to a [`Recipe`]. A small hand parser rather than clap, so the
//! library and the CLI read recipes identically.
//!
//! - `--flag=value` and `--flag value` both work.
//! - Later flags override earlier ones for single-valued settings;
//!   `--param`, `--header`, `--detail-param`, `--detail-header` and `--json`
//!   accumulate, so a recipe can add to an included `@shared.largs`.
//! - Paths in values (`--body=@q.json`, `--spec`, `--cache-dir`,
//!   `--since=latest:FILE`) resolve against the directory of the args file
//!   that wrote them.
//! - `--header` and `--detail-header` replace an earlier header of the
//!   same name; `--param` accumulates, since query arrays repeat names.
//! - `--id` and `--group` accept a bare path (`--id=sha`) as shorthand for
//!   `${sha}`.
//! - `--var=NAME=VALUE` names a value for any template. A later `--var` of
//!   the same name wins, so a command line overrides a recipe's default.
//!   `since`, `until`, `date` and `id` are the engine's own; and a var name
//!   is a plain name, never a path, so it can't be mistaken for a field.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::args::{self, Arg};
use crate::config::{
    CacheSettings, Column, DetailSpec, JsonPath, Paging, ProfileName, Rate, Recipe, RequestSpec,
    Since, Slots, Template, Ttl, Until,
};
use crate::error::{Error, Result};
use crate::shape;

/// Every flag, and whether it takes a value.
const FLAGS: &[(&str, bool)] = &[
    ("url", true),
    ("op", true),
    ("method", true),
    ("param", true),
    ("header", true),
    ("body", true),
    ("spec", true),
    ("auth", true),
    ("paginate", true),
    ("rate", true),
    ("detail-rate", true),
    ("records", true),
    ("date", true),
    ("tz", true),
    ("window", true),
    ("cap", true),
    ("total", true),
    ("incomplete", true),
    ("epoch", true),
    ("server", true),
    ("since", true),
    ("until", true),
    ("lookback", true),
    ("detail-url", true),
    ("detail-op", true),
    ("detail-method", true),
    ("detail-param", true),
    ("detail-header", true),
    ("detail-records", true),
    ("detail-ttl", true),
    ("detail-paginate", true),
    ("detail-concat", true),
    ("columns", true),
    ("explode", true),
    ("group", true),
    ("group-max", true),
    ("slots", true),
    ("json", true),
    ("zip", true),
    ("drop-empty", false),
    ("newest-first", false),
    ("id", true),
    ("cache-dir", true),
    ("no-cache", false),
    ("var", true),
];

/// Names the engine fills in itself; a `--var` may not take them.
const RESERVED_VARS: &[&str] = &["since", "until", "date", "id"];

/// One flag occurrence after splitting `--name=value` / `--name value`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Flag {
    name: String,
    value: String,
    dir: PathBuf,
}

impl Recipe {
    /// Expand `@file` arguments, parse the flags and validate the result:
    /// the CLI's `ledgeline-fetcher @x.largs --since=…` form. Relative paths
    /// resolve against `cwd`.
    ///
    /// Reads the args files with blocking I/O; an async caller can run it
    /// on the blocking pool.
    ///
    /// # Errors
    /// [`Error::Recipe`] for anything wrong in the recipe, [`Error::Io`]
    /// for an args file that can't be read.
    pub fn from_args(args: &[String], cwd: &Path) -> Result<Recipe> {
        let expanded = args::expand(args, cwd)?;
        Self::from_expanded(&expanded.args, expanded.base_dir)
    }

    /// The recipe file at `path` with `extra` flags after it, which add to
    /// or override it, as `@path EXTRA…` on the command line. Pair it with
    /// [`crate::RunOptions::for_recipe_file`].
    ///
    /// # Errors
    /// As [`Recipe::from_args`].
    pub fn from_file(path: &Path, extra: &[String]) -> Result<Recipe> {
        let dir = path.parent().unwrap_or(Path::new(""));
        let args: Vec<String> = std::iter::once(format!("@{}", path.display()))
            .chain(extra.iter().cloned())
            .collect();
        Self::from_args(&args, dir)
    }

    /// An args file's text held in memory (an editor's unsaved buffer),
    /// read as if it were a file in `base_dir`: its `@includes`, `--spec`
    /// and `--body` paths resolve there. `extra` flags follow it.
    ///
    /// # Errors
    /// As [`Recipe::from_args`].
    pub fn from_text(text: &str, base_dir: &Path, extra: &[String]) -> Result<Recipe> {
        let args: Vec<String> = args::parse_lines(text)
            .into_iter()
            .chain(extra.iter().cloned())
            .collect();
        let expanded = args::expand(&args, base_dir)?;
        Self::from_expanded(&expanded.args, base_dir.to_path_buf())
    }

    fn from_expanded(args: &[Arg], base_dir: PathBuf) -> Result<Recipe> {
        let start = Recipe {
            base_dir,
            ..Recipe::default()
        };
        let recipe = split_flags(args)?.into_iter().try_fold(start, apply)?;
        validate(&recipe)?;
        Ok(recipe)
    }
}

fn split_flags(args: &[Arg]) -> Result<Vec<Flag>> {
    let mut out = Vec::with_capacity(args.len());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let body = arg.value.strip_prefix("--").ok_or_else(|| {
            Error::Recipe(format!(
                "unexpected argument `{}` (flags look like --name=value)",
                arg.value
            ))
        })?;
        let (name, inline) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (body, None),
        };
        let takes_value = FLAGS
            .iter()
            .find(|(f, _)| *f == name)
            .map(|(_, v)| *v)
            .ok_or_else(|| Error::Recipe(format!("unknown flag --{name}")))?;
        let value = match (takes_value, inline) {
            (true, Some(v)) => v.to_string(),
            (true, None) => rest
                .next()
                .map(|a| a.value.clone())
                .ok_or_else(|| Error::Recipe(format!("--{name} needs a value")))?,
            (false, None) => String::new(),
            (false, Some(_)) => {
                return Err(Error::Recipe(format!("--{name} takes no value")));
            }
        };
        out.push(Flag {
            name: name.to_string(),
            value,
            dir: arg.dir.clone(),
        });
    }
    Ok(out)
}

fn apply(recipe: Recipe, flag: Flag) -> Result<Recipe> {
    let Flag { name, value, dir } = flag;
    let v = value.trim().to_string();
    let bad = |what: &str| Error::Recipe(format!("--{name}={value}: {what}"));
    let mut r = recipe;
    match name.as_str() {
        "url" => r.request.url = Some(Template(v)),
        "op" => r.request.op = Some(v),
        "method" => r.request.method = Some(method(&v).ok_or_else(|| bad("not an HTTP method"))?),
        "param" => r
            .request
            .params
            .push(param(&v).ok_or_else(|| bad("expected name=value"))?),
        "header" => {
            let h = header(&v).ok_or_else(|| bad("expected `Name: value`"))?;
            r.request.headers = replace_header(std::mem::take(&mut r.request.headers), h);
        }
        "body" => r.request.body = Some(body(&value, &dir)?),
        "spec" => r.spec = Some(spec_location(&v, &dir)),
        "auth" => r.auth = Some(ProfileName(v)),
        "paginate" => r.paging = paging(&v).ok_or_else(|| bad(PAGING_FORMS))?,
        "rate" => {
            r.rate = Some(rate(&v).ok_or_else(|| bad("expected e.g. 30/min, 5000/hour, 200/10s"))?)
        }
        "detail-rate" => {
            r.detail_rate =
                Some(rate(&v).ok_or_else(|| bad("expected e.g. 80/min, 5000/hour, 200/10s"))?)
        }
        "records" => r.records = Some(JsonPath(v)),
        "date" => r.date = Some(JsonPath(v)),
        "tz" => {
            r.tz = Some(tz(&v).ok_or_else(|| bad("expected local, utc or an offset like -07:00"))?)
        }
        "window" => {
            r.window_days = Some(
                days(&v)
                    .filter(|d| *d > 0)
                    .ok_or_else(|| bad("expected a number of days like 30d"))?,
            )
        }
        "cap" => {
            r.cap = Some(
                v.parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| bad("expected a whole number above 0"))?,
            )
        }
        "total" => r.total = Some(JsonPath(v)),
        "incomplete" => r.incomplete = Some(JsonPath(v)),
        "epoch" => r.epoch = Some(date(&v).ok_or_else(|| bad("expected YYYY-MM-DD"))?),
        "server" => {
            r.server = Some(
                url::Url::parse(&v)
                    .ok()
                    .filter(|u| matches!(u.scheme(), "https" | "http"))
                    .map(|_| v.trim_end_matches('/').to_string())
                    .ok_or_else(|| bad("expected an http(s) URL"))?,
            )
        }
        "since" => {
            r.since = since(&v, &dir)
                .ok_or_else(|| bad("expected latest, latest:RULESFILE, all or YYYY-MM-DD"))?
        }
        "until" => {
            r.until =
                Some(until(&v).ok_or_else(|| bad("expected YYYY-MM-DD, today, yesterday or -Nd"))?)
        }
        "lookback" => {
            r.lookback_days = days(&v).ok_or_else(|| bad("expected a number of days like 7d"))?
        }
        "detail-url" => detail(&mut r).request.url = Some(Template(v)),
        "detail-op" => detail(&mut r).request.op = Some(v),
        "detail-method" => {
            detail(&mut r).request.method =
                Some(method(&v).ok_or_else(|| bad("not an HTTP method"))?)
        }
        "detail-param" => detail(&mut r)
            .request
            .params
            .push(param(&v).ok_or_else(|| bad("expected name=value"))?),
        "detail-header" => {
            let h = header(&v).ok_or_else(|| bad("expected `Name: value`"))?;
            let d = detail(&mut r);
            d.request.headers = replace_header(std::mem::take(&mut d.request.headers), h);
        }
        "detail-records" => detail(&mut r).records = Some(JsonPath(v)),
        "detail-ttl" => {
            detail(&mut r).ttl =
                ttl(&v).ok_or_else(|| bad("expected forever or e.g. 1d, 12h, 30m, 90s"))?
        }
        "detail-paginate" => detail(&mut r).paging = paging(&v).ok_or_else(|| bad(PAGING_FORMS))?,
        "detail-concat" => detail(&mut r).concat = Some(JsonPath(v)),
        "columns" => r.shape.columns = columns(&v).map_err(|e| bad(&e))?,
        "explode" => r.shape.explode = Some(JsonPath(v)),
        "group" => r.shape.group = Some(path_template(v)?),
        "group-max" => {
            r.shape.group_max = Some(v.parse().map_err(|_| bad("expected a whole number"))?)
        }
        "slots" => r.shape.slots = Some(slots(&v).ok_or_else(|| bad("expected LIST:KEY:N"))?),
        "json" => r.shape.json.push(JsonPath(v)),
        "zip" => {
            r.shape.zip = Some(
                v.split_once(':')
                    .filter(|(a, b)| !a.is_empty() && !b.is_empty())
                    .map(|(a, b)| (JsonPath(a.to_string()), JsonPath(b.to_string())))
                    .ok_or_else(|| bad("expected NAMES:VALUES"))?,
            )
        }
        "id" => r.id = Some(path_template(v)?),
        "cache-dir" => {
            r.cache = CacheSettings {
                dir: Some(dir.join(&v)),
                ..r.cache
            }
        }
        "var" => {
            let (n, val) = var(&v).map_err(|e| bad(&e))?;
            r.vars = match r.vars.iter().position(|(name, _)| *name == n) {
                Some(i) => r
                    .vars
                    .into_iter()
                    .enumerate()
                    .map(|(j, pair)| {
                        if i == j {
                            (n.clone(), val.clone())
                        } else {
                            pair
                        }
                    })
                    .collect(),
                None => r.vars.into_iter().chain([(n, val)]).collect(),
            };
        }
        "drop-empty" => r.shape.drop_empty = true,
        "newest-first" => r.newest_first = true,
        "no-cache" => {
            r.cache = CacheSettings {
                disabled: true,
                ..r.cache
            }
        }
        // `split_flags` only lets known names through.
        other => return Err(Error::Recipe(format!("unknown flag --{other}"))),
    }
    Ok(r)
}

const PAGING_FORMS: &str = "expected none, link-header, next-url:PATH, cursor:PATH:PARAM[:MORE], page:PARAM[:START] or offset:PARAM";

fn detail(r: &mut Recipe) -> &mut DetailSpec {
    r.detail.get_or_insert_with(DetailSpec::default)
}

/// `NAME=VALUE`; the value may be empty.
fn var(v: &str) -> std::result::Result<(String, String), String> {
    let (name, value) = v
        .split_once('=')
        .ok_or_else(|| "expected NAME=VALUE".to_string())?;
    let name = name.trim();
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if RESERVED_VARS.contains(&name) {
        Err(format!("`{name}` is the engine's own; pick another name"))
    } else if !plain {
        Err(format!(
            "`{name}` isn't a plain name (letters, digits, `_` and `-`); \
             a dotted path would read like a record field"
        ))
    } else {
        Ok((name.to_string(), value.to_string()))
    }
}

fn method(v: &str) -> Option<String> {
    (!v.is_empty() && v.chars().all(|c| c.is_ascii_alphabetic())).then(|| v.to_ascii_uppercase())
}

fn param(v: &str) -> Option<(String, Template)> {
    v.split_once('=')
        .filter(|(n, _)| !n.trim().is_empty())
        .map(|(n, val)| (n.trim().to_string(), Template(val.to_string())))
}

fn header(v: &str) -> Option<(String, Template)> {
    v.split_once(':')
        .map(|(n, val)| (n.trim(), val.trim()))
        .filter(|(n, _)| !n.is_empty() && !n.contains(char::is_whitespace))
        .map(|(n, val)| (n.to_string(), Template(val.to_string())))
}

/// A header replaces an earlier one of the same name (case ignored), so a
/// recipe can change what a shared args file set (GitHub's `Accept`).
fn replace_header(
    headers: Vec<(String, Template)>,
    new: (String, Template),
) -> Vec<(String, Template)> {
    let kept: Vec<_> = headers
        .into_iter()
        .filter(|(n, _)| !n.eq_ignore_ascii_case(&new.0))
        .collect();
    kept.into_iter().chain([new]).collect()
}

/// `@file` is read now, relative to the args file; anything else is inline.
fn body(raw: &str, dir: &Path) -> Result<Template> {
    match raw.trim().strip_prefix('@') {
        Some(file) => {
            let path = dir.join(file);
            fs::read_to_string(&path)
                .map(Template)
                .map_err(|e| Error::Recipe(format!("--body={raw}: {}: {e}", path.display())))
        }
        None => Ok(Template(raw.to_string())),
    }
}

fn spec_location(v: &str, dir: &Path) -> String {
    if v.starts_with("https://") || v.starts_with("http://") {
        v.to_string()
    } else {
        dir.join(v).display().to_string()
    }
}

fn paging(v: &str) -> Option<Paging> {
    let (kind, rest) = v.split_once(':').unwrap_or((v, ""));
    match (kind, rest) {
        ("none", "") => Some(Paging::None),
        ("link-header", "") => Some(Paging::LinkHeader),
        ("next-url", p) if !p.is_empty() => Some(Paging::NextUrl(JsonPath(p.to_string()))),
        ("cursor", r) => {
            let parts: Vec<&str> = r.split(':').collect();
            match parts.as_slice() {
                [path, param, more @ ..]
                    if !path.is_empty()
                        && !param.is_empty()
                        && more.len() <= 1
                        && more.iter().all(|m| !m.is_empty()) =>
                {
                    Some(Paging::Cursor {
                        path: JsonPath((*path).to_string()),
                        param: (*param).to_string(),
                        more: more.first().map(|m| JsonPath((*m).to_string())),
                    })
                }
                _ => None,
            }
        }
        ("page", r) if !r.is_empty() => {
            let (param, start) = match r.split_once(':') {
                Some((p, s)) => (p, s.parse().ok()?),
                None => (r, 1),
            };
            (!param.is_empty()).then(|| Paging::PageNumber {
                param: param.to_string(),
                start,
            })
        }
        ("offset", p) if !p.is_empty() => Some(Paging::Offset {
            param: p.to_string(),
        }),
        _ => None,
    }
}

/// `N/unit` or `N/Munit`: units s/sec, m/min, h/hour, d/day (plurals too).
fn rate(v: &str) -> Option<Rate> {
    let (n, per) = v.split_once('/')?;
    let requests: u32 = n.trim().parse().ok().filter(|n| *n > 0)?;
    let per = per.trim();
    let split = per.find(|c: char| !c.is_ascii_digit()).unwrap_or(per.len());
    let (count, unit) = per.split_at(split);
    let count: u32 = if count.is_empty() {
        1
    } else {
        count.parse().ok().filter(|c| *c > 0)?
    };
    let unit_seconds = match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86_400,
        _ => return None,
    };
    Some(Rate {
        requests,
        per_seconds: count.checked_mul(unit_seconds)?,
    })
}

fn tz(v: &str) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    match lower.as_str() {
        "local" | "utc" => Some(lower),
        _ => {
            let b = v.as_bytes();
            let ok = b.len() == 6
                && (b[0] == b'+' || b[0] == b'-')
                && b[3] == b':'
                && [1, 2, 4, 5].iter().all(|&i| b[i].is_ascii_digit())
                && v[1..3].parse::<u32>().is_ok_and(|h| h <= 23)
                && v[4..6].parse::<u32>().is_ok_and(|m| m <= 59);
            ok.then(|| v.to_string())
        }
    }
}

fn days(v: &str) -> Option<u32> {
    v.strip_suffix('d')?.parse().ok()
}

fn date(v: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(v, "%Y-%m-%d").ok()
}

fn until(v: &str) -> Option<Until> {
    match v {
        "today" => Some(Until::DaysAgo(0)),
        "yesterday" => Some(Until::DaysAgo(1)),
        _ => match v.strip_prefix('-') {
            Some(ago) => days(ago).map(Until::DaysAgo),
            None => date(v).map(Until::Date),
        },
    }
}

fn since(v: &str, dir: &Path) -> Option<Since> {
    match v {
        "latest" => Some(Since::Latest),
        "all" => Some(Since::All),
        _ => match v.strip_prefix("latest:") {
            Some(file) if !file.is_empty() => Some(Since::LatestOf(dir.join(file))),
            Some(_) => None,
            None => date(v).map(Since::Date),
        },
    }
}

fn ttl(v: &str) -> Option<Ttl> {
    if v == "forever" {
        return Some(Ttl::Forever);
    }
    let unit = v.chars().last()?;
    let n: u64 = v[..v.len() - unit.len_utf8()].parse().ok()?;
    let scale = match unit {
        'd' => 86_400,
        'h' => 3600,
        'm' => 60,
        's' => 1,
        _ => return None,
    };
    n.checked_mul(scale).map(Ttl::Seconds)
}

/// Comma-separated `name=path` or `name`; commas inside `fn(a,b)` or a
/// quoted argument don't split.
fn columns(v: &str) -> std::result::Result<Vec<Column>, String> {
    shape::split_top_level(v)
        .into_iter()
        .map(|entry| {
            let entry = entry.trim();
            let (name, path) = entry.split_once('=').unwrap_or((entry, entry));
            let (name, path) = (name.trim(), path.trim());
            if name.is_empty() || path.is_empty() {
                Err(format!("empty column in `{v}`"))
            } else {
                Ok(Column {
                    name: name.to_string(),
                    path: JsonPath(path.to_string()),
                })
            }
        })
        .collect()
}

fn slots(v: &str) -> Option<Slots> {
    let (rest, count) = v.rsplit_once(':')?;
    let (list, key) = rest.rsplit_once(':')?;
    let count = count.parse().ok()?;
    (!list.is_empty() && !key.is_empty()).then(|| Slots {
        list: JsonPath(list.to_string()),
        key: key.to_string(),
        count,
    })
}

/// A bare path becomes `${path}`; templates stay as written.
fn path_template(v: String) -> Result<Template> {
    let t = Template(v);
    if t.is_plain()? {
        Ok(Template(format!("${{{}}}", t.0)))
    } else {
        Ok(t)
    }
}

// -------------------------------------------------------------- validation

fn validate(r: &Recipe) -> Result<()> {
    check_request("", &r.request, r.spec.is_some())?;
    if let Some(d) = &r.detail {
        check_request("detail-", &d.request, r.spec.is_some())?;
        if d.concat.is_some() && d.paging == Paging::None {
            return Err(Error::Recipe(
                "--detail-concat needs --detail-paginate to say how the pages link".to_string(),
            ));
        }
        d.request
            .templates()
            .iter()
            .try_for_each(|t| t.keys().map(|_| ()))?;
    }
    summary_placeholders(&r.request, &r.vars)?;
    column_placeholders(&r.shape.columns, &r.vars)?;
    if let Some(id) = &r.id {
        id.placeholders()?;
    }
    if r.cap.is_some() && r.total.is_none() && r.incomplete.is_none() {
        return Err(Error::Recipe(
            "--cap needs --total (where the API reports the match count) or --incomplete"
                .to_string(),
        ));
    }
    if let (Since::Date(s), Some(Until::Date(u))) = (&r.since, r.until)
        && *s > u
    {
        return Err(Error::Recipe(format!("--since={s} is after --until={u}")));
    }
    shape::validate(&r.shape)
}

fn check_request(prefix: &str, req: &RequestSpec, has_spec: bool) -> Result<()> {
    match (&req.url, &req.op) {
        (None, None) => Err(Error::Recipe(format!(
            "--{prefix}url or --{prefix}op is required"
        ))),
        (Some(_), Some(_)) => Err(Error::Recipe(format!(
            "give --{prefix}url or --{prefix}op, not both"
        ))),
        (None, Some(op)) if !has_spec => Err(Error::Recipe(format!(
            "--{prefix}op={op} needs --spec to look the operation up in"
        ))),
        _ => Ok(()),
    }
}

/// Template columns read vars only, so a typo shows up before any fetch.
fn column_placeholders(columns: &[Column], vars: &[(String, String)]) -> Result<()> {
    columns.iter().try_for_each(|c| {
        Template(c.path.0.clone())
            .placeholders()?
            .iter()
            .find(|p| !vars.iter().any(|(n, _)| n == *p))
            .map_or(Ok(()), |p| {
                Err(Error::Recipe(format!(
                    "column `{}` uses ${{{p}}}, but a column template only has --var names \
                     (name a record field as its own column)",
                    c.name
                )))
            })
    })
}

/// The list call knows the date range and the vars, but no record.
fn summary_placeholders(req: &RequestSpec, vars: &[(String, String)]) -> Result<()> {
    req.templates().iter().try_for_each(|t| {
        t.placeholders()?
            .iter()
            .find(|p| *p != "since" && *p != "until" && !vars.iter().any(|(n, _)| n == *p))
            .map_or(Ok(()), |p| {
                Err(Error::Recipe(format!(
                    "`{}` uses ${{{p}}}, but the list call only has ${{since}}, ${{until}} \
                     and --var names",
                    t.0
                )))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Recipe> {
        let dir = std::env::temp_dir();
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        Recipe::from_args(&args, &dir)
    }

    fn err(args: &[&str]) -> String {
        parse(args).unwrap_err().to_string()
    }

    #[test]
    fn minimal_url_recipe() {
        let r = parse(&["--url=https://x.test/a?q=${since}", "--columns=a"]).unwrap();
        assert_eq!(
            r.request.url,
            Some(Template("https://x.test/a?q=${since}".into()))
        );
        assert_eq!(r.since, Since::Latest);
        assert_eq!(r.paging, Paging::None);
        assert_eq!(r.lookback_days, 0);
        assert_eq!(r.base_dir, std::env::temp_dir());
    }

    #[test]
    fn space_separated_values_and_overrides() {
        let r = parse(&[
            "--url",
            "https://x.test/a",
            "--rate",
            "1/sec",
            "--rate=200/10s",
            "--param",
            "q=a b=c",
            "--param=n=1",
            "--method",
            "post",
            "--no-cache",
        ])
        .unwrap();
        assert_eq!(
            r.rate,
            Some(Rate {
                requests: 200,
                per_seconds: 10
            })
        );
        assert_eq!(
            r.request.params,
            vec![
                ("q".to_string(), Template("a b=c".into())),
                ("n".to_string(), Template("1".into()))
            ]
        );
        assert_eq!(r.request.method.as_deref(), Some("POST"));
        assert!(r.cache.disabled);
    }

    #[test]
    fn paging_forms() {
        let cases = [
            ("none", Paging::None),
            ("link-header", Paging::LinkHeader),
            (
                "next-url:page.next",
                Paging::NextUrl(JsonPath("page.next".into())),
            ),
            (
                "cursor:$.meta.next:start_after",
                Paging::Cursor {
                    path: JsonPath("$.meta.next".into()),
                    param: "start_after".into(),
                    more: None,
                },
            ),
            (
                "cursor:data[-1].id:starting_after:has_more",
                Paging::Cursor {
                    path: JsonPath("data[-1].id".into()),
                    param: "starting_after".into(),
                    more: Some(JsonPath("has_more".into())),
                },
            ),
            (
                "page:page",
                Paging::PageNumber {
                    param: "page".into(),
                    start: 1,
                },
            ),
            (
                "page:p:0",
                Paging::PageNumber {
                    param: "p".into(),
                    start: 0,
                },
            ),
            (
                "offset:skip",
                Paging::Offset {
                    param: "skip".into(),
                },
            ),
        ];
        for (text, want) in cases {
            assert_eq!(paging(text), Some(want), "{text}");
        }
        for bad in [
            "",
            "link",
            "cursor:x",
            "cursor:x:p:",
            "cursor:x:p:m:n",
            "page:",
            "page:p:x",
            "next-url:",
        ] {
            assert_eq!(paging(bad), None, "{bad}");
        }
    }

    #[test]
    fn rates_and_durations() {
        assert_eq!(
            rate("30/min"),
            Some(Rate {
                requests: 30,
                per_seconds: 60
            })
        );
        assert_eq!(
            rate("5000/hour"),
            Some(Rate {
                requests: 5000,
                per_seconds: 3600
            })
        );
        assert_eq!(
            rate("10/sec"),
            Some(Rate {
                requests: 10,
                per_seconds: 1
            })
        );
        assert_eq!(
            rate("10/s"),
            Some(Rate {
                requests: 10,
                per_seconds: 1
            })
        );
        assert_eq!(
            rate("200/10s"),
            Some(Rate {
                requests: 200,
                per_seconds: 10
            })
        );
        assert_eq!(
            rate("1/day"),
            Some(Rate {
                requests: 1,
                per_seconds: 86_400
            })
        );
        assert_eq!(rate("0/min"), None);
        assert_eq!(rate("3/fortnight"), None);
        assert_eq!(ttl("forever"), Some(Ttl::Forever));
        assert_eq!(ttl("1d"), Some(Ttl::Seconds(86_400)));
        assert_eq!(ttl("12h"), Some(Ttl::Seconds(43_200)));
        assert_eq!(ttl("30m"), Some(Ttl::Seconds(1800)));
        assert_eq!(ttl("90s"), Some(Ttl::Seconds(90)));
        assert_eq!(ttl("90"), None);
        assert_eq!(ttl("é"), None);
        assert_eq!(days("30d"), Some(30));
        assert_eq!(days("30"), None);
    }

    #[test]
    fn timezones() {
        assert_eq!(tz("UTC").as_deref(), Some("utc"));
        assert_eq!(tz("local").as_deref(), Some("local"));
        assert_eq!(tz("-07:00").as_deref(), Some("-07:00"));
        assert_eq!(tz("+05:30").as_deref(), Some("+05:30"));
        for bad in ["America/Denver", "+5:30", "+25:00", "-07:60", "07:00"] {
            assert_eq!(tz(bad), None, "{bad}");
        }
    }

    #[test]
    fn since_forms() {
        let dir = Path::new("/r");
        assert_eq!(since("latest", dir), Some(Since::Latest));
        assert_eq!(since("all", dir), Some(Since::All));
        assert_eq!(
            since("latest:x.rules", dir),
            Some(Since::LatestOf("/r/x.rules".into()))
        );
        assert_eq!(
            since("2026-01-31", dir),
            Some(Since::Date(NaiveDate::from_ymd_opt(2026, 1, 31).unwrap()))
        );
        assert_eq!(since("latest:", dir), None);
        assert_eq!(until("yesterday"), Some(Until::DaysAgo(1)));
        assert_eq!(until("today"), Some(Until::DaysAgo(0)));
        assert_eq!(until("-3d"), Some(Until::DaysAgo(3)));
        assert_eq!(
            until("2026-01-31"),
            NaiveDate::from_ymd_opt(2026, 1, 31).map(Until::Date)
        );
        assert_eq!(until("-3"), None);
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        assert_eq!(
            Until::DaysAgo(1).on(today),
            NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()
        );
        assert_eq!(since("yesterday", dir), None);
    }

    #[test]
    fn columns_split_outside_parens() {
        let got =
            columns("date, sha,net=sub(files.additions,files.deletions),repo=repository.full_name")
                .unwrap();
        let pairs: Vec<(&str, &str)> = got
            .iter()
            .map(|c| (c.name.as_str(), c.path.0.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("date", "date"),
                ("sha", "sha"),
                ("net", "sub(files.additions,files.deletions)"),
                ("repo", "repository.full_name")
            ]
        );
        assert!(columns("a,,b").is_err());
    }

    #[test]
    fn headers_and_plain_templates() {
        let r = parse(&[
            "--url=https://x.test",
            "--header=Accept: application/vnd.github+json",
            "--header=X-Other: 1",
            "--header=accept: application/vnd.github.star+json",
            "--id=sha",
            "--explode=files",
            "--group=${sha}",
            "--columns=sha",
        ])
        .unwrap();
        assert_eq!(
            r.request.headers,
            vec![
                ("X-Other".to_string(), Template("1".into())),
                (
                    "accept".to_string(),
                    Template("application/vnd.github.star+json".into())
                )
            ]
        );
        assert_eq!(r.id, Some(Template("${sha}".into())));
        assert_eq!(r.shape.group, Some(Template("${sha}".into())));
    }

    #[test]
    fn errors_are_specific() {
        let cases: &[(&[&str], &str)] = &[
            (&["--url=u", "--bogus=1"], "unknown flag --bogus"),
            (&["--columns=a"], "--url or --op is required"),
            (&["--url=u", "--op=x"], "not both"),
            (&["--op=x"], "needs --spec"),
            (
                &["--url=u", "--detail-param=a=1"],
                "--detail-url or --detail-op",
            ),
            (
                &["--url=u", "--detail-op=get", "--detail-url=v"],
                "not both",
            ),
            (&["--url=u", "--rate=fast"], "--rate=fast"),
            (&["--url=u", "--detail-rate=0/min"], "--detail-rate=0/min"),
            (&["--url=u", "--var=since=2026-01-01"], "engine's own"),
            (&["--url=u", "--var=id=1"], "engine's own"),
            (&["--url=u", "--var=repository.name=x"], "plain name"),
            (&["--url=u", "--var=1st=x"], "plain name"),
            (&["--url=u", "--var=novalue"], "NAME=VALUE"),
            (&["--url=u?q=${user}"], "--var names"),
            (
                &["--url=u", "--columns=n=${number}"],
                "column `n` uses ${number}",
            ),
            (
                &["--url=u", "--detail-url=v", "--detail-concat=files"],
                "--detail-concat needs --detail-paginate",
            ),
            (
                &["--url=u", "--detail-url=v", "--detail-paginate=pages"],
                "--detail-paginate=pages",
            ),
            (&["--url=u", "--window=0d"], "--window=0d"),
            (&["--url=u", "--param=novalue"], "name=value"),
            (&["--url=u", "--header=NoColon"], "Name: value"),
            (&["--url=u", "--group=sha"], "--group needs"),
            (&["--url=u?x=${sha}"], "${sha}"),
            (&["--url=u", "--param=q=${since"], "unclosed"),
            (&["--url=u", "--no-cache=yes"], "takes no value"),
            (&["--url=u", "--since"], "--since needs a value"),
            (&["--url=u", "stray"], "unexpected argument `stray`"),
            (
                &["--url=u", "--since=2026-02-01", "--until=2026-01-01"],
                "after",
            ),
            (&["--url=u", "--slots=files:ext"], "LIST:KEY:N"),
            (&["--url=u", "--body=@/no/such/file.json"], "file.json"),
            (&["--url=u", "--cap=1000"], "--cap needs --total"),
            (&["--url=u", "--cap=0", "--total=n"], "above 0"),
            (&["--url=u", "--server=ftp://x"], "http(s) URL"),
            (&["--url=u", "--epoch=2008"], "YYYY-MM-DD"),
        ];
        for (args, needle) in cases {
            let e = err(args);
            assert!(e.contains(needle), "{args:?}: `{e}` lacks `{needle}`");
        }
    }

    #[test]
    fn window_cap_and_server_flags() {
        let r = parse(&[
            "--url=u",
            "--cap=1000",
            "--total=total_count",
            "--incomplete=incomplete_results",
            "--epoch=2008-01-01",
            "--server=http://127.0.0.1:9/",
            "--drop-empty",
        ])
        .unwrap();
        assert_eq!(r.cap, Some(1000));
        assert_eq!(r.total, Some(JsonPath("total_count".into())));
        assert_eq!(r.incomplete, Some(JsonPath("incomplete_results".into())));
        assert_eq!(r.epoch, NaiveDate::from_ymd_opt(2008, 1, 1));
        assert_eq!(r.server.as_deref(), Some("http://127.0.0.1:9"));
        assert!(r.shape.drop_empty);
    }

    #[test]
    fn vars_override_and_reach_the_list_call() {
        let r = parse(&[
            "--url=https://x.test/${owner}/${repo}",
            "--param=q=author:${user} ${extra} created:${since}",
            "--var=user=CHANGE_ME",
            "--var=extra=",
            "--var=owner=acme",
            "--var=repo=w",
            "--var=user=ann",
        ])
        .unwrap();
        assert_eq!(
            r.vars,
            vec![
                ("user".to_string(), "ann".to_string()),
                ("extra".to_string(), String::new()),
                ("owner".to_string(), "acme".to_string()),
                ("repo".to_string(), "w".to_string()),
            ]
        );
    }

    #[test]
    fn detail_and_shape_flags() {
        let r = parse(&[
            "--spec=https://example.test/api.json",
            "--op=search/commits",
            "--detail-op=repos/get-commit",
            "--detail-param=owner=${repository.owner.login}",
            "--detail-ttl=1d",
            "--detail-rate=80/min",
            "--detail-paginate=link-header",
            "--detail-concat=files",
            "--detail-records=$.data",
            "--detail-method=get",
            "--detail-header=X-A: b",
            "--slots=files:ext:8",
            "--columns=sha,ext=ext(files.filename),added=files.additions",
            "--json=files",
            "--zip=names:values",
            "--group-max=4",
            "--group=sha",
            "--tz=utc",
            "--window=30d",
            "--lookback=7d",
            "--until=2026-12-01",
            "--since=all",
            "--records=$.items",
            "--date=commit.committer.date",
            "--auth=github",
        ])
        .unwrap();
        let d = r.detail.clone().unwrap();
        assert_eq!(d.request.op.as_deref(), Some("repos/get-commit"));
        assert_eq!(d.ttl, Ttl::Seconds(86_400));
        assert_eq!(d.paging, Paging::LinkHeader);
        assert_eq!(d.concat, Some(JsonPath("files".into())));
        assert_eq!(
            r.detail_rate,
            Some(Rate {
                requests: 80,
                per_seconds: 60
            })
        );
        assert_eq!(d.records, Some(JsonPath("$.data".into())));
        assert_eq!(d.request.method.as_deref(), Some("GET"));
        assert_eq!(d.request.headers.len(), 1);
        assert_eq!(r.spec.as_deref(), Some("https://example.test/api.json"));
        assert_eq!(
            r.shape.slots,
            Some(Slots {
                list: JsonPath("files".into()),
                key: "ext".into(),
                count: 8
            })
        );
        assert_eq!(r.shape.group_max, Some(4));
        assert_eq!(r.shape.json, vec![JsonPath("files".into())]);
        assert_eq!(
            r.shape.zip,
            Some((JsonPath("names".into()), JsonPath("values".into())))
        );
        assert_eq!(r.tz.as_deref(), Some("utc"));
        assert_eq!(r.window_days, Some(30));
        assert_eq!(r.lookback_days, 7);
        assert_eq!(r.since, Since::All);
        assert_eq!(r.auth, Some(ProfileName("github".into())));
    }
}
