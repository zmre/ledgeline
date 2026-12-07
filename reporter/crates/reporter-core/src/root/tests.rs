use ledgeline_core::vault::MemVault;

use super::*;

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).expect("a vault path")
}

fn frontmatter(journals: &[&str]) -> Frontmatter {
    Frontmatter {
        journals: journals.iter().map(|s| (*s).to_string()).collect(),
        ..Frontmatter::default()
    }
}

const TXN: &str = "2026-01-01 x\n    (a)  1\n";

fn books() -> MemVault {
    MemVault::new()
        .with_file(
            "all.journal",
            "include money.journal\ninclude habits/days.timedot\n",
        )
        .with_file("money.journal", TXN)
        .with_file("habits/days.timedot", "2026-01-01\nhabits:read  1\n")
        .with_file("reports/r.md", "---\ntype: report\n---\n")
        .with_file("shared/x.args", "-M\n")
}

#[test]
fn frontmatter_entries_resolve_from_the_report_or_the_root() {
    let root = ReportRoot::new(Box::new(books()));
    let report = vp("reports/r.md");
    let resolved = root
        .resolve_journals(&report, &frontmatter(&["../money.journal", "/all.journal"]))
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("money.journal"), vp("all.journal")]);
    assert_eq!(resolved.source, JournalSource::Frontmatter);
}

#[test]
fn bad_frontmatter_entries_say_why() {
    let root = ReportRoot::new(Box::new(books()));
    let report = vp("reports/r.md");
    let why = |entry: &str| match root.resolve_journals(&report, &frontmatter(&[entry])) {
        Err(InputsError::BadEntry { why, .. }) => why,
        other => panic!("{entry}: {other:?}"),
    };
    assert!(why("../../etc/passwd.journal").contains("inside the report folder"));
    assert!(why("~/books.journal").contains("inside the report folder"));
    assert!(why("//server/share/x.journal").contains("inside the report folder"));
    assert!(why("C:/x.journal").contains("inside the report folder"));
    assert!(why("../shared/x.args").contains("must end in"));
    assert!(why("../missing.journal").contains("was not found"));
    assert!(why("").contains("empty"));
}

#[test]
fn the_only_standalone_journal_is_the_fallback() {
    let root = ReportRoot::new(Box::new(books()));
    assert_eq!(root.standalone_journals(), [vp("all.journal")]);
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("all.journal")]);
    assert_eq!(resolved.source, JournalSource::OnlyStandalone);
}

#[test]
fn ledgeline_toml_wins_over_the_only_standalone_journal() {
    // Patrick, 2026-12-07: an explicit setting beats a guess.
    let vault = books()
        .with_file("other.txt", "")
        .with_file("ledgeline.toml", "[reporter]\njournal = \"all.journal\"\n");
    let root = ReportRoot::new(Box::new(vault));
    assert_eq!(root.standalone_journals(), [vp("all.journal")]);
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.source, JournalSource::Settings);
}

#[test]
fn several_standalone_journals_need_a_choice_or_ledgeline_toml() {
    let vault = books().with_file("other.journal", TXN);
    let root = ReportRoot::new(Box::new(vault));
    match root.resolve_journals(&vp("reports/r.md"), &Frontmatter::default()) {
        Err(error @ InputsError::NoJournal { .. }) => {
            let text = error.to_string();
            assert!(text.contains("all.journal, other.journal"), "{text}");
            assert!(text.contains("journal:"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    let vault = books().with_file("other.journal", TXN).with_file(
        "ledgeline.toml",
        "[reporter]\njournal = \"other.journal\"\n",
    );
    let root = ReportRoot::new(Box::new(vault));
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("other.journal")]);
    assert_eq!(resolved.source, JournalSource::Settings);
}

#[test]
fn a_broken_ledgeline_toml_is_reported_only_when_needed() {
    let vault = books()
        .with_file("other.journal", TXN)
        .with_file("ledgeline.toml", "[reporter\n");
    let root = ReportRoot::new(Box::new(vault));
    assert!(matches!(
        root.resolve_journals(&vp("reports/r.md"), &Frontmatter::default()),
        Err(InputsError::Settings(_))
    ));
    // Not consulted when the report names its journal.
    assert!(
        root.resolve_journals(&vp("reports/r.md"), &frontmatter(&["/other.journal"]))
            .is_ok()
    );
}

#[test]
fn no_journal_at_all() {
    let root = ReportRoot::new(Box::new(MemVault::new().with_file("r.md", "")));
    let error = root
        .resolve_journals(&vp("r.md"), &Frontmatter::default())
        .expect_err("nothing to read");
    assert!(error.to_string().contains("none was found"), "{error}");
}

#[test]
fn preflight_records_every_source_with_its_fingerprint() {
    let root = ReportRoot::new(Box::new(books()));
    let inputs = root.preflight(&[vp("all.journal")]).expect("passes");
    let paths: Vec<&str> = inputs.sources().iter().map(|s| s.path.as_str()).collect();
    assert_eq!(
        paths,
        ["all.journal", "money.journal", "habits/days.timedot"]
    );
    assert!(inputs.sources().iter().all(|s| !s.revision.is_empty()));
    assert_eq!(
        inputs.local_files(),
        None,
        "an in-memory vault has no local files"
    );
}

#[test]
fn preflight_refuses_an_include_out_of_the_root_and_hides_the_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books).expect("mkdir");
    std::fs::write(dir.path().join("secret.journal"), TXN).expect("write");
    for (name, include) in [
        ("up.journal", "include ../secret.journal"),
        ("etc.journal", "include ../../../../../../etc/hosts"),
        ("absolute.journal", "include /etc/hosts"),
        ("home.journal", "include ~/secret.journal"),
    ] {
        std::fs::write(books.join(name), format!("{include}\n{TXN}")).expect("write");
        let root = ReportRoot::local(&books);
        match root.preflight(&[vp(name)]) {
            Err(error @ InputsError::Refused { .. }) => {
                let text = error.to_string();
                let canonical = std::fs::canonicalize(&books).expect("canonical");
                assert!(
                    !text.contains(&*canonical.to_string_lossy()),
                    "{name}: the root is redacted: {text}"
                );
                assert!(text.contains("did not run"), "{text}");
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_journal_out_of_the_root_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books).expect("mkdir");
    std::fs::write(dir.path().join("secret.journal"), TXN).expect("write");
    std::os::unix::fs::symlink(
        dir.path().join("secret.journal"),
        books.join("link.journal"),
    )
    .expect("symlink");
    std::fs::write(
        books.join("main.journal"),
        format!("include link.journal\n{TXN}"),
    )
    .expect("write");
    let root = ReportRoot::local(&books);
    assert!(matches!(
        root.preflight(&[vp("main.journal")]),
        Err(InputsError::Refused { .. })
    ));
    let error = root
        .resolve_journals(&vp("r.md"), &frontmatter(&["link.journal"]))
        .expect_err("a link out as the journal itself");
    assert!(
        error.to_string().contains("outside the report folder"),
        "{error}"
    );
}

#[test]
fn preflight_on_a_local_root_gives_hledger_its_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.journal"), TXN).expect("write");
    let root = ReportRoot::local(dir.path());
    let inputs = root.preflight(&[vp("main.journal")]).expect("passes");
    let canonical = std::fs::canonicalize(dir.path()).expect("canonical");
    assert_eq!(
        inputs.local_files(),
        Some(&[canonical.join("main.journal")][..])
    );
    assert_eq!(inputs.root(), canonical);
}

#[test]
fn args_files_resolve_from_the_report_folder() {
    let vault = books().with_file("reports/local.args", "-W\n");
    let root = ReportRoot::new(Box::new(vault));
    let args = root.args(&vp("reports/r.md"));
    assert_eq!(args.report_dir(), "reports");
    let words = crate::BlockBody::parse("bal @local.args @/shared/x.args")
        .words(&args)
        .expect("expanded");
    assert_eq!(words, ["bal", "-W", "-M"]);
}

#[test]
fn reports_are_markdown_files_of_type_report_outside_hidden_folders() {
    let vault = books()
        .with_file("notes.md", "---\ntitle: not a report\n---\n")
        .with_file(".hidden/r.md", "---\ntype: report\n---\n")
        .with_file("node_modules/r.md", "---\ntype: report\n---\n")
        .with_file("deep/er/x.MD", "---\ntype: report\n---\n");
    let root = ReportRoot::new(Box::new(vault));
    let (reports, truncated) = root.report_paths();
    assert_eq!(reports, [vp("deep/er/x.MD"), vp("reports/r.md")]);
    assert!(!truncated);
}
