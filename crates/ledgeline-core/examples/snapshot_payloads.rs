//! Timing + dump harness for the small payloads `ledgeline-server`'s
//! `Snapshot::from_journal` serializes on every open and republish:
//! `/accountnames`, `/prices`, `/commodities`, `/accounts` and `/api/journal`'s
//! `info`, plus the whole-journal passes `info` is made of.
//!
//! ```text
//! nix develop -c cargo build --release -p ledgeline-core --example snapshot_payloads
//! ./target/release/examples/snapshot_payloads JOURNAL [DUMP_DIR] [REPS]
//! ```
//!
//! Each payload is built from the lot-processed journal, exactly as the
//! snapshot serves it, and serialized to bytes; the printed time is the
//! fastest of `REPS` runs (default 5). With a `DUMP_DIR`, each payload's bytes
//! are written there, so two builds' outputs can be compared with `cmp`; pass
//! `REPS` 1 for a dump-only run.

use ledgeline_core::export::load_journal;
use ledgeline_core::{accounts, journal_meta, lots, reports, wire};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The fastest of `reps` runs of `build`, and its last output.
fn fastest<T>(reps: usize, mut build: impl FnMut() -> T) -> (Duration, T) {
    let mut best = Duration::MAX;
    let mut out = None;
    for _ in 0..reps.max(1) {
        let start = Instant::now();
        let value = std::hint::black_box(build());
        best = best.min(start.elapsed());
        out = Some(value);
    }
    (best, out.expect("at least one run"))
}

fn bytes<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(
        args.next()
            .ok_or("usage: snapshot_payloads JOURNAL [DUMP_DIR] [REPS]")?,
    );
    let dump = args.next().filter(|dir| !dir.is_empty()).map(PathBuf::from);
    let reps: usize = args.next().map_or(Ok(5), |reps| reps.parse())?;

    let raw = Arc::new(load_journal(&path)?);
    let journal = lots::apply_shared(&raw);

    let payloads: [(&str, &dyn Fn() -> Vec<u8>); 5] = [
        ("accountnames", &|| {
            bytes(&wire::journal_to_accountnames(&journal))
        }),
        ("prices", &|| bytes(&wire::journal_to_prices(&journal))),
        ("commodities", &|| {
            bytes(&wire::journal_to_commodities(&journal))
        }),
        ("accounts", &|| bytes(&wire::journal_to_accounts(&journal))),
        ("info", &|| bytes(&wire::journal_to_info(&journal))),
    ];
    let mut total = Duration::ZERO;
    for (name, build) in payloads {
        let (took, out) = fastest(reps, build);
        total += took;
        println!("{name:<20} {:>9.2} ms  {:>9} bytes", ms(took), out.len());
        if let Some(dir) = &dump {
            std::fs::write(dump_path(dir, name), &out)?;
        }
    }
    println!("{:<20} {:>9.2} ms", "TOTAL", ms(total));
    if dump.is_some() {
        return Ok(());
    }

    // The passes `info` is made of, for attribution (timing runs only).
    let parts: [(&str, &dyn Fn() -> usize); 5] = [
        ("  report_styles", &|| {
            journal_meta::report_styles(&journal).len()
        }),
        ("  digit_grouping", &|| {
            journal_meta::digit_grouping(&journal).len()
        }),
        ("  dominant_commodity", &|| {
            journal_meta::dominant_commodity(&journal).len()
        }),
        ("  account_classes", &|| {
            reports::account_class::account_classes(&journal).len()
        }),
        ("  closed_accounts", &|| {
            accounts::closed::closed_accounts(&journal).len()
        }),
    ];
    for (name, build) in parts {
        let (took, _) = fastest(reps, build);
        println!("{name:<20} {:>9.2} ms", ms(took));
    }
    Ok(())
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn dump_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}
