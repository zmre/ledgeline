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

fn reporter(args: &[&str], hledger: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"))
        .args(args)
        .env("LEDGELINE_HLEDGER", hledger)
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
    assert_eq!(code, 1, "{stderr}");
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
