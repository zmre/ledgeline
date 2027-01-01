//! Diagnostic logging for the apps' local servers: a `tracing` subscriber on
//! stderr, a panic hook that logs through it, and the per-response pieces
//! [`crate::security::harden`] uses to log every server error with the request
//! it answered.
//!
//! # What is logged, and at which level
//!
//! The default level is `warn`, so a plain launch prints only what went wrong:
//! every `500` response (method, path and the first line of its message) and
//! every panic. Request lines, query strings and full error messages are
//! `debug`, because a query string or an engine message can carry account
//! names, payees and amounts, and those must not land in a terminal or log file
//! the user did not ask for.
//!
//! # Choosing the level
//!
//! In order of precedence:
//!
//! 1. the command-line flags (`-v` = info, `-vv` = debug, `-vvv` = trace;
//!    `--debug` = debug plus a line per request),
//! 2. `$LEDGELINE_LOG`, an `EnvFilter` directive (`debug`,
//!    `ledgeline=trace,tower_http=debug`, …),
//! 3. `$RUST_LOG`, the same syntax,
//! 4. `warn`.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing_subscriber::EnvFilter;

/// The app-specific variable read before `RUST_LOG`.
pub const LOG_ENV: &str = "LEDGELINE_LOG";

/// The level used when no flag or variable says otherwise.
const DEFAULT_DIRECTIVE: &str = "warn";

/// Whether [`crate::security::harden`] adds a per-request trace layer. Set
/// once, by [`init`], before any router is built.
static REQUEST_TRACING: AtomicBool = AtomicBool::new(false);

/// How loud the command line asked the log to be.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogOptions {
    /// How many times `-v`/`--verbose` was given.
    pub verbose: u8,
    /// `--debug`: debug level and one line per HTTP request.
    pub debug: bool,
}

impl LogOptions {
    /// The `EnvFilter` directive the flags ask for, or `None` when they ask for
    /// nothing and the environment decides.
    #[must_use]
    pub fn flag_directive(self) -> Option<&'static str> {
        match (self.debug, self.verbose) {
            (_, 3..) => Some("trace"),
            (true, _) | (false, 2) => Some("debug"),
            (false, 1) => Some("info"),
            (false, 0) => None,
        }
    }
}

/// The directive in force for `options` and the two variables' values, by the
/// precedence in the module docs. Pure, so it is testable without touching the
/// process environment.
#[must_use]
pub fn effective_directive(
    options: LogOptions,
    ledgeline_log: Option<&str>,
    rust_log: Option<&str>,
) -> String {
    options
        .flag_directive()
        .or_else(|| non_empty(ledgeline_log))
        .or_else(|| non_empty(rust_log))
        .unwrap_or(DEFAULT_DIRECTIVE)
        .to_string()
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// Install the stderr subscriber and the panic hook. Call once, first thing in
/// `main`, before any server is built.
///
/// Never fails: an unusable directive falls back to the default with a warning,
/// and a subscriber some dependency already installed is left in place (its
/// output is just as good).
pub fn init(options: LogOptions) {
    let directive = effective_directive(
        options,
        std::env::var(LOG_ENV).ok().as_deref(),
        std::env::var("RUST_LOG").ok().as_deref(),
    );
    let (filter, bad_directive) = match EnvFilter::try_new(&directive) {
        Ok(filter) => (filter, None),
        Err(error) => (EnvFilter::new(DEFAULT_DIRECTIVE), Some(error)),
    };
    let installed = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(true)
        // It says so on stderr when it can't write to stderr, and panics.
        .log_internal_errors(false)
        .try_init()
        .is_ok();
    if let Some(error) = bad_directive {
        tracing::warn!("ignoring the log level {directive:?}: {error}");
    }
    if installed && options.debug {
        REQUEST_TRACING.store(true, Ordering::Relaxed);
    }
    install_panic_hook();
}

/// Whether `--debug` asked for a line per HTTP request.
#[must_use]
pub fn request_tracing() -> bool {
    REQUEST_TRACING.load(Ordering::Relaxed)
}

/// Log every panic through `tracing` (so it lands wherever the rest of the log
/// does, with a timestamp), then hand it to the previous hook, which prints the
/// backtrace when `RUST_BACKTRACE` asks for one.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|at| format!("{}:{}", at.file(), at.line()))
            .unwrap_or_else(|| "an unknown location".to_string());
        let thread = std::thread::current();
        tracing::error!(
            target: "panic",
            "thread '{}' panicked at {location}: {}",
            thread.name().unwrap_or("<unnamed>"),
            panic_message(info.payload()),
        );
        if std::env::var_os("RUST_BACKTRACE").is_some() {
            previous(info);
        }
    }));
}

/// The text of a panic payload: the `&str` or `String` `panic!` was given, or
/// a placeholder for anything else.
#[must_use]
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "a non-text panic payload"
    }
}

/// A server error's message, attached to its response so the logging layer can
/// print it beside the method and path. An app's error type inserts it into
/// the response's extensions when it renders a `5xx`.
#[derive(Debug, Clone)]
pub struct ErrorMessage(pub String);

/// The first line of `message`, at most `max` characters: what an error line
/// at the default level carries. The rest (an engine's stderr, a file's lines)
/// is for `debug`.
#[must_use]
pub fn summary_line(message: &str, max: usize) -> String {
    let first = message.lines().next().unwrap_or_default().trim();
    if first.chars().count() <= max {
        return first.to_string();
    }
    let mut cut: String = first.chars().take(max).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_win_over_the_environment() {
        let verbose = LogOptions {
            verbose: 1,
            debug: false,
        };
        assert_eq!(
            effective_directive(verbose, Some("trace"), Some("error")),
            "info"
        );
        let debug = LogOptions {
            verbose: 0,
            debug: true,
        };
        assert_eq!(effective_directive(debug, None, None), "debug");
        let loud = LogOptions {
            verbose: 5,
            debug: true,
        };
        assert_eq!(effective_directive(loud, None, None), "trace");
    }

    #[test]
    fn ledgeline_log_wins_over_rust_log_and_blank_is_unset() {
        let none = LogOptions::default();
        assert_eq!(
            effective_directive(none, Some("ledgeline=debug"), Some("error")),
            "ledgeline=debug"
        );
        assert_eq!(
            effective_directive(none, Some("  "), Some("error")),
            "error"
        );
        assert_eq!(effective_directive(none, None, None), "warn");
    }

    #[test]
    fn summary_keeps_the_first_line_and_caps_it() {
        assert_eq!(summary_line("first\nsecond", 80), "first");
        assert_eq!(summary_line("abcdef", 3), "abc…");
        assert_eq!(summary_line("", 3), "");
    }

    #[test]
    fn panic_messages_read_both_text_payloads() {
        let owned: Box<dyn std::any::Any + Send> = Box::new(String::from("owned"));
        let fixed: Box<dyn std::any::Any + Send> = Box::new("fixed");
        let other: Box<dyn std::any::Any + Send> = Box::new(7_u8);
        assert_eq!(panic_message(owned.as_ref()), "owned");
        assert_eq!(panic_message(fixed.as_ref()), "fixed");
        assert_eq!(panic_message(other.as_ref()), "a non-text panic payload");
    }
}
