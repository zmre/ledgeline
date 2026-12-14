//! Args files with nested `@` includes, written to a temp dir, parsed into
//! a `Recipe`.

use std::fs;
use std::path::Path;

use chrono::NaiveDate;
use ledgeline_fetcher::Recipe;
use ledgeline_fetcher::config::{
    Column, JsonPath, Paging, ProfileName, Rate, Since, Slots, Template, Ttl, Until,
};

fn write(dir: &Path, name: &str, text: &str) {
    fs::write(dir.join(name), text).unwrap();
}

fn col(name: &str, path: &str) -> Column {
    Column {
        name: name.to_string(),
        path: JsonPath(path.to_string()),
    }
}

#[test]
fn nested_includes_build_the_recipe() {
    let root = tempfile::tempdir().unwrap();
    let shared = root.path().join("shared");
    let recipes = root.path().join("recipes");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&recipes).unwrap();

    write(
        &shared,
        "github.largs",
        "# shared service settings\n\
         --spec=api.github.json\n\
         --auth=github\n\
         --paginate=link-header\n\
         @limits.largs\n\
         --header=Accept: application/vnd.github+json\n",
    );
    write(
        &shared,
        "limits.largs",
        "--rate=30/min\n--cache-dir=cache\n",
    );
    write(&recipes, "query.json", "{\"q\": \"${since:unix}\"}\n");
    write(
        &recipes,
        "github-commits.largs",
        "@../shared/github.largs\n\
         \n\
         --op=search/commits\n\
         --param=q=author:someone committer-date:${since}..${until}\n\
         --param=per_page=100\n\
         --body=@query.json\n\
         --records=$.items\n\
         --window=30d\n\
         --lookback=7d\n\
         --since=latest:github-commits.rules\n\
         --date=commit.committer.date\n\
         --detail-op=repos/get-commit\n\
         --detail-param=owner=${repository.owner.login}\n\
         --detail-param=repo=${repository.name}\n\
         --detail-param=ref=${sha}\n\
         --detail-ttl=forever\n\
         --slots=files:ext:8\n\
         --columns=date,sha,repo=repository.full_name,user=author.login,ext=ext(files.filename),added=files.additions,removed=files.deletions,net=sub(files.additions,files.deletions)\n\
         --id=sha\n",
    );

    // The command line adds to and overrides the files.
    let args: Vec<String> = [
        "@recipes/github-commits.largs",
        "--rate",
        "5000/hour",
        "--param=extra=1",
        "--until=2026-12-01",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let r = Recipe::from_args(&args, root.path()).unwrap();

    let shared_dir = fs::canonicalize(&shared).unwrap();
    let recipes_dir = fs::canonicalize(&recipes).unwrap();
    assert_eq!(r.base_dir, root.path().join("recipes"));
    assert_eq!(
        r.spec.as_deref(),
        Some(shared_dir.join("api.github.json").to_str().unwrap())
    );
    assert_eq!(r.auth, Some(ProfileName("github".into())));
    assert_eq!(r.paging, Paging::LinkHeader);
    assert_eq!(
        r.rate,
        Some(Rate {
            requests: 5000,
            per_seconds: 3600
        })
    );
    assert_eq!(r.cache.dir, Some(shared_dir.join("cache")));
    assert!(!r.cache.disabled);
    assert_eq!(r.request.op.as_deref(), Some("search/commits"));
    assert_eq!(
        r.request.headers,
        vec![(
            "Accept".to_string(),
            Template("application/vnd.github+json".into())
        )]
    );
    assert_eq!(
        r.request.params,
        vec![
            (
                "q".to_string(),
                Template("author:someone committer-date:${since}..${until}".into())
            ),
            ("per_page".to_string(), Template("100".into())),
            ("extra".to_string(), Template("1".into())),
        ]
    );
    assert_eq!(
        r.request.body,
        Some(Template("{\"q\": \"${since:unix}\"}\n".into()))
    );
    assert_eq!(r.records, Some(JsonPath("$.items".into())));
    assert_eq!(r.window_days, Some(30));
    assert_eq!(r.lookback_days, 7);
    assert_eq!(
        r.since,
        Since::LatestOf(recipes_dir.join("github-commits.rules"))
    );
    assert_eq!(
        r.until,
        NaiveDate::from_ymd_opt(2026, 12, 1).map(Until::Date)
    );
    assert_eq!(r.date, Some(JsonPath("commit.committer.date".into())));
    let d = r.detail.as_ref().unwrap();
    assert_eq!(d.request.op.as_deref(), Some("repos/get-commit"));
    assert_eq!(d.request.params.len(), 3);
    assert_eq!(d.ttl, Ttl::Forever);
    assert_eq!(
        r.shape.slots,
        Some(Slots {
            list: JsonPath("files".into()),
            key: "ext".into(),
            count: 8
        })
    );
    assert_eq!(
        r.shape.columns,
        vec![
            col("date", "date"),
            col("sha", "sha"),
            col("repo", "repository.full_name"),
            col("user", "author.login"),
            col("ext", "ext(files.filename)"),
            col("added", "files.additions"),
            col("removed", "files.deletions"),
            col("net", "sub(files.additions,files.deletions)"),
        ]
    );
    assert_eq!(r.id, Some(Template("${sha}".into())));
}

#[test]
fn include_cycle_and_bad_flags_are_reported() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "a.args", "--url=https://x.test\n@b.args\n");
    write(root.path(), "b.args", "@a.args\n");
    let err = Recipe::from_args(&["@a.args".to_string()], root.path()).unwrap_err();
    assert!(err.to_string().contains("include each other"), "{err}");

    write(root.path(), "c.args", "--url=https://x.test\n--colums=a\n");
    let err = Recipe::from_args(&["@c.args".to_string()], root.path()).unwrap_err();
    assert!(err.to_string().contains("--colums"), "{err}");
}
