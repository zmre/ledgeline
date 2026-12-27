//! Setup, updates and removal over a folder in memory and on disk, and the
//! default rules against hledger itself (skipped without `LEDGELINE_HLEDGER`).

use ledgeline_core::Dec;
use ledgeline_core::vault::{Availability, LocalVault, MemVault};

use super::*;
use crate::track::{Kind, Trackers};

const MAIN: &str = "; mine\ncommodity 1.0 min\n\ninclude prices.journal\n\n\
                    2026-12-01 Yoga\n    (habits:yoga)  30 min\n";

fn vault() -> MemVault {
    MemVault::new()
        .with_file("main.journal", MAIN)
        .with_file("prices.journal", "")
}

fn books(vault: MemVault) -> (Arc<MemVault>, HealthBooks) {
    let vault = Arc::new(vault);
    let main = VaultPath::new("main.journal").expect("path");
    (
        Arc::clone(&vault),
        HealthBooks::new(vault as Arc<dyn Vault>, main),
    )
}

fn setup() -> Setup {
    Setup {
        folder: "health".into(),
        journal: "main.journal".into(),
        data: DATA.iter().map(|d| d.id.to_string()).collect(),
        units: Units::Us,
        start: "2025-12-25".into(),
        steps_goal: Some(10_000),
        exercise_goal: Some(30),
        writer: "iPhone A1".into(),
        feed: Feed::Include,
    }
}

fn importing() -> Setup {
    Setup {
        feed: Feed::Import,
        ..setup()
    }
}

fn row(metric: &str, day: &str, value: f64) -> Row {
    Row {
        metric: metric.into(),
        day: day.into(),
        start: None,
        value,
        note: String::new(),
    }
}

fn part(data: &str, from: &str, through: &str, rows: Vec<Row>) -> Part {
    Part {
        data: data.into(),
        from: from.into(),
        through: through.into(),
        rows,
    }
}

/// Two days, one in each year, of every figure there is.
fn everything() -> Vec<Part> {
    let days = ["2025-12-31", "2026-12-20"];
    DATA.iter()
        .map(|data| {
            let rows = data
                .metrics
                .iter()
                .flat_map(|metric| {
                    days.iter().enumerate().map(|(at, day)| Row {
                        start: metric.name.contains('*').then(|| format!("{day}T18:00:00")),
                        note: "18.00 outdoor".into(),
                        ..row(&metric.name.replace('*', "running"), day, 50.25 + at as f64)
                    })
                })
                .collect();
            part(data.id, "2025-12-25", "2026-12-24", rows)
        })
        .collect()
}

fn journal(books: &HealthBooks) -> ledgeline_core::model::Journal {
    books.parse(&HashMap::new()).expect("the books read")
}

#[test]
fn setup_puts_every_figure_in_the_books() {
    let (vault, books) = books(vault());
    let plan = books.plan(&setup()).expect("a plan");
    assert_eq!(plan.include, "include health/health.journal");
    assert!(plan.creates.contains(&"health/health-YEAR.csv".to_string()));
    assert_eq!(vault.write_count(), 0, "a plan writes nothing");

    let settings = books.set_up(&setup(), &everything()).expect("set up");
    assert_eq!(books.settings().expect("reads"), Some(settings));
    assert_eq!(
        vault.text("main.journal").expect("there"),
        MAIN.replace(
            "include prices.journal\n",
            "include prices.journal\ninclude health/health.journal\n"
        )
    );
    let journal = journal(&books);
    let ours: Vec<_> = journal
        .findings
        .iter()
        .filter(|f| f.source_file.to_string_lossy().contains("health"))
        .collect();
    assert!(ours.is_empty(), "{ours:?}");
    let figures: usize = DATA.iter().map(|d| d.metrics.len()).sum();
    assert_eq!(journal.transactions.len(), 1 + 2 * figures);
}

#[test]
fn only_the_main_figures_become_trackers() {
    let (_, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    let trackers = Trackers::read(&journal(&books));
    assert_eq!(trackers.warnings, vec![]);
    let of = |name: &str| trackers.get(name).map(|t| t.kind);
    assert_eq!(of("health:steps"), Some(Kind::Sum));
    assert_eq!(of("health:sleep"), Some(Kind::Duration));
    assert_eq!(of("health:resting_hr"), Some(Kind::Level));
    for none in [
        "health",
        "health:sleep:deep",
        "health:awake",
        "health:workout:running:time",
        "health:heart_rate_max",
    ] {
        assert_eq!(of(none), None, "{none}");
    }
    assert!(of("habits:yoga").is_some(), "the user's own are as before");
}

#[test]
fn todays_figure_moves_and_readings_replace_each_other() {
    let (vault, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    let day = |steps: f64| {
        [part(
            "steps",
            "2026-12-07",
            "2026-12-20",
            vec![row("steps", "2026-12-20", steps)],
        )]
    };
    let first = books.write("iPhone A1", &day(1200.0)).expect("writes");
    assert_eq!(first.changed, ["health/health-2026.csv"]);
    books.write("iPhone A1", &day(9000.0)).expect("writes");
    let writes = vault.write_count();
    let again = books.write("iPhone A1", &day(9000.0)).expect("writes");
    assert_eq!((again.changed.len(), vault.write_count()), (0, writes));

    let journal = journal(&books);
    let total = |account: &str| -> Vec<Dec> {
        journal
            .transactions
            .iter()
            .flat_map(|t| &t.postings)
            .filter(|p| p.account.0 == account)
            .flat_map(|p| p.amounts.iter().map(|a| a.quantity))
            .collect()
    };
    assert_eq!(total("health:steps"), [Dec::new(50, 0), Dec::new(9000, 0)]);
}

#[test]
fn a_new_year_starts_its_own_file_with_its_rules() {
    let (vault, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    let new = [part(
        "steps",
        "2026-12-20",
        "2027-01-01",
        vec![
            row("steps", "2026-12-20", 5.0),
            row("steps", "2027-01-01", 7.0),
        ],
    )];
    let written = books.write("iPhone A1", &new).expect("writes");
    assert_eq!(
        written.changed,
        ["health/health-2026.csv", "health/health-2027.csv"]
    );
    assert_eq!(
        vault.text("health/health-2027.csv.rules").as_deref(),
        Some("include health.rules\n")
    );
    let days: Vec<String> = journal(&books)
        .transactions
        .iter()
        .map(|t| t.date.clone())
        .collect();
    assert!(days.contains(&"2027-01-01".to_string()));
}

#[test]
fn only_the_named_device_writes_until_another_takes_over() {
    let (_, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    let steps = [part(
        "steps",
        "2026-12-20",
        "2026-12-20",
        vec![row("steps", "2026-12-20", 5.0)],
    )];
    let refused = books.write("iPad B2", &steps).expect_err("not this one");
    assert!(matches!(refused, HealthError::OtherDevice(who) if who == "iPhone A1"));
    books.take_over("iPad B2").expect("takes over");
    assert!(books.write("iPad B2", &steps).is_ok());
    assert!(books.write("iPhone A1", &steps).is_err());
}

/// A device that starts again picks up at the last day there is, however long
/// ago that was; a line of the user's own isn't one of Reporter's days.
#[test]
fn the_last_day_is_the_latest_figure_of_any_year() {
    let (vault, books) = books(vault());
    assert!(matches!(books.last_day(), Err(HealthError::NotSetUp)));
    books.set_up(&setup(), &everything()).expect("set up");
    assert_eq!(books.last_day().expect("reads"), Some("2026-12-20".into()));

    let of = |text: &str| {
        let path = VaultPath::new("health/health-2026.csv").expect("a path");
        let (_, revision) = vault.read_pinned(&path, None).expect("reads");
        vault
            .replace(&path, text.as_bytes(), &revision)
            .expect("writes");
        books.last_day().expect("reads")
    };
    let mine = "2026-12-24 mood,2026-12-24,mood,4,pts,\n";
    let steps = "2026-10-01 steps,2026-10-01,steps,900,steps,\n";
    assert_eq!(of(&format!("{steps}{mine}")), Some("2026-10-01".into()));
    assert_eq!(of(mine), Some("2025-12-31".into()), "the year before");
}

#[test]
fn nothing_from_health_writes_nothing() {
    let (vault, books) = books(vault());
    let empty = [part("steps", "2026-12-01", "2026-12-24", vec![])];
    assert!(matches!(
        books.set_up(&setup(), &empty),
        Err(HealthError::Nothing)
    ));
    assert_eq!(vault.write_count(), 0);
}

#[test]
fn a_setup_that_fails_takes_its_files_back() {
    // Rows that can't be written fail after the first files are there.
    let (vault, books) = books(vault());
    let mut parts = everything();
    parts[0].rows[1].value = f64::INFINITY;
    assert!(books.set_up(&setup(), &parts).is_err());
    assert_eq!(vault.text("main.journal").as_deref(), Some(MAIN));
    for gone in [
        "health/health.rules",
        "health/health-2025.csv",
        "ledgeline.toml",
    ] {
        assert_eq!(vault.text(gone), None, "{gone}");
    }
    books.set_up(&setup(), &everything()).expect("then works");
}

#[test]
fn what_cant_be_set_up_is_refused_in_words() {
    let with = |change: &dyn Fn(&mut Setup)| {
        let (vault, books) = books(vault().with_file("taken/health.rules", "mine"));
        let mut setup = setup();
        change(&mut setup);
        let refused = books.set_up(&setup, &everything()).map(|_| ());
        assert_eq!(vault.write_count(), 0, "{setup:?}");
        refused.expect_err("refused").to_string()
    };
    for folder in [
        "", ".", "../out", "/tmp/x", ".hidden", "a/.b", "taken", "CON",
    ] {
        with(&|s| s.folder = folder.into());
    }
    assert!(with(&|s| s.folder = "taken".into()).contains("taken/health.rules is already"));
    assert!(with(&|s| s.journal = "other.journal".into()).contains("other.journal"));
    assert!(with(&|s| s.data = vec![]).contains("at least one"));
    assert!(with(&|s| s.data = vec!["mood".into()]).contains("mood"));
    assert!(with(&|s| s.start = "2026-02-30".into()).contains("not a date"));
}

#[test]
fn a_second_setup_is_refused() {
    let (_, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    let other = Setup {
        folder: "other".into(),
        ..setup()
    };
    assert!(matches!(
        books.set_up(&other, &everything()),
        Err(HealthError::AlreadySetUp)
    ));
}

#[test]
fn a_nested_journal_reaches_the_folder() {
    let (vault, books) = books(
        MemVault::new()
            .with_file("main.journal", "include 2026/personal.journal\n")
            .with_file("2026/personal.journal", "; mine"),
    );
    assert_eq!(
        books.journals().expect("reads"),
        ["main.journal", "2026/personal.journal"]
    );
    let nested = Setup {
        journal: "2026/personal.journal".into(),
        ..setup()
    };
    books.set_up(&nested, &everything()).expect("set up");
    assert_eq!(
        vault.text("2026/personal.journal").as_deref(),
        Some("; mine\ninclude ../health/health.journal\n")
    );
    let dashboard = vault.text("health/health.md").expect("there");
    assert!(
        dashboard.contains("journal: ../2026/personal.journal\n"),
        "{dashboard}"
    );
}

#[test]
fn choosing_more_declares_it_and_keeps_edits() {
    let (vault, books) = books(vault());
    let few = Setup {
        data: vec!["steps".into()],
        ..setup()
    };
    let steps = vec![part(
        "steps",
        "2026-12-01",
        "2026-12-20",
        vec![row("steps", "2026-12-20", 5.0)],
    )];
    books.set_up(&few, &steps).expect("set up");
    let mine = vault.text("health/health.journal").expect("there").replace(
        "account health:steps  ; track: sum",
        "account health:steps  ; track: level",
    );
    vault.modify_externally("health/health.journal", &mine);
    let settings = books
        .choose(&["steps".into(), "sleep".into()])
        .expect("chosen");
    assert_eq!(settings.data, ["steps", "sleep"]);
    let after = vault.text("health/health.journal").expect("there");
    assert!(after.contains("account health:steps  ; track: level"));
    assert_eq!(after.matches("account health:steps").count(), 1);
    assert!(after.contains("account health:sleep  ; track: duration, unit: h, better: up\n"));
    assert!(after.ends_with("\ninclude health-*.csv\n"), "{after}");
}

#[test]
fn removing_leaves_the_books_as_they_were() {
    let (vault, books) = books(vault().with_file("health/notes.txt", "mine"));
    books.set_up(&setup(), &everything()).expect("set up");
    books.remove().expect("removed");
    assert_eq!(vault.text("main.journal").as_deref(), Some(MAIN));
    assert_eq!(books.settings().expect("reads"), None);
    assert_eq!(vault.text("health/notes.txt").as_deref(), Some("mine"));
    for gone in [
        JOURNAL,
        RULES,
        DASHBOARD,
        "health-2026.csv",
        "health-2025.csv.rules",
    ] {
        assert_eq!(vault.text(&format!("health/{gone}")), None, "{gone}");
    }
}

/// Files taken out by hand must not leave Health stuck half set up.
#[test]
fn removing_works_when_its_files_are_gone_already() {
    for renamed in [false, true] {
        let dir = tempfile::tempdir().expect("a folder");
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("main.journal"), "include 2026.journal\n").expect("written");
        std::fs::write(
            at("2026.journal"),
            MAIN.replace("include prices.journal\n", ""),
        )
        .expect("written");
        let books = HealthBooks::new(
            Arc::new(LocalVault::new(
                dir.path().canonicalize().expect("canonical"),
            )),
            VaultPath::new("main.journal").expect("path"),
        );
        let setup = Setup {
            journal: "2026.journal".into(),
            ..setup()
        };
        books.set_up(&setup, &everything()).expect("set up");
        std::fs::remove_dir_all(at("health")).expect("removed by hand");
        if renamed {
            std::fs::remove_file(at("2026.journal")).expect("gone");
            std::fs::write(at("2027.journal"), "").expect("written");
            std::fs::write(at("main.journal"), "include 2027.journal\n").expect("written");
        }
        books.remove().expect("removed");
        assert_eq!(books.settings().expect("reads"), None);
        books
            .set_up(
                &Setup {
                    journal: "main.journal".into(),
                    ..setup
                },
                &everything(),
            )
            .expect("set up again");
    }
}

#[test]
fn choosing_never_rewrites_a_file_that_is_not_utf_8() {
    let dir = tempfile::tempdir().expect("a folder");
    std::fs::write(
        dir.path().join("main.journal"),
        MAIN.replace("include prices.journal\n", ""),
    )
    .expect("written");
    let books = HealthBooks::new(
        Arc::new(LocalVault::new(
            dir.path().canonicalize().expect("canonical"),
        )),
        VaultPath::new("main.journal").expect("path"),
    );
    let few = Setup {
        data: vec!["steps".into()],
        ..setup()
    };
    let steps = [part(
        "steps",
        "2026-12-20",
        "2026-12-20",
        vec![row("steps", "2026-12-20", 5.0)],
    )];
    books.set_up(&few, &steps).expect("set up");
    let file = dir.path().join("health/health.journal");
    let mut latin = std::fs::read(&file).expect("read");
    latin.extend_from_slice(b"; caf\xe9\n");
    std::fs::write(&file, &latin).expect("written");
    let error = books.choose(&["steps".into(), "sleep".into()]);
    assert!(
        error.is_err_and(|e| e.to_string().contains("not UTF-8")),
        "refused"
    );
    assert_eq!(std::fs::read(&file).expect("read"), latin);
}

#[test]
fn removing_takes_the_settings_file_only_when_nothing_else_is_in_it() {
    let (vault, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    assert!(vault.text("ledgeline.toml").is_some());
    books.remove().expect("removed");
    assert_eq!(vault.text("ledgeline.toml"), None);

    for mine in ["# Mine.\n", "# Mine.\n\n[ui]\ntheme = \"dark\"\n"] {
        let (vault, books) = self::books(self::vault().with_file("ledgeline.toml", mine));
        books.set_up(&setup(), &everything()).expect("set up");
        books.remove().expect("removed");
        let left = vault.text("ledgeline.toml").expect("still there");
        assert_eq!(left.trim_end(), mine.trim_end());
    }
}

/// Settled days: Ledgeline's sync imports them, so nothing includes them too.
#[test]
fn importing_adds_a_source_and_no_include_of_the_csv() {
    let toml = "[ui]\ntheme = \"dark\"\n";
    let (vault, books) = books(vault().with_file("ledgeline.toml", toml));
    let plan = books.plan(&importing()).expect("a plan");
    assert_eq!(plan.source.as_deref(), Some("health/health-*.csv"));
    let settings = books.set_up(&importing(), &everything()).expect("set up");
    assert_eq!(books.settings().expect("reads"), Some(settings));

    assert_eq!(journal(&books).transactions.len(), 1, "imported later");
    let text = vault.text("health/health.journal").expect("there");
    assert!(!text.contains("include"), "{text}");
    let rules = vault.text("health/health.rules").expect("there");
    assert!(rules.contains("\ndedup uid %id\n"), "{rules}");
    assert_eq!(vault.text("health/health-2026.csv.rules"), None);

    let (sync, warnings) = config::parse(&vault.text("ledgeline.toml").expect("there"));
    assert_eq!(warnings, Vec::<String>::new());
    let source = sync.source(SOURCE).expect("the source");
    assert_eq!(source.watch.as_deref(), Some("health/health-*.csv"));
    assert_eq!(
        (source.rules.as_str(), source.target.as_str()),
        ("health/health.rules", "main.journal")
    );

    let new = [part(
        "steps",
        "2027-01-01",
        "2027-01-01",
        vec![row("steps", "2027-01-01", 7.0)],
    )];
    books.write("iPhone A1", &new).expect("writes");
    assert_eq!(vault.text("health/health-2027.csv.rules"), None);

    books.remove().expect("removed");
    assert_eq!(vault.text("main.journal").as_deref(), Some(MAIN));
    let after = vault.text("ledgeline.toml").expect("there");
    assert!(
        after.starts_with(toml) && !after.contains("health"),
        "{after}"
    );
}

#[test]
fn a_day_the_books_have_already_is_not_counted_twice() {
    let had = format!("{MAIN}\n2026-12-20 steps\n    (health:steps)  900 steps\n");
    let (_, books) = books(vault().with_file("main.journal", &had));
    let refused = books.plan(&setup()).expect_err("twice").to_string();
    assert!(refused.contains("health:steps on 2026-12-20"), "{refused}");
    let later = Setup {
        start: "2026-12-21".into(),
        ..setup()
    };
    assert!(books.plan(&later).is_ok());
    let other = Setup {
        data: vec!["sleep".into()],
        ..setup()
    };
    assert!(books.plan(&other).is_ok());
}

#[test]
fn a_source_of_that_name_is_left_alone() {
    let toml = "[[sync.source]]\nid = \"health\"\nkind = \"csv\"\nwatch = \"in/*.csv\"\n\
                rules = \"in.rules\"\ntarget = \"main.journal\"\n";
    let (_, books) = books(vault().with_file("ledgeline.toml", toml));
    let refused = books.plan(&importing()).expect_err("taken").to_string();
    assert!(refused.contains("a sync source called health"), "{refused}");
    assert!(books.plan(&setup()).is_ok(), "including needs none");
}

#[test]
fn a_file_still_in_the_cloud_is_asked_for_and_not_replaced() {
    let (vault, books) = books(vault());
    books.set_up(&setup(), &everything()).expect("set up");
    vault.set_availability("health/health-2026.csv", Availability::NotDownloaded);
    let steps = [part(
        "steps",
        "2026-12-20",
        "2026-12-20",
        vec![row("steps", "2026-12-20", 5.0)],
    )];
    let away = books.write("iPhone A1", &steps).expect_err("not there yet");
    assert!(
        matches!(&away, HealthError::NotDownloaded(paths) if paths == &["health/health-2026.csv"]),
        "{away:?}"
    );
}

/// The dashboard's blocks all read. (That they draw is the app's to test.)
#[test]
fn the_dashboard_has_no_mistakes() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.journal"), "").expect("journal");
    let root = dir.path().canonicalize().expect("canonical");
    let vault = Arc::new(LocalVault::new(root.clone()));
    let main = VaultPath::new("main.journal").expect("path");
    let books = HealthBooks::new(vault, main);
    books.set_up(&setup(), &everything()).expect("set up");
    let text = std::fs::read_to_string(root.join("health/health.md")).expect("there");
    let report = crate::Report::parse(&text);
    assert_eq!(report.warnings, vec![], "{text}");
    assert_eq!(report.blocks.len(), 7, "{text}");
}

/// hledger reads the whole setup, and its balances are ours.
#[test]
fn hledger_agrees() {
    let Some(hledger) = std::env::var_os("LEDGELINE_HLEDGER").filter(|v| !v.is_empty()) else {
        eprintln!("skipped: LEDGELINE_HLEDGER is not set");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.journal"), "").expect("journal");
    let main = VaultPath::new("main.journal").expect("path");
    let books = HealthBooks::new(
        Arc::new(LocalVault::new(
            dir.path().canonicalize().expect("canonical"),
        )),
        main,
    );
    books.set_up(&setup(), &everything()).expect("set up");
    let run = |args: &[&str]| {
        let out = std::process::Command::new(&hledger)
            .args(["--no-conf", "-f"])
            .arg(dir.path().join("main.journal"))
            .args(args)
            .env_remove("LEDGER_FILE")
            .output()
            .expect("hledger runs");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("UTF-8")
    };
    run(&["check", "commodities"]);
    let balances = run(&["bal", "-N", "--flat"]);
    for (account, balance) in [
        ("health:steps", "101 steps"),
        ("health:sleep:deep", "101.50 h"),
        ("health:resting_hr", "51.2 bpm"),
        ("health:workout:running:distance", "101.50 mi"),
        ("health:workout:running:hr_max", "51.2 bpm"),
    ] {
        let line = balances
            .lines()
            .find(|l| l.ends_with(&format!("  {account}")))
            .unwrap_or_else(|| panic!("no {account} in\n{balances}"));
        assert!(line.contains(balance), "{account}: {line}");
    }
}
