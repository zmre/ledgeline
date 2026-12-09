//! Tests for the preferences store (`src/prefs.rs`) and hledger resolution
//! (`src/hledger.rs`, which runs it through `ledgeline_core::hledger`), WP-11
//! lane A.
//!
//! # Why the modules are included by `#[path]`
//!
//! Both are private modules of the library (`mod prefs;` / `mod hledger;` in
//! `lib.rs`), which is correct — their public surface is the `/api/prefs` and
//! `/api/import/capabilities` routes, not a Rust API — but it means an
//! integration test crate cannot `use ledgeline::prefs`. Compiling the
//! sources into this test binary is the standard way out, and it keeps `lib.rs`
//! unchanged. `crate::prefs` inside `hledger.rs` resolves to the `prefs` module
//! declared below, because this file is the root of the test crate.
//!
//! # Env-var isolation: child processes, not a mutex
//!
//! `$LEDGELINE_CONFIG_DIR` and `$LEDGELINE_HLEDGER` are process-global, and
//! libtest runs tests on threads of ONE process. Two tests setting the same
//! variable race, and a test that sets one while another reads it corrupts a
//! result that will look like a logic bug. Worse, `std::env::set_var` is
//! `unsafe` in edition 2024 precisely because it is not thread-safe, and this
//! codebase does not use `unsafe`.
//!
//! So env-dependent tests never mutate this process's environment. They
//! re-execute THIS test binary as a child ([`run_child`]) with the variables set
//! for that child alone, naming a single `#[ignore]`d test to run. Each child
//! gets a pristine, private environment, so the tests are hermetic, order-
//! independent, and safe to run in parallel — and they exercise the real
//! `std::env::var_os` code path rather than a test-only seam around it.
//!
//! Everything that does NOT need the environment is driven through `load_from` /
//! `store_in`, which take the store path explicitly. That is the same shape
//! `recents.rs`'s own tests use.
//!
//! No test requires a real `hledger`: every resolution test points at a stub
//! written into a tempdir (`common::write_stub`: a shell script, or a batch
//! file on Windows). A test whose stub must do more than print a version banner
//! is a shell script and Unix-only, as are the sibling tests, which need the
//! stub to be a real `hledger.exe` on Windows.

mod common;

// `app_dirs` is the shared shell's (`ledgeline_shell::app_dirs`); naming it
// here is what lets `crate::app_dirs` inside the two sources below resolve.
use ledgeline_shell::app_dirs;

#[path = "../src/prefs.rs"]
mod prefs;

// Off Unix the invocation tests, the only users of most of `Invocation` and
// `Output` here, are compiled out (their stubs are shell scripts), so the
// dead-code lint is relaxed there and only there. The module re-exports the
// runner from `ledgeline_core::hledger` for the whole library, and this file
// names only some of it, hence `unused_imports`.
#[path = "../src/hledger.rs"]
#[cfg_attr(not(unix), allow(dead_code))]
#[allow(unused_imports)]
mod hledger;

use app_dirs::AppDirs;
use common::{stub_path, write_stub};
#[cfg(unix)]
use hledger::NO_CONF;
use hledger::{Hledger, HledgerError, MIN_HLEDGER, Version};
use prefs::{Prefs, PrefsError};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The env var this test file uses to hand a child process its scratch dir,
/// since a child cannot be given a `TempDir` handle.
const CHILD_DIR_ENV: &str = "LEDGELINE_TEST_CHILD_DIR";

/// [`Hledger::resolve`] with the desktop's directories, which is where
/// `$LEDGELINE_HLEDGER` enters resolution ([`AppDirs::from_env`]). Every
/// resolution test goes through this, so the env-var children still exercise
/// the real environment lookup.
fn resolve(prefs: &Prefs) -> Result<Hledger, HledgerError> {
    hledger::resolve(prefs, &AppDirs::from_env())
}

/// Write a non-executable regular file and return its path.
fn write_plain_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, "not a program").expect("write plain file");
    path
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod the stub executable");
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) {}

/// Re-execute this test binary, running exactly the `#[ignore]`d test named
/// `test_name` with `env` applied to the child alone.
///
/// `--exact` pins the name, `--ignored` opts the child test in (it is ignored in
/// a normal run precisely so it only executes here), and `--test-threads=1`
/// keeps the child's output readable when it fails.
///
/// Asserts the child passed, printing its captured output on failure — otherwise
/// a broken child test reports only "exit code 101" with the real assertion
/// message thrown away.
fn run_child(test_name: &str, env: &[(&str, &Path)]) {
    let exe = std::env::current_exe().expect("locate this test binary");
    let mut command = Command::new(exe);
    command.args([test_name, "--exact", "--ignored", "--test-threads=1"]);
    // The child inherits our environment and then overrides these. Any var this
    // suite may have been handed is cleared so a child never sees a stale one.
    command.env_remove("LEDGELINE_CONFIG_DIR");
    command.env_remove("LEDGELINE_HLEDGER");
    command.env_remove(CHILD_DIR_ENV);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command
        .output()
        .expect("re-run this test binary as a child");
    assert!(
        output.status.success(),
        "child test `{test_name}` failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// As [`run_child`], but runs a COPY of this test binary placed in `dir`, so the
/// child's `std::env::current_exe()` resolves inside `dir`.
///
/// This is what makes the sibling-`hledger` step testable. [`run_child`] runs the
/// binary out of `target/…/deps/`, so exercising that step through it would mean
/// writing a stub `hledger` into the build directory — where every other test in
/// this binary would then resolve it too, and where it would be left behind
/// afterwards. Copying into the per-test `TempDir` keeps the assertion hermetic
/// and order-independent, which is the same reason the rest of this file uses
/// child processes at all.
///
/// A Rust test binary links libstd statically, so the copy runs standalone with
/// no `@rpath` fixups.
#[cfg(unix)]
fn run_child_beside(test_name: &str, dir: &Path, env: &[(&str, &Path)]) {
    let exe = std::env::current_exe().expect("locate this test binary");
    let copy = dir.join("ledgeline-test-harness");
    std::fs::copy(&exe, &copy).expect("copy this test binary into the scratch dir");
    make_executable(&copy);

    let mut command = Command::new(&copy);
    command.args([test_name, "--exact", "--ignored", "--test-threads=1"]);
    command.env_remove("LEDGELINE_CONFIG_DIR");
    command.env_remove("LEDGELINE_HLEDGER");
    command.env_remove(CHILD_DIR_ENV);
    for (key, value) in env {
        command.env(key, value);
    }
    let output =
        output_retrying_while_busy(&mut command).expect("re-run the copied test binary as a child");
    assert!(
        output.status.success(),
        "child test `{test_name}` failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Run `command` to completion, waiting out a program the kernel reports as
/// **busy** (`ETXTBSY`).
///
/// [`run_child_beside`] writes a copy of this binary and runs it at once, from a
/// process whose other test threads are forking children of their own. A fork
/// that lands while the copy's write descriptor is open carries it into that
/// child until the child `exec`s, and Linux refuses to run a file anyone holds
/// open for writing. The same race `hledger::spawn_retrying_while_busy` closes
/// for the stubs; the window is microseconds, so a short poll covers it.
#[cfg(unix)]
fn output_retrying_while_busy(command: &mut Command) -> std::io::Result<std::process::Output> {
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match command.output() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < give_up =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            settled => return settled,
        }
    }
}

/// The scratch directory a child was given, or `None` when this test was invoked
/// directly (`cargo test -- --ignored`) rather than by [`run_child`].
///
/// Child tests return early in that case instead of failing: they are not
/// standalone tests, and a bare `--ignored` run should not report a failure for
/// a harness that was never set up.
fn child_dir() -> Option<PathBuf> {
    std::env::var_os(CHILD_DIR_ENV).map(PathBuf::from)
}

// ---------------------------------------------------------------------------
// prefs: round-trip, defaults, forward compatibility
// ---------------------------------------------------------------------------

/// The basic contract: what goes in comes back out, a set path and a cleared
/// one alike.
#[test]
fn prefs_round_trip_through_the_store() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");

    for hledger_path in [Some(stub), None] {
        let written = Prefs { hledger_path };
        prefs::store_in(&store, &written).expect("store valid prefs");
        assert_eq!(
            prefs::load_from(&store),
            written,
            "{written:?} must survive the round trip verbatim"
        );
    }
}

/// An absent store is the "never opened the settings screen" state, and must not
/// leave anything behind on disk.
#[test]
fn a_missing_store_reads_as_defaults() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");

    assert_eq!(prefs::load_from(&store), Prefs::default());
    assert_eq!(Prefs::default().hledger_path, None);
    assert!(!store.exists(), "reading must not create the store");
    assert!(
        !store.with_extension("toml.corrupt").exists(),
        "an absent store is not a corrupt one"
    );
}

/// The stored key is camelCase, matching the `/api/prefs` wire the SPA reads,
/// and the file is TOML a person can read.
#[test]
fn the_stored_toml_uses_camel_case_keys() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");

    prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(stub),
        },
    )
    .expect("store");

    let text = std::fs::read_to_string(&store).expect("read the store back");
    // A plain TOML string; which quotes is toml_edit's choice (a Windows path's
    // `\` makes it a literal `'…'` string).
    assert!(
        text.contains("\nhledgerPath = \"") || text.contains("\nhledgerPath = '"),
        "got: {text}"
    );
    assert!(text.starts_with("# Ledgeline preferences."), "got: {text}");
}

/// Forward compatibility, both directions: a file written by a LATER version
/// carries keys we have never heard of, and one written by an EARLIER version
/// is missing keys we now expect. Neither may fail to load.
#[test]
fn unknown_and_missing_fields_both_load() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");

    std::fs::write(
        &store,
        "futureSetting = \"some value\"\n[futureTable]\nnested = [1, 2, 3]\n",
    )
    .expect("write a forward-compatible store");

    assert_eq!(
        prefs::load_from(&store),
        Prefs { hledger_path: None },
        "unknown keys must be ignored, not rejected"
    );
    assert!(
        !store.with_extension("toml.corrupt").exists(),
        "a readable file with extra keys is not corrupt"
    );

    // An older version's file: no keys at all.
    std::fs::write(&store, "").expect("write an empty file");
    assert_eq!(prefs::load_from(&store), Prefs::default());
}

/// What TOML through `toml_edit` buys over the JSON store: a save from the
/// settings form keeps a person's comments, the key order, and keys this build
/// does not know (a newer build's settings), instead of rewriting the file.
#[test]
fn a_store_keeps_comments_and_unknown_keys() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");
    std::fs::write(
        &store,
        "# my own note\nfutureSetting = 1   # from a newer build\nhledgerPath = \"/old\" # pinned for work\n\n[futureTable]\nx = true\n",
    )
    .expect("write a hand-edited store");

    prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(stub.clone()),
        },
    )
    .expect("store");
    let text = std::fs::read_to_string(&store).expect("read back");
    let quoted = toml_edit::Value::from(stub.to_str().expect("utf-8 temp path")).to_string();
    assert_eq!(
        text,
        format!(
            "# my own note\nfutureSetting = 1   # from a newer build\nhledgerPath = {quoted} # pinned for work\n\n[futureTable]\nx = true\n"
        )
    );

    // Clearing the path removes just that key.
    prefs::store_in(&store, &Prefs::default()).expect("clear");
    let text = std::fs::read_to_string(&store).expect("read back");
    assert!(!text.contains("hledgerPath"), "got: {text}");
    assert!(
        text.contains("# my own note") && text.contains("[futureTable]"),
        "got: {text}"
    );
}

// ---------------------------------------------------------------------------
// prefs: the one-shot migration from prefs.json
// ---------------------------------------------------------------------------

/// The upgrade path. A `prefs.json` from before WP-5 — still carrying the
/// retired `gitAutocommit` — becomes `prefs.toml` holding the same hledger
/// path, and the old file is kept, renamed, byte for byte.
#[test]
fn a_legacy_prefs_json_is_migrated_once_and_kept_aside() {
    for legacy in [
        serde_json::json!(true),
        serde_json::json!(false),
        serde_json::Value::Null,
    ] {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("prefs.toml");
        let json = dir.path().join("prefs.json");
        let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");
        let text = serde_json::json!({ "hledgerPath": stub, "gitAutocommit": legacy }).to_string();
        std::fs::write(&json, &text).expect("write a legacy store");

        assert_eq!(
            prefs::load_from(&store),
            Prefs {
                hledger_path: Some(stub.clone()),
            },
            "the hledger path survives the migration (gitAutocommit: {legacy})"
        );
        let toml = std::fs::read_to_string(&store).expect("prefs.toml written");
        assert!(toml.contains("hledgerPath = "), "got: {toml}");
        assert!(!toml.contains("gitAutocommit"), "got: {toml}");
        assert!(
            !json.exists(),
            "prefs.json is renamed, not left to migrate again"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("prefs.json.migrated"))
                .expect("the old file is kept"),
            text
        );

        // Idempotent: a second load reads prefs.toml and touches nothing.
        assert_eq!(prefs::load_from(&store).hledger_path, Some(stub));
        assert!(!json.exists());
    }
}

/// The migration converts and does not re-validate: probing the binary would
/// EXECUTE it during a startup read. A stale path survives, as any stale path
/// survives `load`, and `Hledger::resolve` falls through it.
#[test]
fn the_migration_never_probes_the_stored_path() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let counter = dir.path().join("runs");
    let impostor = dir.path().join("counting-impostor");
    std::fs::write(
        &impostor,
        format!("#!/bin/sh\nprintf 'x\\n' >> '{}'\n", counter.display()),
    )
    .expect("write counting stub");
    make_executable(&impostor);
    std::fs::write(
        dir.path().join("prefs.json"),
        serde_json::json!({ "hledgerPath": impostor }).to_string(),
    )
    .expect("write a legacy store");

    assert_eq!(prefs::load_from(&store).hledger_path, Some(impostor));
    assert!(!counter.exists(), "the migration must not run the binary");
}

/// `prefs.toml` wins once it exists: a `prefs.json` beside it (restored from a
/// backup, say) is neither read nor touched.
#[test]
fn an_existing_prefs_toml_is_never_overwritten_by_a_migration() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let json = dir.path().join("prefs.json");
    std::fs::write(&store, "hledgerPath = \"/from/toml\"\n").expect("write prefs.toml");
    std::fs::write(&json, r#"{"hledgerPath": "/from/json"}"#).expect("write prefs.json");

    assert_eq!(
        prefs::load_from(&store).hledger_path,
        Some(PathBuf::from("/from/toml"))
    );
    assert_eq!(
        std::fs::read_to_string(&json).expect("untouched"),
        r#"{"hledgerPath": "/from/json"}"#
    );
}

/// An unparseable `prefs.json` is set aside as corrupt, exactly as the JSON
/// store did, and no `prefs.toml` is invented from it.
#[test]
fn a_corrupt_legacy_prefs_json_is_set_aside_not_migrated() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    std::fs::write(dir.path().join("prefs.json"), "{ not json ]").expect("write garbage");

    assert_eq!(prefs::load_from(&store), Prefs::default());
    assert!(!store.exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("prefs.json.corrupt")).expect("kept"),
        "{ not json ]"
    );
}

/// A store through the settings form on a machine that still has only
/// `prefs.json` migrates first, so the legacy file is not left behind
/// unmigrated under a new `prefs.toml`.
#[test]
fn storing_migrates_a_legacy_file_first() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    std::fs::write(
        dir.path().join("prefs.json"),
        r#"{"hledgerPath": "/legacy/hledger"}"#,
    )
    .expect("write a legacy store");

    prefs::store_in(&store, &Prefs::default()).expect("store");
    assert!(dir.path().join("prefs.json.migrated").is_file());
    assert_eq!(prefs::load_from(&store), Prefs::default());
}

// ---------------------------------------------------------------------------
// prefs: the corrupt-store rule
// ---------------------------------------------------------------------------

/// The rule `recents.rs` established and this store inherits: a file we cannot
/// parse is content we FAILED TO READ, not content that is not there. It is
/// moved aside byte-for-byte and defaults are returned, so a settings file is
/// never destroyed by a parse bug.
#[test]
fn a_corrupt_store_is_moved_aside_on_load_and_its_bytes_survive() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let garbage = "hledgerPath = [unclosed";
    std::fs::write(&store, garbage).expect("write garbage");

    assert_eq!(
        prefs::load_from(&store),
        Prefs::default(),
        "an unreadable store reads as defaults"
    );

    let aside = store.with_extension("toml.corrupt");
    assert_eq!(
        std::fs::read_to_string(&aside).expect("the unreadable bytes are kept"),
        garbage,
        "the original bytes must survive in the moved-aside file"
    );
    assert!(!store.exists(), "and the corrupt store itself is gone");
}

/// The same rule on the WRITE path. `store_in` replaces the file wholesale, so
/// a caller that stores without loading first would otherwise be the one path
/// that silently destroys an unparseable file.
#[test]
fn storing_over_a_corrupt_file_preserves_it_too() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let garbage = "\u{feff}not toml = = at all";
    std::fs::write(&store, garbage).expect("write garbage");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");

    prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(stub.clone()),
        },
    )
    .expect("store over a corrupt file");

    assert_eq!(
        std::fs::read_to_string(store.with_extension("toml.corrupt"))
            .expect("the unreadable bytes are kept"),
        garbage
    );
    assert_eq!(
        prefs::load_from(&store).hledger_path,
        Some(stub),
        "and the store recovers rather than staying broken"
    );
}

/// TOML that parses but holds a `hledgerPath` of the wrong TYPE (a number, an
/// array, a table, a boolean) is corrupt too — not something this store wrote
/// or can interpret — and each must take the preserve-and-recover path rather
/// than panicking or reading as defaults-with-the-file-still-there.
#[test]
fn well_formed_toml_of_the_wrong_shape_is_also_corrupt() {
    for (index, garbage) in [
        "hledgerPath = 42\n",
        "hledgerPath = [1, 2, 3]\n",
        "[hledgerPath]\na = 1\n",
        "hledgerPath = true\n",
    ]
    .into_iter()
    .enumerate()
    {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("prefs.toml");
        std::fs::write(&store, garbage).expect("write");

        assert_eq!(prefs::load_from(&store), Prefs::default(), "case {index}");
        assert_eq!(
            std::fs::read_to_string(store.with_extension("toml.corrupt")).expect("kept"),
            garbage,
            "case {index}: {garbage} must be preserved, not overwritten"
        );
    }
}

// ---------------------------------------------------------------------------
// prefs: store-time validation of hledger_path
// ---------------------------------------------------------------------------

/// The whole point of validating at store time: a bad path must be refused HERE,
/// where the user just typed it and the form can say why, rather than persisted
/// and re-surfacing three screens later as "could not run hledger".
///
/// Every rejection case, and each must leave the filesystem untouched.
#[test]
fn an_unusable_hledger_path_is_rejected_and_nothing_is_written() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");

    let missing = dir.path().join("no-such-binary");
    let a_directory = dir.path().join("subdir");
    std::fs::create_dir(&a_directory).expect("create dir");
    let not_executable = write_plain_file(dir.path(), "hledger.txt");
    let relative = PathBuf::from("hledger");

    // The execute-bit case only exists on unix; `cfg!` rather than `#[cfg]` so
    // `not_executable` is used on every platform and the list stays one
    // expression.
    let unix_only: Vec<(&str, PathBuf, &str)> = if cfg!(unix) {
        vec![(
            "a file without the execute bit",
            not_executable,
            "is not executable",
        )]
    } else {
        Vec::new()
    };
    let cases: Vec<(&str, PathBuf, &str)> = vec![
        ("a path that does not exist", missing, "does not exist"),
        ("a directory", a_directory, "is not a regular file"),
        ("a relative path", relative, "must be an absolute path"),
    ]
    .into_iter()
    .chain(unix_only)
    .collect();

    for (label, path, expected_reason) in cases {
        let attempted = Prefs {
            hledger_path: Some(path),
        };
        let error = prefs::store_in(&store, &attempted)
            .expect_err(&format!("{label} must be rejected, not persisted"));
        match error {
            PrefsError::InvalidHledgerPath { reason } => {
                assert_eq!(reason, expected_reason, "{label}");
            }
            other => panic!("{label}: expected InvalidHledgerPath, got {other:?}"),
        }
        assert!(
            !store.exists(),
            "{label}: a rejected value must not create the store"
        );
    }
}

/// SEC-14. `hledgerPath` becomes the first candidate handed to `Command::new`
/// on every import, and it survives restarts — so a scraped access token used
/// once against `PUT /api/prefs` used to buy persistent code execution as this
/// user. Two properties are what raise that cost, and both must be checked
/// BEFORE anything is written.
///
/// This is defence in depth, not a fix for the token exposure: an attacker who
/// owns the binary outright and makes it print a version banner still gets
/// through. See `src/security.rs`.
#[cfg(unix)]
#[test]
fn a_binary_writable_by_other_users_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");

    // A perfectly plausible hledger — right banner, execute bit set — that
    // anyone on the machine may rewrite between our check and our exec.
    for mode in [0o777, 0o775, 0o757] {
        let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(mode))
            .expect("chmod the stub");

        let error = prefs::store_in(
            &store,
            &Prefs {
                hledger_path: Some(stub),
            },
        )
        .expect_err(&format!("mode {mode:o} must be refused, not persisted"));
        match error {
            PrefsError::InvalidHledgerPath { reason } => assert_eq!(
                reason, "is writable by other users, so it is not safe to run (chmod go-w it)",
                "mode {mode:o}"
            ),
            other => panic!("mode {mode:o}: expected InvalidHledgerPath, got {other:?}"),
        }
        assert!(
            !store.exists(),
            "mode {mode:o}: a rejected value must not create the store"
        );
    }
}

/// The other half of SEC-14: the candidate is RUN before it is persisted, so
/// "this is not hledger" is answered next to the field the user typed it into
/// rather than at import time as an unattributable "could not run hledger".
#[cfg(unix)]
#[test]
fn a_binary_that_does_not_answer_like_hledger_is_refused() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");

    // Owner-only, executable, absolute, a regular file — it passes every check
    // that existed before — and it is not hledger.
    let impostor = write_stub(dir.path(), "not-hledger", "this is not a version banner");

    let error = prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(impostor.clone()),
        },
    )
    .expect_err("a binary that does not report an hledger version must be refused");
    match error {
        PrefsError::InvalidHledgerPath { reason } => {
            assert_eq!(reason, "did not report an hledger version (1.40+ required)")
        }
        other => panic!("expected InvalidHledgerPath, got {other:?}"),
    }
    assert!(
        !store.exists(),
        "a rejected value must not create the store"
    );

    // …and the reason still names no path, like every other rejection here.
    let rendered = PrefsError::InvalidHledgerPath {
        reason: "did not report an hledger version (1.40+ required)",
    }
    .to_string();
    assert!(
        !rendered.contains(&*impostor.to_string_lossy()),
        "{rendered}"
    );
}

/// The store-time probe is itself an `exec` of whatever the caller named, so it
/// must run the candidate exactly ONCE per save. It used to retry an
/// unrecognised answer with config reading allowed (the import-time pre-1.40
/// diagnosis), which ran an impostor twice per `PUT /api/prefs`.
#[cfg(unix)]
#[test]
fn the_store_time_probe_runs_the_candidate_exactly_once() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let counter = dir.path().join("runs");
    let impostor = dir.path().join("counting-impostor");
    std::fs::write(
        &impostor,
        format!(
            "#!/bin/sh\nprintf 'x\\n' >> '{}'\nprintf 'not a version banner\\n'\n",
            counter.display()
        ),
    )
    .expect("write counting stub");
    make_executable(&impostor);

    let error = prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(impostor),
        },
    )
    .expect_err("an impostor must be refused");
    assert!(
        matches!(error, PrefsError::InvalidHledgerPath { .. }),
        "{error:?}"
    );
    let runs = std::fs::read_to_string(&counter).expect("the stub ran");
    assert_eq!(
        runs.lines().count(),
        1,
        "the candidate must run exactly once"
    );
}

/// A TOO-OLD hledger is still storable. The version gate belongs to
/// `Hledger::resolve`, which reports `TooOld` with the number the user needs;
/// refusing it here would replace that actionable message with a store-time
/// rejection that cannot explain itself.
#[cfg(unix)]
#[test]
fn a_too_old_hledger_is_still_a_valid_preference() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let ancient = write_stub(dir.path(), "hledger", "hledger 1.30, ancient");

    prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(ancient.clone()),
        },
    )
    .expect("a runnable but too-old hledger is a legitimate preference");
    assert_eq!(prefs::load_from(&store).hledger_path, Some(ancient));
}

/// The rejection message must not carry the path. `/api/prefs` renders
/// `PrefsError` through `Display`, and `tests/error_surface.rs` pins that no
/// `/api/*` body discloses an absolute path.
#[test]
fn a_rejection_message_never_names_the_path() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let missing = dir.path().join("definitely-not-here");

    let error = prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(missing.clone()),
        },
    )
    .expect_err("rejected");

    let rendered = error.to_string();
    assert!(
        !rendered.contains(&*missing.to_string_lossy()),
        "the error body must not disclose a path: {rendered}"
    );
    assert!(!rendered.contains(&*dir.path().to_string_lossy()));
    assert_eq!(rendered, "the hledger path does not exist");
}

/// A rejected write must not clobber settings that are already there. The
/// validation happens before anything touches the filesystem, and this is what
/// pins that ordering.
#[test]
fn a_rejected_write_leaves_existing_settings_intact() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");

    let good = Prefs {
        hledger_path: Some(stub),
    };
    prefs::store_in(&store, &good).expect("store good prefs");

    let error = prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(dir.path().join("gone")),
        },
    );
    assert!(error.is_err());
    assert_eq!(
        prefs::load_from(&store),
        good,
        "the previous settings must survive a rejected write untouched"
    );
}

/// `hledger_path: None` is always valid — clearing the setting is how a user
/// goes back to automatic discovery, and it must not be caught by the validator.
#[test]
fn clearing_the_hledger_path_is_always_valid() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");

    prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(stub),
        },
    )
    .expect("store");
    prefs::store_in(&store, &Prefs::default()).expect("clearing must be accepted");
    assert_eq!(prefs::load_from(&store), Prefs::default());
}

// ---------------------------------------------------------------------------
// prefs: on-disk hygiene
// ---------------------------------------------------------------------------

/// Written through `ledgeline_core::edit::atomic_write`, like `recents.rs`: the
/// store lands complete and owner-only, and no temp file is left behind. A
/// crash mid-write must leave the previous settings intact rather than a
/// truncated file that would read back as corrupt.
#[test]
fn the_store_is_written_atomically_and_owner_only() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("prefs.toml");

    prefs::store_in(&store, &Prefs { hledger_path: None }).expect("store");

    let leftovers: Vec<PathBuf> = std::fs::read_dir(dir.path())
        .expect("read config dir")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().contains(".ledgeline-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&store)
            .expect("stat")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode & !0o600,
            0,
            "a freshly created prefs store must not be wider than 0600, got {mode:o}"
        );
    }
}

/// A config directory that does not exist yet is created — this is the very
/// first run of a fresh install.
#[test]
fn storing_creates_a_missing_config_directory() {
    let dir = TempDir::new().expect("temp dir");
    let store = dir.path().join("nested").join("deeper").join("prefs.toml");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");

    prefs::store_in(
        &store,
        &Prefs {
            hledger_path: Some(stub.clone()),
        },
    )
    .expect("store into a not-yet-existing directory");

    assert_eq!(prefs::load_from(&store).hledger_path, Some(stub));
}

// ---------------------------------------------------------------------------
// prefs: $LEDGELINE_CONFIG_DIR (child process — see the module docs)
// ---------------------------------------------------------------------------

/// `$LEDGELINE_CONFIG_DIR` redirects the whole store, exactly as it does for
/// `recents.rs`. Driven in a child process so this suite never mutates its own
/// environment and never touches the real user config.
#[test]
fn the_config_dir_env_var_redirects_the_store() {
    let dir = TempDir::new().expect("temp dir");
    run_child(
        "child_config_dir_env_var_is_honoured",
        &[
            ("LEDGELINE_CONFIG_DIR", dir.path()),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );

    // Asserted from the PARENT as well, so the child cannot pass by asserting
    // nothing: the file really is where the env var said, under that exact name.
    let store = dir.path().join("prefs.toml");
    assert!(
        store.is_file(),
        "the child's `store()` must have written {}",
        store.display()
    );
    assert_eq!(
        prefs::load_from(&store),
        Prefs {
            hledger_path: Some(stub_path(dir.path(), "hledger")),
        }
    );
}

/// Runs only as a child of [`the_config_dir_env_var_redirects_the_store`], with
/// `$LEDGELINE_CONFIG_DIR` set for this process alone.
#[test]
#[ignore = "child process: driven by the_config_dir_env_var_redirects_the_store"]
fn child_config_dir_env_var_is_honoured() {
    let Some(dir) = child_dir() else { return };

    // The env-reading `load`/`store`, not the `_in` variants: this is the one
    // test that exercises the real environment path end to end.
    assert_eq!(
        prefs::load(&AppDirs::from_env()),
        Prefs::default(),
        "a fresh config dir has no settings"
    );

    let written = Prefs {
        hledger_path: Some(write_stub(&dir, "hledger", "hledger 1.52, mac-aarch64")),
    };
    prefs::store(&AppDirs::from_env(), &written).expect("store through the env-resolved path");
    assert_eq!(
        prefs::load(&AppDirs::from_env()),
        written,
        "and load reads back what store wrote"
    );
    assert!(
        dir.join("prefs.toml").is_file(),
        "the store must live directly in $LEDGELINE_CONFIG_DIR"
    );
}

// ---------------------------------------------------------------------------
// hledger: version parsing
// ---------------------------------------------------------------------------

/// Table-driven over real-shaped `hledger --version` output.
///
/// The tail after the version varies by build (platform triple, patch level, a
/// git-describe suffix), so the parser reads only the leading dotted-numeric run
/// of the second token. Every accepted shape here was taken from a real banner
/// or a real build convention.
#[test]
fn version_parses_every_real_banner_shape() {
    let cases = [
        // The exact string from hledger 1.52 on this machine.
        ("hledger 1.52, mac-aarch64", 1, 52),
        ("hledger 1.40, linux-x86_64", 1, 40),
        ("hledger 1.52, linux-aarch64\n", 1, 52),
        // A patch component: kept out of the comparison, not a parse failure.
        ("hledger 1.32.3, mac-aarch64", 1, 32),
        ("hledger 1.40.1", 1, 40),
        // A dev build's git-describe suffix.
        ("hledger 1.42.1-g8f3a2b1-20260115, linux-x86_64", 1, 42),
        // Two components only.
        ("hledger 1.5", 1, 5),
        // Trailing text with no comma.
        ("hledger 1.52 mac-aarch64", 1, 52),
        // Multi-line output: only the first non-empty line is read.
        ("hledger 1.52, mac-aarch64\nsomething else entirely", 1, 52),
        ("\n\nhledger 1.52, mac-aarch64", 1, 52),
        // Leading/trailing whitespace.
        ("  hledger 1.52, mac-aarch64  \n", 1, 52),
        // A `v` prefix hledger does not currently emit, tolerated anyway:
        // rejecting a real binary costs the user their import.
        ("hledger v1.52, mac-aarch64", 1, 52),
        // Multi-digit minor, and a major bump.
        ("hledger 1.100, x", 1, 100),
        ("hledger 2.0, mac-aarch64", 2, 0),
        // A missing minor reads as .0 rather than failing.
        ("hledger 2", 2, 0),
    ];
    for (banner, major, minor) in cases {
        assert_eq!(
            Version::parse(banner),
            Some(Version { major, minor }),
            "failed to parse: {banner:?}"
        );
    }
}

/// Output that is not an hledger banner must not parse into some plausible-
/// looking version — a wrong number here is a version gate that passes for the
/// wrong binary.
#[test]
fn version_rejects_anything_that_is_not_an_hledger_banner() {
    for banner in [
        "",
        "\n\n",
        "hledger",
        "hledger ",
        // A different program that happens to print a version.
        "ledger 3.3.2",
        "hledger-ui 1.52, mac-aarch64",
        "git version 2.51.0",
        // The right program name but no number.
        "hledger unknown",
        "hledger , mac-aarch64",
        // Not a leading token.
        "this is hledger 1.52",
    ] {
        assert_eq!(Version::parse(banner), None, "must not parse: {banner:?}");
    }
}

/// Versions compare as NUMBERS, not strings. 1.9 vs 1.40 is the case that
/// matters: a lexicographic comparison calls 1.9 the newer one and lets exactly
/// the ancient distro package this gate exists to catch straight through.
#[test]
fn versions_compare_numerically_not_lexicographically() {
    let v = |major, minor| Version { major, minor };

    assert!(v(1, 9) < v(1, 40), "1.9 is OLDER than 1.40");
    assert!(v(1, 9) < MIN_HLEDGER);
    assert!(v(1, 39) < MIN_HLEDGER);
    assert!(v(1, 40) >= MIN_HLEDGER, "1.40 is the floor, inclusive");
    assert!(v(1, 52) >= MIN_HLEDGER);
    assert!(v(2, 0) > v(1, 100));
    assert_eq!(MIN_HLEDGER, v(1, 40), "the floor is the --rules rename");
}

/// The `Display` used in the `TooOld` sentence the banner shows.
#[test]
fn version_displays_as_major_dot_minor() {
    assert_eq!(
        Version {
            major: 1,
            minor: 52
        }
        .to_string(),
        "1.52"
    );
    assert_eq!(MIN_HLEDGER.to_string(), "1.40");
    assert_eq!(
        HledgerError::TooOld {
            found: Version {
                major: 1,
                minor: 34
            },
            min: MIN_HLEDGER,
        }
        .to_string(),
        "hledger 1.34 is older than 1.40"
    );
}

// ---------------------------------------------------------------------------
// hledger: resolution (child processes — $LEDGELINE_HLEDGER is process-global)
// ---------------------------------------------------------------------------

/// `$LEDGELINE_HLEDGER` naming a current-enough stub resolves to exactly that
/// path, and reports the version the stub printed.
#[test]
fn resolve_honours_the_env_var() {
    let dir = TempDir::new().expect("temp dir");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");
    run_child(
        "child_resolve_uses_the_env_var",
        &[("LEDGELINE_HLEDGER", &stub), (CHILD_DIR_ENV, dir.path())],
    );
}

#[test]
#[ignore = "child process: driven by resolve_honours_the_env_var"]
fn child_resolve_uses_the_env_var() {
    let Some(dir) = child_dir() else { return };
    let expected = stub_path(&dir, "hledger");

    let resolved = resolve(&Prefs::default()).expect("the stub must resolve");
    assert_eq!(resolved.path(), expected);
    assert_eq!(
        resolved.version(),
        Version {
            major: 1,
            minor: 52
        }
    );
}

/// The documented precedence: `prefs.hledger_path` beats `$LEDGELINE_HLEDGER`.
/// Both stubs are valid and current, and they report DIFFERENT versions, so the
/// assertion identifies which one actually ran rather than merely that something
/// did.
#[test]
fn a_preference_outranks_the_env_var() {
    let dir = TempDir::new().expect("temp dir");
    write_stub(dir.path(), "from-prefs", "hledger 1.52, mac-aarch64");
    let from_env = write_stub(dir.path(), "from-env", "hledger 1.44, mac-aarch64");
    run_child(
        "child_preference_outranks_the_env_var",
        &[
            ("LEDGELINE_HLEDGER", &from_env),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

#[test]
#[ignore = "child process: driven by a_preference_outranks_the_env_var"]
fn child_preference_outranks_the_env_var() {
    let Some(dir) = child_dir() else { return };

    // Sanity: with no preference, the env var wins and we get 1.44.
    let from_env = resolve(&Prefs::default()).expect("env stub resolves");
    assert_eq!(from_env.path(), stub_path(&dir, "from-env"));
    assert_eq!(from_env.version().minor, 44);

    // With a preference set, it takes precedence — and the version proves it.
    let preferred = resolve(&Prefs {
        hledger_path: Some(stub_path(&dir, "from-prefs")),
    })
    .expect("preferred stub resolves");
    assert_eq!(preferred.path(), stub_path(&dir, "from-prefs"));
    assert_eq!(
        preferred.version().minor,
        52,
        "the preference must win over $LEDGELINE_HLEDGER"
    );
}

/// A binary that runs and reports a version below the floor is refused with
/// `TooOld` carrying both numbers — not a cryptic `--rules` usage dump halfway
/// through an import.
#[test]
fn an_old_hledger_is_refused_as_too_old() {
    let dir = TempDir::new().expect("temp dir");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.39, mac-aarch64");
    run_child(
        "child_an_old_stub_is_too_old",
        &[("LEDGELINE_HLEDGER", &stub), (CHILD_DIR_ENV, dir.path())],
    );
}

#[test]
#[ignore = "child process: driven by an_old_hledger_is_refused_as_too_old"]
fn child_an_old_stub_is_too_old() {
    let Some(_dir) = child_dir() else { return };

    match resolve(&Prefs::default()) {
        Err(HledgerError::TooOld { found, min }) => {
            assert_eq!(
                found,
                Version {
                    major: 1,
                    minor: 39
                }
            );
            assert_eq!(min, MIN_HLEDGER);
        }
        other => panic!("expected TooOld, got {other:?}"),
    }
}

/// `TooOld` is TERMINAL — it does not fall through to the next candidate. A
/// preference pointing at an old binary must be reported, not silently replaced
/// by a newer one found further down the list, or "I set the path and it used a
/// different one" becomes unexplainable.
#[test]
fn too_old_does_not_fall_through_to_a_newer_candidate() {
    let dir = TempDir::new().expect("temp dir");
    write_stub(dir.path(), "old", "hledger 1.30, mac-aarch64");
    let new = write_stub(dir.path(), "new", "hledger 1.52, mac-aarch64");
    run_child(
        "child_too_old_is_terminal",
        &[("LEDGELINE_HLEDGER", &new), (CHILD_DIR_ENV, dir.path())],
    );
}

#[test]
#[ignore = "child process: driven by too_old_does_not_fall_through_to_a_newer_candidate"]
fn child_too_old_is_terminal() {
    let Some(dir) = child_dir() else { return };

    let error = resolve(&Prefs {
        hledger_path: Some(stub_path(&dir, "old")),
    })
    .expect_err("an old preference must be reported, not skipped");

    assert!(
        matches!(error, HledgerError::TooOld { found, .. } if found.minor == 30),
        "expected TooOld(1.30), got {error:?}"
    );
}

// ---------------------------------------------------------------------------
// hledger: the sibling binary (resolution step 4) — what makes the shipped
// Ledgeline.app able to import at all
// ---------------------------------------------------------------------------

/// An `hledger` sitting next to our own executable is found with NO preference,
/// NO `$LEDGELINE_HLEDGER` and nothing useful on `$PATH`.
///
/// This is the release DMG's whole import story: the bundle ships `hledger` in
/// `Contents/MacOS/` beside the app binary, because a Finder-launched app
/// inherits launchd's `$PATH` rather than the user's shell one, and the baked
/// `/nix/store/…` path does not exist on their Mac.
///
/// The assertion is on the resolved PATH, not merely on success, so the test
/// still proves the sibling was used on a developer machine that has a real
/// hledger installed and on `$PATH`.
#[cfg(unix)] // the sibling must be `hledger.exe` on Windows, which no stub can be
#[test]
fn resolve_finds_an_hledger_next_to_the_executable() {
    let dir = TempDir::new().expect("temp dir");
    write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");
    run_child_beside(
        "child_resolve_uses_the_sibling",
        dir.path(),
        &[(CHILD_DIR_ENV, dir.path())],
    );
}

#[cfg(unix)] // the sibling must be `hledger.exe` on Windows, which no stub can be
#[test]
#[ignore = "child process: driven by resolve_finds_an_hledger_next_to_the_executable"]
fn child_resolve_uses_the_sibling() {
    let Some(dir) = child_dir() else { return };

    let resolved = resolve(&Prefs::default()).expect("the sibling stub must resolve");
    assert_eq!(
        resolved.path(),
        dir.join("hledger"),
        "the binary beside the executable must win over anything on $PATH"
    );
    assert_eq!(resolved.version().minor, 52);
}

/// The documented precedence: `$LEDGELINE_HLEDGER` (step 2) outranks a sibling
/// (step 4). Both stubs are current and report DIFFERENT versions, so the
/// assertion identifies which one actually ran.
///
/// This direction is the one worth pinning. A bundled app carries a sibling
/// *always*, so if the sibling outranked the explicit sources, a user who set a
/// path in the settings form to work around a bad bundled hledger would be
/// silently ignored — and "I set the path and it used a different one" is
/// exactly the failure the resolution order exists to prevent.
#[cfg(unix)] // the sibling must be `hledger.exe` on Windows, which no stub can be
#[test]
fn an_explicit_path_outranks_a_sibling() {
    let dir = TempDir::new().expect("temp dir");
    write_stub(dir.path(), "hledger", "hledger 1.44, mac-aarch64");
    let elsewhere = TempDir::new().expect("temp dir");
    write_stub(elsewhere.path(), "chosen", "hledger 1.52, mac-aarch64");
    run_child_beside(
        "child_explicit_outranks_the_sibling",
        dir.path(),
        &[
            ("LEDGELINE_HLEDGER", &elsewhere.path().join("chosen")),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

#[cfg(unix)] // the sibling must be `hledger.exe` on Windows, which no stub can be
#[test]
#[ignore = "child process: driven by an_explicit_path_outranks_a_sibling"]
fn child_explicit_outranks_the_sibling() {
    let Some(dir) = child_dir() else { return };

    // Sanity: the sibling IS present and usable — so the assertion below is
    // about precedence, not about the sibling having failed to resolve.
    assert!(dir.join("hledger").is_file(), "the sibling stub must exist");

    let resolved = resolve(&Prefs::default()).expect("a stub must resolve");
    assert_eq!(
        resolved.version().minor,
        52,
        "$LEDGELINE_HLEDGER must win over the binary beside the executable"
    );
}

/// A preference whose binary has been DELETED (a Nix garbage-collect will do it)
/// falls through to the next candidate rather than failing the import. That is
/// the opposite disposition to `TooOld`, and the distinction is deliberate: a
/// missing file is not an answer, a version number is.
#[test]
fn a_stale_preference_falls_through_to_the_next_candidate() {
    let dir = TempDir::new().expect("temp dir");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.52, mac-aarch64");
    run_child(
        "child_stale_preference_falls_through",
        &[("LEDGELINE_HLEDGER", &stub), (CHILD_DIR_ENV, dir.path())],
    );
}

#[test]
#[ignore = "child process: driven by a_stale_preference_falls_through_to_the_next_candidate"]
fn child_stale_preference_falls_through() {
    let Some(dir) = child_dir() else { return };

    for stale in [
        dir.join("deleted-by-a-gc"), // missing
        dir.clone(),                 // a directory, which `exists()` would accept
        PathBuf::from("hledger"),    // relative
    ] {
        let resolved = resolve(&Prefs {
            hledger_path: Some(stale.clone()),
        })
        .unwrap_or_else(|error| panic!("{stale:?} should fall through, got {error:?}"));
        assert_eq!(
            resolved.path(),
            stub_path(&dir, "hledger"),
            "{stale:?} must fall through to $LEDGELINE_HLEDGER"
        );
    }
}

/// With no preference, no env var, and a `$PATH` that contains no `hledger`, the
/// answer is `NotFound` — the actionable banner's case.
///
/// The child's `$PATH` is pointed at an empty directory, so the result does not
/// depend on whether the machine running the suite happens to have hledger
/// installed. That is what keeps this test hermetic in both directions: it
/// passes on a developer laptop with hledger on `$PATH` and in CI without.
#[test]
fn nothing_anywhere_reports_not_found() {
    let dir = TempDir::new().expect("temp dir");
    let empty = dir.path().join("empty-path-entry");
    std::fs::create_dir(&empty).expect("create an empty PATH entry");

    run_child(
        "child_nothing_is_not_found",
        &[("PATH", &empty), (CHILD_DIR_ENV, dir.path())],
    );
}

#[test]
#[ignore = "child process: driven by nothing_anywhere_reports_not_found"]
fn child_nothing_is_not_found() {
    if child_dir().is_none() {
        return;
    }
    assert_eq!(
        resolve(&Prefs::default()),
        Err(HledgerError::NotFound),
        "no preference, no env var and an empty $PATH is NotFound"
    );
}

/// A binary that runs but does not answer like hledger is `Unrunnable`, and that
/// too is terminal: a program called `hledger` that prints something else is a
/// misconfiguration to report, not one to paper over.
#[test]
fn a_binary_that_is_not_hledger_is_unrunnable() {
    let dir = TempDir::new().expect("temp dir");
    let stub = write_stub(dir.path(), "hledger", "ledger 3.3.2");
    run_child(
        "child_not_hledger_is_unrunnable",
        &[("LEDGELINE_HLEDGER", &stub), (CHILD_DIR_ENV, dir.path())],
    );
}

#[test]
#[ignore = "child process: driven by a_binary_that_is_not_hledger_is_unrunnable"]
fn child_not_hledger_is_unrunnable() {
    if child_dir().is_none() {
        return;
    }
    assert_eq!(resolve(&Prefs::default()), Err(HledgerError::Unrunnable));
}

// ---------------------------------------------------------------------------
// hledger: the invocation helper
//
// Unix-only, every one: each stub here is a shell script that echoes its
// arguments, reads stdin, writes stderr or fails, and Windows runs no `#!`
// script. There a `#!/bin/sh` stub cannot spawn, so resolution falls through
// to whatever hledger the machine has (CI sets `$LEDGELINE_HLEDGER`) and the
// assertions would be made against the wrong program.
// ---------------------------------------------------------------------------

/// The invariant the whole preview feature rests on: stdout and stderr are
/// captured SEPARATELY. `hledger import --dry-run` writes the proposed
/// transactions to stdout and its `would import N new transactions` status line
/// to stderr, and merging them would put a status line in the middle of journal
/// text.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn stdout_and_stderr_are_captured_separately() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, mac-aarch64\\n' ;;\n\
         *) printf '2026-01-01 Opening\\n    assets:bank  $1.00\\n'\n\
            printf 'would import 1 new transactions from data.csv:\\n' >&2\n\
            exit 0 ;;\n\
         esac\n",
    )
    .expect("write the two-stream stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let output = hledger
        .invoke(["import", "--dry-run"])
        .run()
        .expect("the stub runs");

    assert!(output.success());
    assert_eq!(
        output.stdout_lossy(),
        "2026-01-01 Opening\n    assets:bank  $1.00\n",
        "stdout must be the journal text alone"
    );
    assert_eq!(
        output.stderr_lossy(),
        "would import 1 new transactions from data.csv:\n",
        "and the status line must be on stderr alone"
    );
}

/// Arguments go through as a `Vec<OsString>` — no shell, so no quoting, no
/// word-splitting and no substitution. Every one of these would be mangled if
/// the call went through `sh -c`.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn arguments_are_passed_verbatim_with_no_shell() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    // Echoes each argument on its own line, so word-splitting is visible.
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) for a in \"$@\"; do printf '%s\\n' \"$a\"; done ;;\n\
         esac\n",
    )
    .expect("write the echo stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let hostile = [
        "a file with spaces.csv",
        "$(rm -rf /)",
        "`whoami`",
        "quote\"and'quote",
        "semi;colon && pipe | redirect > /tmp/x",
        "wild*card?glob[abc]",
        "trailing\\backslash",
        "--rules",
    ];
    let output = hledger.invoke(hostile).run().expect("the stub runs");

    // `--no-conf` first, then the caller's arguments byte for byte. This is the
    // BEHAVIOURAL half of the config-file guard — the flag is observed arriving
    // at a real process, where `import_api`'s lint only inspects the vector —
    // and it belongs in this test because "the flag is added" and "nothing else
    // is touched" are the same assertion made once.
    let expected: Vec<&str> = std::iter::once(NO_CONF).chain(hostile).collect();
    assert_eq!(
        output.stdout_lossy().lines().collect::<Vec<_>>(),
        expected,
        "every argument must arrive byte-for-byte as it was passed, behind --no-conf"
    );
}

/// A binary too old to know `--no-conf` is still reported as **too old**, not as
/// unrunnable.
///
/// `--no-conf` arrived in hledger 1.40 — the same release that introduced config
/// files and the same release [`MIN_HLEDGER`] is set to — so against a 1.39 the
/// flag is an unrecognised option and the version probe would learn nothing. The
/// probe therefore retries once without it, and this pins that: the user of an
/// ancient hledger gets a number to act on instead of "could not run hledger"
/// about a binary that is sitting right there.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn a_binary_that_predates_the_flag_still_reports_its_version() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    // Exactly how a pre-1.40 hledger behaves: an unknown flag is a usage error
    // on stderr and a non-zero exit, with nothing version-shaped on stdout.
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--no-conf*) printf 'hledger: Unknown flag: --no-conf\\n' >&2; exit 1 ;;\n\
         *--version*) printf 'hledger 1.39\\n' ;;\n\
         esac\n",
    )
    .expect("write the ancient stub");
    make_executable(&script);

    let error = resolve(&Prefs {
        hledger_path: Some(script.clone()),
    })
    .expect_err("1.39 is below the floor");
    assert!(
        matches!(
            error,
            HledgerError::TooOld {
                found: Version {
                    major: 1,
                    minor: 39
                },
                ..
            }
        ),
        "{error}"
    );
}

/// `arg` and `args` extend the same list in order — the shape the import lane
/// builds a call with (fixed flags, then a path it computed).
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn arg_and_args_append_in_order() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) for a in \"$@\"; do printf '%s\\n' \"$a\"; done ;;\n\
         esac\n",
    )
    .expect("write stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let output = hledger
        .invoke(["import"])
        .arg("--dry-run")
        .args(["--rules", "/tmp/bank.rules"])
        .arg(Path::new("/tmp/data.csv"))
        .run()
        .expect("runs");

    assert_eq!(
        output.stdout_lossy().lines().collect::<Vec<_>>(),
        [
            // Prepended by `Invocation::argv`, ahead of the subcommand — a
            // config file's own injected command word would otherwise sit in
            // front of it.
            NO_CONF,
            "import",
            "--dry-run",
            "--rules",
            "/tmp/bank.rules",
            "/tmp/data.csv"
        ]
    );
}

/// stdin is how the balance check is done: hledger's balance ASSERTIONS do not
/// aggregate across two `-f` flags, so combined verification is
/// `cat A B | hledger -f- check`. This is that pipe, without a shell.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn stdin_is_delivered_to_the_child() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) cat ;;\n\
         esac\n",
    )
    .expect("write the cat stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let journal = "2026-01-01 A\n    assets:bank  $1.00\n    equity  $-1.00\n";
    let output = hledger
        .invoke(["-f-", "check"])
        .stdin(journal.as_bytes().to_vec())
        .run()
        .expect("runs");

    assert_eq!(output.stdout_lossy(), journal);
}

/// A payload larger than one pipe buffer (~64 KiB) must not deadlock. This is
/// the case a naive `wait()`-then-`read()` hangs on, and it is exactly the size
/// an `import --dry-run` of a few hundred transactions produces — so it is the
/// realistic case, not an exotic one.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn a_payload_larger_than_a_pipe_buffer_does_not_deadlock() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) cat; printf 'done\\n' >&2 ;;\n\
         esac\n",
    )
    .expect("write stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    // 1 MiB in and 1 MiB back out, both far past any pipe buffer.
    let payload = "2026-01-01 A description that is a realistic length\n".repeat(20_000);
    let output = hledger
        .invoke(["-f-", "print"])
        .stdin(payload.as_bytes().to_vec())
        .timeout(std::time::Duration::from_secs(30))
        .run()
        .expect("runs without deadlocking");

    assert_eq!(output.stdout.len(), payload.len());
    assert_eq!(output.stderr_lossy(), "done\n");
}

/// A child that never exits is killed at the deadline rather than hanging the
/// GUI forever. `TimedOut` names the budget so the banner can say what happened.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn a_hung_child_is_killed_at_the_timeout() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) sleep 120 ;;\n\
         esac\n",
    )
    .expect("write the hanging stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let budget = std::time::Duration::from_millis(250);
    let started = std::time::Instant::now();
    let error = hledger
        .invoke(["import"])
        .timeout(budget)
        .run()
        .expect_err("a hung child must not return output");
    let elapsed = started.elapsed();

    assert_eq!(error, HledgerError::TimedOut { after: budget });
    assert!(
        elapsed < std::time::Duration::from_secs(20),
        "the call must return at the deadline, not when the child would have \
         finished; took {elapsed:?}"
    );
}

/// A non-zero exit is REPORTED, not turned into an `Err`: hledger exits non-zero
/// for a failed `check` or a rules error, and its stderr is good enough to show
/// the user verbatim. Swallowing it as an error would lose that text.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn a_non_zero_exit_is_reported_with_its_output() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) printf 'hledger: Error: balance assertion failed\\n' >&2; exit 1 ;;\n\
         esac\n",
    )
    .expect("write the failing stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let output = hledger.invoke(["check"]).run().expect("runs to completion");

    assert!(!output.success());
    assert_eq!(output.status.code(), Some(1));
    assert!(
        output.stderr_lossy().contains("balance assertion failed"),
        "hledger's own diagnostic must survive: {:?}",
        output.stderr_lossy()
    );
}

/// The child gets no stdin unless we supply some, so nothing can block reading a
/// terminal a windowed app does not have.
#[cfg(unix)] // a shell-script stub; see the section note
#[test]
fn the_child_never_inherits_our_stdin() {
    let dir = TempDir::new().expect("temp dir");
    let script = dir.path().join("hledger");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *--version*) printf 'hledger 1.52, x\\n' ;;\n\
         *) cat; printf 'eof\\n' ;;\n\
         esac\n",
    )
    .expect("write stub");
    make_executable(&script);

    let hledger = resolve_stub(&script);
    let output = hledger
        .invoke(["print"])
        .timeout(std::time::Duration::from_secs(10))
        .run()
        .expect("a child with no stdin must reach EOF immediately");

    assert_eq!(output.stdout_lossy(), "eof\n");
}

/// A binary that is momentarily **busy** is waited for, not reported missing.
///
/// Linux refuses to `exec` a file that any process holds open for writing
/// (`ETXTBSY`), and a spawn failure resolves to `NotFound` — so without the retry
/// in `spawn_retrying_while_busy` the answer is "hledger was not found" about the
/// binary the user configured, which sends them looking for an installation that
/// is right there.
///
/// This is not hypothetical, and it is why the retry exists: every stub in this
/// file is written and then immediately run from a test binary running tests on
/// every core, and `fork` carries a write descriptor another thread had open at
/// that instant into the window. It surfaced as
/// `a_binary_that_predates_the_flag_still_reports_its_version` failing on a
/// 4-core Ubuntu CI runner — and only there, because the same binary on a 32-core
/// machine rarely loses the race.
///
/// Holding the descriptor open is the deterministic form of that race. macOS does
/// not implement `ETXTBSY` — a spawn against an open write descriptor simply
/// succeeds — so there is nothing to pin there and this test is Linux-only rather
/// than platform-agnostic with an assertion that proves nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_binary_that_is_still_open_for_writing_is_waited_for() {
    let dir = TempDir::new().expect("temp dir");
    let script = write_stub(dir.path(), "hledger", "hledger 1.52, x");

    let held = std::fs::OpenOptions::new()
        .write(true)
        .open(&script)
        .expect("hold the stub open for writing");
    // Released well inside the retry budget, so the first spawn must fail with
    // ETXTBSY and a later one must succeed. Without the retry, `resolve` answers
    // the first failure.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        drop(held);
    });

    let hledger = resolve(&Prefs {
        hledger_path: Some(script.clone()),
    })
    .expect("a momentarily busy binary must be waited for, not called missing");
    assert_eq!(hledger.path(), script);
}

/// Resolve a stub by absolute path through the ordinary preference route, so the
/// invocation tests exercise the same `Hledger` a real caller would hold.
#[cfg(unix)]
fn resolve_stub(path: &Path) -> Hledger {
    resolve(&Prefs {
        hledger_path: Some(path.to_path_buf()),
    })
    .expect("the stub resolves")
}
