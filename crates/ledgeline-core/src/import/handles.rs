//! Handles a client names files by (a rules file, a journal, a CSV
//! destination): checked on shape before anything touches the filesystem, and
//! the one id → rules-file resolution.

use crate::rules::{Discovery, RulesPath};

use super::ImportError;

/// Longest client-supplied relative handle accepted, in bytes. `PATH_MAX` on
/// macOS; a handle longer than the platform's own limit cannot name a file that
/// exists. Same number, and the same argument, as Ledgeline's
/// Ledgeline's rules routes (`rules_api::MAX_ID_BYTES`).
pub const MAX_ID_BYTES: usize = 1024;

/// How many `/`-separated components a handle may have. Matches
/// `rules_api::MAX_ID_COMPONENTS`, which is the discovery scan's depth plus the
/// file name — a cap below that would refuse a handle the scan itself produced.
pub const MAX_ID_COMPONENTS: usize = 9;

/// The caller's own string, escaped and clipped, ready for an error body.
///
/// `{:?}` escapes control characters, so a NUL or an ANSI escape sequence in a
/// hostile handle reaches a terminal or a dialog as `\u{0}` rather than as
/// itself. Byte-for-byte the argument Ledgeline's `rules_api::quoted` makes.
#[must_use]
pub fn quoted(value: &str) -> String {
    /// Long enough for any real handle, short enough that a hostile one cannot
    /// make a response large.
    const MAX_QUOTED_CHARS: usize = 120;
    let clipped: String = value.chars().take(MAX_QUOTED_CHARS).collect();
    if clipped.len() < value.len() {
        format!("{clipped:?}…")
    } else {
        format!("{clipped:?}")
    }
}

/// Reject a relative handle that could not name a file inside the journal
/// directory — on SHAPE alone, before anything touches the filesystem.
///
/// Refused: empty; over [`MAX_ID_BYTES`]; more than [`MAX_ID_COMPONENTS`]
/// components; a leading `/`; a `\` anywhere (a Windows separator, which would
/// make `..\` a traversal on one platform and a filename on another); an empty,
/// `.` or `..` component; a `:` (a Windows drive letter, and an NTFS/macOS
/// alternate data stream); any ASCII control character; and anything not ending
/// in `suffix` when one is required.
///
/// **This is not what provides confinement.** For `rulesId` and `journalId` that
/// is set membership; for `csvPath` it is the import's `resolve_destination`. This layer
/// exists so that a bug in one of those is not the only thing standing between a
/// caller's string and a path.
pub fn validate_relative_id(id: &str, what: &str, suffix: Option<&str>) -> Result<(), ImportError> {
    let components: Vec<&str> = id.split('/').collect();
    let well_formed = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.starts_with('/')
        && !id.contains('\\')
        && !id.contains(':')
        && !crate::text::has_ascii_control(id)
        && components.len() <= MAX_ID_COMPONENTS
        && components
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != "..")
        && suffix.is_none_or(|suffix| ends_with_suffix(id, suffix));
    if well_formed {
        return Ok(());
    }
    let requirement = suffix.map_or_else(String::new, |suffix| {
        format!(", and it must end in `{suffix}`")
    });
    Err(ImportError::BadRequest(format!(
        "{} is not a usable {what}: it is a path relative to the journal directory, \
         forward-slash separated, at most {MAX_ID_COMPONENTS} plain components and \
         {MAX_ID_BYTES} bytes{requirement}",
        quoted(id)
    )))
}

/// Does `id` end in `suffix`, matched ASCII-case-insensitively?
///
/// Compared as BYTES: slicing a `&str` at a fixed offset from the end could land
/// mid-code-point and panic, while `[u8]` has no such hazard and every suffix
/// here is pure ASCII.
#[must_use]
pub fn ends_with_suffix(id: &str, suffix: &str) -> bool {
    let (bytes, suffix) = (id.as_bytes(), suffix.as_bytes());
    bytes.len() > suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The `404` every resolution failure returns.
///
/// **Identical for every cause**, so the route cannot be used to tell "not
/// there" from "not a regular file" from "outside the root". It names the
/// caller's own handle and nothing else.
#[must_use]
pub fn unresolved(what: &str, id: &str) -> ImportError {
    ImportError::NotFound(format!(
        "no {what} {} is available beside this journal",
        quoted(id)
    ))
}

/// Resolve a `rulesId` through the discovery scan — the only id → rules-file
/// resolution in this codebase, by exact string equality against a set scanned
/// in this request.
pub fn resolve_rules(discovery: &Discovery, id: &str) -> Result<RulesPath, ImportError> {
    validate_relative_id(id, "rules file id", Some(".rules"))?;
    discovery
        .resolve(id)
        .map(|found| found.path().clone())
        .ok_or_else(|| unresolved("rules file", id))
}
