//! End to end over the git half (`--no-github`): a throwaway repo, the real
//! binary, a journal written twice. No network, no `gh`, no hledger.
//!
//! Every git call here, and the binary under test, runs with git's
//! repository-local environment REMOVED. These tests can run under a git hook
//! (pre-push runs the suites), where git exports GIT_DIR and friends; left in
//! place, every `git` below would act on the real repository instead of the
//! temp one. The user's global and system git config are shut out too, so a
//! signing or hook setting there can't break the temp repo's commits.
//!
//! The nix `tests` check has no git in its sandbox, so each test SKIPS (with
//! a note on stderr) when `git` can't be run.

use std::path::Path;
use std::process::{Command, Output};

use ledgeline_core::parse::parse_journal;

/// `git rev-parse --local-env-vars`, plus the work-tree pair.
const GIT_LOCAL_ENV: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

fn isolated(mut cmd: Command) -> Command {
    for var in GIT_LOCAL_ENV {
        cmd.env_remove(var);
    }
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("TZ", "UTC");
    cmd
}

fn git_available() -> bool {
    isolated(Command::new("git"))
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

macro_rules! require_git {
    () => {
        if !git_available() {
            eprintln!("skipping: git is not available here (e.g. the nix tests sandbox)");
            return;
        }
    };
}

fn git(repo: &Path, args: &[&str], date: &str) {
    let out = isolated(Command::new("git"))
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(repo: &Path, name: &str, body: &str) {
    let path = repo.join(name);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(path, body).unwrap();
}

fn commit(repo: &Path, message: &str, date: &str) {
    git(repo, &["add", "-A"], date);
    git(repo, &["commit", "-q", "-m", message], date);
}

/// A repo with renames, a binary file, a dot-file, a co-author and a merge.
fn make_repo(repo: &Path) {
    git(repo, &["init", "-q"], "2026-01-01T00:00:00Z");
    git(
        repo,
        &["config", "user.name", "Ann Lee"],
        "2026-01-01T00:00:00Z",
    );
    git(
        repo,
        &["config", "user.email", "123+ann@users.noreply.github.com"],
        "2026-01-01T00:00:00Z",
    );
    git(
        repo,
        &["config", "commit.gpgsign", "false"],
        "2026-01-01T00:00:00Z",
    );

    write(repo, "src/a.rs", "fn a() {}\nfn b() {}\nfn c() {}\n");
    write(repo, ".gitignore", "target\n");
    write(repo, "README", "hello\n");
    commit(repo, "First; with a semicolon", "2026-01-02T10:00:00Z");

    write(
        repo,
        "src/a.rs",
        "fn a() {}\nfn c() {}\nfn d() {}\nfn e() {}\n",
    );
    write(repo, "web/app.js", "let x = 1;\nlet y = 2;\n");
    std::fs::write(repo.join("logo.png"), [0u8, 159, 146, 150, 0, 1, 2]).unwrap();
    commit(
        repo,
        "Second\n\nCo-authored-by: Claude <noreply@anthropic.com>",
        "2026-01-03T10:00:00Z",
    );

    // A side branch merged back with --no-ff, so there is a merge commit.
    git(
        repo,
        &["checkout", "-q", "-b", "side"],
        "2026-01-04T00:00:00Z",
    );
    git(
        repo,
        &["mv", "web/app.js", "web/app.ts"],
        "2026-01-04T00:00:00Z",
    );
    write(repo, "web/app.ts", "let x = 1;\nlet y = 2;\nlet z = 3;\n");
    commit(repo, "Port to TypeScript", "2026-01-04T10:00:00Z");
    git(repo, &["checkout", "-q", "-"], "2026-01-05T00:00:00Z");
    git(
        repo,
        &["merge", "-q", "--no-ff", "-m", "Merge side", "side"],
        "2026-01-05T10:00:00Z",
    );
}

fn run_tool(repo: &Path, journal: &Path, extra: &[&str]) -> Output {
    let out = isolated(Command::new(env!("CARGO_BIN_EXE_ledgeline-repo-journal")))
        .args([
            "sync",
            "--no-github",
            "--repo",
            "test/demo",
            "--ref",
            "HEAD",
        ])
        .arg("--git-dir")
        .arg(repo)
        .arg("--file")
        .arg(journal)
        .args(extra)
        .output()
        .expect("run ledgeline-repo-journal");
    assert!(
        out.status.success(),
        "ledgeline-repo-journal failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn balance(text: &str, account: &str) -> i64 {
    let journal = parse_journal(text, "demo.journal").expect("journal parses");
    journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .filter(|p| p.account.as_str() == account)
        .flat_map(|p| &p.amounts)
        .map(|a| i64::try_from(a.quantity.mantissa).unwrap())
        .sum()
}

#[test]
fn git_half_end_to_end_and_idempotent() {
    require_git!();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    make_repo(&repo);
    let journal = tmp.path().join("demo.journal");

    run_tool(&repo, &journal, &[]);
    let first = std::fs::read_to_string(&journal).unwrap();
    assert!(
        first.starts_with("; Activity of github.com/test/demo"),
        "{first}"
    );
    assert!(first.contains("commodity 1. line\n"));

    // Three non-merge commits, one merge.
    assert_eq!(balance(&first, "github:test:demo:commits"), 3, "{first}");
    assert_eq!(balance(&first, "github:test:demo:merges"), 1);
    // The tree: a.rs 4, app.ts 3, .gitignore 1, README 1 (logo.png binary).
    // The js→ts rename leaves js and ts off by the rename; the true-up
    // squares them with the tree.
    assert_eq!(balance(&first, "github:test:demo:loc:total:rs"), 4);
    assert_eq!(balance(&first, "github:test:demo:loc:total:ts"), 3);
    assert_eq!(balance(&first, "github:test:demo:loc:total:js"), 0);
    assert_eq!(balance(&first, "github:test:demo:loc:total:gitignore"), 1);
    assert_eq!(balance(&first, "github:test:demo:loc:total:noext"), 1);
    assert!(!first.contains(":png"), "binary rows are skipped");
    assert!(first.contains("event:loc"), "{first}");
    assert!(first.contains("= 3 line"), "{first}");
    // Logins from the noreply email; co-author trailer; no stray `;`.
    assert!(
        first.contains(" ann | First, with a semicolon  ; hash:"),
        "{first}"
    );
    assert!(first.contains("coauthor:Claude"), "{first}");
    assert!(first.contains(", merge:"), "{first}");
    // Every posted account is declared (what `check --strict` needs).
    let parsed = parse_journal(&first, "demo.journal").unwrap();
    let declared: Vec<&str> = parsed.accounts.iter().map(|a| a.name.as_str()).collect();
    for p in parsed.transactions.iter().flat_map(|t| &t.postings) {
        assert!(
            declared.contains(&p.account.as_str()),
            "undeclared {}",
            p.account.0
        );
    }

    // Second run: nothing new, file untouched.
    let again = run_tool(&repo, &journal, &[]);
    assert!(String::from_utf8_lossy(&again.stderr).contains("nothing new"));
    assert_eq!(std::fs::read_to_string(&journal).unwrap(), first);

    // A new commit: appended alone, after the untouched original.
    write(&repo, "src/a.rs", "fn a() {}\n");
    commit(&repo, "Trim", "2026-01-06T10:00:00Z");
    let dry = run_tool(&repo, &journal, &["--dry-run"]);
    assert_eq!(
        std::fs::read_to_string(&journal).unwrap(),
        first,
        "dry run writes nothing"
    );
    let preview = String::from_utf8_lossy(&dry.stdout);
    assert!(preview.contains("ann | Trim"), "{preview}");
    assert!(
        !preview.contains("commodity"),
        "no header on an existing file"
    );

    run_tool(&repo, &journal, &[]);
    let third = std::fs::read_to_string(&journal).unwrap();
    assert!(third.starts_with(&first));
    let appended = &third[first.len()..];
    assert_eq!(appended.matches(" | ").count(), 1, "{appended}");
    assert!(
        appended.starts_with("\n2026-01-06 ann | Trim"),
        "{appended}"
    );
    assert_eq!(balance(&third, "github:test:demo:loc:total:rs"), 1);
    assert_eq!(balance(&third, "github:test:demo:commits"), 4);
    let last = run_tool(&repo, &journal, &[]);
    assert!(String::from_utf8_lossy(&last.stderr).contains("nothing new"));
}

#[test]
fn not_a_github_remote_needs_repo() {
    require_git!();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path();
    git(repo, &["init", "-q"], "2026-01-01T00:00:00Z");
    let out = isolated(Command::new(env!("CARGO_BIN_EXE_ledgeline-repo-journal")))
        .args(["sync", "--no-github", "--ref", "HEAD", "--git-dir"])
        .arg(repo)
        .arg("--file")
        .arg(repo.join("j.journal"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--repo"));
    assert!(!repo.join("j.journal").exists());
}

#[test]
fn missing_folder_fails_before_any_work() {
    // No git needed: the folder check comes first.
    let tmp = tempfile::tempdir().unwrap();
    let out = isolated(Command::new(env!("CARGO_BIN_EXE_ledgeline-repo-journal")))
        .args([
            "sync",
            "--no-github",
            "--repo",
            "test/demo",
            "--ref",
            "HEAD",
            "--git-dir",
        ])
        .arg(tmp.path())
        .arg("--file")
        .arg(tmp.path().join("missing/j.journal"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no such folder"));
}
