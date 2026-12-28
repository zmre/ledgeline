//! Template blocks: a `Template` display names a Tera
//! template (`file=blocks/kpi-cards.html`) that turns the block's
//! [`DataTable`] into HTML. User-defined presentation with no code
//! execution: the same output in the app, the CLI, snapshots and (later)
//! iOS.
//!
//! ```text
//! file= ──TemplatePath::resolve──▶ ReportRoot::template_source (vault, capped)
//!                                         │
//! DataTable + options + theme ──context──▶ Tera (sandboxed) ──▶ sanitise ──▶ <div class="lr-template">…</div>
//! ```
//!
//! # The sandbox
//!
//! Reports and their `blocks/` travel in repos, so a template is untrusted:
//!
//! - **Paths** resolve as `@x.args` do ([`TemplatePath::resolve`]): relative
//!   to the report, `/`-rooted from the root, never out of it, `*.html`
//!   only, read through the vault (no symlinks), at most
//!   [`MAX_TEMPLATE_BYTES`].
//! - **No files, no environment.** Tera 2 is built without `glob_fs`; it has
//!   no filesystem or environment function. The one template is registered
//!   alone, so `{% include %}`, `{% import %}` and `{% extends %}` can name
//!   nothing and fail when the template is added.
//! - **Bounded.** Output stops at [`MAX_OUTPUT_BYTES`]; the render runs on
//!   its own thread and is abandoned after [`RENDER_TIME_LIMIT`] (the writer
//!   and the helpers also refuse to go on after the deadline, so a runaway
//!   loop that prints or calls one stops at once); `for` loops may nest at
//!   most [`MAX_LOOP_DEPTH`] deep, and `{% component %}` is refused, as its
//!   loops would nest inside the caller's; so is `{% set_global %}`, with
//!   which a loop could double a string on every pass; `range()` is capped
//!   at [`MAX_RANGE`] items.
//! - **Sanitised.** Whatever the template prints goes through an ammonia
//!   allowlist ([`sanitize_html`]): text and table markup and inline SVG
//!   basics, `class`, and a `style` whose properties are allowlisted and
//!   whose values carry no `url(`, `expression`, `@import`, `javascript:`
//!   or CSS escape. No script, no event attribute, no link, no image, no
//!   comment survives.
//!
//! # What a template sees
//!
//! See [`context`]: `table` (rows, columns, sections, totals, kind,
//! commodity), `rows`/`columns`/`totals` at the top level as shortcuts,
//! `options` (the display's `key=value` pairs), `theme` (colour tokens:
//! CSS variables with fallbacks in the app, plain colours in a snapshot)
//! and `block.id`. Helpers are filters: `format_amount`, `sum`, `avg`,
//! `sort_by`, `group_by`, `top`, `percent`, `sparkline_svg` (see
//! [`helpers`]).

mod context;
pub mod helpers;
mod sanitize;
#[cfg(test)]
mod tests;

use std::io::{self, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use thiserror::Error;

pub use context::context;
pub use sanitize::sanitize_html;

use crate::grammar::{DisplayOption, confined_path};
use crate::render::ThemeMode;
use crate::table::DataTable;

/// The largest template file read, in bytes.
pub const MAX_TEMPLATE_BYTES: u64 = 64 << 10;
/// The most a template may print before it is stopped, in bytes.
pub const MAX_OUTPUT_BYTES: usize = 256 << 10;
/// How long a template may take.
pub const RENDER_TIME_LIMIT: Duration = Duration::from_secs(2);
/// How deep `{% for %}` loops may nest. Two, not three: a loop that prints
/// nothing can't be interrupted, and three loops over a 5 000-row table is
/// ~10^11 iterations, which an abandoned thread would grind through for
/// hours. Two is ~2.5 × 10^7 at worst: seconds.
pub const MAX_LOOP_DEPTH: usize = 2;
/// The most items `range()` gives.
pub const MAX_RANGE: i64 = 1_000;

/// The wrapper every rendered template sits in (`class="lr-template"`).
pub const WRAPPER_CLASS: &str = "lr-template";

/// Why a template block shows its table instead.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TemplateError {
    /// No `file=`.
    #[error("a Template display needs `file=blocks/name.html`")]
    NoFile,
    /// The path is refused.
    #[error("template `{path}`: {why}")]
    BadPath {
        /// As written (escaped).
        path: String,
        /// Why.
        why: &'static str,
    },
    /// It couldn't be read.
    #[error("template `{path}`: {message}")]
    Read {
        /// The root-relative path.
        path: String,
        /// Why.
        message: String,
    },
    /// Tera refused the template (syntax, an unknown filter, an include).
    #[error("template `{path}` doesn't compile: {message}")]
    Syntax {
        /// The path, as written.
        path: String,
        /// Tera's message.
        message: String,
    },
    /// The template failed while rendering.
    #[error("template `{path}` failed: {message}")]
    Render {
        /// The path, as written.
        path: String,
        /// Tera's message.
        message: String,
    },
    /// `for` loops nest too deep.
    #[error("template `{0}` nests `for` loops more than {MAX_LOOP_DEPTH} deep")]
    TooDeep(String),
    /// It defines a component.
    #[error("template `{0}` defines a component; a template block can't have one")]
    Component(String),
    /// It uses `set_global`.
    #[error(
        "template `{0}` uses `set_global`, which a template block can't; `set` works, and `sum` or `avg` adds up a list"
    )]
    SetGlobal(String),
    /// Over [`MAX_OUTPUT_BYTES`].
    #[error("template `{0}` printed more than {kb} KB", kb = MAX_OUTPUT_BYTES / 1024)]
    TooLarge(String),
    /// Over [`RENDER_TIME_LIMIT`].
    #[error("template `{0}` took longer than {s} s", s = RENDER_TIME_LIMIT.as_secs())]
    TooSlow(String),
}

/// A template file's root-relative path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplatePath(String);

impl TemplatePath {
    /// Resolve `file=` written in a report whose folder is `report_dir`
    /// (root-relative, `/`-separated): the rules of `@x.args`, ending
    /// `.html`.
    ///
    /// # Errors
    /// [`TemplateError::BadPath`].
    pub fn resolve(raw: &str, report_dir: &str) -> Result<Self, TemplateError> {
        confined_path(raw, report_dir, ".html", "templates must end in `.html`")
            .map(Self)
            .map_err(|why| TemplateError::BadPath {
                path: raw.escape_debug().to_string(),
                why,
            })
    }

    /// The normalised path, `/`-separated.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a template renders over.
#[derive(Debug, Clone, Copy)]
pub struct TemplateInput<'a> {
    /// The block's table.
    pub table: &'a DataTable,
    /// The display's options (`file=` included).
    pub options: &'a [DisplayOption],
    /// Live (CSS variables) or snapshot (plain colours).
    pub theme: ThemeMode,
    /// The block id.
    pub block_id: &'a str,
}

/// Render `source` (the template's text; `name` is `file=` as written, for
/// messages) over `input`, sandboxed, and sanitise what it prints. The
/// result is wrapped in `<div class="lr-template">` and has no blank line,
/// so it is one HTML block wherever markdown embeds it.
///
/// # Errors
/// [`TemplateError::Syntax`], [`TemplateError::Render`],
/// [`TemplateError::TooDeep`], [`TemplateError::Component`],
/// [`TemplateError::SetGlobal`], [`TemplateError::TooLarge`],
/// [`TemplateError::TooSlow`].
pub fn render_template(
    name: &str,
    source: &str,
    input: &TemplateInput<'_>,
) -> Result<String, TemplateError> {
    let shown = name.escape_debug().to_string();
    if loop_depth(source) > MAX_LOOP_DEPTH {
        return Err(TemplateError::TooDeep(shown));
    }
    if tags(source).any(|tag| tag == "component") {
        return Err(TemplateError::Component(shown));
    }
    if tags(source).any(|tag| tag == "set_global") {
        return Err(TemplateError::SetGlobal(shown));
    }
    let mut tera = tera::Tera::new();
    helpers::register(&mut tera, input.table);
    tera.add_raw_template(TEMPLATE_NAME, source)
        .map_err(|e| TemplateError::Syntax {
            path: shown.clone(),
            message: tera_message(&e),
        })?;
    let ctx =
        tera::Context::from_serialize(&context(input)).map_err(|e| TemplateError::Render {
            path: shown.clone(),
            message: tera_message(&e),
        })?;
    let raw = run_bounded(tera, ctx, RENDER_TIME_LIMIT).map_err(|stop| match stop {
        Stop::TooLarge => TemplateError::TooLarge(shown.clone()),
        Stop::TooSlow => TemplateError::TooSlow(shown.clone()),
        Stop::Failed(message) => TemplateError::Render {
            path: shown.clone(),
            message,
        },
    })?;
    Ok(wrap(&sanitize_html(&raw)))
}

/// The name the one template is registered under: `.html`, so Tera
/// autoescapes every printed value.
const TEMPLATE_NAME: &str = "block.html";

/// `<div class="lr-template">…</div>` with blank lines dropped, so the
/// whole thing is a single CommonMark HTML block.
fn wrap(html: &str) -> String {
    let body: Vec<&str> = html
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    format!(
        "<div class=\"{WRAPPER_CLASS}\">{}</div>",
        if body.is_empty() {
            String::new()
        } else {
            format!("\n{}\n", body.join("\n"))
        }
    )
}

/// Tera's message and its causes. Tera only ever sees [`TEMPLATE_NAME`],
/// never a path, so nothing here needs redacting.
fn tera_message(error: &tera::Error) -> String {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        message.push_str(": ");
        message.push_str(&inner.to_string());
        source = inner.source();
    }
    message
}

/// The name of every `{% tag %}` (those in comments and raw blocks too,
/// which can only over-count: a refusal, never a pass).
fn tags(source: &str) -> impl Iterator<Item = &str> {
    source.split("{%").skip(1).map(|rest| {
        let tag = rest.trim_start_matches(['-', '+', ' ', '\t', '\r', '\n']);
        let end = tag
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(tag.len());
        &tag[..end]
    })
}

/// How deep `{% for %}` tags nest, read from the [`tags`] alone.
fn loop_depth(source: &str) -> usize {
    let mut depth = 0usize;
    let mut deepest = 0usize;
    for tag in tags(source) {
        match tag {
            "for" => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            "endfor" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Why a bounded render stopped.
enum Stop {
    TooLarge,
    TooSlow,
    Failed(String),
}

/// A writer that refuses to grow past [`MAX_OUTPUT_BYTES`] or to write
/// after the deadline.
struct Bounded {
    out: Vec<u8>,
    deadline: Instant,
    over: Option<bool>,
}

impl Write for Bounded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if Instant::now() > self.deadline {
            self.over = Some(false);
            return Err(io::Error::other("time"));
        }
        if self.out.len() + buf.len() > MAX_OUTPUT_BYTES {
            self.over = Some(true);
            return Err(io::Error::other("size"));
        }
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Whether a template render is still running, possibly one abandoned past
/// its deadline. Only one runs at a time, so a hostile template that keeps a
/// thread busy can't pile up more of them on every live update: a later
/// render waits up to [`RENDER_TIME_LIMIT`] for the slot, then gives up.
static RENDERING: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
static SLOT_FREED: std::sync::Condvar = std::sync::Condvar::new();

/// Holds the render slot; frees it when the worker ends, however it ends.
struct Running;

impl Running {
    fn take() -> Option<Self> {
        let busy = RENDERING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut busy, _) = SLOT_FREED
            .wait_timeout_while(busy, RENDER_TIME_LIMIT, |busy| *busy)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *busy {
            return None;
        }
        *busy = true;
        Some(Self)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *RENDERING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        SLOT_FREED.notify_one();
    }
}

thread_local! {
    /// When the render on this thread must stop, for the helpers.
    static DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Whether the render on this thread is past its deadline.
fn out_of_time() -> bool {
    DEADLINE.get().is_some_and(|at| Instant::now() > at)
}

/// Render on a worker thread, waiting at most `limit`.
fn run_bounded(tera: tera::Tera, ctx: tera::Context, limit: Duration) -> Result<String, Stop> {
    let Some(running) = Running::take() else {
        return Err(Stop::Failed(
            "another template is still rendering; try again in a moment".to_string(),
        ));
    };
    let deadline = Instant::now() + limit;
    let (send, receive) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("lr-template".to_string())
        .spawn(move || {
            let _running = running;
            DEADLINE.set(Some(deadline));
            let mut writer = Bounded {
                out: Vec::new(),
                deadline,
                over: None,
            };
            let result = tera.render_to(TEMPLATE_NAME, &ctx, &mut writer);
            let outcome = match (result, writer.over) {
                (Ok(()), _) => String::from_utf8(writer.out)
                    .map_err(|_| Stop::Failed("it printed something that isn't text".into())),
                (Err(_), Some(true)) => Err(Stop::TooLarge),
                (Err(_), Some(false)) => Err(Stop::TooSlow),
                (Err(_), None) if out_of_time() => Err(Stop::TooSlow),
                (Err(e), None) => Err(Stop::Failed(tera_message(&e))),
            };
            // The receiver may have given up; nothing to do then.
            let _ = send.send(outcome);
        });
    if worker.is_err() {
        return Err(Stop::Failed("no thread to render it on".to_string()));
    }
    match receive.recv_timeout(limit + Duration::from_millis(250)) {
        Ok(outcome) => outcome,
        // Abandoned: the worker's next write or helper fails, and it ends on
        // its own.
        Err(_) => Err(Stop::TooSlow),
    }
}
