//! `HledgerEngine` end to end: pre-flight, run, decode, cache.
//!
//! - The real-hledger tests are gated on `LEDGELINE_HLEDGER` (the binary to
//!   run) and skip cleanly without it; the nix `tests` check sets it.
//! - The cache tests use a stand-in `#!/bin/sh` hledger that counts its own
//!   invocations, so they run everywhere on Unix with no hledger at all.
#![cfg(feature = "hledger")]

use std::path::{Path, PathBuf};

use ledgeline_core::hledger::Hledger;
use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, EngineError, HledgerEngine};
use reporter_core::{BlockBody, DataSpec, ReportRoot, TableKind};

fn spec(source: &str) -> DataSpec {
    BlockBody::parse(source)
        .data_spec(&reporter_core::NoArgsFiles)
        .unwrap_or_else(|e| panic!("{source}: {e}"))
}

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).expect("a vault path")
}

fn real_hledger() -> Option<PathBuf> {
    let path = std::env::var_os("LEDGELINE_HLEDGER").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(path))
}

/// hledger's own table and the native one agree on what a report at cost
/// converted, and on the commodity a chart of it shows.
#[test]
fn both_engines_know_what_a_report_converted() {
    let Some(hledger) = real_hledger() else {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
        return;
    };
    let dir = tempfile::tempdir().expect("a scratch folder");
    std::fs::write(
        dir.path().join("usage.journal"),
        "P 2026-01-01 HRS EUR 2.00\n\n2026-10-01 usage\n    (usage:alder)  900 HRS\n    \
         (usage:basil)  4 HRS @@ $20.00\n    (usage:cedar)  7 TRIPS\n",
    )
    .expect("journal");
    let engine = HledgerEngine::resolve([hledger]).expect("hledger resolves");
    let root = ReportRoot::local(dir.path());
    let inputs = root.preflight(&[vp("usage.journal")]).expect("pre-flight");
    for (source, shown) in [
        ("bal ^usage -M -B", "$"),
        ("bal ^usage -M -V", "EUR"),
        ("bal ^usage -M -X EUR", "EUR"),
        ("bal ^usage -M", "HRS"),
    ] {
        let DataSpec::Hledger(spec) = spec(source) else {
            panic!("{source} is an hledger command");
        };
        let theirs = engine.run_on_hledger(&spec, &inputs).expect(source);
        let ours = engine.run(&DataSpec::Hledger(spec), &inputs).expect(source);
        assert_eq!(theirs.converted, ours.converted, "{source}");
        assert_eq!(theirs.default_commodity(), Some(shown), "{source}");
        assert_eq!(ours.default_commodity(), Some(shown), "{source}");
    }
}

#[test]
fn real_hledger_runs_every_report_shape() {
    let Some(hledger) = real_hledger() else {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
        return;
    };
    let engine = HledgerEngine::resolve([hledger]).expect("hledger resolves");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/s3");
    let root = ReportRoot::local(&fixtures);
    let inputs = root.preflight(&[vp("all.journal")]).expect("pre-flight");
    // The two engines agree on the books' `print`.
    let DataSpec::Hledger(print) = spec("print") else {
        panic!("print is an hledger command");
    };
    assert_eq!(engine.compare_engines(&print, &inputs), Some(Vec::new()));
    for (source, kind) in [
        ("bal", TableKind::Balance),
        ("bal -M --pivot color expenses", TableKind::Periodic),
        ("bal -M --budget -b 2026-10 -e 2027-01", TableKind::Budget),
        (
            "bal -D --count habits -b 2026-12-01 -e 2026-12-04",
            TableKind::Periodic,
        ),
        ("reg fitness", TableKind::Register),
        ("areg assets:checking", TableKind::Aregister),
        ("print", TableKind::Transactions),
        ("is -M", TableKind::Compound),
    ] {
        let table = engine
            .run(&spec(source), &inputs)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(table.kind, kind, "{source}");
    }
    // An `inacct:` query runs on hledger (core computes plain `reg` itself), so
    // it is cached.
    engine
        .run(&spec("reg fitness inacct:fitness"), &inputs)
        .expect("runs");
    let before = engine.cache_stats();
    engine
        .run(&spec("reg fitness inacct:fitness"), &inputs)
        .expect("cached");
    assert_eq!(engine.cache_stats().hits, before.hits + 1);

    // An hledger error comes back with the root redacted.
    let error = engine
        .run(&spec("bal -b nonsense-date-words"), &inputs)
        .expect_err("a bad date");
    let canonical = std::fs::canonicalize(&fixtures).expect("canonical");
    match &error {
        EngineError::Failed { stderr } => {
            assert!(!stderr.contains(&*canonical.to_string_lossy()), "{stderr}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn reporter_commands_run_natively_without_hledger() {
    // No hledger at all: the engine hands Reporter's own commands to its
    // native engine, which needs none.
    let engine = HledgerEngine::new(Hledger::for_tests(Path::new("/nonexistent/hledger")));
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("a.journal"),
        "account assets:receivable  ; type: A\n\n2026-01-01 Acme  ; invoice:1, customer:Acme\n    \
         assets:receivable  $10\n    revenue\n",
    )
    .expect("write");
    let inputs = ReportRoot::local(dir.path())
        .preflight(&[vp("a.journal")])
        .expect("pre-flight");
    let table = engine
        .run(&spec("balances receivable -e 2026-02-01"), &inputs)
        .expect("native");
    assert_eq!(table.rows[0].name, "Acme");
    // `print` and `bal` are computed natively too; what core doesn't
    // compute yet still needs hledger.
    let table = engine.run(&spec("print"), &inputs).expect("native print");
    assert_eq!(table.kind, TableKind::Transactions);
    let table = engine.run(&spec("bal"), &inputs).expect("native bal");
    assert_eq!(table.kind, TableKind::Balance);
    for source in ["bal inacct:a", "print inacct:a"] {
        let error = engine.run(&spec(source), &inputs).expect_err("no hledger");
        assert!(
            matches!(error, EngineError::Hledger(_)),
            "{source}: {error:?}"
        );
    }
}

/// With a day set, both engines read a relative period from it, and a
/// block's own `--today` still wins.
#[test]
fn both_engines_count_from_the_day_they_are_given() {
    let Some(hledger) = real_hledger() else {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
        return;
    };
    let dir = tempfile::tempdir().expect("a scratch folder");
    std::fs::write(
        dir.path().join("spring.journal"),
        "2026-03-02 x\n    (garden)  $5.00\n\n2026-05-04 y\n    (garden)  $7.00\n",
    )
    .expect("journal");
    let engine = HledgerEngine::resolve([hledger])
        .expect("hledger resolves")
        .with_today("2026-03-10");
    let root = ReportRoot::local(dir.path());
    let inputs = root.preflight(&[vp("spring.journal")]).expect("pre-flight");
    for (source, amount) in [
        ("bal -p thismonth", "$5.00"),
        ("bal -p thismonth --today 2026-05-20", "$7.00"),
    ] {
        let DataSpec::Hledger(spec) = spec(source) else {
            panic!("{source} is an hledger command");
        };
        let theirs = engine.run_on_hledger(&spec, &inputs).expect(source);
        let ours = engine.run(&DataSpec::Hledger(spec), &inputs).expect(source);
        for table in [&theirs, &ours] {
            let text = table.to_markdown();
            assert!(
                text.contains(&format!("| garden | {amount} |")),
                "{source}: {text}"
            );
        }
    }
}

#[cfg(unix)]
mod fake {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in hledger: answers `--version` like hledger 2.0; any other
    /// call appends a line to `count` and runs `body`.
    fn fake_hledger(dir: &Path, body: &str) -> (PathBuf, PathBuf) {
        let script = dir.join("hledger");
        let count = dir.join("count");
        let text = format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = \"--version\" ]; then echo 'hledger 2.0'; \
             exit 0; fi\ndone\necho run >> '{}'\n{body}\n",
            count.display()
        );
        std::fs::write(&script, text).expect("write the script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        (script, count)
    }

    fn runs(count: &Path) -> usize {
        std::fs::read_to_string(count).map_or(0, |text| text.lines().count())
    }

    /// A balance report's JSON. The tests below run `bal inacct:a`, which core
    /// doesn't compute, so it reaches the stand-in.
    const BALANCE: &str = r#"printf '%s' '[[["a","a",0,[]]],[]]'"#;

    #[test]
    fn the_cache_hits_until_any_source_changes() {
        let tools = tempfile::tempdir().expect("tempdir");
        let books = tempfile::tempdir().expect("tempdir");
        let (script, count) = fake_hledger(tools.path(), BALANCE);
        std::fs::write(books.path().join("all.journal"), "include inc.journal\n").expect("write");
        let included = books.path().join("inc.journal");
        std::fs::write(&included, "2026-01-01 x\n    (a)  1\n").expect("write");

        let engine = HledgerEngine::resolve([script]).expect("the stand-in resolves");
        let root = ReportRoot::local(books.path());
        let run = |source: &str| {
            let inputs = root.preflight(&[vp("all.journal")]).expect("pre-flight");
            engine.run(&spec(source), &inputs).expect("runs")
        };

        run("bal inacct:a");
        assert_eq!(runs(&count), 1);
        run("bal inacct:a");
        assert_eq!(runs(&count), 1, "unchanged books: a cache hit");
        run("bal inacct:a -M");
        assert_eq!(runs(&count), 2, "a different spec is a miss");

        // The same bytes written again are still the same books.
        std::fs::write(&included, "2026-01-01 x\n    (a)  1\n").expect("rewrite");
        run("bal inacct:a");
        assert_eq!(runs(&count), 2);

        // A change to an INCLUDED file invalidates.
        std::fs::write(&included, "2026-01-01 x\n    (a)  2\n").expect("edit");
        run("bal inacct:a");
        assert_eq!(runs(&count), 3);
        let stats = engine.cache_stats();
        assert_eq!((stats.hits, stats.misses), (2, 3));
    }

    /// The inputs are checked again right before each run: what was safe
    /// when they were made may not be any more.
    #[test]
    fn files_that_changed_since_the_preflight_are_checked_before_hledger_reads_them() {
        let tools = tempfile::tempdir().expect("tempdir");
        let books = tempfile::tempdir().expect("tempdir");
        let (script, count) = fake_hledger(tools.path(), BALANCE);
        let file = |name: &str, text: &str| {
            std::fs::write(books.path().join(name), text).expect("write");
        };
        file("all.journal", "include data/a.csv\ninclude more/*\n");
        for folder in ["data", "more"] {
            std::fs::create_dir(books.path().join(folder)).expect("mkdir");
        }
        file("more/a.journal", "2026-01-01 x\n    (a)  1\n");
        file("data/a.csv", "2026-01-01,x,1\n");
        let rules = "fields date, description, amount\naccount1 a\n";
        file("data/a.csv.rules", rules);
        let engine = HledgerEngine::resolve([script]).expect("the stand-in resolves");
        let inputs = ReportRoot::local(books.path())
            .preflight(&[vp("all.journal")])
            .expect("pre-flight");
        let run = |source: &str| engine.run(&spec(source), &inputs);

        // Changed, and still safe: hledger answers, but for other files than
        // the ones the result would be kept under.
        file("data/a.csv", "2026-01-01,x,2\n");
        for expected in 1..=2 {
            run("bal inacct:a").expect("runs");
            assert_eq!(runs(&count), expected, "not cached");
        }

        // A command in the rules, a new file the wildcard matches, rules gone.
        let refused = |why: &str| {
            let error = run("bal inacct:a").expect_err("refused").to_string();
            assert!(error.contains(why), "{error}");
            assert_eq!(runs(&count), 2, "hledger must not run");
        };
        file(
            "data/a.csv.rules",
            &format!("source | touch canary\n{rules}"),
        );
        refused("never runs a command");
        file("data/a.csv.rules", rules);
        file("more/b.rules", &format!("source | touch canary\n{rules}"));
        refused("never runs a command");
        std::fs::remove_file(books.path().join("more/b.rules")).expect("remove");
        std::fs::remove_file(books.path().join("data/a.csv.rules")).expect("remove");
        refused("which was not found");

        // Back as they were: nothing was cached under a wrong key.
        file("data/a.csv", "2026-01-01,x,1\n");
        file("data/a.csv.rules", rules);
        run("bal inacct:a").expect("runs");
        run("bal inacct:a").expect("cached");
        assert_eq!(runs(&count), 3);
    }

    #[test]
    fn a_failure_is_redacted_and_not_cached() {
        let tools = tempfile::tempdir().expect("tempdir");
        let books = tempfile::tempdir().expect("tempdir");
        let canonical = std::fs::canonicalize(books.path()).expect("canonical");
        let (script, count) = fake_hledger(
            tools.path(),
            &format!(
                "echo 'hledger: Error: {}/all.journal:1:1: bad' >&2\nexit 1",
                canonical.display()
            ),
        );
        std::fs::write(books.path().join("all.journal"), "").expect("write");
        let engine = HledgerEngine::resolve([script]).expect("resolves");
        let inputs = ReportRoot::local(books.path())
            .preflight(&[vp("all.journal")])
            .expect("pre-flight");
        for expected in 1..=2 {
            match engine.run(&spec("bal inacct:a"), &inputs) {
                Err(EngineError::Failed { stderr }) => {
                    assert_eq!(stderr, "hledger: Error: all.journal:1:1: bad");
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(runs(&count), expected, "failures are never cached");
        }
    }

    #[test]
    fn a_native_refusal_shows_hledgers_own_message() {
        // A failed balance assertion: the native engine refuses too, but the
        // user reads hledger's error, so hledger runs.
        let tools = tempfile::tempdir().expect("tempdir");
        let books = tempfile::tempdir().expect("tempdir");
        let (script, count) = fake_hledger(
            tools.path(),
            "echo 'hledger: Error: balance assertion failed' >&2\nexit 1",
        );
        std::fs::write(
            books.path().join("all.journal"),
            "2026-01-01 x\n    a  $1  = $2\n    b\n",
        )
        .expect("write");
        let engine = HledgerEngine::resolve([script]).expect("resolves");
        let inputs = ReportRoot::local(books.path())
            .preflight(&[vp("all.journal")])
            .expect("pre-flight");
        match engine.run(&spec("print"), &inputs) {
            Err(EngineError::Failed { stderr }) => {
                assert_eq!(stderr, "hledger: Error: balance assertion failed");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(runs(&count), 1);
    }

    #[test]
    fn comparing_the_engines_shows_where_they_differ() {
        // A stand-in that answers `print` with no transactions: the native
        // engine's rows are the difference. An `inacct:` query isn't computed
        // natively, so there is nothing to compare.
        let tools = tempfile::tempdir().expect("tempdir");
        let books = tempfile::tempdir().expect("tempdir");
        let (script, _) = fake_hledger(tools.path(), "printf '%s' '[]'");
        std::fs::write(
            books.path().join("all.journal"),
            "2026-01-01 x\n    a  $1\n    b\n",
        )
        .expect("write");
        let engine = HledgerEngine::resolve([script]).expect("resolves");
        let inputs = ReportRoot::local(books.path())
            .preflight(&[vp("all.journal")])
            .expect("pre-flight");
        let hledger = |source: &str| match spec(source) {
            DataSpec::Hledger(hledger) => hledger,
            DataSpec::Native(_) => panic!("{source}: not an hledger command"),
        };
        let differences = engine
            .compare_engines(&hledger("print"), &inputs)
            .expect("print is computed natively");
        assert!(!differences.is_empty());
        assert_eq!(
            engine.compare_engines(&hledger("reg inacct:a"), &inputs),
            None
        );
    }

    #[test]
    fn json_that_is_not_a_report_is_a_decode_error() {
        let tools = tempfile::tempdir().expect("tempdir");
        let books = tempfile::tempdir().expect("tempdir");
        let (script, _) = fake_hledger(tools.path(), "printf '%s' '{}'");
        std::fs::write(books.path().join("all.journal"), "").expect("write");
        let engine = HledgerEngine::resolve([script]).expect("resolves");
        let inputs = ReportRoot::local(books.path())
            .preflight(&[vp("all.journal")])
            .expect("pre-flight");
        let error = engine
            .run(&spec("reg inacct:a"), &inputs)
            .expect_err("not JSON rows");
        assert!(matches!(error, EngineError::Decode(_)), "{error:?}");
    }
}
