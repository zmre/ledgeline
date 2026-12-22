//! crates.io downloads: which crates the tree publishes (its `Cargo.toml`
//! files), crates.io's per-day counts for each, and the days not yet
//! recorded. The client shells out to `curl`, like the rest of the tool
//! shells out to `git` and `gh`; everything else is pure and tested below.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::{Days, NaiveDate};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::model::{Entry, Post, Rank, Unit};
use crate::render::account_segment;
use crate::state::parse_date;

/// crates.io's counts for a day keep arriving for a while; a day is
/// recorded once it is this many days behind today (UTC).
pub const LAG_DAYS: u64 = 2;

/// How far back crates.io's per-day series reaches.
const WINDOW_DAYS: u64 = 90;

const API: &str = "https://crates.io/api/v1/crates";

/// crates.io's crawler policy: say who you are, at most one request a second.
const USER_AGENT: &str = concat!("ledgeline-repo-journal/", env!("CARGO_PKG_VERSION"));
const REQUEST_GAP: Duration = Duration::from_secs(1);

/// What crates.io says about a crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrateInfo {
    pub name: String,
    /// All-time downloads.
    pub downloads: i64,
    pub repository: Option<String>,
    /// Version id → version number.
    pub versions: HashMap<u64, String>,
}

/// One day's downloads of one version. `version` is `None` for crates.io's
/// `extra_downloads`: every version outside the five newest, as one series.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayCount {
    pub date: NaiveDate,
    pub version: Option<u64>,
    pub downloads: i64,
}

// -------------------------------------------------------------- discovery --

/// A tree path that is a crate manifest (or the workspace root's).
pub fn is_manifest(path: &str) -> bool {
    path == "Cargo.toml" || path.ends_with("/Cargo.toml")
}

/// Whether a `publish` value allows crates.io: absent or `true`, or a
/// non-empty registry list. `publish.workspace = true` reads the root's
/// `[workspace.package] publish` instead.
fn publishes(value: Option<&toml::Value>, workspace: Option<&toml::Value>) -> bool {
    match value {
        None => true,
        Some(toml::Value::Boolean(b)) => *b,
        Some(toml::Value::Array(registries)) => !registries.is_empty(),
        Some(toml::Value::Table(t))
            if t.get("workspace").and_then(toml::Value::as_bool) == Some(true) =>
        {
            publishes(workspace, None)
        }
        Some(_) => true,
    }
}

/// The crates the tree's manifests (`(path, text)`) would publish, sorted
/// and deduplicated. A manifest that doesn't parse, or has no `[package]`
/// name (a virtual workspace root), names nothing.
pub fn publishable(manifests: &[(String, String)]) -> Vec<String> {
    let parsed: Vec<(&str, toml::Table)> = manifests
        .iter()
        .filter_map(|(path, text)| Some((path.as_str(), text.parse::<toml::Table>().ok()?)))
        .collect();
    let workspace_publish = parsed
        .iter()
        .find(|(path, _)| *path == "Cargo.toml")
        .and_then(|(_, t)| t.get("workspace")?.get("package")?.get("publish"));
    let mut names: Vec<String> = parsed
        .iter()
        .filter_map(|(_, t)| {
            let package = t.get("package")?;
            let name = package.get("name")?.as_str()?;
            publishes(package.get("publish"), workspace_publish).then(|| name.to_string())
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A repository URL reduced to `host/owner/repo`: lowercase, without its
/// scheme, `www.`, `.git`, or anything after the repo (a monorepo crate's
/// `…/tree/main/crates/x`).
pub fn normalize_repository(url: &str) -> String {
    let lower = url.trim().to_lowercase();
    let rest = lower.split_once("://").map_or(lower.as_str(), |(_, r)| r);
    rest.strip_prefix("www.")
        .unwrap_or(rest)
        .split('/')
        .filter(|s| !s.is_empty())
        .take(3)
        .map(|s| s.strip_suffix(".git").unwrap_or(s))
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether crates.io's `repository` is `github.com/OWNER/REPO`.
pub fn is_this_repository(repository: Option<&str>, owner_repo: &str) -> bool {
    repository.is_some_and(|r| {
        normalize_repository(r) == normalize_repository(&format!("github.com/{owner_repo}"))
    })
}

// ------------------------------------------------------------------ JSON --

/// `/crates/NAME`.
pub fn parse_crate(json: &Value) -> Result<CrateInfo> {
    let krate = &json["crate"];
    Ok(CrateInfo {
        name: krate["name"]
            .as_str()
            .ok_or_else(|| Error::new("crates.io answered without a crate name"))?
            .to_string(),
        downloads: krate["downloads"].as_i64().unwrap_or(0),
        repository: krate["repository"].as_str().map(String::from),
        versions: json["versions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|v| Some((v["id"].as_u64()?, v["num"].as_str()?.to_string())))
            .collect(),
    })
}

fn day_count(v: &Value, version: Option<u64>) -> Result<DayCount> {
    let date = v["date"].as_str().unwrap_or_default();
    Ok(DayCount {
        date: parse_date(date)
            .ok_or_else(|| Error::new(format!("bad date from crates.io: {date:?}")))?,
        version,
        downloads: v["downloads"].as_i64().unwrap_or(0),
    })
}

/// `/crates/NAME/downloads`: `version_downloads` (the five newest versions,
/// by version id) then `meta.extra_downloads` (the rest, as one series).
pub fn parse_downloads(json: &Value) -> Result<Vec<DayCount>> {
    let rows = |v: &Value| v.as_array().map(Vec::as_slice).unwrap_or_default().to_vec();
    rows(&json["version_downloads"])
        .iter()
        .map(|v| day_count(v, v["version"].as_u64()))
        .chain(
            rows(&json["meta"]["extra_downloads"])
                .iter()
                .map(|v| day_count(v, None)),
        )
        .collect()
}

// ------------------------------------------------------------------ diff --

fn entry(
    info: &CrateInfo,
    date: NaiveDate,
    note: String,
    baseline: bool,
    posts: Vec<Post>,
) -> Entry {
    let tags = [("crate", info.name.as_str()), ("event", "crate-downloads")]
        .into_iter()
        .chain(baseline.then_some(("baseline", "")))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Entry {
        date,
        ts: date
            .and_hms_opt(0, 0, 0)
            .map_or(0, |t| t.and_utc().timestamp()),
        rank: Rank::Crates,
        payee: "crates.io".into(),
        note,
        tags,
        posts,
    }
}

/// Sorts a day's versions newest first (by id), `other` (`None`) last.
type VersionOrder = (bool, Reverse<Option<u64>>);

/// One entry per UTC day with downloads, at least [`LAG_DAYS`] old and not
/// yet in `recorded`, one posting per version (newest first, `other` last).
///
/// A `baseline` entry comes first, the day before the series begins, when
/// the series can't account for everything: on a crate's first sync
/// (`recorded` is `None`), and on a sync whose 90-day window starts after
/// the last recorded day (the days between fell out unrecorded). It holds
/// the all-time count less `recorded_total` (everything the journal holds
/// for the crate) less the series days not yet recorded (the recent ones
/// are recorded later), so the journal's total meets crates.io's. Only on
/// those syncs: between them a positive remainder is a late count for a
/// recorded day, and a lump for it would blur the daily numbers.
pub fn crate_entries(
    info: &CrateInfo,
    days: &[DayCount],
    recorded: Option<&HashSet<NaiveDate>>,
    recorded_total: i64,
    today_utc: NaiveDate,
) -> Vec<Entry> {
    let account = format!("crates:{}", account_segment(&info.name));
    let label = |version: Option<u64>| match version {
        Some(id) => info
            .versions
            .get(&id)
            .cloned()
            .unwrap_or_else(|| id.to_string()),
        None => "other".to_string(),
    };
    let window_start = today_utc.checked_sub_days(Days::new(WINDOW_DAYS - 1));
    let gap = recorded.is_none_or(|r| {
        r.iter()
            .max()
            .and_then(|last| last.checked_add_days(Days::new(1)))
            < window_start
    });
    let baseline = gap.then(|| {
        let unrecorded: i64 = days
            .iter()
            .filter(|d| recorded.is_none_or(|r| !r.contains(&d.date)))
            .map(|d| d.downloads)
            .sum();
        let before = info.downloads - recorded_total - unrecorded;
        let first = days.iter().map(|d| d.date).min().unwrap_or(today_utc);
        let start =
            first.checked_sub_days(Days::new(if days.is_empty() { WINDOW_DAYS } else { 1 }));
        start.filter(|_| before > 0).map(|date| {
            entry(
                info,
                date,
                format!(
                    "crates.io downloads of {} {}before {}",
                    info.name,
                    if recorded.is_some() { "missed " } else { "" },
                    first.format("%Y-%m-%d")
                ),
                true,
                vec![Post::flow(account.clone(), before, Unit::Download)],
            )
        })
    });
    let last_day = today_utc.checked_sub_days(Days::new(LAG_DAYS));
    let by_day: BTreeMap<NaiveDate, BTreeMap<VersionOrder, i64>> =
        days.iter().fold(BTreeMap::new(), |mut acc, d| {
            *acc.entry(d.date)
                .or_default()
                .entry((d.version.is_none(), Reverse(d.version)))
                .or_default() += d.downloads;
            acc
        });
    let daily = by_day
        .into_iter()
        .filter(|(date, _)| last_day.is_some_and(|last| *date <= last))
        .filter(|(date, _)| recorded.is_none_or(|r| !r.contains(date)))
        .filter_map(|(date, versions)| {
            let posts: Vec<Post> = versions
                .into_iter()
                .filter(|(_, n)| *n > 0)
                .map(|((_, Reverse(version)), n)| {
                    Post::flow(account.clone(), n, Unit::Download)
                        .tagged("version", &label(version))
                })
                .collect();
            (!posts.is_empty()).then(|| {
                entry(
                    info,
                    date,
                    format!("crates.io downloads of {}", info.name),
                    false,
                    posts,
                )
            })
        });
    baseline.flatten().into_iter().chain(daily).collect()
}

// ---------------------------------------------------------------- client --

/// A crate name as crates.io allows it, so it can go into a URL as is.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// curl's output with `-w '\n%{http_code}'`: the body, and the status on the
/// last line.
pub fn split_status(out: &str) -> Result<(&str, u16)> {
    out.rsplit_once('\n')
        .and_then(|(body, code)| Some((body, code.trim().parse().ok()?)))
        .ok_or_else(|| Error::new("curl gave no HTTP status"))
}

/// crates.io through `curl`, at most one request per [`REQUEST_GAP`].
#[derive(Default)]
pub struct CratesIo {
    last: Option<Instant>,
}

impl CratesIo {
    /// GET `API/path`: `Some(json)` on 200, `None` on 404.
    fn get(&mut self, path: &str) -> Result<Option<Value>> {
        if let Some(last) = self.last {
            std::thread::sleep(REQUEST_GAP.saturating_sub(last.elapsed()));
        }
        let url = format!("{API}/{path}");
        let out = Command::new("curl")
            .args([
                "-sS",
                "--proto",
                "=https",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
            ])
            .args(["-A", USER_AGENT, "-H", "Accept: application/json"])
            .args(["-w", "\n%{http_code}", &url])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| Error::new(format!("couldn't run curl: {e}")))?;
        self.last = Some(Instant::now());
        if !out.status.success() {
            return Err(Error::new(format!(
                "curl {url}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        match split_status(&text)? {
            (body, 200) => serde_json::from_str(body)
                .map(Some)
                .map_err(|e| Error::new(format!("bad JSON from crates.io: {e}"))),
            (_, 404) => Ok(None),
            (_, status) => Err(Error::new(format!("HTTP {status} for {url}"))),
        }
    }

    /// The crate, or `None` when crates.io has no crate by that name.
    pub fn krate(&mut self, name: &str) -> Result<Option<CrateInfo>> {
        if !valid_name(name) {
            return Err(Error::new(format!("not a crate name: {name:?}")));
        }
        self.get(name)?.as_ref().map(parse_crate).transpose()
    }

    pub fn downloads(&mut self, name: &str) -> Result<Vec<DayCount>> {
        Ok(match self.get(&format!("{name}/downloads"))? {
            Some(json) => parse_downloads(&json)?,
            None => Vec::new(),
        })
    }
}

/// One crate and its series, or `None` when crates.io has no such crate or
/// (with `check_repo`) its repository isn't this one: a same-named crate of
/// someone else's, skipped with a notice.
fn fetch_crate(
    client: &mut CratesIo,
    name: &str,
    check_repo: bool,
    owner_repo: &str,
) -> Result<Option<(CrateInfo, Vec<DayCount>)>> {
    let Some(info) = client.krate(name)? else {
        return Ok(None);
    };
    if check_repo && !is_this_repository(info.repository.as_deref(), owner_repo) {
        let theirs = info.repository.as_deref().unwrap_or("without a repository");
        eprintln!(
            "ledgeline-repo-journal: crates.io's {name} is {theirs}, \
             not github.com/{owner_repo}; skipping it"
        );
        return Ok(None);
    }
    let days = client.downloads(name)?;
    Ok(Some((info, days)))
}

/// Every crate's new entries; `check_repo` for crates found in the tree
/// rather than named. The first crates.io failure ends the crates with a
/// notice; the rest of the sync still writes.
pub fn sync_entries(
    names: &[String],
    check_repo: bool,
    owner_repo: &str,
    recorded: &HashMap<String, HashSet<NaiveDate>>,
    recorded_totals: &HashMap<String, i64>,
    today_utc: NaiveDate,
) -> Vec<Entry> {
    let mut client = CratesIo::default();
    let mut out = Vec::new();
    for name in names {
        match fetch_crate(&mut client, name, check_repo, owner_repo) {
            // Keyed by crates.io's own spelling, which the `crate:` tag
            // carries: it treats `-` and `_` as one name.
            Ok(Some((info, days))) => {
                let done = recorded.get(&info.name);
                let total = recorded_totals.get(&info.name).copied().unwrap_or(0);
                out.extend(crate_entries(&info, &days, done, total, today_utc));
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("ledgeline-repo-journal: crates.io: {e}; skipping crates");
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::sort_entries;
    use crate::render::{batch, commodity_declarations, header};
    use crate::state::State;
    use serde_json::json;

    const P: &str = "github:o:r";

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn m(path: &str, text: &str) -> (String, String) {
        (path.to_string(), text.to_string())
    }

    #[test]
    fn manifests_in_a_tree() {
        let paths = [
            "Cargo.toml",
            "Cargo.lock",
            "crates/a/Cargo.toml",
            "crates/a/src/main.rs",
            "docs/NotCargo.toml",
        ];
        let found: Vec<&str> = paths.into_iter().filter(|p| is_manifest(p)).collect();
        assert_eq!(found, vec!["Cargo.toml", "crates/a/Cargo.toml"]);
    }

    #[test]
    fn discovery_follows_publish() {
        let manifests = vec![
            m(
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/*\"]\n[workspace.package]\npublish = false\n",
            ),
            m("crates/plain/Cargo.toml", "[package]\nname = \"plain\"\n"),
            m(
                "crates/off/Cargo.toml",
                "[package]\nname = \"off\"\npublish = false\n",
            ),
            m(
                "crates/none/Cargo.toml",
                "[package]\nname = \"none\"\npublish = []\n",
            ),
            m(
                "crates/some/Cargo.toml",
                "[package]\nname = \"some\"\npublish = [\"crates-io\"]\n",
            ),
            m(
                "crates/inherits/Cargo.toml",
                "[package]\nname = \"inherits\"\npublish.workspace = true\n",
            ),
            m("crates/broken/Cargo.toml", "[package\nname = "),
            m("crates/dup/Cargo.toml", "[package]\nname = \"plain\"\n"),
        ];
        assert_eq!(publishable(&manifests), vec!["plain", "some"]);
        // A workspace that publishes (or doesn't say) passes inheritance on.
        let mut open = manifests.clone();
        open[0] = m(
            "Cargo.toml",
            "[workspace]\n[workspace.package]\nversion = \"1.0.0\"\n",
        );
        assert_eq!(publishable(&open), vec!["inherits", "plain", "some"]);
        // A root manifest that is a package too.
        let root = vec![m("Cargo.toml", "[package]\nname = \"root\"\n[workspace]\n")];
        assert_eq!(publishable(&root), vec!["root"]);
    }

    #[test]
    fn repositories() {
        for url in [
            "https://github.com/zmre/ledgeline",
            "https://github.com/zmre/ledgeline/",
            "https://github.com/zmre/ledgeline.git",
            "http://www.github.com/Zmre/Ledgeline.git/",
            "git+https://github.com/zmre/ledgeline",
            "github.com/zmre/ledgeline",
        ] {
            assert!(is_this_repository(Some(url), "zmre/ledgeline"), "{url}");
        }
        assert!(!is_this_repository(
            Some("https://github.com/someone/ledgeline"),
            "zmre/ledgeline"
        ));
        assert!(!is_this_repository(
            Some("https://gitlab.com/zmre/ledgeline"),
            "zmre/ledgeline"
        ));
        assert!(!is_this_repository(None, "zmre/ledgeline"));
        assert_eq!(
            normalize_repository("HTTPS://WWW.GitHub.com/a/b.git/"),
            "github.com/a/b"
        );
    }

    fn info() -> CrateInfo {
        parse_crate(&json!({
            "crate": {"name": "ledgeline-core", "downloads": 225,
                      "repository": "https://github.com/zmre/ledgeline"},
            "versions": [
                {"id": 4090902, "num": "0.5.0", "downloads": 33, "yanked": false},
                {"id": 4042084, "num": "0.4.1", "downloads": 27, "yanked": false}]
        }))
        .unwrap()
    }

    fn series() -> Vec<DayCount> {
        parse_downloads(&json!({
            "version_downloads": [
                {"version": 4042084, "downloads": 4, "date": "2026-12-18"},
                {"version": 4090902, "downloads": 1, "date": "2026-12-18"},
                {"version": 4090902, "downloads": 0, "date": "2026-12-19"},
                {"version": 4090902, "downloads": 2, "date": "2026-12-20"},
                {"version": 4090902, "downloads": 5, "date": "2026-12-22"}],
            "meta": {"extra_downloads": [
                {"date": "2026-09-24", "downloads": 1},
                {"date": "2026-12-18", "downloads": 3}]}
        }))
        .unwrap()
    }

    #[test]
    fn parses_crate_and_series() {
        let i = info();
        assert_eq!(i.name, "ledgeline-core");
        assert_eq!(i.downloads, 225);
        assert_eq!(i.versions.get(&4090902).map(String::as_str), Some("0.5.0"));
        let s = series();
        assert_eq!(s.len(), 7);
        assert_eq!(
            s[6],
            DayCount {
                date: d("2026-12-18"),
                version: None,
                downloads: 3
            }
        );
        assert!(parse_crate(&json!({"errors": [{"detail": "nope"}]})).is_err());
        assert!(parse_downloads(&json!({"version_downloads": [{"date": "soon"}]})).is_err());
        assert!(parse_downloads(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn first_sync_baseline_and_lagged_days() {
        let today = d("2026-12-22");
        let e = crate_entries(&info(), &series(), None, 0, today);
        // Baseline, 09-24, 12-18, 12-20; not 12-19 (zero) or 12-22 (too new).
        let dates: Vec<NaiveDate> = e.iter().map(|e| e.date).collect();
        assert_eq!(
            dates,
            vec![
                d("2026-09-23"),
                d("2026-09-24"),
                d("2026-12-18"),
                d("2026-12-20")
            ]
        );
        // 225 all-time less every day of the series, 12-22 included.
        assert_eq!(
            e[0].posts,
            vec![Post::flow(
                "crates:ledgeline-core",
                225 - 16,
                Unit::Download
            )]
        );
        assert_eq!(
            e[0].note,
            "crates.io downloads of ledgeline-core before 2026-09-24"
        );
        assert_eq!(
            e[0].tags,
            vec![
                ("crate".to_string(), "ledgeline-core".to_string()),
                ("event".to_string(), "crate-downloads".to_string()),
                ("baseline".to_string(), String::new()),
            ]
        );
        assert_eq!(e[0].payee, "crates.io");
        assert_eq!(
            e[1].posts[0].tags,
            vec![("version".to_string(), "other".to_string())]
        );
        // Newest version first, `other` last.
        let day: Vec<(String, i64)> = e[2]
            .posts
            .iter()
            .map(|p| (p.tags[0].1.clone(), p.qty))
            .collect();
        assert_eq!(
            day,
            vec![
                ("0.5.0".into(), 1),
                ("0.4.1".into(), 4),
                ("other".into(), 3)
            ]
        );
        assert_eq!(e[2].note, "crates.io downloads of ledgeline-core");
        assert!(e[2].tags.iter().all(|(k, _)| k != "baseline"));

        // All-time no more than the series: no baseline.
        let mut young = info();
        young.downloads = 16;
        assert_eq!(crate_entries(&young, &series(), None, 0, today).len(), 3);
        // Nothing in the window: the baseline sits before the window.
        let quiet = crate_entries(&info(), &[], None, 0, today);
        assert_eq!(quiet.len(), 1);
        assert_eq!(quiet[0].date, d("2026-09-23"));
        assert_eq!(quiet[0].posts[0].qty, 225);
    }

    #[test]
    fn later_syncs_record_each_day_once() {
        let recorded = HashSet::from([d("2026-09-24"), d("2026-12-18")]);
        // Two days on, 12-22 is old enough; 12-20 is new; no baseline.
        let e = crate_entries(&info(), &series(), Some(&recorded), 0, d("2026-12-24"));
        let dates: Vec<NaiveDate> = e.iter().map(|e| e.date).collect();
        assert_eq!(dates, vec![d("2026-12-20"), d("2026-12-22")]);
        // A version id crates.io didn't list keeps its id.
        let odd = vec![DayCount {
            date: d("2026-12-01"),
            version: Some(7),
            downloads: 2,
        }];
        let e = crate_entries(&info(), &odd, Some(&HashSet::new()), 223, d("2026-12-24"));
        assert_eq!(e[0].posts[0].tags[0].1, "7");
        // A crate with only a baseline recorded has no days yet.
        assert_eq!(
            crate_entries(
                &info(),
                &series(),
                Some(&HashSet::new()),
                225 - 16,
                d("2026-12-22")
            )
            .len(),
            3
        );
    }

    #[test]
    fn repository_subpaths_and_others() {
        assert!(is_this_repository(
            Some("https://github.com/zmre/ledgeline/tree/main/crates/foo"),
            "zmre/ledgeline"
        ));
        assert!(!is_this_repository(
            Some("https://github.com/zmre/ledgeline-other"),
            "zmre/ledgeline"
        ));
    }

    /// Syncs more than 90 days apart: the days that fell out of the window
    /// come back as one `baseline` lump, so the totals still meet.
    #[test]
    fn a_gap_longer_than_the_window_is_trued_up() {
        // Last recorded day 120 days back; the journal holds 150 of 225.
        let recorded = HashSet::from([d("2026-08-24")]);
        let e = crate_entries(&info(), &series(), Some(&recorded), 150, d("2026-12-22"));
        assert_eq!(e[0].posts[0].qty, 225 - 150 - 16);
        assert!(e[0].tags.contains(&("baseline".to_string(), String::new())));
        assert_eq!(
            e[0].note,
            "crates.io downloads of ledgeline-core missed before 2026-09-24"
        );
        // Recent syncs never lump, even with a remainder (a late count).
        let recent = HashSet::from([d("2026-12-18")]);
        let e = crate_entries(&info(), &series(), Some(&recent), 150, d("2026-12-22"));
        assert!(
            e.iter()
                .all(|e| !e.tags.iter().any(|(k, _)| k == "baseline"))
        );
    }

    #[test]
    fn curl_status() {
        assert_eq!(split_status("{\"a\":1}\n200").unwrap(), ("{\"a\":1}", 200));
        assert_eq!(split_status("\n404").unwrap(), ("", 404));
        assert!(split_status("no status").is_err());
        assert!(valid_name("ledgeline-core") && valid_name("serde_json"));
        assert!(!valid_name("../etc") && !valid_name("a b") && !valid_name(""));
    }

    /// Render, parse back with State, and diff again: nothing new, and the
    /// journal's total meets crates.io's all-time count once the recent days
    /// are recorded.
    #[test]
    fn idempotent_round_trip() {
        let today = d("2026-12-22");
        let diff = |s: &State, today| {
            let mut e = crate_entries(
                &info(),
                &series(),
                s.crate_days.get("ledgeline-core"),
                s.crate_downloads
                    .get("ledgeline-core")
                    .copied()
                    .unwrap_or(0),
                today,
            );
            sort_entries(&mut e);
            e
        };
        let head = header("o/r", P);
        let s0 = State::parse(&head, "rt.journal", P).unwrap();
        let first = diff(&s0, today);
        assert_eq!(commodity_declarations(&first, &s0.declared_commodities), "");
        let text = format!("{head}\n{}", batch(P, &first, &s0.declared, &s0.accounts));
        assert!(
            text.contains("    (github:o:r:crates:ledgeline-core)  1 download  ; version:0.5.0\n"),
            "{text}"
        );
        assert!(text.contains("2026-09-23 crates.io | crates.io downloads of ledgeline-core before 2026-09-24  ; crate:ledgeline-core, event:crate-downloads, baseline:\n"), "{text}");
        let s1 = State::parse(&text, "rt.journal", P).unwrap();
        assert!(
            s1.accounts.keys().all(|a| s1.declared.contains(a)),
            "{text}"
        );
        assert_eq!(diff(&s1, today), Vec::<Entry>::new());

        // Two days later the last day lands, and the totals meet.
        let later = diff(&s1, d("2026-12-24"));
        assert_eq!(later.len(), 1);
        let text = format!("{text}\n{}", batch(P, &later, &s1.declared, &s1.accounts));
        let s2 = State::parse(&text, "rt.journal", P).unwrap();
        assert_eq!(s2.balance("github:o:r:crates:ledgeline-core"), 225);
        assert_eq!(diff(&s2, d("2026-12-24")), Vec::<Entry>::new());
    }
}
