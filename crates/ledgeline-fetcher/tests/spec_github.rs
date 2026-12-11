//! The two GitHub operations the commit recipes use, against a trimmed copy
//! of the real spec (api.github.com.2026-03-10.json: just these operations
//! and the components they reference, examples and descriptions removed).

use std::path::Path;

use ledgeline_fetcher::config::JsonPath;
use ledgeline_fetcher::spec::{self, LoadOptions, Spec};

async fn github() -> Spec {
    let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/spec"));
    spec::load("github-commits.json", dir, &LoadOptions::default())
        .await
        .expect("fixture loads")
}

fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[tokio::test]
async fn search_commits() {
    let spec = github().await;
    let op = spec.operation("search/commits").unwrap();
    assert_eq!(
        (op.method.as_str(), op.path.as_str()),
        ("GET", "/search/commits")
    );
    assert_eq!(op.server, "https://api.github.com");

    let built = spec::build_url(
        &op,
        &params(&[
            ("q", "author:someone committer-date:2026-01-01..2026-01-31"),
            ("per_page", "100"),
        ]),
    )
    .unwrap();
    assert_eq!(built.url, "https://api.github.com/search/commits");
    assert_eq!(built.query.len(), 2);
    assert!(built.warnings.is_empty(), "{:?}", built.warnings);

    let fields = spec
        .response_fields(&op, Some(&JsonPath("$.items".into())))
        .unwrap();
    for want in [
        "sha",
        "html_url",
        "commit.author.date",
        "commit.author.email",
        "commit.committer.date",
        "commit.message",
        "repository.full_name",
        "repository.owner.login",
        "author.login",
        "parents[].sha",
        "score",
    ] {
        assert!(
            fields.iter().any(|f| f == want),
            "{want} missing from {fields:?}"
        );
    }
}

#[tokio::test]
async fn get_commit() {
    let spec = github().await;
    let op = spec.operation("repos/get-commit").unwrap();
    assert_eq!(op.path, "/repos/{owner}/{repo}/commits/{ref}");

    let built = spec::build_url(
        &op,
        &params(&[("owner", "zmre"), ("repo", "ledgeline"), ("ref", "abc123")]),
    )
    .unwrap();
    assert_eq!(
        built.url,
        "https://api.github.com/repos/zmre/ledgeline/commits/abc123"
    );
    assert!(built.query.is_empty());

    let err = spec::build_url(&op, &params(&[("owner", "zmre"), ("repo", "x")]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("`ref`"), "{err}");

    let fields = spec.response_fields(&op, None).unwrap();
    for want in [
        "sha",
        "commit.author.date",
        "commit.message",
        "stats.additions",
        "stats.deletions",
        "stats.total",
        "files[].filename",
        "files[].additions",
        "files[].deletions",
        "files[].changes",
        "files[].status",
        "author.login",
    ] {
        assert!(
            fields.iter().any(|f| f == want),
            "{want} missing from {fields:?}"
        );
    }
}

/// The operations the per-repository recipes use, from a second trimmed
/// copy of the same spec, with the fields their `--columns` read.
#[tokio::test]
async fn repository_operations() {
    let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/spec"));
    let spec = spec::load("github-repo.json", dir, &LoadOptions::default())
        .await
        .expect("fixture loads");
    let cases: &[(&str, &str, Option<&str>, &[&str])] = &[
        (
            "issues/list-for-repo",
            "/repos/{owner}/{repo}/issues",
            None,
            &[
                "number",
                "created_at",
                "user.login",
                "title",
                "pull_request.url",
            ],
        ),
        (
            "issues/list-events-for-repo",
            "/repos/{owner}/{repo}/issues/events",
            None,
            &[
                "id",
                "event",
                "created_at",
                "actor.login",
                "issue.number",
                "issue.title",
                "issue.state_reason",
                "issue.pull_request.merged_at",
            ],
        ),
        (
            "activity/list-stargazers-for-repo",
            "/repos/{owner}/{repo}/stargazers",
            None,
            &["starred_at", "user.login"],
        ),
        (
            "repos/list-forks",
            "/repos/{owner}/{repo}/forks",
            None,
            &["full_name", "created_at", "owner.login"],
        ),
        (
            "repos/get-views",
            "/repos/{owner}/{repo}/traffic/views",
            Some("views"),
            &["timestamp", "count", "uniques"],
        ),
        (
            "repos/get-clones",
            "/repos/{owner}/{repo}/traffic/clones",
            Some("clones"),
            &["timestamp", "count", "uniques"],
        ),
    ];
    for (id, path, records, wants) in cases {
        let op = spec.operation(id).unwrap();
        assert_eq!(
            (op.method.as_str(), op.path.as_str()),
            ("GET", *path),
            "{id}"
        );
        let built =
            spec::build_url(&op, &params(&[("owner", "acme"), ("repo", "widgets")])).unwrap();
        assert_eq!(
            built.url,
            format!(
                "https://api.github.com{}",
                path.replace("{owner}/{repo}", "acme/widgets")
            )
        );
        let records = records.map(|r| JsonPath(r.to_string()));
        let fields = spec.response_fields(&op, records.as_ref()).unwrap();
        for want in *wants {
            assert!(
                fields.iter().any(|f| f == want),
                "{id}: {want} missing from {fields:?}"
            );
        }
    }
}
