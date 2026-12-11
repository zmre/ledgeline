//! The GitHub commit case: a record shaped like
//! `GET /repos/{owner}/{repo}/commits/{sha}` turned into per-extension rows
//! (`--group` with `--slots`) and into one row (`--slots`), then written as
//! CSV. Made-up data.

use ledgeline_fetcher::Recipe;
use ledgeline_fetcher::csv_out;
use ledgeline_fetcher::shape::{self, Row};
use serde_json::{Value, json};

const COLUMNS: &str = "--columns=date,sha,user=author.login,ext=ext(files.filename),\
added=files.additions,removed=files.deletions,net=sub(files.additions,files.deletions)";

fn commit(sha: &str, date: &str, files: Value) -> Value {
    json!({
        "sha": sha,
        "node_id": "C_x",
        "commit": {
            "author": {"name": "Ann Example", "email": "ann@example.test", "date": date},
            "committer": {"name": "Ann Example", "email": "ann@example.test", "date": date},
            "message": "bump things",
            "comment_count": 0
        },
        "author": {"login": "ann-example", "id": 1, "type": "User"},
        "committer": {"login": "ann-example", "id": 1, "type": "User"},
        "parents": [{"sha": "p1", "url": "https://api.github.test/p1"}],
        "stats": {"total": 26, "additions": 13, "deletions": 13},
        "files": files
    })
}

fn sample() -> Value {
    commit(
        "fbe5a8",
        "2026-12-07T18:04:00Z",
        json!([
            {"sha": "f1", "filename": "flake.lock", "status": "modified",
             "additions": 9, "deletions": 9, "changes": 18},
            {"sha": "f2", "filename": "flake.nix", "status": "modified",
             "additions": 2, "deletions": 2, "changes": 4},
            {"sha": "f3", "filename": "nix/pkgs.nix", "status": "modified",
             "additions": 1, "deletions": 0, "changes": 1},
            {"sha": "f4", "filename": "src/Main.RS", "status": "added",
             "additions": 1, "deletions": 0, "changes": 1},
            {"sha": "f5", "filename": ".gitignore", "status": "modified",
             "additions": 0, "deletions": 2, "changes": 2},
            {"sha": "f6", "filename": "README", "status": "modified",
             "additions": 0, "deletions": 0, "changes": 0}
        ]),
    )
}

fn recipe(extra: &[&str]) -> Recipe {
    let args: Vec<String> = ["--url=https://api.github.test/x", COLUMNS]
        .iter()
        .chain(extra)
        .map(|s| s.to_string())
        .collect();
    Recipe::from_args(&args, &std::env::temp_dir()).unwrap()
}

fn extras(date: &str, sha: &str) -> Vec<(String, String)> {
    vec![
        ("date".to_string(), date.to_string()),
        ("id".to_string(), sha.to_string()),
    ]
}

fn r(xs: &[&str]) -> Row {
    xs.iter().map(|s| s.to_string()).collect()
}

#[test]
fn group_writes_one_row_per_extension() {
    let rec = recipe(&["--slots=files:ext:8", "--group=sha"]);
    assert_eq!(
        shape::header(&rec.shape).unwrap(),
        r(&[
            "nrows", "group", "date", "sha", "user", "ext", "added", "removed", "net"
        ])
    );
    let rows = shape::rows(&rec.shape, &sample(), &extras("2026-12-07", "fbe5a8")).unwrap();
    // Largest first by |added| + |removed| + |net|; ties by extension.
    let base = ["5", "fbe5a8", "2026-12-07", "fbe5a8", "ann-example"];
    let want: Vec<Row> = [
        ["lock", "9", "9", "0"],
        ["nix", "3", "2", "1"],
        ["gitignore", "0", "2", "-2"],
        ["rs", "1", "0", "1"],
        ["noext", "0", "0", "0"],
    ]
    .iter()
    .map(|tail| base.iter().chain(tail).copied().collect::<Vec<_>>())
    .map(|v| r(&v))
    .collect();
    assert_eq!(rows, want);
}

#[test]
fn group_max_folds_the_smallest_extensions() {
    let rec = recipe(&["--slots=files:ext:8", "--group=sha", "--group-max=3"]);
    let rows = shape::rows(&rec.shape, &sample(), &extras("2026-12-07", "fbe5a8")).unwrap();
    let tails: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.iter().map(String::as_str).collect())
        .map(|row: Vec<&str>| row[..2].iter().chain(&row[5..]).copied().collect())
        .collect();
    assert_eq!(
        tails,
        vec![
            vec!["3", "fbe5a8", "lock", "9", "9", "0"],
            vec!["3", "fbe5a8", "nix", "3", "2", "1"],
            vec!["3", "fbe5a8", "other", "1", "2", "-1"],
        ]
    );
}

#[test]
fn explode_group_writes_one_row_per_file() {
    let rec = recipe(&["--explode=files", "--group=${sha}"]);
    let rows = shape::rows(&rec.shape, &sample(), &extras("2026-12-07", "fbe5a8")).unwrap();
    assert_eq!(rows.len(), 6);
    assert!(rows.iter().all(|row| row[0] == "6"));
    assert_eq!(
        rows.iter().map(|row| row[5].as_str()).collect::<Vec<_>>(),
        vec!["lock", "nix", "nix", "rs", "gitignore", "noext"]
    );
}

#[test]
fn slots_write_one_row_per_commit() {
    let rec = recipe(&["--slots=files:ext:3"]);
    let header = shape::header(&rec.shape).unwrap();
    assert_eq!(
        header,
        r(&[
            "date", "sha", "user", "ext1", "added1", "removed1", "net1", "ext2", "added2",
            "removed2", "net2", "ext3", "added3", "removed3", "net3"
        ])
    );
    let rows = shape::rows(&rec.shape, &sample(), &extras("2026-12-07", "fbe5a8")).unwrap();
    assert_eq!(
        rows,
        vec![r(&[
            "2026-12-07",
            "fbe5a8",
            "ann-example",
            "lock",
            "9",
            "9",
            "0",
            "nix",
            "3",
            "2",
            "1",
            "other",
            "1",
            "2",
            "-1"
        ])]
    );
}

#[test]
fn grouped_csv_is_date_sorted_with_groups_intact() {
    let rec = recipe(&["--slots=files:ext:8", "--group=sha"]);
    let later = sample();
    let earlier = commit(
        "0a1b2c",
        "2026-12-01T09:00:00Z",
        json!([{"filename": "docs/a.md", "additions": 4, "deletions": 1}]),
    );
    let empty = commit("e0e0e0", "2026-12-03T09:00:00Z", json!([]));
    let rows: Vec<Row> = [
        (later, "2026-12-07", "fbe5a8"),
        (earlier, "2026-12-01", "0a1b2c"),
        (empty, "2026-12-03", "e0e0e0"),
    ]
    .iter()
    .flat_map(|(c, d, s)| shape::rows(&rec.shape, c, &extras(d, s)).unwrap())
    .collect();
    let header = shape::header(&rec.shape).unwrap();
    let mut out = Vec::new();
    csv_out::write_sorted(&mut out, &header, rows).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(
        text,
        "nrows,group,date,sha,user,ext,added,removed,net\n\
         1,0a1b2c,2026-12-01,0a1b2c,ann-example,md,4,1,3\n\
         1,e0e0e0,2026-12-03,e0e0e0,ann-example,,,,\n\
         5,fbe5a8,2026-12-07,fbe5a8,ann-example,lock,9,9,0\n\
         5,fbe5a8,2026-12-07,fbe5a8,ann-example,nix,3,2,1\n\
         5,fbe5a8,2026-12-07,fbe5a8,ann-example,gitignore,0,2,-2\n\
         5,fbe5a8,2026-12-07,fbe5a8,ann-example,rs,1,0,1\n\
         5,fbe5a8,2026-12-07,fbe5a8,ann-example,noext,0,0,0\n"
    );
}

#[test]
fn flatten_lists_commit_paths_without_secrets() {
    let paths: Vec<String> = shape::flatten(&sample())
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    for want in [
        "sha",
        "commit.author.date",
        "author.login",
        "stats.total",
        "files.filename",
        "files.additions",
        "parents.sha",
    ] {
        assert!(paths.iter().any(|p| p == want), "{want} missing");
    }
}

#[test]
fn drop_empty_skips_files_without_line_counts() {
    let rec = recipe(&["--slots=files:ext:8", "--group=sha", "--drop-empty"]);
    let rows = shape::rows(&rec.shape, &sample(), &extras("2026-12-07", "fbe5a8")).unwrap();
    // README (0/0) no longer makes a `noext` row.
    assert_eq!(
        rows.iter().map(|row| row[5].as_str()).collect::<Vec<_>>(),
        vec!["lock", "nix", "gitignore", "rs"]
    );
    assert!(rows.iter().all(|row| row[0] == "4"));

    // Nothing but binary files: still one row, with empty file columns.
    let binary = commit(
        "b1b1b1",
        "2026-12-08T09:00:00Z",
        json!([{"filename": "logo.png", "additions": 0, "deletions": 0, "changes": 0}]),
    );
    let rows = shape::rows(&rec.shape, &binary, &extras("2026-12-08", "b1b1b1")).unwrap();
    assert_eq!(
        rows,
        vec![r(&[
            "1",
            "b1b1b1",
            "2026-12-08",
            "b1b1b1",
            "ann-example",
            "",
            "",
            "",
            ""
        ])]
    );
}

#[test]
fn first_line_takes_the_subject() {
    let args: Vec<String> = [
        "--url=https://api.github.test/x",
        "--columns=sha,subject=first_line(commit.message)",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let rec = Recipe::from_args(&args, &std::env::temp_dir()).unwrap();
    let mut c = sample();
    c["commit"]["message"] = json!("  Fix the parser  \n\nLonger body\nCo-authored-by: X");
    let rows = shape::rows(&rec.shape, &c, &[]).unwrap();
    assert_eq!(rows, vec![r(&["fbe5a8", "Fix the parser"])]);
}
