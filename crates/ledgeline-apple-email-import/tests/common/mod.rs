//! Shared by the integration tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// `tests/fixtures/<rel>`.
pub fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(rel)
}

/// `examples/apple-receipts.csv.rules`.
pub fn rules_file() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("apple-receipts.csv.rules")
}

/// `$LEDGELINE_HLEDGER`, else `hledger` on PATH; `None` when neither runs.
pub fn hledger() -> Option<PathBuf> {
    let candidate = std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from);
    std::process::Command::new(&candidate)
        .arg("--version")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|_| candidate)
}
