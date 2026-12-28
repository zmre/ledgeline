//! `ledgeline-reporter embed` end to end, on scratch copies of
//! `tests/fixtures/books` (never the committed fixtures). Needs real hledger:
//! gated on `LEDGELINE_HLEDGER` like the other CLI tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn hledger() -> Option<String> {
    let path = std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|v| !v.is_empty());
    if path.is_none() {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
    }
    path
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A scratch copy of the books root.
fn books() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("books");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/books"),
        &root,
    );
    (dir, root)
}

/// Settings folders that aren't there, so no test reads this machine's
/// `ui-prefs.toml`.
const NO_SETTINGS: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-settings");

fn reporter(args: &[&str], hledger: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"))
        .args(args)
        .env("LEDGELINE_HLEDGER", hledger)
        .env("LEDGELINE_CONFIG_DIR", NO_SETTINGS)
        .output()
        .expect("the binary runs");
    (
        output.status.code().expect("an exit code"),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn embed(root: &Path, report: &str, extra: &[&str], hledger: &str) -> (i32, String, String) {
    let file = root.join(report);
    let mut args = vec!["embed", file.to_str().unwrap(), "--today", "2026-12-07"];
    args.extend_from_slice(extra);
    reporter(&args, hledger)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn check_exits_1_while_stale_and_0_once_embedded() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    let money = root.join("reports/money.md");
    let original = fs::read_to_string(&money).unwrap();

    let (code, stdout, stderr) = embed(&root, "reports/money.md", &["--check"], &hledger);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("reports/money.md: stale (report)"),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(&money).unwrap(),
        original,
        "--check writes nothing"
    );

    let (code, stdout, stderr) = embed(&root, "reports/money.md", &[], &hledger);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("reports/money.md: updated (report)"),
        "{stdout}"
    );
    let embedded = fs::read_to_string(&money).unwrap();
    assert!(embedded.contains("<!-- ledgeline-report:images -->"));
    assert!(embedded.contains("\nmodified: "));

    let (code, stdout, _) = embed(&root, "reports/money.md", &["--check"], &hledger);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("reports/money.md: unchanged"), "{stdout}");
    let (code, _, _) = embed(&root, "reports/money.md", &[], &hledger);
    assert_eq!(code, 0);
    assert_eq!(fs::read_to_string(&money).unwrap(), embedded, "idempotent");

    // Prose outside the regions doesn't make it stale; a changed block does.
    fs::write(
        &money,
        embedded.replace("Invented books.", "Invented books, again."),
    )
    .unwrap();
    assert_eq!(
        embed(&root, "reports/money.md", &["--check"], &hledger).0,
        0
    );
    let edited = fs::read_to_string(&money)
        .unwrap()
        .replace("bal expenses -b 2026-09", "bal expenses -b 2026-10");
    fs::write(&money, edited).unwrap();
    assert_eq!(
        embed(&root, "reports/money.md", &["--check"], &hledger).0,
        1
    );

    // `query` and `check` read the source, never the snapshots.
    let (code, stdout, _) = reporter(&["check", root.to_str().unwrap()], &hledger);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("checked 2 reports (11 blocks)"), "{stdout}");
}

#[test]
fn files_mode_cleanup_and_orphans() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    let health = root.join("reports/health.md");
    let folder = root.join("reports/health.snapshots");

    let (code, stdout, stderr) =
        embed(&root, "reports/health.md", &["--images", "files"], &hledger);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("(report, 4 images written)"), "{stdout}");
    assert_eq!(names(&folder).len(), 4);
    fs::write(folder.join("notes.txt"), "mine").unwrap();

    // Removing a block deletes its SVG on the next update.
    let text = fs::read_to_string(&health).unwrap();
    let block = "```ledgeline-report\nreg body:weight\n\nLine\n```\n";
    assert!(text.contains(block));
    fs::write(&health, text.replacen(block, "", 1)).unwrap();
    let (code, stdout, _) = embed(&root, "reports/health.md", &["--images", "files"], &hledger);
    assert_eq!(code, 0);
    assert!(stdout.contains("(report, 1 image removed)"), "{stdout}");
    assert_eq!(names(&folder).len(), 4, "3 SVGs and notes.txt");

    // Renamed: `check` lists the old folder, `embed --prune` removes its SVGs.
    fs::rename(&health, root.join("reports/fitness.md")).unwrap();
    let (code, stdout, _) = reporter(&["check", root.to_str().unwrap()], &hledger);
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains(
            "reports/health.snapshots: note: a snapshots folder with no report beside it"
        ),
        "{stdout}"
    );
    let (code, stdout, _) = embed(
        &root,
        "reports/fitness.md",
        &["--images", "files", "--prune", "--check"],
        &hledger,
    );
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("reports/health.snapshots: would prune (3 images removed)"),
        "{stdout}"
    );
    assert_eq!(names(&folder).len(), 4);
    let (code, stdout, _) = embed(
        &root,
        "reports/fitness.md",
        &["--images", "files", "--prune"],
        &hledger,
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("reports/health.snapshots: pruned (3 images removed)"),
        "{stdout}"
    );
    assert_eq!(names(&folder), vec!["notes.txt"], "other files survive");
    assert_eq!(names(&root.join("reports/fitness.snapshots")).len(), 3);

    // Switching to inline empties the folder and removes it.
    let (code, stdout, _) = embed(
        &root,
        "reports/fitness.md",
        &["--images", "inline"],
        &hledger,
    );
    assert_eq!(code, 0);
    assert!(
        stdout.contains("3 images removed, reports/fitness.snapshots removed"),
        "{stdout}"
    );
    assert!(!root.join("reports/fitness.snapshots").exists());
    assert!(
        fs::read_to_string(root.join("reports/fitness.md"))
            .unwrap()
            .contains("data:image/svg+xml;base64,")
    );
}

#[test]
fn failures_become_cautions_and_non_reports_are_refused() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    let money = root.join("reports/money.md");
    let text = fs::read_to_string(&money).unwrap();
    fs::write(
        &money,
        text.replacen(
            "bal expenses --pivot color",
            "bal expenses --pivot color -o out.csv",
            1,
        ),
    )
    .unwrap();
    let (code, _, stderr) = embed(&root, "reports/money.md", &[], &hledger);
    // The callout is written, and the run still fails so CI notices.
    assert_eq!(code, 3, "{stderr}");
    assert!(
        stderr.contains("`-o` is not supported in reports"),
        "{stderr}"
    );
    let embedded = fs::read_to_string(&money).unwrap();
    let callout = "> [!CAUTION]\n> `-o` is not supported in reports";
    assert!(embedded.contains(callout), "no {callout:?} after embedding");

    fs::write(root.join("notes.md"), "# Not a report\n").unwrap();
    let (code, _, stderr) = embed(&root, "notes.md", &[], &hledger);
    assert_eq!(code, 1);
    assert!(stderr.contains("not a report"), "{stderr}");
    assert_eq!(
        fs::read_to_string(root.join("notes.md")).unwrap(),
        "# Not a report\n"
    );
}

#[test]
fn a_report_whose_journal_cannot_be_resolved_is_left_alone() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    let money = root.join("reports/money.md");
    let before = fs::read_to_string(&money).unwrap().replacen(
        "journal: ../all.journal",
        "journal: ../missing.journal",
        1,
    );
    assert!(before.contains("missing.journal"));
    fs::write(&money, &before).unwrap();
    let (code, _, stderr) = embed(&root, "reports/money.md", &[], &hledger);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("nothing written"), "{stderr}");
    assert_eq!(fs::read_to_string(&money).unwrap(), before);
}

#[test]
fn template_blocks_embed_their_html_from_the_blocks_folder() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    fs::create_dir_all(root.join("blocks")).unwrap();
    fs::write(
        root.join("blocks/kpi.html"),
        "{% for r in rows | top(n=1, attribute=\"total.value\") %}<p class=\"lr-kpi\" onclick=\"x()\">{{ r.label }}: {{ r.total.value | format_amount }}</p><script>x()</script>{% endfor %}",
    )
    .unwrap();
    let report = "---\ntype: report\n---\n\n```ledgeline-report\nbal expenses -b 2026-09 -e 2026-12\n\nTemplate file=/blocks/kpi.html\n```\n\n```ledgeline-report\nbal expenses -b 2026-09 -e 2026-12\n\nTemplate file=../../../../etc/passwd.html\n```\n";
    fs::write(root.join("reports/kpi.md"), report).unwrap();
    let (code, stdout, stderr) = embed(&root, "reports/kpi.md", &[], &hledger);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stderr.contains("it leaves the report folder; showing the table"),
        "{stderr}"
    );
    let text = fs::read_to_string(root.join("reports/kpi.md")).unwrap();
    assert!(
        text.contains("<div class=\"lr-template\">\n<p class=\"lr-kpi\">expenses:rent: $3,600.00</p>\n</div>\n\n<!-- ledgeline-report:data -->"),
        "{text}"
    );
    assert!(!text.contains("onclick") && !text.contains("<script"));
    assert_eq!(embed(&root, "reports/kpi.md", &["--check"], &hledger).0, 0);
}

#[test]
fn render_loads_template_blocks_as_embed_does() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    fs::create_dir_all(root.join("blocks")).unwrap();
    fs::write(root.join("blocks/kpi.html"), "<p>{{ rows | length }}</p>").unwrap();
    let report = "---\ntype: report\n---\n\n```ledgeline-report\nbal expenses -b 2026-09 -e 2026-12\n\nTemplate file=/blocks/kpi.html\n```\n\n```ledgeline-report\nbal expenses -b 2026-09 -e 2026-12\n\nTemplate file=/blocks/missing.html\n```\n";
    let file = root.join("reports/kpi.md");
    fs::write(&file, report).unwrap();
    let (code, stdout, stderr) = reporter(
        &["render", file.to_str().unwrap(), "--today", "2026-12-07"],
        &hledger,
    );
    assert_eq!(code, 0, "{stdout}{stderr}");
    // The good template is read (no "wasn't loaded" fallback); the missing
    // one says why it falls back to the table.
    assert!(!stderr.contains("wasn't loaded"), "{stderr}");
    assert!(stderr.contains("a template (HTML), no SVG"), "{stderr}");
    assert!(stderr.contains("missing.html"), "{stderr}");
    assert!(stderr.contains("showing the table"), "{stderr}");
}

#[test]
fn account_tags_set_direction_and_target_in_render_and_embed() {
    let Some(hledger) = hledger() else { return };
    let (_dir, root) = books();
    // A tag Reporter can't read warns and is ignored.
    let mut journal = fs::read_to_string(root.join("all.journal")).unwrap();
    journal.push_str("\naccount fitness:swim          ; better: sideways\n");
    fs::write(root.join("all.journal"), journal).unwrap();
    // body:weight falls and is tagged `better: down`; health:weight is tagged
    // `target: 170`. No block says `better=` except the second.
    let report = "---\ntype: report\n---\n\n```ledgeline-report\nbal body:weight -M -H -b 2026-09 -e 2026-12\n\nValueChange\n```\n\n```ledgeline-report\nbal body:weight -M -H -b 2026-09 -e 2026-12\n\nValueChange better=up\n```\n\n```ledgeline-report\nbal health:weight -W -H -b 2026-06-01 -e 2026-12-01\n\nValue\n```\n";
    let file = root.join("reports/tags.md");
    fs::write(&file, report).unwrap();

    let charts = root.join("charts");
    let (code, stdout, stderr) = reporter(
        &[
            "render",
            file.to_str().unwrap(),
            "--dir",
            charts.to_str().unwrap(),
            "--today",
            "2026-12-07",
        ],
        &hledger,
    );
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stderr.contains("account fitness:swim: `better: sideways` is not up or down"),
        "{stderr}"
    );
    let svgs: Vec<String> = names(&charts)
        .iter()
        .map(|n| fs::read_to_string(charts.join(n)).unwrap())
        .collect();
    let changes: Vec<&String> = svgs
        .iter()
        .filter(|s| s.contains(r#"data-kind="ValueChange""#))
        .collect();
    assert_eq!(changes.len(), 2);
    // The tag makes the fall "better"; the option still wins ("worse").
    let verdicts: Vec<bool> = changes.iter().map(|s| s.contains("better.")).collect();
    assert!(
        changes
            .iter()
            .all(|s| s.contains("better.") || s.contains("worse.")),
        "every ValueChange has a verdict: {changes:?}"
    );
    assert_eq!(verdicts.iter().filter(|b| **b).count(), 1, "{changes:?}");
    let value = svgs
        .iter()
        .find(|s| s.contains(r#"data-kind="Value""#))
        .expect("the Value chart");
    assert!(value.contains("170.0 lb goal"), "{value}");

    let (code, stdout, stderr) = embed(&root, "reports/tags.md", &[], &hledger);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("better.") && text.contains("worse."),
        "{text}"
    );
    assert!(text.contains("170.0 lb goal"), "{text}");
}

/// A scratch copy of `tests/fixtures/outside`: `books/` reads `../shared/`.
fn outside() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/outside"),
        dir.path(),
    );
    let root = dir.path().join("books");
    (dir, root)
}

/// `embed --json`, whose stdout must be one JSON document. No hledger is
/// named: these reports are computed without it.
fn embed_json(root: &Path, report: &str, extra: &[&str]) -> (i32, serde_json::Value, String) {
    let args: Vec<&str> = ["--json"]
        .into_iter()
        .chain(extra.iter().copied())
        .collect();
    let (code, stdout, stderr) = embed(root, report, &args, "");
    let json = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}{stderr}"));
    (code, json, stderr)
}

const TWO_BLOCKS: &str = "---\ntype: report\njournal: ../main.journal\n---\n\n```ledgeline-report\nbal expenses\n```\n\n```ledgeline-report\nbal expenses -o out.csv\n```\n";

#[test]
fn json_says_what_was_written_and_which_files_were_outside() {
    let (_dir, root) = outside();
    let (code, json, stderr) = embed_json(&root, "reports/garden.md", &[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "note: reports/garden.md: reads 2 files from outside the folder: \
             ../shared/garden.journal, ../shared/prices.journal"
        ),
        "{stderr}"
    );
    assert_eq!(json["error"], serde_json::Value::Null);
    assert_eq!(json["pruned"], serde_json::json!([]));
    let report = &json["reports"][0];
    let id = report["blocks"][0]["id"].as_str().unwrap();
    assert_eq!(
        *report,
        serde_json::json!({
            "path": "reports/garden.md",
            "status": "updated",
            "written": true,
            "images": {"written": [], "removed": []},
            "error": null,
            "blocks": [{"id": id, "line": 9, "error": null, "warnings": []}],
            "outside": ["../shared/garden.journal", "../shared/prices.journal"],
            "warnings": [],
        })
    );

    let (code, json, _) = embed_json(&root, "reports/garden.md", &[]);
    assert_eq!(code, 0);
    assert_eq!(json["reports"][0]["status"], "unchanged");
    assert_eq!(json["reports"][0]["written"], false);

    let (code, json, _) = embed_json(&root, "reports/food.md", &["--check"]);
    assert_eq!(code, 1);
    assert_eq!(json["reports"][0]["status"], "stale");
    assert_eq!(json["reports"][0]["written"], false);
}

#[test]
fn a_failed_block_exits_3_written_or_not_and_1_under_check() {
    let (_dir, root) = outside();
    let file = root.join("reports/two.md");
    fs::write(&file, TWO_BLOCKS).unwrap();
    for (status, written) in [("updated", true), ("unchanged", false)] {
        let (code, json, stderr) = embed_json(&root, "reports/two.md", &[]);
        assert_eq!(code, 3, "{stderr}");
        let report = &json["reports"][0];
        assert_eq!(report["status"], status);
        assert_eq!(report["written"], written);
        assert_eq!(report["error"], serde_json::Value::Null);
        assert_eq!(report["blocks"][0]["error"], serde_json::Value::Null);
        let error = report["blocks"][1]["error"].as_str().unwrap();
        assert!(error.contains("`-o` is not supported"), "{error}");
    }
    let (code, ..) = embed_json(&root, "reports/two.md", &["--check"]);
    assert_eq!(code, 1, "--check only ever answers 0, 1 or 2");
    // A report that fails outright outranks one with a failed block.
    fs::write(root.join("notes.md"), "# Not a report\n").unwrap();
    let notes = root.join("notes.md");
    let (code, json, _) = embed_json(&root, "reports/two.md", &[notes.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert_eq!(json["reports"][1]["status"], "failed");
    assert_eq!(json["reports"][1]["blocks"], serde_json::json!([]));
}

#[cfg(unix)]
#[test]
fn a_report_that_changes_while_it_runs_exits_4_and_keeps_the_change() {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, root) = outside();
    let file = root.join("reports/two.md");
    fs::write(&file, TWO_BLOCKS).unwrap();
    // A stand-in hledger, run after the report is read, that edits it.
    let stand_in = dir.path().join("hledger");
    fs::write(
        &stand_in,
        format!("#!/bin/sh\necho edited >> '{}'\nexit 1\n", file.display()),
    )
    .unwrap();
    fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).unwrap();
    let (code, stdout, stderr) = embed(
        &root,
        "reports/two.md",
        &["--json"],
        stand_in.to_str().unwrap(),
    );
    assert_eq!(code, 4, "{stdout}{stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let report = &json["reports"][0];
    assert_eq!(report["status"], "changed-on-disk");
    assert_eq!(report["written"], false);
    assert!(report["error"].as_str().unwrap().contains("try again"));
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with(TWO_BLOCKS) && text.ends_with("edited\n"));
}

#[test]
fn inside_only_refuses_outside_files_and_writes_nothing() {
    let (_dir, root) = outside();
    for (report, why) in [
        (
            "reports/garden.md",
            "journal `../../shared/garden.journal`: it is outside the folder, which \
             --inside-only refuses; nothing written",
        ),
        (
            "reports/food.md",
            "main.journal includes a file outside the folder, which --inside-only refuses",
        ),
    ] {
        let before = fs::read_to_string(root.join(report)).unwrap();
        let (code, json, stderr) = embed_json(&root, report, &["--inside-only"]);
        assert_eq!(code, 1, "{stderr}");
        assert!(stderr.contains(why), "{stderr}");
        let result = &json["reports"][0];
        assert_eq!(result["status"], "failed");
        assert_eq!(result["outside"], serde_json::json!([]));
        assert!(result["error"].as_str().unwrap().contains(why), "{result}");
        assert_eq!(fs::read_to_string(root.join(report)).unwrap(), before);
    }
    // Everything inside: as without the flag.
    let (_dir, books) = books();
    fs::write(
        books.join("reports/in.md"),
        TWO_BLOCKS
            .replace("main.journal", "all.journal")
            .replace(" -o out.csv", ""),
    )
    .unwrap();
    let (code, json, stderr) = embed_json(&books, "reports/in.md", &["--inside-only"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(json["reports"][0]["status"], "updated");
}

#[test]
fn a_usage_error_is_json_too_and_keeps_what_was_done() {
    let (_dir, root) = outside();
    let (code, json, _) = embed_json(&root, "reports/missing.md", &[]);
    assert_eq!(code, 2);
    assert!(json["error"].as_str().unwrap().contains("missing.md"));
    assert_eq!(json["reports"], serde_json::json!([]));

    let binary = root.join("reports/binary.md");
    fs::write(&binary, [0xff, 0xfe]).unwrap();
    let (code, json, _) = embed_json(&root, "reports/garden.md", &[binary.to_str().unwrap()]);
    assert_eq!(code, 2);
    assert!(json["error"].as_str().unwrap().contains("not UTF-8"));
    assert_eq!(json["reports"][0]["status"], "updated");
}

#[cfg(unix)]
#[test]
fn a_cleanup_that_fails_still_says_the_report_was_written() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, root) = outside();
    let folder = root.join("reports/garden.snapshots");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("lr-old1.svg"), "<svg/>").unwrap();
    let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    let before = fs::read_to_string(root.join("reports/garden.md")).unwrap();
    let (code, json, stderr) = embed_json(&root, "reports/garden.md", &[]);
    mode(0o755);
    assert_eq!(code, 1, "{stderr}");
    let report = &json["reports"][0];
    assert_eq!(report["status"], "failed");
    assert!(report["error"].as_str().unwrap().contains("lr-old1.svg"));
    assert_ne!(
        fs::read_to_string(root.join("reports/garden.md")).unwrap(),
        before
    );
    assert_eq!(report["written"], true);
    assert_eq!(report["images"]["removed"], serde_json::json!([]));
}

/// A report at `reports/case.md` with one block that computes without hledger.
fn case(root: &Path, frontmatter: &str) -> &'static str {
    let text =
        format!("---\ntype: report\n{frontmatter}---\n\n```ledgeline-report\nbal expenses\n```\n");
    fs::write(root.join("reports/case.md"), text).unwrap();
    "reports/case.md"
}

#[cfg(unix)]
#[test]
fn inside_only_holds_through_links_and_csv_rules() {
    use std::os::unix::fs::symlink;
    const TXN: &str = "2026-10-01 x\n    expenses:x  $1.00\n    assets:cash\n";
    const RULES: &str = "fields date, description, amount\naccount1 assets:bank\n";
    let (_dir, root) = outside();
    let shared = root.parent().unwrap().join("shared");
    fs::create_dir(shared.join("deep")).unwrap();
    for (path, text) in [
        (shared.join("out.journal"), TXN),
        (shared.join("out.csv"), "2026-01-02,bread,-4\n"),
        (root.join("out.journal"), TXN),
        (root.join("out.csv"), "2026-01-02,bread,-4\n"),
    ] {
        fs::write(path, text).unwrap();
    }
    symlink("../shared/deep", root.join("deep")).unwrap();
    symlink("../shared/out.journal", root.join("linked.journal")).unwrap();
    fs::write(
        root.join("bank.rules"),
        format!("{RULES}source ../shared/out.csv\n"),
    )
    .unwrap();
    let report = case(&root, "journal: ../case.journal\n");
    let before = fs::read_to_string(root.join(report)).unwrap();
    for (include, why) in [
        // The harmless `out.journal` beside the link is not what hledger reads.
        ("deep/../out.journal", "leave a linked folder"),
        ("linked.journal", "--inside-only refuses"),
        ("link*.journal", "outside the"),
        ("bank.rules", "--inside-only refuses"),
        ("../shared/out.csv", "--inside-only refuses"),
    ] {
        fs::write(root.join("case.journal"), format!("include {include}\n")).unwrap();
        let (code, json, stderr) = embed_json(&root, report, &["--inside-only"]);
        assert_eq!(code, 1, "{include}: {stderr}");
        let result = &json["reports"][0];
        assert_eq!(result["status"], "failed", "{include}");
        let error = result["error"].as_str().unwrap();
        assert!(error.contains(why), "{include}: {error}");
        assert_eq!(
            fs::read_to_string(root.join(report)).unwrap(),
            before,
            "{include}"
        );
    }
}

#[test]
fn inside_only_explains_why_no_journal_could_be_chosen() {
    let (_dir, root) = outside();
    fs::write(root.join("ledgeline.toml"), "").unwrap();
    fs::rename(root.join("main.journal"), root.join("books.journal")).unwrap();
    let text = fs::read_to_string(root.join("books.journal")).unwrap();
    fs::write(
        root.join("books.journal"),
        format!("include part.journal\n{text}"),
    )
    .unwrap();
    fs::write(root.join("part.journal"), "").unwrap();
    let report = case(&root, "");
    let (code, _, stderr) = embed_json(&root, report, &["--check"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("reads a file from outside"), "{stderr}");
    let (code, json, _) = embed_json(&root, report, &["--inside-only"]);
    assert_eq!(code, 1);
    let error = json["reports"][0]["error"].as_str().unwrap();
    assert!(error.contains("2 standalone journals"), "{error}");
    assert!(error.contains("With --inside-only"), "{error}");
}

#[test]
fn warnings_about_the_report_and_its_blocks_are_in_the_json() {
    let (_dir, root) = outside();
    let report = case(&root, "journal: ../main.journal\nsnapshot-images: bogus\n");
    let text = fs::read_to_string(root.join(report)).unwrap();
    fs::write(
        root.join(report),
        text.replace("bal expenses\n", "bal expenses\n\nWibble\n"),
    )
    .unwrap();
    let (code, json, stderr) = embed_json(&root, report, &[]);
    assert_eq!(code, 0, "{stderr}");
    let result = &json["reports"][0];
    for (warnings, about) in [
        (&result["warnings"], "bogus"),
        (&result["blocks"][0]["warnings"], "Wibble"),
    ] {
        let [warning] = warnings.as_array().unwrap().as_slice() else {
            panic!("one warning about {about}: {warnings}");
        };
        assert!(warning.as_str().unwrap().contains(about), "{warning}");
        assert_eq!(stderr.matches(about).count(), 1, "{stderr}");
    }
}

#[test]
fn pruned_folders_are_in_the_json() {
    let (_dir, root) = outside();
    let orphan = root.join("reports/gone.snapshots");
    fs::create_dir(&orphan).unwrap();
    fs::write(orphan.join("lr-old1.svg"), "<svg/>").unwrap();
    let (code, json, stderr) = embed_json(&root, "reports/garden.md", &["--prune"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        json["pruned"],
        serde_json::json!([{
            "folder": "reports/gone.snapshots",
            "removed": ["reports/gone.snapshots/lr-old1.svg"],
            "error": null,
        }])
    );
    assert!(!orphan.exists());
}
