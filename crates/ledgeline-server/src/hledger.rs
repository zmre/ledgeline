//! Where Ledgeline looks for the `hledger` binary (WP-11).
//!
//! Running it — the argv-only, timed, `--no-conf`, scrubbed-environment
//! [`Invocation`] and everything around it — moved to
//! [`ledgeline_core::hledger`] (plan 57 R1), so Ledgeline and Reporter share
//! one runner; this module re-exports it. **That module is the ONLY place
//! `Command::new` may run hledger**; read its docs before adding a call. What
//! stays here is the part that depends on Ledgeline's own settings: the
//! ordered candidate list [`resolve`] hands to [`Hledger::resolve`], and the
//! `external-tools` gate (which also turns on `ledgeline-core/process`).
//!
//! # Resolution order
//!
//! Fixed, and chosen so the most specific answer wins:
//!
//! 1. `prefs.hledger_path` — the user pointed at one in the settings form.
//! 2. [`AppDirs::hledger_bin`] — on the desktop `$LEDGELINE_HLEDGER`
//!    ([`AppDirs::from_env`]), a per-launch override, and what the tests drive.
//! 3. A path baked in at COMPILE time via `option_env!("LEDGELINE_HLEDGER_PATH")`,
//!    so the Nix flake can pin the exact store path it built against. Note that
//!    without a `build.rs` emitting `cargo:rerun-if-env-changed`, changing this
//!    variable does not by itself force a rebuild.
//! 4. An `hledger` sitting NEXT TO our own executable — see below.
//! 5. `hledger` on `$PATH` (appended by [`Hledger::resolve`] itself).
//!
//! # Why a sibling binary is a resolution step at all (step 4)
//!
//! This is what makes the shipped `Ledgeline.app` work, and it exists because
//! the two steps around it BOTH miss in a downloaded release:
//!
//!   * The baked path (step 3) is a `/nix/store/…` path. It is correct on the
//!     machine that built it and is meaningless on a user's Mac, where the stat
//!     check drops it.
//!   * `$PATH` (step 5) is not what you think it is inside a `.app`. A process
//!     launched from Finder or the Dock inherits `launchd`'s environment, NOT the
//!     one your shell exports from `.zshrc`. A user who has `hledger` installed
//!     via Homebrew and working in their terminal still gets "hledger was not
//!     found" from a double-clicked Ledgeline, because `/opt/homebrew/bin` is
//!     simply not on the PATH the app was handed.
//!
//! The release DMG therefore ships `hledger` inside the bundle, as a sibling of
//! our own binary in `Contents/MacOS/`, and this step is how it is found
//! ([`sibling_hledger`]). `current_exe()` resolves symlinks, which is what makes
//! it work for the Nix `macDist` layout too: `bin/ledgeline` there is a symlink
//! INTO `Ledgeline.app/Contents/MacOS/`, so the sibling lookup lands in the
//! bundle rather than in `bin/`.
//!
//! It is deliberately BELOW the baked path: an explicitly pinned binary is a more
//! specific answer than "whatever happens to be next to me". It is deliberately
//! ABOVE `$PATH` for the reason above — inside a bundle, the sibling is the one
//! we shipped and verified, and `$PATH` is a coin flip.
//!
//! Steps 1–4 are explicit paths and are stat-checked
//! ([`ledgeline_core::hledger::check_executable`], which
//! [`prefs::check_storable`](crate::prefs::check_storable) also starts with)
//! before we try to run them; a candidate that is missing or unrunnable falls
//! through to the next. What does NOT fall through is a binary that runs and
//! reports too old a version — see [`Hledger::resolve`].

use crate::app_dirs::AppDirs;
use crate::prefs::Prefs;
use ledgeline_core::hledger::sibling_hledger;
use std::path::{Path, PathBuf};

pub(crate) use ledgeline_core::hledger::{Hledger, HledgerError, Invocation, MIN_HLEDGER, Output};
// Only the argv lints and the version tests name these.
#[cfg(test)]
pub(crate) use ledgeline_core::hledger::{NO_CONF, Version};

/// An `hledger` path baked in at build time (resolution step 3), for the Nix
/// flake to pin its own store path. `None` in an ordinary `cargo build`.
const BAKED_HLEDGER: Option<&str> = option_env!("LEDGELINE_HLEDGER_PATH");

/// Whether this build may run hledger at all — the `external-tools` feature.
/// Checked here as well as in core (whose `process` feature this one turns
/// on), so a build without it answers [`HledgerError::Disabled`] even when
/// some other crate in the same build enabled `ledgeline-core/process`.
const EXTERNAL_TOOLS: bool = cfg!(feature = "external-tools");

/// Find a usable `hledger`, in the order documented on the module.
///
/// # Errors
/// As [`Hledger::resolve`], and [`HledgerError::Disabled`] in a build without
/// `external-tools`.
pub(crate) fn resolve(prefs: &Prefs, dirs: &AppDirs) -> Result<Hledger, HledgerError> {
    if !EXTERNAL_TOOLS {
        return Err(HledgerError::Disabled);
    }
    Hledger::resolve(candidates(prefs, dirs))
}

/// Resolution steps 1–4, best-first; [`Hledger::resolve`] stat-checks them and
/// appends step 5.
fn candidates(prefs: &Prefs, dirs: &AppDirs) -> impl Iterator<Item = PathBuf> {
    [
        prefs.hledger_path.clone(),
        dirs.hledger_bin.clone(),
        BAKED_HLEDGER.map(PathBuf::from),
        sibling_hledger(),
    ]
    .into_iter()
    .flatten()
}

/// Does `program` actually answer `--version` like hledger? The store-time
/// half of `hledgerPath` validation (SEC-14) — see
/// [`ledgeline_core::hledger::probe_answers_like_hledger`].
///
/// # Errors
/// A fixed phrase — never the path, which
/// [`prefs::check_storable`](crate::prefs::check_storable) would otherwise leak
/// into an `/api/prefs` body — saying which way the probe failed.
pub(crate) fn probe_answers_like_hledger(program: &Path) -> Result<(), &'static str> {
    if !EXTERNAL_TOOLS {
        return Err("cannot be run by this build (it has no external-tools support)");
    }
    ledgeline_core::hledger::probe_answers_like_hledger(program)
}

/// A build without `external-tools` spawns nothing: run with
/// `cargo test -p ledgeline --no-default-features --features watcher --lib`.
#[cfg(all(test, not(feature = "external-tools")))]
mod without_external_tools {
    use super::*;

    #[test]
    fn nothing_is_spawned_and_the_error_says_why() {
        let resolved = resolve(&Prefs::default(), &AppDirs::from_env());
        assert!(matches!(resolved, Err(HledgerError::Disabled)));
        assert!(
            HledgerError::Disabled
                .to_string()
                .contains("external-tools")
        );
        assert!(probe_answers_like_hledger(Path::new("/bin/sh")).is_err());
    }
}
