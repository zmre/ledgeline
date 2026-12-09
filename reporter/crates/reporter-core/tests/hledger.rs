//! Accepted specs run on the real hledger.
//!
//! The validator's canonical argv must be something hledger 2.0 takes: every
//! source below is parsed, validated, turned into argv and run on the
//! invented journal in `tests/fixtures/s3/` (spike S3's), and must exit 0
//! with JSON on stdout.
//!
//! Gated on `LEDGELINE_HLEDGER` (the binary to run): `cargo test` stays
//! hermetic and needs no hledger, and the nix `tests` check sets it.
//! `LEDGELINE_HLEDGER=$(which hledger) cargo test -p ledgeline-reporter-core`.

use std::path::{Path, PathBuf};
use std::process::Command;

use reporter_core::{ArgsPath, ArgsResolver, BlockBody, DataSpec};

/// Args files read from the fixture folder.
struct Folder(PathBuf);

impl ArgsResolver for Folder {
    fn read_args(&self, path: &ArgsPath) -> Result<String, String> {
        std::fs::read_to_string(self.0.join(path.as_str())).map_err(|e| e.to_string())
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/s3")
}

/// Sources the validator accepts, covering every command, the cmdargs
/// spellings it normalises (`-MH`, `-Tb…`, `-p=…`, `-NUM`, `--budget food`)
/// and an args file.
const SOURCES: &[&str] = &[
    "bal",
    "bal -% expenses",
    "bal -M --pivot color expenses",
    "bal -MH body",
    "bal -MTA fitness",
    "bal -M --budget -b 2026-10 -e 2027-01",
    "bal --budget=food -M",
    "bal --budget food -M",
    "bal -D --count habits -b 2026-12-01 -e 2026-12-04",
    "bal -Tb2026-10 -2",
    "bal -p=2026q4 --depth=fitness=1 -S",
    "bal --forecast=2027 -Y",
    "bal --forecast -E --declared -t",
    "bal -X=mi -V --infer-costs --infer-equity -B",
    "bal --value=end --cumulative -Q --transpose",
    "bal --valuechange -M",
    "bal --gain",
    "bal -MN --sum --lots",
    "is --no-total -M",
    "reg --lots fitness",
    "bal --alias '/fitness/=sport' --drop 1 -l --invert --summary-only -M -T",
    "bal --auto --related -C -U -P -R --real --date2 --today 2026-12-01",
    "bal not:fitness -- not:body",
    "bal @shared/spending.args",
    "reg fitness",
    "reg -r fitness -H -A",
    "areg assets:checking",
    "print",
    "print --invert -W",
    "bs -M",
    "bse",
    "is -M -% -B",
    "cf --count",
    "hledger balance --monthly",
];

/// hledger reads files with the locale's encoding; a sandbox with none gets
/// `C.UTF-8` on Linux, as Ledgeline's runner does.
fn needs_utf8_locale() -> bool {
    let effective = ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty());
    effective.is_none_or(|value| value == "C" || value == "POSIX")
}

#[test]
fn accepted_specs_run_on_hledger() {
    let Some(hledger) = std::env::var_os("LEDGELINE_HLEDGER").filter(|v| !v.is_empty()) else {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger 2.0 binary to run it");
        return;
    };
    let root = fixtures();
    let journal = root.join("all.journal");
    let resolver = Folder(root.clone());
    for source in SOURCES {
        let spec = BlockBody::parse(source)
            .data_spec(&resolver)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        // The canonical source must be the same spec.
        let canonical = spec.to_source_string();
        assert_eq!(
            BlockBody::parse(&canonical).data_spec(&resolver).as_ref(),
            Ok(&spec),
            "{source} → {canonical}"
        );
        let argv = spec
            .hledger_argv(std::slice::from_ref(&journal))
            .expect("an hledger command");
        // Scrubbed environment, argv only, root as working directory (plan 57 §3).
        let mut command = Command::new(&hledger);
        command.args(&argv).current_dir(&root).env_clear();
        // Windows programs can fail to start without SYSTEMROOT.
        for var in ["PATH", "HOME", "LANG", "LC_ALL", "LC_CTYPE", "SYSTEMROOT"] {
            if let Some(value) = std::env::var_os(var) {
                command.env(var, value);
            }
        }
        if cfg!(target_os = "linux") && needs_utf8_locale() {
            command.env("LC_ALL", "C.UTF-8");
        }
        let output = command.output().expect("hledger runs");
        assert!(
            output.status.success(),
            "{source} → {argv:?}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: Result<serde_json::Value, _> = serde_json::from_slice(&output.stdout);
        assert!(json.is_ok(), "{source}: stdout is not JSON");
    }
}

#[test]
fn reporter_commands_never_reach_hledger() {
    for source in [
        "aging receivable",
        "trial-balance",
        "unbilled time",
        "ledger assets",
    ] {
        let spec = DataSpec::from_words(&shlex::split(source).unwrap_or_default()).expect("valid");
        assert!(
            spec.hledger_argv(&[fixtures().join("all.journal")])
                .is_none(),
            "{source}"
        );
    }
}
