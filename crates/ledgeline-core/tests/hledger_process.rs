//! `ledgeline_core::hledger`'s runner, against real child processes: the
//! scrubbed environment (plan 57 R1), the output cap, and — when
//! `$LEDGELINE_HLEDGER` names one — a real hledger through the runner and the
//! decoder together.
//!
//! Unix only: the stand-ins for hledger are `#!/bin/sh` scripts. Needs the
//! `process` feature (`ledgeline`'s `external-tools` turns it on in a
//! workspace build); without it there is nothing to run.
//!
//! # Env-var isolation: a child test, not `set_var`
//!
//! Proving that `LEDGER_FILE` does not reach hledger needs a parent process
//! that HAS it. Setting it on this one would race every other test thread
//! (and `std::env::set_var` is `unsafe` in edition 2024), so
//! [`the_child_sees_only_the_allowlist`] re-executes this test binary with the
//! variables set for that child alone, running only the `#[ignore]`d
//! [`child_reports_what_hledger_would_see`] — the pattern
//! `crates/ledgeline-server/tests/prefs.rs` uses.

#![cfg(all(unix, feature = "process"))]

use ledgeline_core::hledger::{ENV_ALLOWLIST, Hledger, HledgerError, json::BalanceReport};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Hands the child test its stand-in script (and is itself not allowlisted,
/// so the stand-in must not see it either).
const SCRIPT_ENV: &str = "LEDGELINE_CORE_TEST_ENV_SCRIPT";

/// Variables set on the child test that must NOT reach hledger.
const FORBIDDEN: &[(&str, &str)] = &[
    ("LEDGER_FILE", "/elsewhere/main.journal"),
    ("HLEDGER_OPTS", "--auto"),
    ("HLEDGER_ANYTHING", "1"),
    ("LEDGELINE_IGNORE_USER_HLEDGER_CONF", "1"),
    ("XDG_CONFIG_HOME", "/elsewhere/config"),
    ("COLUMNS", "40"),
    ("SOME_ARBITRARY_VARIABLE", "leak"),
];

/// Allowlisted variables set on the child test, which must arrive intact.
const PASSED: &[(&str, &str)] = &[
    ("TZ", "Pacific/Auckland"),
    ("LANG", "en_NZ.UTF-8"),
    ("LC_TIME", "en_GB.UTF-8"),
];

/// What a shell adds to its own exported set, whatever it was handed.
const SHELL_ADDED: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_"];

/// Write an executable `#!/bin/sh` script.
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write the script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// The names in `export -p` output: dash writes `export NAME='v'`, bash
/// `export NAME="v"` (as `sh`) or `declare -x NAME="v"`.
fn exported_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            line.strip_prefix("export ")
                .or_else(|| line.strip_prefix("declare -x "))
        })
        .map(|rest| rest.split('=').next().unwrap_or(rest).trim().to_string())
        .collect()
}

#[test]
fn the_child_sees_only_the_allowlist() {
    let dir = TempDir::new().expect("tempdir");
    let reporter = script(
        dir.path(),
        "hledger",
        "export -p\necho ---\nfor name in TZ LANG LC_TIME; do eval \"printf '%s=%s\\n' $name \\\"\\${$name-<unset>}\\\"\"; done",
    );
    let mut child = Command::new(std::env::current_exe().expect("this test binary"));
    child
        .args([
            "--exact",
            "child_reports_what_hledger_would_see",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SCRIPT_ENV, &reporter);
    for (name, value) in FORBIDDEN.iter().chain(PASSED) {
        child.env(name, value);
    }
    let output = child.output().expect("the child test runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("1 passed"),
        "the child test must actually have run: {stdout}"
    );
}

/// Run by [`the_child_sees_only_the_allowlist`] with the variables set; does
/// nothing when run without them.
#[test]
#[ignore = "run as a child of the_child_sees_only_the_allowlist"]
fn child_reports_what_hledger_would_see() {
    let Some(reporter) = std::env::var_os(SCRIPT_ENV) else {
        return;
    };
    let output = Hledger::for_tests(Path::new(&reporter))
        .invoke(["balance"])
        .run()
        .expect("the stand-in runs");
    assert!(output.success(), "{}", output.stderr_lossy());
    let text = output.stdout_lossy();
    let (exported, values) = text.split_once("---\n").expect("both halves");
    let names = exported_names(exported);

    for (name, _) in FORBIDDEN {
        assert!(
            !names.iter().any(|seen| seen == name),
            "{name} leaked: {names:?}"
        );
    }
    assert!(
        !names.iter().any(|seen| seen == SCRIPT_ENV),
        "{SCRIPT_ENV} leaked"
    );
    let unexpected: Vec<&String> = names
        .iter()
        .filter(|name| {
            !ENV_ALLOWLIST.contains(&name.as_str()) && !SHELL_ADDED.contains(&name.as_str())
        })
        .collect();
    assert!(
        unexpected.is_empty(),
        "only the allowlist may reach hledger: {unexpected:?}"
    );

    for (name, value) in PASSED {
        assert!(
            values.lines().any(|line| line == format!("{name}={value}")),
            "{name} must arrive as {value}: {values}"
        );
    }
    for name in ["PATH", "HOME"] {
        assert_eq!(
            names.iter().any(|seen| seen == name),
            std::env::var_os(name).is_some(),
            "{name} passes through exactly when it is set"
        );
    }
}

#[test]
fn output_past_the_cap_kills_the_child() {
    let dir = TempDir::new().expect("tempdir");
    let endless = script(
        dir.path(),
        "endless",
        "while :; do echo 0123456789012345678901234567890123456789; done",
    );
    let started = Instant::now();
    let result = Hledger::for_tests(&endless)
        .invoke(["print"])
        .timeout(Duration::from_secs(20))
        .max_output(10_000)
        .run();
    assert_eq!(
        result.map(|output| output.stdout.len()),
        Err(HledgerError::OutputTooLarge { limit: 10_000 })
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "killed at the cap, not at the timeout: {:?}",
        started.elapsed()
    );

    let noisy = script(dir.path(), "noisy", "printf 'x%.0s' $(seq 1 100) >&2");
    assert_eq!(
        Hledger::for_tests(&noisy)
            .invoke(["check"])
            .max_output(50)
            .run()
            .map(|output| output.status.success()),
        Err(HledgerError::OutputTooLarge { limit: 50 }),
        "stderr is capped too"
    );
}

#[test]
fn output_within_the_cap_is_whole_and_no_cap_is_the_default() {
    let dir = TempDir::new().expect("tempdir");
    let hello = script(dir.path(), "hello", "printf 'hello\\n'");
    let exact = Hledger::for_tests(&hello)
        .invoke(["print"])
        .max_output(6)
        .run()
        .expect("at the cap is allowed");
    assert_eq!(exact.stdout_lossy(), "hello\n");
    assert_eq!(
        Hledger::for_tests(&hello)
            .invoke(["print"])
            .max_output(5)
            .run()
            .map(|output| output.stdout),
        Err(HledgerError::OutputTooLarge { limit: 5 })
    );

    let large = script(
        dir.path(),
        "large",
        "i=0; while [ $i -lt 5000 ]; do echo 0123456789012345678901234567890123456789; i=$((i+1)); done",
    );
    let uncapped = Hledger::for_tests(&large)
        .invoke(["print"])
        .run()
        .expect("no cap by default");
    assert_eq!(uncapped.stdout.len(), 5000 * 41);
}

/// A real hledger, found the way a host finds it, run through the runner and
/// read by the decoder. Skipped when `$LEDGELINE_HLEDGER` is unset (the Nix
/// test sandbox has no hledger; `just test` sets it from the dev shell).
#[test]
fn a_real_hledger_runs_and_its_answer_decodes() {
    let Some(binary) = std::env::var_os("LEDGELINE_HLEDGER").filter(|value| !value.is_empty())
    else {
        eprintln!("skipped: $LEDGELINE_HLEDGER is not set");
        return;
    };
    let hledger = Hledger::resolve([PathBuf::from(binary)]).expect("a usable hledger");
    let journal =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hledger-json/books/all.journal");
    let output = hledger
        .invoke(["balance", "-f"])
        .arg(&journal)
        .args(["-O", "json"])
        .max_output(1 << 20)
        .run()
        .expect("hledger runs");
    assert!(output.success(), "{}", output.stderr_lossy());
    let report: BalanceReport =
        serde_json::from_str(&output.stdout_lossy()).expect("a balance report");
    let checking = report
        .rows
        .iter()
        .find(|row| row.name == "assets:checking")
        .expect("assets:checking");
    assert_eq!(checking.amounts[0].quantity.mantissa, 145_790);
}
