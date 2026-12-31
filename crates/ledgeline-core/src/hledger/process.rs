//! Version-gating and running the `hledger` binary (moved into core so
//! Ledgeline and Reporter share one runner).
//!
//! # This module is the ONLY place `Command::new` may run hledger
//!
//! And it is switched off by building without the `process` feature (iOS, a
//! sandboxed host where there is no `hledger` to run and no real path to hand
//! it; `ledgeline`'s `external-tools` feature turns it on):
//! [`Hledger::resolve`] and [`Invocation::run`] then answer
//! [`HledgerError::Disabled`] without spawning anything. The rest of the module
//! still compiles, so nothing that merely *mentions* an invocation needs a `cfg`
//! of its own.
//!
//! Ledgeline runs exactly one external program: `hledger` (here). Every other
//! module that needs to run it goes through this one. The rule is worth stating
//! as a rule because the alternative — process spawning scattered across the
//! import pipeline — is how the invariants below get quietly broken one call
//! site at a time. `docs/development/imports-internals.md` says the same thing.
//!
//! The six invariants, enforced by [`Invocation`] and documented at its
//! definition:
//!
//! 1. **Arguments are a `Vec<OsString>`, never a shell string.** There is no
//!    `sh -c` anywhere in this codebase. Journal paths, rules paths and account
//!    names are all user data containing spaces, quotes and `$`.
//! 2. **Every call has a wall-clock timeout.** Ledgeline is a desktop GUI; a
//!    subprocess that never exits (an `hledger` reading a FIFO) must not be able
//!    to hang the window forever.
//! 3. **stdout and stderr are captured SEPARATELY.** This one is load-bearing
//!    rather than tidy: `hledger import --dry-run` writes the proposed
//!    transactions to **stdout** as re-parseable journal text and its
//!    `would import N new transactions from FILE:` status line to **stderr**.
//!    The entire preview feature is that split. Merging the streams would put a
//!    human-readable status line in the middle of the journal text and force us
//!    to regex it back out.
//! 4. **The child never inherits our stdin.** It is `/dev/null` unless the
//!    caller supplies bytes, so nothing can block reading a terminal that a
//!    windowed app does not have.
//! 5. **No hledger we run reads a config file.** Every argv starts with
//!    [`NO_CONF`]. See below — this is the one invariant that defends against a
//!    file nobody in this process chose.
//! 6. **The child sees only an allowlisted environment** ([`ENV_ALLOWLIST`]).
//!    See below — the environment is the other input nobody in this process
//!    chose.
//!
//! # Why every invocation passes `--no-conf`
//!
//! hledger 1.40 introduced automatic config files, and the search is not opt-in:
//! it reads `hledger.conf` from the **current directory or any directory above
//! it**, then `$HOME/.hledger.conf`, then the XDG config dir. [`Invocation`]
//! deliberately sets no working directory, so without this flag we would inherit
//! whatever config happens to sit above wherever Ledgeline was launched from —
//! a file this application never chose, never read and cannot see.
//!
//! That is not untidiness. A config file can **replace the command**. Verified
//! against hledger 1.52, with a `hledger.conf` whose entire content is the bare
//! word `balance`:
//!
//! ```text
//! $ hledger import --dry-run -f rt.journal --rules ms.csv.rules ms.csv
//! hledger: Error: Unknown flag: --dry-run
//! * while parsing the following args, final command line:
//! *  balance import --dry-run -f rt.journal --rules ms.csv.rules ms.csv
//! ```
//!
//! Our command was demoted to an argument of somebody else's. hledger's own
//! manual states the rule: a first word in the config's general section that does
//! not begin with a dash is taken as the command, overriding the command line.
//! That example errors, but the shape generalises: a config could inject
//! `--auto`, `--forecast`, `-b`/`-e`, `--depth` or `--alias` into invocations
//! whose output this crate **parses** and whose results it **appends to the
//! user's journal**. Explicit flags do beat config ones (`-O json` on our command
//! line was verified to beat `-O csv` in a config), so the danger is not only
//! breakage — it is that our subprocesses stop being determined by this process.
//!
//! So the flag is added in [`Invocation::argv`], which is the single point every
//! invocation's arguments pass through on the way to `Command::args`, rather than
//! at the call sites — a call site is a thing that can be added without it.
//! `import_api`'s own tests lint the built argv of every invocation the import
//! path makes, because a behavioural test would need a hostile config file
//! planted on the machine running it.
//!
//! Reading a config file is a separate concern, deliberately kept separate:
//! [`crate::hledger_conf`] parses one *itself* for the `--alias` options it
//! declares. We never delegate to a config by passing `--conf`.
//!
//! # Why the environment is cleared
//!
//! The same argument, one input over. hledger reads environment variables a
//! user may have exported for their own terminal use: `LEDGER_FILE` names the
//! journal any invocation without `-f` reads, `COLUMNS` reflows text output,
//! and future releases are free to read more (`HLEDGER_*`, as other tools'
//! `*_OPTS` do). A desktop app launched from a shell inherits all of it, and
//! Reporter runs report blocks from repositories it does not trust, so what a
//! report produces must depend on the report and the books, not on the
//! launching shell. [`Invocation::run`] therefore clears the child's
//! environment and copies back only [`ENV_ALLOWLIST`]: what a program needs to
//! find itself, its temp dir and its locale. Nothing a caller adds can widen it
//! — there is no setter.
//!
//! # Candidates and resolution
//!
//! WHERE to look for hledger is the host's business (Ledgeline: a preference,
//! `$LEDGELINE_HLEDGER`, a path baked in by Nix, the binary shipped beside its
//! own executable — see `ledgeline::hledger`), so [`Hledger::resolve`] takes an
//! ordered list of explicit candidates and owns only the mechanics: stat-check
//! each one ([`check_executable`]), append the `hledger` found in `$PATH`'s
//! absolute entries,
//! probe the first that answers, and apply the [`MIN_HLEDGER`] floor.
//! [`sibling_hledger`] is here because both apps ship that layout.
//!
//! # Why 1.40 is the floor
//!
//! `--rules-file` was renamed to `--rules` in hledger 1.40 (the old spelling
//! survives only as a hidden alias). We emit `--rules`. Against 1.39 that is an
//! unrecognised flag and the failure surfaces mid-import as an unhelpful usage
//! dump, so the version is checked once, up front, and reported as
//! [`HledgerError::TooOld`] with a number the user can act on.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use thiserror::Error;

/// The oldest hledger we will run: the release that renamed `--rules-file` to
/// `--rules`.
pub const MIN_HLEDGER: Version = Version {
    major: 1,
    minor: 40,
};

/// The file name looked up in `$PATH`'s absolute entries (the last
/// resolution step), and — because they are the same file name — what a
/// bundled sibling is called.
const PATH_LOOKUP: &str = "hledger";

/// An `hledger` shipped alongside our own executable: the one inside
/// `Ledgeline.app/Contents/MacOS/` (or beside `ledgeline.exe`).
///
/// `current_exe()` is deliberately allowed to fail into `None` rather than being
/// unwrapped: it is documented as being able to error, and on some platforms it
/// can return a path that no longer exists (a binary deleted or replaced while
/// running). Every caller already treats a missing candidate as "try the next
/// one", so there is nothing to report and nothing to abort — a failure simply
/// means this step contributes no candidate.
///
/// The result is NOT stat-checked here; [`Hledger::resolve`] runs
/// [`check_executable`] over it as over every explicit candidate, so a bundle
/// without a sibling falls through to `$PATH`.
///
/// On macOS `current_exe()` answers with the path the program was started
/// by, so for a symbolic link to the binary (a Nix profile's
/// `bin/ledgeline-reporter`) the sibling is beside the link, not the binary.
/// So when there is no sibling beside the path as answered, the one beside
/// the canonical path is offered instead; a sibling beside the answered path
/// is used exactly as before.
#[must_use]
pub fn sibling_hledger() -> Option<PathBuf> {
    sibling_of(&std::env::current_exe().ok()?)
}

/// The sibling `hledger` path for the program at `exe`: beside `exe` when
/// there is a file there, else beside its canonical path when there is one
/// there, else beside `exe` ([`sibling_hledger`]).
fn sibling_of(exe: &Path) -> Option<PathBuf> {
    let beside = exe.parent()?.join(sibling_name());
    if beside.exists() {
        return Some(beside);
    }
    let real = std::fs::canonicalize(exe)
        .ok()
        .and_then(|real| Some(real.parent()?.join(sibling_name())))
        .filter(|sibling| sibling.exists());
    Some(real.unwrap_or(beside))
}

/// The first `hledger` (`hledger.exe` on Windows) in an **absolute** `PATH`
/// entry that passes [`check_executable`], as an absolute path; `None` when
/// there is none.
///
/// This is the resolver's last step. It used to hand the bare name to the OS
/// loader, which searches `PATH` as the child would — including any relative
/// entry (`.`, an empty entry) against the child's working directory, which
/// for a report is the folder being reported on. A folder (a repository
/// someone else wrote) could then ship its own `hledger`. Searching here, once,
/// and skipping relative entries closes that, and the binary that runs is the
/// one [`Hledger::path`] names.
fn path_hledger(path_var: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(sibling_name()))
        .find(|candidate| check_executable(candidate).is_ok())
}

/// The bundled sibling's file name: `hledger.exe` on Windows (where the MSI
/// installs it beside `ledgeline.exe`), `hledger` elsewhere — for the
/// sibling and the `PATH` search alike: a stat of a joined path is literal,
/// and [`check_executable`] would drop a suffix-less file as missing.
fn sibling_name() -> String {
    format!("{PATH_LOOKUP}{}", std::env::consts::EXE_SUFFIX)
}

/// The flag that stops hledger reading a config file nobody in this process
/// chose. Prepended to **every** argv by [`Invocation::argv`]; see the module
/// docs for what a config file can otherwise do to a command.
///
/// The long spelling rather than `-n`: when hledger echoes an argv back in a
/// usage dump, `--no-conf` says what it is, and there is no short option to
/// confuse it with.
pub const NO_CONF: &str = "--no-conf";

/// The variables a child inherits from this process, on every platform; see
/// the module docs for why the rest are dropped. Copied only when set.
///
/// * `PATH` — so a bare `hledger` resolves the same way it did for us, and so
///   anything the binary itself execs (a Nix wrapper script) still works;
/// * `HOME` — the directory `~` means in an `include ~/…` path;
/// * `TMPDIR`, `TZ` — scratch space, and the zone `today` is computed in (a
///   relative period such as `thismonth` must agree with Ledgeline's own);
/// * `LANG`, `LC_ALL`, `LC_CTYPE`, `LC_NUMERIC`, `LC_TIME`, `LC_COLLATE`,
///   `LC_MESSAGES` — hledger decodes every file in the locale's encoding, so
///   dropping these turns a UTF-8 journal into "cannot decode byte sequence"
///   (see [`needs_utf8_locale`] for the one case we fill in ourselves);
/// * `LOCALE_ARCHIVE`, `LOCPATH` — where glibc finds those locales. A
///   Nix-built hledger on Linux has no `/usr/lib/locale` to fall back on, so
///   without them a `LANG=en_US.UTF-8` silently becomes `C` and the same decode
///   error follows. Unset (and so not copied) everywhere else.
pub const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TZ",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_COLLATE",
    "LC_MESSAGES",
    "LOCALE_ARCHIVE",
    "LOCPATH",
];

/// The extra variables a Windows child inherits, on top of [`ENV_ALLOWLIST`].
///
/// A process started with a truly empty block is not a working Windows
/// process: `SystemRoot` is read by system DLLs during start-up (Winsock and
/// the crypto provider fail without it), `TEMP`/`TMP` are where
/// `GetTempPath` looks, `USERPROFILE` (with `HOMEDRIVE`/`HOMEPATH`) is what a
/// GHC program's home directory falls back to, `APPDATA`/`LOCALAPPDATA` are the
/// known-folder fallbacks, and `ComSpec`/`PATHEXT` are what a `.cmd` (the test
/// stubs) needs to run through `cmd.exe`. Windows variable names are
/// case-insensitive, and so are `std::env::var_os` and `Command::env` there.
pub const WINDOWS_ENV_ALLOWLIST: &[&str] = &[
    "SystemRoot",
    "SYSTEMDRIVE",
    "windir",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "PATHEXT",
    "COMSPEC",
];

/// Wall-clock budget for the `--version` probe. Short: this runs during startup
/// / the capabilities request, and the answer is a single line of output.
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// Default wall-clock budget for an ordinary invocation. Generous enough for a
/// large `import --dry-run`, short enough that a hung child does not look like a
/// frozen application. Override per call with [`Invocation::timeout`].
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// How often the wait loop checks whether the child has exited. The cost is one
/// wakeup per interval for the life of the call; the benefit is that a fast
/// command is not rounded up to a coarse tick.
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Minimum time allowed for a drain thread to hand over output the child has
/// ALREADY finished writing. See [`collect`].
const COLLECT_GRACE: Duration = Duration::from_millis(250);

/// How long a spawn may keep waiting on a binary the kernel reports as *busy* —
/// generous, because the condition lasts microseconds and the alternative is
/// telling the user their hledger does not exist. See
/// [`spawn_retrying_while_busy`].
const BUSY_BUDGET: Duration = Duration::from_millis(250);

/// How often that wait retries. The cost of a needless attempt is one failed
/// `exec`.
const BUSY_INTERVAL: Duration = Duration::from_millis(5);

/// An hledger release, compared as NUMBERS.
///
/// Which matters more than it looks: hledger 1.9 and hledger 1.40 sort the wrong
/// way round as strings, and 1.9 is exactly the sort of ancient distro package
/// this gate exists to catch. Deriving `Ord` over `(major, minor)` in that field
/// order gives the correct comparison for free.
///
/// Patch level is deliberately not modelled. Nothing we branch on has ever been
/// introduced in a patch release, and parsing one more component is one more way
/// to fail to recognise a version we could have run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    /// `2` in `hledger 2.0`.
    pub major: u32,
    /// `0` in `hledger 2.0`.
    pub minor: u32,
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl Version {
    /// Parse the leading `hledger MAJOR.MINOR` out of `hledger --version` output.
    ///
    /// Real output is one line, shaped like `hledger 1.52, mac-aarch64`, but the
    /// tail varies by build: a patch component (`1.32.3`), a git describe suffix
    /// (`1.42.1-g8f3a2b1-20260115`), a different platform triple, or nothing at
    /// all. So this reads only what it needs — the first token must be
    /// `hledger`, and the second contributes its leading dotted-numeric run —
    /// and ignores the rest rather than trying to model it.
    ///
    /// A missing minor component reads as `.0`, so a hypothetical `hledger 2`
    /// is 2.0 rather than a parse failure. An optional leading `v` is tolerated
    /// because the cost of accepting a spelling hledger does not currently emit
    /// is nil, while rejecting a genuine binary costs the user their import.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut tokens = text
            .lines()
            .find(|line| !line.trim().is_empty())?
            .split_whitespace();
        if tokens.next()? != "hledger" {
            return None;
        }
        let mut parts = tokens
            .next()?
            .trim_start_matches(['v', 'V'])
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()?
            .split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().map_or(Ok(0), str::parse).ok()?;
        Some(Self { major, minor })
    }
}

/// A resolved, version-checked `hledger`. Holding one is the proof that a
/// runnable binary of at least [`MIN_HLEDGER`] exists at [`path`](Self::path) —
/// which is why both fields are private and the only production constructor is
/// [`resolve`](Self::resolve).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hledger {
    path: PathBuf,
    version: Version,
}

/// Why we have no usable `hledger`, or why a run of it produced nothing.
///
/// The three variants of the runner's contract, plus [`TimedOut`](Self::TimedOut)
/// — a hung child is a distinct condition from a missing one and the banner has
/// to say so, where "could not run hledger" would send the user looking for a
/// binary that is right there — and [`OutputTooLarge`](Self::OutputTooLarge),
/// which only a caller that set [`Invocation::max_output`] can see.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HledgerError {
    /// No candidate could be run at all.
    #[error("hledger was not found")]
    NotFound,
    /// This build runs no external programs (`ledgeline-core` was built without
    /// its `process` feature, which `ledgeline`'s `external-tools` turns on).
    /// Nothing was spawned. The text is the one Ledgeline has always shown.
    #[error(
        "this build of Ledgeline cannot run hledger (it was built without the `external-tools` \
         feature)"
    )]
    Disabled,
    /// The first candidate that answered is older than `min`.
    #[error("hledger {found} is older than {min}")]
    TooOld {
        /// What it reported.
        found: Version,
        /// [`MIN_HLEDGER`].
        min: Version,
    },
    /// It could not be spawned, its pipes failed, or it answered `--version`
    /// with something that is not an hledger banner.
    #[error("could not run hledger")]
    Unrunnable,
    /// It outlived its budget and was killed.
    #[error("hledger did not finish within {}s", .after.as_secs())]
    TimedOut {
        /// The budget it was given.
        after: Duration,
    },
    /// It wrote more than [`Invocation::max_output`] bytes to one stream and
    /// was killed. Whatever it had written is discarded.
    #[error("hledger's output was larger than {limit} bytes")]
    OutputTooLarge {
        /// The cap it was given.
        limit: usize,
    },
}

/// Whether this build may spawn subprocesses at all — the `process` feature. A
/// `const` rather than a `cfg` on each body, so the gated functions keep one
/// implementation and the compiler checks it in every build.
const PROCESS: bool = cfg!(feature = "process");

/// The outcome of probing one candidate path.
enum Probe {
    /// It ran and reported this version.
    Reported(Version),
    /// Nothing runnable there — try the next candidate.
    Absent,
    /// Something ran but did not answer like hledger. Terminal: a binary named
    /// `hledger` that prints something else is a misconfiguration to report, not
    /// one to paper over by quietly using a different one.
    Unrecognised,
}

impl Hledger {
    /// Find a usable `hledger`: the first of `explicit` that passes
    /// [`check_executable`], then the first `hledger` in an absolute `$PATH`
    /// entry ([`path_hledger`]), probed in that order until one answers.
    ///
    /// `explicit` is the host's ordered list (Ledgeline:
    /// `ledgeline::hledger::resolve`). Empty paths are skipped. The explicit
    /// candidates are stat-checked so a stale preference costs a `stat` rather
    /// than a failed `fork`/`exec`, and so a path that names a directory or a
    /// FIFO is dropped before `Command` ever sees it. That fall-through is
    /// deliberate: a Nix garbage-collect can delete the binary a preference
    /// names, and silently using a working `hledger` beats refusing to import.
    /// The `$PATH` fallback is searched here, over absolute entries only, so
    /// the resolved path is always absolute and never depends on the working
    /// directory a command later runs in.
    ///
    /// # Errors
    /// [`HledgerError::Disabled`] without the `process` feature;
    /// [`HledgerError::NotFound`] if no candidate could be run at all;
    /// [`HledgerError::TooOld`] if the first candidate that answered reports
    /// below [`MIN_HLEDGER`]; [`HledgerError::Unrunnable`] if it answered with
    /// something that is not an hledger version banner.
    ///
    /// `TooOld` is terminal — it does NOT fall through to the next candidate.
    /// Silently ignoring the binary a user explicitly configured, because we
    /// found a newer one elsewhere, is how "I set the path and it still used the
    /// wrong one" happens. A too-old answer is a real answer, so we report it.
    pub fn resolve<I>(explicit: I) -> Result<Self, HledgerError>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        if !PROCESS {
            return Err(HledgerError::Disabled);
        }
        // Lazy: `find` stops at the first candidate that answers, so the common
        // case spawns exactly one process.
        let answered = explicit
            .into_iter()
            .filter(|path| !path.as_os_str().is_empty())
            .filter(|path| check_executable(path).is_ok())
            .chain(path_hledger(std::env::var_os("PATH").as_deref()))
            .map(|path| {
                let probe = probe_version(&path);
                (path, probe)
            })
            .find(|(_, probe)| !matches!(probe, Probe::Absent));

        match answered {
            None | Some((_, Probe::Absent)) => Err(HledgerError::NotFound),
            Some((_, Probe::Unrecognised)) => Err(HledgerError::Unrunnable),
            Some((path, Probe::Reported(version))) if version >= MIN_HLEDGER => {
                Ok(Self { path, version })
            }
            Some((_, Probe::Reported(found))) => Err(HledgerError::TooOld {
                found,
                min: MIN_HLEDGER,
            }),
        }
    }

    /// A resolved-looking `Hledger` for tests that only BUILD invocations.
    ///
    /// The private fields and the single `resolve` constructor exist so that
    /// holding one of these is proof a runnable binary was found. This bypasses
    /// that proof, which is why it is hidden from the docs and named for what
    /// it is for: the argv lints in `ledgeline`'s `import_api` assert on
    /// arguments and must not spawn a process to do it, and requiring a real
    /// hledger on the machine would make an argument-level assertion depend on
    /// the test host's installation. It is `pub` rather than `#[cfg(test)]`
    /// because those tests live in other crates. It grants nothing
    /// `std::process::Command` does not: the program still runs through
    /// [`Invocation::run`] and every invariant applies.
    #[doc(hidden)]
    #[must_use]
    pub fn for_tests(path: &Path) -> Self {
        Self::for_tests_at(path, MIN_HLEDGER)
    }

    /// [`for_tests`](Self::for_tests) at a chosen version, for the flags that
    /// differ between hledger 1 and 2.
    #[doc(hidden)]
    #[must_use]
    pub fn for_tests_at(path: &Path, version: Version) -> Self {
        Self {
            path: path.to_path_buf(),
            version,
        }
    }

    /// The version this binary reported at [`resolve`](Self::resolve) time.
    #[must_use]
    pub fn version(&self) -> Version {
        self.version
    }

    /// Whether this is hledger 2 or later, whose defaults differ from 1.x in
    /// ways our calls notice. Every version-dependent flag is decided
    /// by one of the methods below, never by a caller comparing versions.
    fn is_hledger2(&self) -> bool {
        self.version.major >= 2
    }

    /// The `print`/`import` option that keeps hledger 1's posting layout.
    /// hledger 2 aligns amounts on their decimal mark at column 53; 1.x
    /// rejects the flag, and needs none. `None` on 1.x.
    #[must_use]
    pub fn hledger1_layout(&self) -> Option<&'static str> {
        self.is_hledger2().then_some("--layout=hledger1")
    }

    /// The general option that makes hledger 2 print entries as the rules
    /// wrote them: no lot subaccounts, no inferred cost basis annotations, no
    /// generated gain postings. hledger 2 runs lot tracking on
    /// what it imports, and an import appends what it prints: without this,
    /// a statement's sale would land in the user's file with hledger's
    /// inferred gain leg and its lot selection written out, which Ledgeline
    /// (and hledger) re-infer on every read anyway. 1.x rejects the flag and
    /// tracks no lots. `None` on 1.x.
    #[must_use]
    pub fn as_written(&self) -> Option<&'static str> {
        self.is_hledger2().then_some("--ignore-lots")
    }

    /// The `help` arguments that print the whole hledger manual as man-page
    /// text. 1.x prints it for a bare `help`. hledger 2's bare `help` is a
    /// one-screen quick reference; asking for a top-level `PART` topic prints
    /// the whole manual, from NAME through every part, in the same layout
    /// (verified on 2.0: 14.5k lines, against 1.52's 10.9k). The quick
    /// reference has no `HLEDGER(1)` header, and the assistant's docs index
    /// drops any output without one, so a future change here costs the manual,
    /// not a docs index full of quick-reference fragments.
    fn manual_args(&self) -> &'static [&'static str] {
        if self.is_hledger2() {
            &["help", "manual", "PART 1", "--pager=n", "--color=n"]
        } else {
            &["help", "--pager=n", "--color=n"]
        }
    }

    /// The resolved binary, always an absolute path (the `$PATH` fallback is
    /// searched by the resolver, not left to the OS loader).
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Build an invocation of this hledger. Nothing runs until
    /// [`Invocation::run`].
    ///
    /// Arguments are taken as anything `OsStr`-like and stored as `OsString`, so
    /// a journal path with a space, a quote or a `$` in it is passed through
    /// verbatim — there is no shell to quote for.
    ///
    /// ```ignore
    /// let output = hledger
    ///     .invoke(["import", "--dry-run", "--rules"])   // &str args
    ///     .arg(rules_path)                              // or an OsStr-like one
    ///     .timeout(Duration::from_secs(120))
    ///     .run()?;
    /// let proposed = output.stdout_lossy();   // journal text
    /// let status   = output.stderr_lossy();   // "would import N new transactions"
    /// ```
    #[must_use]
    pub fn invoke<I, S>(&self, args: I) -> Invocation
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Invocation::new(
            self.path.clone(),
            args.into_iter()
                .map(|arg| arg.as_ref().to_os_string())
                .collect(),
        )
    }

    /// The user manual built into this hledger (`hledger help`), as plain
    /// text, for the assistant's offline docs search.
    ///
    /// **The second exception to [`NO_CONF`]**, after [`probe_version`]'s:
    /// `help` rejects the flag outright ("Unknown flag: --no-conf"). It is
    /// safe because:
    ///
    /// * the arguments are fixed here — `help --pager=n --color=n` — and no
    ///   caller can add to them;
    /// * the manual is static text compiled into the binary; a config file
    ///   can only add options to `help` (a pager, colour), and stdout is a
    ///   pipe, so neither takes effect;
    /// * nothing reads a journal, and the output is only split into sections
    ///   and searched as text — never parsed as journal data or written.
    ///
    /// The environment is still scrubbed ([`ENV_ALLOWLIST`]), so of the config
    /// tiers only `./hledger.conf` upwards and `$HOME/.hledger.conf` (and the
    /// default XDG path under `$HOME`) remain reachable: `$XDG_CONFIG_HOME` is
    /// not passed.
    ///
    /// # Errors
    /// As [`Invocation::run`].
    pub fn manual(&self) -> Result<Output, HledgerError> {
        let mut invocation = Invocation::new(
            self.path.clone(),
            self.manual_args()
                .iter()
                .copied()
                .map(OsString::from)
                .collect(),
        );
        invocation.read_config = true;
        invocation.run()
    }
}

/// One prepared subprocess call: program, arguments, timeout, optional stdin,
/// optional output cap.
///
/// Immutable-by-move builder — every method consumes `self` and returns it — so
/// a half-configured invocation cannot be shared or reused by accident, and the
/// only thing that can run is a complete one.
///
/// This type is where the module's invariants actually live:
///
/// * `args` is a `Vec<OsString>` handed straight to `Command::args`. **Never a
///   shell string, and there is no `sh -c`.**
/// * `timeout` always has a value (defaulting to [`DEFAULT_TIMEOUT`]); there is
///   no way to construct an unbounded call.
/// * `run` pipes stdout and stderr **separately** — see invariant 3 in the
///   module docs, which the whole dry-run preview depends on.
/// * stdin is `/dev/null` unless [`stdin`](Self::stdin) supplied bytes.
/// * [`argv`](Self::argv) prepends [`NO_CONF`], so no invocation this type can
///   build reads a config file. Invariant 5, and the only exceptions are
///   [`probe_version`]'s fallback and [`Hledger::manual`], each argued at its
///   definition.
/// * `run` clears the environment and copies back [`ENV_ALLOWLIST`] only.
///   Invariant 6; there is no setter for an environment variable.
///
/// [`run`](Self::run) BLOCKS. Call it inside `tokio::task::spawn_blocking`
/// (under the existing `reports_api::compute` semaphore), never on the async
/// runtime's threads.
pub struct Invocation {
    program: PathBuf,
    /// The caller's arguments, **without** [`NO_CONF`]. See [`argv`](Self::argv).
    args: Vec<OsString>,
    timeout: Duration,
    stdin: Option<Vec<u8>>,
    /// The most bytes either stream may carry; `None` for no cap.
    max_output: Option<usize>,
    /// Let hledger read a config file. `false` everywhere but the legacy
    /// version probe and [`Hledger::manual`]; there is no public setter.
    read_config: bool,
    /// The child's working directory; `None` inherits ours.
    current_dir: Option<PathBuf>,
}

impl Invocation {
    /// An invocation with the defaults: [`DEFAULT_TIMEOUT`], no stdin, no
    /// output cap, no config file.
    fn new(program: PathBuf, args: Vec<OsString>) -> Self {
        Self {
            program,
            args,
            timeout: DEFAULT_TIMEOUT,
            stdin: None,
            max_output: None,
            read_config: false,
            current_dir: None,
        }
    }

    /// The complete argument vector, exactly as `Command::args` will receive it.
    ///
    /// **This is the choke point for [`NO_CONF`]**, and the reason the flag is
    /// here rather than at any call site: every invocation is eventually run by
    /// [`run`](Self::run), `run` builds its `Command` from this method, and this
    /// method is the only thing that constructs the final vector. A new call
    /// site therefore inherits the flag by construction — there is nothing for
    /// it to forget.
    ///
    /// The flag goes **first**, before the subcommand, because it is a general
    /// option and a config file's own injected command word would otherwise sit
    /// ahead of it.
    ///
    /// Public so `import_api`'s tests can lint it. A behavioural test would have
    /// to plant a hostile `hledger.conf` above the test runner's working
    /// directory — which is the repository — so the argument-level assertion is
    /// the one that can actually run in CI.
    ///
    /// **Also the choke point for Windows verbatim paths.** The vault root is
    /// canonicalized, and on Windows `fs::canonicalize` answers `\\?\C:\…`.
    /// Every `-f`, `--rules` and CSV path handed to hledger derives from it, and
    /// hledger would echo that spelling into its diagnostics and resolve
    /// `include`s against it; `dunce::simplified` turns it back into `C:\…`
    /// whenever that names the same file, and is the identity everywhere else
    /// (and on any argument that is not such a path).
    #[must_use]
    pub fn argv(&self) -> Vec<OsString> {
        let args = self
            .args
            .iter()
            .map(|arg| dunce::simplified(Path::new(arg)).as_os_str().to_os_string());
        if self.read_config {
            return args.collect();
        }
        std::iter::once(OsString::from(NO_CONF))
            .chain(args)
            .collect()
    }

    /// Append one more argument.
    #[must_use]
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    /// Append several more arguments.
    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_os_string()));
        self
    }

    /// Replace the wall-clock budget for this one call.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Cap what the child may write: more than `bytes` on stdout, or on
    /// stderr, kills it and fails the call with
    /// [`HledgerError::OutputTooLarge`]. No cap by default.
    ///
    /// For a caller whose arguments come from somewhere it does not trust
    /// (Reporter's report blocks): `hledger print` on a large journal, or a
    /// `register` with no query, is a few hundred megabytes of JSON that would
    /// otherwise all be held in memory before anyone could look at it.
    #[must_use]
    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output = Some(bytes);
        self
    }

    /// Run the child in `dir` (Reporter: the report root). Not
    /// a config-file concern — [`NO_CONF`] still stops hledger reading one
    /// from `dir` or above — but it keeps anything hledger resolves against
    /// its working directory inside the books, not wherever the app started.
    #[must_use]
    pub fn current_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.current_dir = Some(dir.into());
        self
    }

    /// Feed `bytes` to the child on stdin and close it.
    ///
    /// Needed for the concatenation form the balance check requires: hledger's
    /// balance ASSERTIONS do not aggregate across two `-f` flags (it answers a
    /// silently wrong number, not an error), so combined verification has to be
    /// `cat A B | hledger -f- check`. This is that pipe, without a shell.
    #[must_use]
    pub fn stdin(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = Some(bytes);
        self
    }

    /// Run to completion, or kill the child at the timeout (or the output cap).
    ///
    /// # Errors
    /// [`HledgerError::Disabled`] without the `process` feature;
    /// [`HledgerError::Unrunnable`] if the process could not be spawned or its
    /// pipes could not be read; [`HledgerError::TimedOut`] if it outlived the
    /// budget, and [`HledgerError::OutputTooLarge`] if it wrote past
    /// [`max_output`](Self::max_output) (either way it is killed, and whatever
    /// it had already written is discarded — partial journal text is worse than
    /// none).
    ///
    /// # Why the streams are drained on their own threads
    ///
    /// A pipe holds ~64 KiB. A child writing more than that to stdout blocks
    /// until someone reads it, so the obvious `wait()`-then-`read()` deadlocks
    /// on exactly the payload this module was built for — an `import --dry-run`
    /// of a few hundred transactions is comfortably past that. Both pipes are
    /// therefore drained concurrently while this thread waits for exit, and
    /// stdin is written on its own thread for the mirror-image reason (a child
    /// that does not read its input would otherwise block us mid-`write_all`).
    ///
    /// # Why those threads are DETACHED rather than joined
    ///
    /// The obvious spelling is `std::thread::scope`, which joins them for us.
    /// It hangs, and a test pins it (`a_hung_child_is_killed_at_the_timeout`).
    ///
    /// Killing a child does not kill ITS children, and a grandchild inherits the
    /// same stdout pipe. So after we time out and kill, the read end can stay
    /// open — held by a process we did not spawn and cannot see — and the join
    /// blocks for as long as the grandchild lives. Measured: a 250 ms timeout
    /// took 120 s to return. Joining the drain threads reintroduces exactly the
    /// unbounded wait the timeout exists to prevent.
    ///
    /// So the threads own their pipes outright, report through a channel, and
    /// are abandoned on the timeout path. An abandoned reader holds one pipe and
    /// one buffer and exits as soon as the last writer to that pipe does; the
    /// caller is not made to wait for it.
    pub fn run(self) -> Result<Output, HledgerError> {
        /// Windows' `CREATE_NO_WINDOW` process-creation flag, the documented
        /// value (a `windows-sys` feature for one constant is not worth it).
        #[cfg(windows)]
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if !PROCESS {
            return Err(HledgerError::Disabled);
        }
        // Fixed before the spawn, so the process's own start-up cost counts
        // against the caller's budget rather than extending it.
        let deadline = Instant::now() + self.timeout;
        let mut command = Command::new(&self.program);
        command
            // Invariant 5 lands here: `argv`, never `self.args`.
            .args(self.argv())
            .stdin(if self.stdin.is_some() {
                Stdio::piped()
            } else {
                // Invariant 4: never `inherit`. A windowed app has no terminal
                // for a child to block reading.
                Stdio::null()
            })
            // Separately, never merged and never inherited: invariant 3, which
            // the whole dry-run preview depends on.
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = &self.current_dir {
            command.current_dir(dir);
        }
        // Invariant 6: nothing but the allowlist, read from our own
        // environment at the moment of the call.
        command
            .env_clear()
            .envs(allowed_env(&|name| std::env::var_os(name)));
        // Windows: a console program started from a windowed app gets a
        // console window of its own, flashing up on every hledger run.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
        if cfg!(target_os = "linux") && needs_utf8_locale(&|name| std::env::var_os(name)) {
            command.env("LC_ALL", "C.UTF-8");
        }
        // Bounded by the caller's own deadline as well as by the retry budget,
        // so waiting out a busy binary can never extend a call past its timeout.
        let mut child = spawn_retrying_while_busy(&mut command, deadline)
            .map_err(|_| HledgerError::Unrunnable)?;
        let _ours = crate::own_programs::Running::new(child.id());

        let over = Arc::new(AtomicBool::new(false));
        let out = drain(child.stdout.take(), self.max_output, &over);
        let err = drain(child.stderr.take(), self.max_output, &over);
        if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), self.stdin) {
            std::thread::spawn(move || {
                // A broken pipe here means the child exited without reading its
                // input, which is the child's business and not an error of ours;
                // the exit status and stderr describe what happened. Dropping
                // `pipe` at the end of this closure is what sends EOF.
                let _ = pipe.write_all(&bytes);
                let _ = pipe.flush();
            });
        }

        let limits = Limits {
            deadline,
            timeout: self.timeout,
            max_output: self.max_output.unwrap_or(usize::MAX),
        };
        let status = wait_until(&mut child, &limits, &over)?;
        Ok(Output {
            status,
            stdout: collect(&out, &limits)?,
            stderr: collect(&err, &limits)?,
        })
    }
}

/// The allowlisted part of an environment ([`ENV_ALLOWLIST`], plus
/// [`WINDOWS_ENV_ALLOWLIST`] on Windows), in list order, read through `var` so
/// the selection is testable without touching the process's own environment.
/// A variable that is unset is simply absent; an empty one is copied as empty.
fn allowed_env(var: &dyn Fn(&str) -> Option<OsString>) -> Vec<(&'static str, OsString)> {
    let windows: &[&str] = if cfg!(windows) {
        WINDOWS_ENV_ALLOWLIST
    } else {
        &[]
    };
    ENV_ALLOWLIST
        .iter()
        .chain(windows)
        .filter_map(|&name| var(name).map(|value| (name, value)))
        .collect()
}

/// Whether hledger would read files as ASCII: no locale set, or `C`/`POSIX`.
///
/// hledger decodes files with the locale's encoding, so under one of those any
/// non-ASCII character in a journal is an error ("cannot decode byte
/// sequence"). On Linux that is a service, a container or a build sandbox with
/// no locale; the caller then hands hledger `C.UTF-8` (built into glibc).
/// A locale the user did choose, UTF-8 or not, is left alone — and reaches the
/// child, because every variable read here is on [`ENV_ALLOWLIST`].
fn needs_utf8_locale(var: &dyn Fn(&str) -> Option<OsString>) -> bool {
    let effective = ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(var)
        .find(|value| !value.is_empty());
    effective.is_none_or(|value| value == "C" || value == "POSIX")
}

/// Spawn, waiting out a kernel that says the program is **busy**.
///
/// Linux refuses to `exec` a file that any process still holds open for WRITING,
/// with `ETXTBSY` — and the process holding it need not be one that is doing any
/// writing. `fork` copies the file-descriptor table, so a write descriptor that
/// another thread had open at that instant lives on in the forked child until it
/// reaches its own `exec`, and any attempt to run that file in the window loses.
/// Writing a program and immediately running it from a multi-threaded process is
/// therefore a race, on a file that is complete, closed and executable.
///
/// Untreated it is the worst possible diagnosis: [`probe_version`] reads a spawn
/// failure as "not here, try the next candidate", so a transient `ETXTBSY` on the
/// binary the user configured resolves to `hledger was not found` — sending them
/// to look for a missing installation that is sitting right there. A package
/// manager replacing hledger during an import is the real-world trigger; the
/// tests, which write a stub and run it from a test binary running tests on
/// every core, are the frequent one and the reason this was found.
///
/// The window closes as soon as the forked child `exec`s — microseconds — so a
/// short poll covers it. macOS does not implement the behaviour at all, which is
/// why the test that pins this is Linux-only.
fn spawn_retrying_while_busy(
    command: &mut Command,
    deadline: Instant,
) -> std::io::Result<std::process::Child> {
    let give_up = deadline.min(Instant::now() + BUSY_BUDGET);
    loop {
        match command.spawn() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < give_up =>
            {
                std::thread::sleep(BUSY_INTERVAL);
            }
            settled => return settled,
        }
    }
}

/// Why a drain thread produced no buffer.
#[derive(Debug)]
enum DrainError {
    /// The pipe could not be read.
    Io,
    /// The stream passed the cap; the thread stopped reading and dropped the
    /// pipe.
    TooLarge,
}

/// What a drain thread hands back.
type Drained = Result<Vec<u8>, DrainError>;

/// The bounds one call is held to, carried together through the wait.
struct Limits {
    deadline: Instant,
    /// The budget `deadline` was computed from, for the error only.
    timeout: Duration,
    /// [`Invocation::max_output`], or `usize::MAX`.
    max_output: usize,
}

/// Drain one pipe to EOF (or to `limit + 1` bytes) on a detached thread,
/// reporting through a channel. Passing the limit also raises `over`, so the
/// waiting thread can kill the child without waiting for it to finish writing.
///
/// Generic over the reader so `ChildStdout` and `ChildStderr` — distinct types
/// with no common trait object we can name — share one implementation.
fn drain<R: Read + Send + 'static>(
    pipe: Option<R>,
    limit: Option<usize>,
    over: &Arc<AtomicBool>,
) -> Receiver<Drained> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let over = Arc::clone(over);
    std::thread::spawn(move || {
        let drained = read_all(pipe, limit);
        if matches!(drained, Err(DrainError::TooLarge)) {
            over.store(true, Ordering::Release);
        }
        // A send failure means the caller already gave up (it timed out and
        // dropped the receiver), which is not this thread's problem.
        let _ = sender.send(drained);
    });
    receiver
}

/// Read everything the pipe will give us, up to one byte past `limit`. An
/// absent pipe reads as empty rather than as an error: `Command` only leaves
/// `None` where we did not ask for a pipe, which cannot happen here, and
/// inventing a failure for it would be noise.
fn read_all<R: Read>(pipe: Option<R>, limit: Option<usize>) -> Drained {
    let mut buffer = Vec::new();
    let Some(pipe) = pipe else {
        return Ok(buffer);
    };
    match limit {
        None => {
            let mut pipe = pipe;
            pipe.read_to_end(&mut buffer).map_err(|_| DrainError::Io)?;
        }
        Some(limit) => {
            // One byte more than allowed is enough to know the cap was passed;
            // reading stops there and the pipe is dropped with this thread.
            let wanted = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
            pipe.take(wanted)
                .read_to_end(&mut buffer)
                .map_err(|_| DrainError::Io)?;
            if buffer.len() > limit {
                return Err(DrainError::TooLarge);
            }
        }
    }
    Ok(buffer)
}

/// Take one drained stream, still bounded by the call's deadline.
///
/// The child has already exited by the time this runs, so the pipes are closed
/// and the reader is at most microseconds from finishing — but "the child
/// exited" does not prove the pipe is closed (see [`Invocation::run`] on
/// grandchildren), so this waits with a bound rather than forever.
///
/// [`COLLECT_GRACE`] is the floor on that bound. Without it a command that
/// finished legitimately, just barely inside its budget, would report a timeout
/// for output that is already sitting in the channel.
fn collect(stream: &Receiver<Drained>, limits: &Limits) -> Result<Vec<u8>, HledgerError> {
    let remaining = limits
        .deadline
        .saturating_duration_since(Instant::now())
        .max(COLLECT_GRACE);
    match stream.recv_timeout(remaining) {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(DrainError::Io)) => Err(HledgerError::Unrunnable),
        Ok(Err(DrainError::TooLarge)) => Err(HledgerError::OutputTooLarge {
            limit: limits.max_output,
        }),
        Err(RecvTimeoutError::Timeout) => Err(HledgerError::TimedOut {
            after: limits.timeout,
        }),
        // The reader thread panicked, which for a `read_to_end` into a `Vec`
        // means an allocation failure we cannot do anything useful about.
        Err(RecvTimeoutError::Disconnected) => Err(HledgerError::Unrunnable),
    }
}

/// Wait for the child to exit, or kill it at the deadline or as soon as a
/// drain thread reports the output cap passed (`over`).
///
/// A poll loop rather than a blocking `wait()` on a helper thread because we
/// need the `&mut Child` to kill with, and handing it to another thread to get a
/// blocking wait means we no longer have it when the timeout fires. The sleep is
/// clamped to the remaining budget, so a short timeout is honoured to within one
/// syscall rather than rounded up to a whole poll interval.
fn wait_until(
    child: &mut std::process::Child,
    limits: &Limits,
    over: &AtomicBool,
) -> Result<ExitStatus, HledgerError> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Err(_) => return Err(HledgerError::Unrunnable),
            Ok(None) => {}
        }
        let now = Instant::now();
        let failure = if over.load(Ordering::Acquire) {
            Some(HledgerError::OutputTooLarge {
                limit: limits.max_output,
            })
        } else if now >= limits.deadline {
            Some(HledgerError::TimedOut {
                after: limits.timeout,
            })
        } else {
            None
        };
        if let Some(failure) = failure {
            let _ = child.kill();
            // Reap it, so a killed child does not linger as a zombie for the
            // life of a long-running desktop session.
            let _ = child.wait();
            return Err(failure);
        }
        std::thread::sleep(POLL_INTERVAL.min(limits.deadline - now));
    }
}

/// What a finished invocation produced. `stdout` and `stderr` are separate
/// buffers and stay that way — see invariant 3 on the module.
#[derive(Debug, Clone)]
pub struct Output {
    /// The child's exit status. hledger uses a non-zero exit for a failed check
    /// or a rules error, which is normal and expected, so this is reported
    /// rather than turned into an `Err`.
    pub status: ExitStatus,
    /// For `import --dry-run`, the proposed transactions as journal text.
    pub stdout: Vec<u8>,
    /// For `import --dry-run`, the `would import N new transactions` line — and
    /// for a failure, hledger's own diagnostic, which is good enough to show the
    /// user verbatim.
    pub stderr: Vec<u8>,
}

impl Output {
    /// Did the child exit zero?
    #[must_use]
    pub fn success(&self) -> bool {
        self.status.success()
    }

    /// stdout as text, replacing any invalid UTF-8 rather than failing: this is
    /// shown to a user or re-parsed as a journal, and neither is improved by an
    /// error about byte 4,318.
    ///
    /// Line endings are normalised to `\n`. hledger on Windows writes text
    /// mode, so its piped output ends every line `\r\n`; everything downstream
    /// (the proposal appended to a journal, the reconciliation input, CSV and
    /// JSON parsing, the preview) is written for `\n`, and a write into a
    /// journal re-applies that file's own terminator
    /// ([`crate::edit::dominant_line_terminator`]). One choke point rather than
    /// a `trim_end_matches('\r')` at every caller.
    #[must_use]
    pub fn stdout_lossy(&self) -> String {
        lossy_lf(&self.stdout)
    }

    /// stderr as text. See [`stdout_lossy`](Self::stdout_lossy).
    #[must_use]
    pub fn stderr_lossy(&self) -> String {
        lossy_lf(&self.stderr)
    }
}

/// `bytes` as UTF-8 (lossily) with every `\r\n` turned into `\n`. A lone `\r`
/// is left alone: it is not a line ending hledger writes, so it is data.
fn lossy_lf(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text.into_owned()
    }
}

/// Ask one candidate binary what version it is.
///
/// A spawn failure or a timeout is [`Probe::Absent`] — "not here, try the next"
/// — because both are what a stale preference or a broken symlink look like.
/// Output that does not parse is [`Probe::Unrecognised`], which is terminal.
/// A binary that is momentarily *busy* looks like neither and is waited out
/// before it can be mistaken for a missing one: [`spawn_retrying_while_busy`].
///
/// # The one invocation that may fall back to reading a config
///
/// [`NO_CONF`] did not exist before hledger 1.40 — the same release that
/// introduced config files, and the same release [`MIN_HLEDGER`] is set to. So
/// against a 1.39 the flag is an unrecognised option: hledger prints a usage
/// dump, nothing parses as a version, and this would answer
/// [`Probe::Unrecognised`], which resolves to [`HledgerError::Unrunnable`] —
/// "could not run hledger" — for a binary sitting right there that we could have
/// named a version for.
///
/// Losing [`HledgerError::TooOld`] would be losing the one message that tells
/// that user what to do. So an unrecognised answer is retried **once** without
/// the flag, and only that retry may read a config. It is safe to make the
/// exception exactly here and nowhere else:
///
/// * it is only ever reached on a binary that has just rejected `--no-conf`,
///   i.e. one too old to read a config file at all;
/// * the sole thing done with the result is compare it against [`MIN_HLEDGER`],
///   which the retry can only make *more* conservative — a config cannot invent
///   a version banner, and anything unparseable stays `Unrecognised`;
/// * nothing it produces is parsed as a journal or written anywhere.
fn probe_version(program: &Path) -> Probe {
    match ask_version(program, false) {
        Probe::Unrecognised => ask_version(program, true),
        answered => answered,
    }
}

/// Run `program --version` exactly once and classify the answer. See
/// [`probe_version`] for when `read_config` may be `true`.
fn ask_version(program: &Path, read_config: bool) -> Probe {
    let mut invocation = Invocation::new(program.to_path_buf(), vec![OsString::from("--version")])
        .timeout(VERSION_TIMEOUT);
    invocation.read_config = read_config;
    invocation.run().map_or(Probe::Absent, |output| {
        Version::parse(&output.stdout_lossy()).map_or(Probe::Unrecognised, Probe::Reported)
    })
}

/// Does `program` actually answer `--version` like hledger?
///
/// The STORE-time half of `hledgerPath` validation (SEC-14), exposed from this
/// module because running a program is this module's job and nobody else's —
/// see the `Command::new` rule at the top of the file.
///
/// It deliberately says nothing about the version. [`Hledger::resolve`] owns the
/// [`MIN_HLEDGER`] gate, and it has to keep owning it: a user who pins an old
/// hledger should get [`HledgerError::TooOld`], which names the number they need,
/// rather than a store-time refusal that cannot say what is wrong with the path
/// they just typed. So this accepts any [`Probe::Reported`].
///
/// It runs the candidate exactly ONCE, with [`NO_CONF`] — never
/// [`probe_version`]'s config-reading retry. Whoever holds the access token can
/// name any binary here, and the probe is itself an `exec`, so every extra run is
/// an extra execution handed to that caller for free. The cost is that a pre-1.40
/// hledger, which rejects `--no-conf`, is refused at save time with a generic
/// message instead of reaching [`Hledger::resolve`]'s [`HledgerError::TooOld`].
///
/// # Errors
/// A fixed phrase — never the path, which a settings route would otherwise leak
/// into its response body — saying which way the probe failed.
pub fn probe_answers_like_hledger(program: &Path) -> Result<(), &'static str> {
    if !PROCESS {
        return Err("cannot be run by this build (it has no external-tools support)");
    }
    match ask_version(program, false) {
        Probe::Reported(_) => Ok(()),
        Probe::Absent => Err("could not be run"),
        Probe::Unrecognised => Err("did not report an hledger version (1.40+ required)"),
    }
}

/// Whether `path` names a binary we could actually execute: the cheap, purely
/// stat-based check [`Hledger::resolve`] runs over every explicit candidate,
/// and the first step of a host's store-time check on a path a user typed.
///
/// Four properties, each earning its place:
///
/// * **Absolute.** A relative path resolves against the process's working
///   directory, which for a double-clicked desktop app is `/` on macOS and the
///   user's home on Linux. A preference that means a different binary depending
///   on how the app was launched is not a preference.
/// * **Exists.**
/// * **A regular file.** `exists()` is equally true of a directory, a device
///   node and a FIFO, and handing `Command::new` one of those is a call that
///   can take an unbounded time to fail.
/// * **Executable.** Checked via the mode bits on unix. This is an
///   INFORMATIONAL check, not an access-control one: it can race, and the real
///   authority is the kernel at `exec` time. It exists to produce a good error
///   at the moment the user typed the path rather than a bad one much later.
///
/// On non-unix targets the mode check is skipped (Windows has no execute bit;
/// executability there is a function of the file extension).
///
/// # Errors
/// A fixed phrase naming the failed property, never the path.
pub fn check_executable(path: &Path) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("must be an absolute path");
    }
    let meta = std::fs::metadata(path).map_err(|_| "does not exist")?;
    if !meta.is_file() {
        return Err("is not a regular file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err("is not executable");
        }
    }
    Ok(())
}

/// A build without `process` spawns nothing: run with
/// `cargo test -p ledgeline-core --lib hledger`.
#[cfg(all(test, not(feature = "process")))]
mod without_process {
    use super::*;

    #[test]
    fn nothing_is_spawned_and_the_error_says_why() {
        let resolved = Hledger::resolve([PathBuf::from("/bin/sh")]);
        assert!(matches!(resolved, Err(HledgerError::Disabled)));
        let ran = Hledger::for_tests(Path::new("/bin/sh"))
            .invoke(["--version"])
            .run();
        assert!(matches!(ran, Err(HledgerError::Disabled)));
        assert!(
            HledgerError::Disabled
                .to_string()
                .contains("external-tools")
        );
        assert!(probe_answers_like_hledger(Path::new("/bin/sh")).is_err());
    }
}

#[cfg(test)]
mod hledger2_tests {
    use super::*;

    fn at(major: u32, minor: u32) -> Hledger {
        Hledger::for_tests_at(Path::new("/bin/hledger"), Version { major, minor })
    }

    /// The flag 1.x rejects is only ever passed to hledger 2.
    #[test]
    fn the_hledger1_layout_flag_goes_to_hledger_2_only() {
        assert_eq!(at(1, 52).hledger1_layout(), None);
        assert_eq!(at(2, 0).hledger1_layout(), Some("--layout=hledger1"));
        assert_eq!(at(3, 1).hledger1_layout(), Some("--layout=hledger1"));
        assert_eq!(at(1, 52).as_written(), None);
        assert_eq!(at(2, 0).as_written(), Some("--ignore-lots"));
    }

    /// hledger 2's bare `help` is a quick reference; the manual is a PART.
    #[test]
    fn the_manual_arguments_follow_the_version() {
        assert_eq!(at(1, 52).manual_args(), ["help", "--pager=n", "--color=n"]);
        assert_eq!(at(2, 0).manual_args()[..3], ["help", "manual", "PART 1"]);
    }

    /// hledger 2 reads `-I` as `--ignore-assertions --ignore-lots`, which
    /// silently changes what a lot-tracking journal adds up to.
    /// The long form means the same in both versions, so production code never
    /// spells it short. The argv builders take arbitrary strings, so this
    /// scans the non-test source of every crate in the workspace that can build
    /// an invocation — this one, the apps, and Reporter's once it exists. A
    /// directory that is absent (a packaged `ledgeline-core` on its own) is
    /// skipped.
    #[test]
    fn no_production_invocation_passes_the_short_ignore_flag() {
        fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    found.push(path);
                }
            }
        }
        let core = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        sources(&core.join("src"), &mut files);
        if let Some(root) = core.parent().and_then(Path::parent) {
            for crates in [
                root.join("crates"),
                root.join("invoicer/crates"),
                root.join("reporter/crates"),
            ] {
                let Ok(members) = std::fs::read_dir(crates) else {
                    continue;
                };
                for member in members.flatten() {
                    if member.path() != core {
                        sources(&member.path().join("src"), &mut files);
                    }
                }
            }
        }
        assert!(
            files
                .iter()
                .any(|path| path.ends_with("hledger/process.rs")),
            "the scan must at least see this file"
        );
        let offenders: Vec<String> = files
            .iter()
            .filter(|path| {
                let text = std::fs::read_to_string(path).expect("readable source");
                let production = text
                    .split_once("#[cfg(test)]")
                    .map_or(text.as_str(), |(before, _)| before);
                production.contains("\"-I\"")
            })
            .map(|path| path.display().to_string())
            .collect();
        assert!(
            offenders.is_empty(),
            "use \"--ignore-assertions\", not \"-I\" (hledger 2 also reads it as \
             --ignore-lots): {offenders:?}"
        );
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;

    fn output(stdout: &[u8], stderr: &[u8]) -> Output {
        Output {
            status: ExitStatus::default(),
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    /// hledger.exe writing to a pipe ends lines `\r\n`; callers see `\n`.
    #[test]
    fn windows_line_endings_are_read_as_lf() {
        let crlf = output(
            b"2026-02-01 A\r\n    assets:bank  $-405\r\n    expenses\r\n\r\n",
            b"would import 1 new transactions\r\n",
        );
        assert_eq!(
            crlf.stdout_lossy(),
            "2026-02-01 A\n    assets:bank  $-405\n    expenses\n\n"
        );
        assert_eq!(crlf.stderr_lossy(), "would import 1 new transactions\n");
    }

    #[test]
    fn lf_output_and_a_lone_cr_are_untouched() {
        assert_eq!(output(b"a\nb\n", b"").stdout_lossy(), "a\nb\n");
        assert_eq!(output(b"a\rb\n", b"").stdout_lossy(), "a\rb\n");
        assert_eq!(
            output(b"caf\xc3\xa9\r\n\xff", b"").stdout_lossy(),
            "caf\u{e9}\n\u{fffd}"
        );
    }

    #[test]
    fn the_sibling_carries_the_platform_executable_suffix() {
        let expected = if cfg!(windows) {
            "hledger.exe"
        } else {
            "hledger"
        };
        assert_eq!(sibling_name(), expected);
    }

    /// Plain arguments and Unix paths pass through `argv` byte for byte.
    #[test]
    fn argv_leaves_ordinary_arguments_alone() {
        let argv = Hledger::for_tests(Path::new("/bin/hledger"))
            .invoke(["-f", "/books/main.journal", "balance", "--alias=a=b"])
            .argv();
        assert_eq!(
            argv,
            [
                "--no-conf",
                "-f",
                "/books/main.journal",
                "balance",
                "--alias=a=b"
            ]
            .map(OsString::from)
        );
    }

    /// On Windows a canonical `\\?\C:\…` path reaches hledger as `C:\…`.
    #[cfg(windows)]
    #[test]
    fn argv_simplifies_verbatim_paths() {
        let argv = Hledger::for_tests(Path::new(r"C:\hledger.exe"))
            .invoke(["-f", r"\\?\C:\books\main.journal"])
            .argv();
        assert_eq!(argv[2], OsString::from(r"C:\books\main.journal"));
    }

    /// The cap reads one byte past the limit and no further.
    #[test]
    fn a_capped_read_stops_one_byte_past_the_limit() {
        let read = |bytes: &'static [u8], limit| read_all(Some(bytes), limit);
        assert_eq!(read(b"abc", Some(3)).expect("at the cap"), b"abc");
        assert!(matches!(read(b"abcd", Some(3)), Err(DrainError::TooLarge)));
        assert_eq!(read(b"abcd", None).expect("no cap"), b"abcd");
        assert_eq!(read(b"", Some(0)).expect("empty"), b"");
        assert!(matches!(read(b"a", Some(0)), Err(DrainError::TooLarge)));
    }
}

#[cfg(all(test, unix))]
mod path_search_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn executable(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).expect("mkdir");
        let file = dir.join("hledger");
        std::fs::write(&file, "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        file
    }

    /// Its answer is its own number, asked about while it runs.
    #[cfg(feature = "process")]
    #[test]
    fn hledger_is_a_tool_of_ours_while_it_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = executable(dir.path());
        std::fs::write(
            &file,
            "#!/bin/sh\necho $$ > id.new; mv id.new id; exec sleep 1\n",
        )
        .expect("write");
        let tool = Hledger::for_tests(&file);
        std::thread::scope(|scope| {
            let run = scope.spawn(|| {
                tool.invoke(["--version"])
                    .current_dir(dir.path())
                    .timeout(Duration::from_secs(5))
                    .run()
            });
            let id = loop {
                let said = std::fs::read_to_string(dir.path().join("id"));
                if let Some(id) = said.ok().and_then(|id| id.trim().parse().ok()) {
                    break id;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            assert!(crate::own_programs::is_running(id));
            let _ = run.join().expect("it ran");
            assert!(!crate::own_programs::is_running(id));
        });
    }

    // Security finding 9: the `PATH` fallback is resolved here, to an
    // absolute path, skipping relative entries (`.`, empty), which the OS
    // loader would have searched against the working directory a report
    // runs in — the folder being reported on.
    #[test]
    fn the_path_search_skips_relative_entries_and_answers_absolute() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = dir.path().join("first");
        std::fs::create_dir_all(&first).expect("mkdir");
        let found = executable(&dir.path().join("second"));
        let not_executable = dir.path().join("third");
        std::fs::create_dir_all(&not_executable).expect("mkdir");
        std::fs::write(not_executable.join("hledger"), "").expect("write");
        let path = std::env::join_paths([
            PathBuf::from("."),
            PathBuf::from("relative/bin"),
            PathBuf::new(),
            first,
            not_executable,
            dir.path().join("second"),
        ])
        .expect("PATH");
        assert_eq!(path_hledger(Some(&path)), Some(found));
        let only_relative = std::env::join_paths([".", "bin"]).expect("PATH");
        assert_eq!(path_hledger(Some(&only_relative)), None);
        assert_eq!(path_hledger(None), None);
    }

    // Code review 30: a link to the binary finds the sibling beside the
    // binary, not beside the link (the canonicalization `sibling_hledger`
    // applies to `current_exe()`).
    #[test]
    fn the_sibling_is_looked_for_beside_the_real_binary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let real = executable(&root.join("store/app/bin")).with_file_name("ledgeline-reporter");
        std::fs::write(&real, "").expect("write");
        let profile = root.join("profile/bin");
        std::fs::create_dir_all(&profile).expect("mkdir");
        let link = profile.join("ledgeline-reporter");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        assert_eq!(
            sibling_of(&link),
            Some(root.join("store/app/bin/hledger")),
            "beside the binary, not the link"
        );
        // One beside the link itself is used as before.
        let beside = executable(&profile);
        assert_eq!(sibling_of(&link), Some(beside));
        // A path that can't be canonicalized is used as it is.
        assert_eq!(
            sibling_of(&root.join("gone/app")),
            Some(root.join("gone/hledger"))
        );
    }
}

#[cfg(test)]
mod env_tests {
    use super::{ENV_ALLOWLIST, WINDOWS_ENV_ALLOWLIST, allowed_env, needs_utf8_locale};
    use std::ffi::OsString;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), OsString::from(value)))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        }
    }

    fn with(pairs: &[(&str, &str)]) -> bool {
        needs_utf8_locale(&lookup(pairs))
    }

    #[test]
    fn only_a_missing_or_plain_c_locale_gets_utf8() {
        assert!(with(&[]));
        assert!(with(&[("LANG", "C")]));
        assert!(with(&[("LC_ALL", ""), ("LANG", "POSIX")]));
        assert!(!with(&[("LANG", "en_US.UTF-8")]));
        assert!(!with(&[("LC_CTYPE", "de_DE.ISO-8859-1"), ("LANG", "C")]));
        assert!(with(&[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")]));
    }

    /// Only allowlisted names are selected, set ones only, in list order.
    #[test]
    fn the_allowlist_selects_and_nothing_else_passes() {
        let selected = allowed_env(&lookup(&[
            ("LEDGER_FILE", "/elsewhere/main.journal"),
            ("HLEDGER_OPTS", "--auto"),
            ("COLUMNS", "40"),
            ("XDG_CONFIG_HOME", "/x"),
            ("LANG", "en_US.UTF-8"),
            ("PATH", "/bin"),
            ("TZ", ""),
        ]));
        let names: Vec<&str> = selected.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["PATH", "TZ", "LANG"]);
        assert_eq!(selected[2].1, OsString::from("en_US.UTF-8"));
    }

    /// The locale variables `needs_utf8_locale` reads must reach the child too,
    /// or its answer would describe a locale hledger never sees.
    #[test]
    fn every_locale_input_is_allowlisted() {
        for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
            assert!(ENV_ALLOWLIST.contains(&name), "{name}");
        }
        for name in ["LEDGER_FILE", "HLEDGER", "COLUMNS"] {
            assert!(
                !ENV_ALLOWLIST
                    .iter()
                    .chain(WINDOWS_ENV_ALLOWLIST)
                    .any(|allowed| allowed.eq_ignore_ascii_case(name)),
                "{name}"
            );
        }
    }
}
