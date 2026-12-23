//! Releases and their asset downloads: a marker per published release, and
//! per sync the downloads each asset gained since the journal last recorded
//! it. GitHub keeps only a running total per asset, so the journal's own sums
//! (`asset:ID` posting tags) are the baseline. All pure, tested below.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

use crate::github::{Asset, Release};
use crate::model::{Entry, Post, Rank, Unit};
use crate::render::login_slug;
use crate::sync::local_date;

const SEPARATORS: [char; 3] = ['-', '_', '.'];

/// `name` without the first `needle` that stands alone (start or a
/// separator before it, end or a separator after it), taking the separator
/// before it along. `None` when there is no such occurrence.
fn without(name: &str, needle: &str) -> Option<String> {
    if needle.is_empty() {
        return None;
    }
    name.match_indices(needle).find_map(|(i, _)| {
        let end = i + needle.len();
        let before = name[..i].chars().next_back();
        let after = name[end..].chars().next();
        let bounded = |c: Option<char>| c.is_none_or(|c| SEPARATORS.contains(&c));
        (bounded(before) && bounded(after)).then(|| {
            let start = before.map_or(i, |c| i - c.len_utf8());
            format!("{}{}", &name[..start], &name[end..])
        })
    })
}

/// A run of separators becomes its last (`x-.zip` → `x.zip`), and none
/// lead or trail.
fn collapse_separators(s: &str) -> String {
    s.chars()
        .fold(String::new(), |mut out, c| {
            if SEPARATORS.contains(&c)
                && out
                    .chars()
                    .next_back()
                    .is_some_and(|p| SEPARATORS.contains(&p))
            {
                out.pop();
            }
            out.push(c);
            out
        })
        .trim_matches(SEPARATORS)
        .to_string()
}

/// An account segment from an asset name: hledger ends an account at `:`
/// (a subaccount), `;` (a comment), `()`/`[]` (virtual postings) and two
/// spaces, so brackets go, and `:`, `;` and whitespace runs become `-`.
fn segment(s: &str) -> String {
    let mapped: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .filter(|c| !matches!(c, '(' | ')' | '[' | ']'))
        .map(|c| if matches!(c, ':' | ';') { '-' } else { c })
        .collect();
    collapse_separators(&mapped)
}

/// The asset name with the release's version taken out, so one account
/// follows an asset across versions: `Ledgeline-0.5.0-arm64.dmg` →
/// `Ledgeline-arm64.dmg`. The tag is tried before the bare version (so
/// `app-v1.2.zip` loses `-v1.2`, not `1.2`).
pub fn slot(name: &str, tag: &str) -> String {
    let name = segment(name);
    let version = tag.strip_prefix('v').unwrap_or(tag);
    [tag, version]
        .iter()
        .find_map(|needle| without(&name, needle))
        .map(|s| collapse_separators(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
}

/// The OS an asset is for, from its name: the first family whose words or
/// extensions match (Rust target triples land right: `apple-darwin`,
/// `pc-windows-msvc`, `unknown-linux-gnu`).
pub fn os_of(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let families: [(&str, &[&str], &[&str]); 3] = [
        ("windows", &["windows", "win32", "win64"], &[".msi", ".exe"]),
        (
            "macos",
            &["macos", "darwin", "apple", "osx"],
            &[".dmg", ".pkg"],
        ),
        ("linux", &["linux"], &[".appimage", ".deb", ".rpm"]),
    ];
    families
        .iter()
        .find(|(_, words, exts)| {
            words.iter().any(|w| lower.contains(w)) || exts.iter().any(|e| lower.ends_with(e))
        })
        .map_or("other", |(os, _, _)| os)
}

/// Checksums and signatures: downloaded by verifiers and mirrors, not users,
/// so they stay out of the `downloads` totals.
pub fn is_checksum(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["sha256", "sha512", "checksum"]
        .iter()
        .any(|w| lower.contains(w))
        || [".sig", ".asc", ".minisig", ".sha256", ".sha512"]
            .iter()
            .any(|e| lower.ends_with(e))
}

/// The account an asset's downloads post to, relative to the repo prefix:
/// `downloads:OS:SLOT`, or `checksums:SLOT`.
pub fn asset_account(asset: &Asset, tag: &str) -> String {
    let slot = slot(&asset.name, tag);
    if is_checksum(&asset.name) {
        format!("checksums:{slot}")
    } else {
        format!("downloads:{}:{slot}", os_of(&asset.name))
    }
}

/// A marker for each published release not yet recorded, dated when it was
/// published, by whoever published it.
pub fn release_entries<Tz: TimeZone>(
    releases: &[Release],
    recorded: &HashSet<String>,
    tz: &Tz,
) -> Vec<Entry> {
    releases
        .iter()
        .filter(|r| !recorded.contains(&r.tag))
        .map(|r| {
            let login = login_slug(&r.author);
            let tags = [("release", r.tag.as_str()), ("event", "released")]
                .into_iter()
                .chain(r.prerelease.then_some(("prerelease", "")))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            Entry {
                date: local_date(r.published, tz),
                ts: r.published.timestamp(),
                rank: Rank::Release,
                payee: login,
                note: format!("Released {}", r.tag),
                tags,
                posts: vec![Post::flow("releases", 1, Unit::Release)],
            }
        })
        .collect()
}

/// The newest published non-prerelease, by publish time: what a person
/// downloading today takes.
fn latest_stable(releases: &[Release]) -> Option<&Release> {
    releases
        .iter()
        .filter(|r| !r.prerelease)
        .max_by_key(|r| r.published)
}

/// One entry per release whose assets gained downloads since the journal's
/// sums, dated `now` (GitHub keeps no history, so the gain is the sync's).
/// Two bot heuristics ride along as tags: `baseline` on a release's first
/// downloads entry (it holds everything to date), and `superseded` on a
/// release published before the latest stable one (people take the latest,
/// crawlers walk old versions). A re-uploaded asset has a new id, so it
/// starts from zero; a total that went down posts nothing.
pub fn download_entries<Tz: TimeZone>(
    releases: &[Release],
    recorded: &HashMap<u64, i64>,
    last_recorded: &HashMap<String, NaiveDate>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Vec<Entry> {
    let latest = latest_stable(releases);
    let mut ordered: Vec<&Release> = releases.iter().collect();
    ordered.sort_by_key(|r| r.published);
    ordered
        .into_iter()
        .filter_map(|r| {
            let posts: Vec<Post> = r
                .assets
                .iter()
                .filter_map(|a| {
                    let gained = a.downloads - recorded.get(&a.id).copied().unwrap_or(0);
                    (gained > 0).then(|| {
                        Post::flow(asset_account(a, &r.tag), gained, Unit::Download)
                            .tagged("asset", &a.id.to_string())
                    })
                })
                .collect();
            if posts.is_empty() {
                return None;
            }
            let last = last_recorded.get(&r.tag);
            let superseded = latest.is_some_and(|l| r.published < l.published);
            let tags = [("release", r.tag.as_str()), ("event", "downloads")]
                .into_iter()
                .chain(last.is_none().then_some(("baseline", "")))
                .chain(superseded.then_some(("superseded", "")))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let note = match last {
                Some(day) => format!("Downloads of {} since {}", r.tag, day.format("%Y-%m-%d")),
                None => format!("Downloads of {} to date", r.tag),
            };
            Some(Entry {
                date: local_date(now, tz),
                ts: now.timestamp(),
                rank: Rank::Downloads,
                payee: "github".into(),
                note,
                tags,
                posts,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::parse_time;
    use crate::model::sort_entries;
    use crate::render::{batch, commodity_declarations};
    use crate::state::State;

    const P: &str = "github:o:r";

    fn t(s: &str) -> DateTime<Utc> {
        parse_time(s).unwrap()
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn asset(id: u64, name: &str, downloads: i64) -> Asset {
        Asset {
            id,
            name: name.into(),
            downloads,
        }
    }

    fn release(tag: &str, published: &str, assets: Vec<Asset>) -> Release {
        Release {
            tag: tag.into(),
            prerelease: false,
            published: t(published),
            author: "github-actions[bot]".into(),
            assets,
        }
    }

    fn has(e: &Entry, key: &str) -> bool {
        e.tags.iter().any(|(k, _)| k == key)
    }

    #[test]
    fn slots_drop_the_version() {
        let cases = [
            ("Ledgeline-0.5.0-arm64.dmg", "v0.5.0", "Ledgeline-arm64.dmg"),
            (
                "Ledgeline-0.5.0-windows-x64-portable.zip",
                "v0.5.0",
                "Ledgeline-windows-x64-portable.zip",
            ),
            (
                "LedgelineInvoicer-0.5.0-windows-arm64.msi",
                "v0.5.0",
                "LedgelineInvoicer-windows-arm64.msi",
            ),
            ("SHA256SUMS.txt", "v0.5.0", "SHA256SUMS.txt"),
            (
                "tool-v1.2.3-aarch64-apple-darwin.tar.gz",
                "v1.2.3",
                "tool-aarch64-apple-darwin.tar.gz",
            ),
            ("tool_1.2.3_amd64.deb", "v1.2.3", "tool_amd64.deb"),
            ("tool.1.2.3.zip", "1.2.3", "tool.zip"),
            ("1.2.3-tool.zip", "v1.2.3", "tool.zip"),
            // Only a version standing alone is taken out.
            ("tool-10.zip", "v1", "tool-10.zip"),
            ("tool-1.zip", "v1", "tool.zip"),
            // Account-breaking characters and space runs become `-`.
            ("My App (x64) 1.0.zip", "v1.0", "My-App-x64.zip"),
            ("a:b;c[d].zip", "v9", "a-b-cd.zip"),
            ("odd [beta].zip", "v9", "odd-beta.zip"),
            // Nothing but the version: keep the name.
            ("v2.0", "v2.0", "v2.0"),
        ];
        for (name, tag, want) in cases {
            assert_eq!(slot(name, tag), want, "{name} @ {tag}");
        }
    }

    #[test]
    fn operating_systems() {
        let cases = [
            ("Ledgeline-0.5.0-arm64.dmg", "macos"),
            ("Ledgeline-0.5.0-windows-x64-portable.zip", "windows"),
            ("Ledgeline-0.5.0-windows-arm64.msi", "windows"),
            ("LedgelineInvoicer-0.5.0-arm64.dmg", "macos"),
            ("tool-x86_64-pc-windows-msvc.zip", "windows"),
            ("tool-aarch64-apple-darwin.tar.gz", "macos"),
            ("tool-x86_64-apple-darwin.tar.gz", "macos"),
            ("tool-x86_64-unknown-linux-gnu.tar.gz", "linux"),
            ("tool-aarch64-unknown-linux-musl.tar.xz", "linux"),
            ("Tool.AppImage", "linux"),
            ("tool_amd64.deb", "linux"),
            ("tool.x86_64.rpm", "linux"),
            ("setup.exe", "windows"),
            ("tool-win64.zip", "windows"),
            ("Tool-macOS.zip", "macos"),
            ("tool.pkg", "macos"),
            ("source.tar.gz", "other"),
            ("SHA256SUMS.txt", "other"),
        ];
        for (name, want) in cases {
            assert_eq!(os_of(name), want, "{name}");
        }
    }

    #[test]
    fn checksums_and_signatures() {
        for name in [
            "SHA256SUMS.txt",
            "sha512sums",
            "checksums.txt",
            "Ledgeline-0.5.0-arm64.dmg.sig",
            "tool.tar.gz.asc",
            "tool.zip.minisig",
            "tool.zip.sha256",
            "tool.zip.SHA512",
        ] {
            assert!(is_checksum(name), "{name}");
        }
        for name in ["Ledgeline-0.5.0-arm64.dmg", "signal.zip", "ascii.tar.gz"] {
            assert!(!is_checksum(name), "{name}");
        }
        assert_eq!(
            asset_account(&asset(1, "SHA256SUMS.txt", 2), "v0.5.0"),
            "checksums:SHA256SUMS.txt"
        );
        assert_eq!(
            asset_account(&asset(1, "Ledgeline-0.5.0-windows-x64.msi", 2), "v0.5.0"),
            "downloads:windows:Ledgeline-windows-x64.msi"
        );
    }

    #[test]
    fn release_markers() {
        let mut rc = release("v0.6.0-rc1", "2026-12-10T05:00:00Z", vec![]);
        rc.prerelease = true;
        rc.author = "zmre".into();
        let releases = vec![release("v0.5.0", "2026-12-06T23:22:21Z", vec![]), rc];
        let recorded = HashSet::from(["v0.5.0".to_string()]);
        let e = release_entries(&releases, &recorded, &Utc);
        assert_eq!(e.len(), 1, "a recorded release is skipped");
        assert_eq!(e[0].date, d("2026-12-10"));
        assert_eq!(e[0].payee, "zmre");
        assert_eq!(e[0].note, "Released v0.6.0-rc1");
        assert_eq!(
            e[0].tags,
            vec![
                ("release".to_string(), "v0.6.0-rc1".to_string()),
                ("event".to_string(), "released".to_string()),
                ("prerelease".to_string(), String::new()),
            ]
        );
        assert_eq!(e[0].posts, vec![Post::flow("releases", 1, Unit::Release)]);

        let all = release_entries(&releases, &HashSet::new(), &Utc);
        assert_eq!(all[0].payee, "github-actions", "a bot's [bot] is dropped");
        assert!(!has(&all[0], "prerelease"));
        // Dated in local time.
        let west = chrono::FixedOffset::west_opt(8 * 3600).unwrap();
        assert_eq!(
            release_entries(&releases, &HashSet::new(), &west)[0].date,
            d("2026-12-06")
        );
    }

    #[test]
    fn downloads_first_then_deltas() {
        let now = t("2026-12-22T15:00:00Z");
        let old = release(
            "v0.4.1",
            "2026-12-03T05:22:33Z",
            vec![asset(10, "Ledgeline-0.4.1-arm64.dmg", 9)],
        );
        let new = release(
            "v0.5.0",
            "2026-12-06T23:22:21Z",
            vec![
                asset(20, "Ledgeline-0.5.0-arm64.dmg", 11),
                asset(21, "SHA256SUMS.txt", 2),
                asset(22, "Ledgeline-0.5.0-windows-x64.msi", 0),
            ],
        );
        let releases = vec![new.clone(), old.clone()];

        // First run: everything to date, a baseline, oldest release first.
        let first = download_entries(&releases, &HashMap::new(), &HashMap::new(), now, &Utc);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].note, "Downloads of v0.4.1 to date");
        assert!(has(&first[0], "baseline") && has(&first[0], "superseded"));
        assert!(has(&first[1], "baseline") && !has(&first[1], "superseded"));
        assert_eq!(first[1].date, d("2026-12-22"));
        assert_eq!(first[1].payee, "github");
        assert_eq!(first[1].rank, Rank::Downloads);
        assert_eq!(
            first[1].posts,
            vec![
                Post::flow("downloads:macos:Ledgeline-arm64.dmg", 11, Unit::Download)
                    .tagged("asset", "20"),
                Post::flow("checksums:SHA256SUMS.txt", 2, Unit::Download).tagged("asset", "21"),
            ],
            "an asset with no downloads posts nothing"
        );

        // Later: only the gain, `since` the last recorded day, no baseline.
        let recorded = HashMap::from([(10, 9), (20, 11), (21, 2)]);
        let last = HashMap::from([
            ("v0.4.1".to_string(), d("2026-12-13")),
            ("v0.5.0".to_string(), d("2026-12-13")),
        ]);
        let mut moved = new.clone();
        moved.assets[0].downloads = 14;
        moved.assets[2].downloads = 1;
        let later = download_entries(&[moved, old.clone()], &recorded, &last, now, &Utc);
        assert_eq!(later.len(), 1, "an unchanged release posts nothing");
        assert_eq!(later[0].note, "Downloads of v0.5.0 since 2026-12-13");
        assert!(!has(&later[0], "baseline") && !has(&later[0], "superseded"));
        let gains: Vec<(&str, i64)> = later[0]
            .posts
            .iter()
            .map(|p| (p.account.as_str(), p.qty))
            .collect();
        assert_eq!(
            gains,
            vec![
                ("downloads:macos:Ledgeline-arm64.dmg", 3),
                ("downloads:windows:Ledgeline-windows-x64.msi", 1),
            ]
        );

        // Unchanged: nothing at all.
        assert!(download_entries(&releases, &recorded, &last, now, &Utc).is_empty());

        // A re-uploaded asset (new id) starts from zero; a total that went
        // down never posts a negative.
        let mut reuploaded = new.clone();
        reuploaded.assets = vec![
            asset(30, "Ledgeline-0.5.0-arm64.dmg", 2),
            asset(21, "SHA256SUMS.txt", 1),
        ];
        let e = download_entries(&[reuploaded], &recorded, &last, now, &Utc);
        assert_eq!(e.len(), 1);
        assert_eq!(
            e[0].posts,
            vec![
                Post::flow("downloads:macos:Ledgeline-arm64.dmg", 2, Unit::Download)
                    .tagged("asset", "30")
            ]
        );
    }

    #[test]
    fn superseded_follows_the_latest_stable() {
        let now = t("2026-12-22T15:00:00Z");
        let a = |id| vec![asset(id, "x.dmg", 1)];
        let stable = release("v1.0.0", "2026-12-01T00:00:00Z", a(1));
        let older = release("v0.9.0", "2026-11-01T00:00:00Z", a(2));
        let mut old_rc = release("v1.0.0-rc1", "2026-11-20T00:00:00Z", a(3));
        old_rc.prerelease = true;
        let mut next_rc = release("v1.1.0-rc1", "2026-12-10T00:00:00Z", a(4));
        next_rc.prerelease = true;
        let e = download_entries(
            &[stable, older, old_rc, next_rc.clone()],
            &HashMap::new(),
            &HashMap::new(),
            now,
            &Utc,
        );
        let superseded: Vec<(&str, bool)> = e
            .iter()
            .map(|e| (e.tags[0].1.as_str(), has(e, "superseded")))
            .collect();
        assert_eq!(
            superseded,
            vec![
                ("v0.9.0", true),
                ("v1.0.0-rc1", true),
                ("v1.0.0", false),
                // Newer than the latest stable: a tester's download, not a
                // crawler's.
                ("v1.1.0-rc1", false),
            ]
        );
        // Only prereleases: none is superseded.
        let only = download_entries(&[next_rc], &HashMap::new(), &HashMap::new(), now, &Utc);
        assert!(!has(&only[0], "superseded"));
    }

    /// Render releases and downloads onto a journal that predates both
    /// units, parse it back, and diff again: nothing new.
    #[test]
    fn idempotent_round_trip() {
        let now = t("2026-12-22T15:00:00Z");
        let releases = vec![
            release(
                "v0.5.0",
                "2026-12-06T23:22:21Z",
                vec![
                    asset(842989670, "Ledgeline-0.5.0-arm64.dmg", 11),
                    asset(842989815, "SHA256SUMS.txt", 2),
                ],
            ),
            release(
                "v0.4.1",
                "2026-12-03T05:22:33Z",
                vec![asset(825669509, "Ledgeline-0.4.1-arm64.dmg", 9)],
            ),
        ];
        let diff = |s: &State| {
            let mut e = release_entries(&releases, &s.releases, &Utc);
            e.extend(download_entries(
                &releases,
                &s.asset_downloads,
                &s.release_downloads,
                now,
                &Utc,
            ));
            sort_entries(&mut e);
            e
        };
        // An older journal: the original commodities only.
        let head = "commodity 1. issue\ncommodity 1. star\n";
        let s0 = State::parse(head, "rt.journal", P).unwrap();
        let first = diff(&s0);
        assert_eq!(first.len(), 2 + 2);
        let text = format!(
            "{head}\n{}\n{}",
            commodity_declarations(&first, &s0.declared_commodities),
            batch(P, &first, &s0.declared, &s0.accounts)
        );
        assert!(text.contains("commodity 1. release\ncommodity 1. download\n"));
        assert!(
            text.contains(
                "    (github:o:r:downloads:macos:Ledgeline-arm64.dmg)  11 download  ; asset:842989670\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("    (github:o:r:checksums:SHA256SUMS.txt)              2 download  ; asset:842989815\n"),
            "{text}"
        );
        assert!(text.contains("; release:v0.5.0, event:downloads, baseline:\n"));
        assert!(text.contains("; release:v0.4.1, event:downloads, baseline:, superseded:\n"));

        let s1 = State::parse(&text, "rt.journal", P).unwrap();
        assert_eq!(s1.asset_downloads.get(&842989670), Some(&11));
        assert_eq!(s1.release_downloads.get("v0.5.0"), Some(&d("2026-12-22")));
        assert!(s1.releases.contains("v0.4.1"));
        assert!(s1.declared_commodities.contains("download"));
        assert!(
            s1.accounts.keys().all(|a| s1.declared.contains(a)),
            "{text}"
        );
        assert_eq!(diff(&s1), Vec::<Entry>::new());
        assert_eq!(commodity_declarations(&first, &s1.declared_commodities), "");
    }
}
