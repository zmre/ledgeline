//! `--since=latest` against made-up hledger state files in a temp folder.

use std::path::Path;

use chrono::NaiveDate;
use ledgeline_fetcher::config::Since;
use ledgeline_fetcher::since::{self, resolve};

fn d(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("date")
}

fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| {
            let e = e.expect("entry");
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).expect("read"),
            )
        })
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn latest_takes_the_max_date_and_applies_lookback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rules = dir.path().join("gh.rules");
    std::fs::write(
        dir.path().join(".latest.gh.rules"),
        "2026-03-01\n2026-03-04\n2026-03-04\n\n",
    )
    .expect("write");
    let before = listing(dir.path());

    let r = resolve(&Since::Latest, Some(&rules), dir.path(), 0)
        .await
        .expect("resolve");
    assert_eq!(r.start, Some(d("2026-03-04")));
    assert!(r.warnings.is_empty());

    let r = resolve(&Since::Latest, Some(&rules), dir.path(), 7)
        .await
        .expect("resolve");
    assert_eq!(r.start, Some(d("2026-02-25")));

    assert_eq!(listing(dir.path()), before, "never writes hledger's files");
}

#[tokio::test]
async fn seen_is_preferred_and_bad_lines_are_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rules = dir.path().join("gh.rules");
    std::fs::write(dir.path().join(".latest.gh.rules"), "2026-05-01\n").expect("write");
    std::fs::write(
        dir.path().join(".seen.gh.rules"),
        "2026-03-02 abc123 commit\nnot a date line\n2026-04-10 #00ff00ff00ff00ff\n2026-04-11\n",
    )
    .expect("write");
    let r = resolve(&Since::Latest, Some(&rules), dir.path(), 1)
        .await
        .expect("resolve");
    assert_eq!(r.start, Some(d("2026-04-09")));
    assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
    assert!(r.warnings[0].contains(".seen.gh.rules:2"));
}

#[tokio::test]
async fn an_empty_seen_falls_back_to_latest() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rules = dir.path().join("gh.rules");
    std::fs::write(dir.path().join(".seen.gh.rules"), "").expect("write");
    std::fs::write(dir.path().join(".latest.gh.rules"), "2026-01-15\n").expect("write");
    let r = resolve(&Since::Latest, Some(&rules), dir.path(), 0)
        .await
        .expect("resolve");
    assert_eq!(r.start, Some(d("2026-01-15")));
}

#[tokio::test]
async fn nothing_found_means_everything() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rules = dir.path().join("gh.rules");
    let r = resolve(&Since::Latest, Some(&rules), dir.path(), 7)
        .await
        .expect("resolve");
    assert_eq!(r.start, None);
    let r = resolve(&Since::Latest, None, dir.path(), 7)
        .await
        .expect("resolve");
    assert_eq!(r.start, None);
    assert_eq!(r.warnings.len(), 1);
}

#[tokio::test]
async fn latest_of_another_rules_file_resolves_relative_to_base() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("import")).expect("mkdir");
    std::fs::write(dir.path().join("import/.latest.bank.rules"), "2026-02-02\n").expect("write");
    let since = Since::LatestOf("import/bank.rules".into());
    let r = resolve(&since, None, dir.path(), 2).await.expect("resolve");
    assert_eq!(r.start, Some(d("2026-01-31")));
}

#[tokio::test]
async fn explicit_dates_and_all() {
    let dir = tempfile::tempdir().expect("tempdir");
    let r = resolve(&Since::Date(d("2026-06-01")), None, dir.path(), 7)
        .await
        .expect("resolve");
    assert_eq!(
        r.start,
        Some(d("2026-06-01")),
        "lookback only moves found progress"
    );
    let r = resolve(&Since::All, None, dir.path(), 7)
        .await
        .expect("resolve");
    assert_eq!(r.start, None);
}

#[test]
fn args_file_maps_to_rules_file() {
    assert_eq!(
        since::rules_file_for(Path::new("dir/github-commits.largs")),
        Path::new("dir/github-commits.rules")
    );
    // Any extension still pairs, for recipes written before `.largs`.
    assert_eq!(
        since::rules_file_for(Path::new("dir/github-commits.args")),
        Path::new("dir/github-commits.rules")
    );
}
