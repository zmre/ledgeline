//! A report's `journal:` key (plan 58 B, "Journal paths").
//!
//! Reporter's writers only ever write paths **relative to the report**
//! (`../all.journal`), so a report keeps working whichever folder it is
//! opened from. A hand-written `/x` still means "from the folder opened"
//! ([`crate::root`]); [`root_based`] finds such entries for `check` and the
//! problems drawer, and [`make_relative`] rewrites them. [`rebase`] keeps
//! relative entries pointing at the same files when a report moves.
//!
//! Each writer replaces the whole key (one entry: a scalar; several: a flow
//! list), leaves every other line alone, and reads the result back.

use ledgeline_core::vault::VaultPath;

use super::EditError;
use super::frontmatter::{relative_entry, remove_key, set_key, yaml_scalar};
use crate::report::Frontmatter;

/// What `check` and the problems drawer say about a `/x` entry.
pub const ROOT_BASED_WARNING: &str = "starts with `/`, so it depends on which folder Reporter opens; \
     make it relative to the report";

/// The `journal:` entries that start with `/` (from the folder opened), not
/// `//` (a network path, refused anyway).
#[must_use]
pub fn root_based(frontmatter: &Frontmatter) -> Vec<String> {
    frontmatter
        .journals
        .iter()
        .filter(|e| is_root_based(e))
        .cloned()
        .collect()
}

fn is_root_based(entry: &str) -> bool {
    entry.starts_with('/') && !entry.starts_with("//")
}

/// Whether `entry` is relative to the report (not `/x`, `~/x`, a drive or a
/// network path): what [`rebase`] moves.
fn is_report_relative(entry: &str) -> bool {
    let bytes = entry.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    !(entry.starts_with('/') || entry.starts_with('\\') || entry.starts_with('~') || drive)
}

/// The entries for a report in `report_dir` reading `journals` (root-relative):
/// each relative to the report. A journal outside the folder is written as
/// its path is spelled from the root (`../shared/x.journal`), rebased.
#[must_use]
pub fn entries_for(report_dir: &VaultPath, journals: &[VaultPath]) -> Vec<String> {
    journals
        .iter()
        .map(|journal| lexical_relative(report_dir.as_str(), journal.as_str()))
        .collect()
}

/// `text` with `journal:` naming `entries` (relative to the report), or
/// without the key when there are none (the folder's fallbacks then apply).
///
/// # Errors
/// [`EditError::Frontmatter`] for an unusual layout; [`EditError::Verify`]
/// when the result doesn't read back as `entries`.
pub fn set_entries(text: &str, entries: &[String]) -> Result<String, EditError> {
    let out = match entries {
        [] => remove_key(text, "journal")?,
        _ => set_key(text, "journal", &yaml_value(entries))?,
    };
    let read = Frontmatter::parse(&out, &mut Vec::new());
    if read.journals != entries {
        return Err(EditError::Verify(format!(
            "journal: reads back as {:?}",
            read.journals
        )));
    }
    Ok(out)
}

/// The report at `report`'s text with every `/x` entry made relative to it.
/// Unchanged when there is none.
///
/// # Errors
/// As [`set_entries`].
pub fn make_relative(text: &str, report: &VaultPath) -> Result<String, EditError> {
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    if root_based(&frontmatter).is_empty() {
        return Ok(text.to_string());
    }
    let dir = report.parent().unwrap_or_default();
    let entries: Vec<String> = frontmatter
        .journals
        .iter()
        .map(|entry| match entry.strip_prefix('/') {
            Some(rest) if is_root_based(entry) => relative_entry(dir.as_str(), rest),
            _ => entry.clone(),
        })
        .collect();
    set_entries(text, &entries)
}

/// The text of a report moving from folder `from` to folder `to` (both
/// root-relative): every report-relative entry rewritten so it names the
/// same file from `to`. `/x`, `~/x` and absolute entries stay as written.
/// Unchanged when the folder is the same or there is nothing to rewrite.
///
/// # Errors
/// As [`set_entries`].
pub fn rebase(text: &str, from: &VaultPath, to: &VaultPath) -> Result<String, EditError> {
    if from == to {
        return Ok(text.to_string());
    }
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    if !frontmatter.journals.iter().any(|e| is_report_relative(e)) {
        return Ok(text.to_string());
    }
    let entries: Vec<String> = frontmatter
        .journals
        .iter()
        .map(|entry| {
            if is_report_relative(entry) {
                let target = join(from.as_str(), entry);
                lexical_relative(to.as_str(), &target)
            } else {
                entry.clone()
            }
        })
        .collect();
    set_entries(text, &entries)
}

/// `entry` (relative, `/` or `\` separated) resolved lexically against
/// folder `dir`: `..` past the root stays as leading `..` segments.
pub(super) fn join(dir: &str, entry: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for part in entry.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            name => parts.push(name),
        }
    }
    parts.join("/")
}

/// The path from folder `dir` (inside the root) to `target` (root-relative,
/// possibly starting with `..` when it is outside the root).
pub(super) fn lexical_relative(dir: &str, target: &str) -> String {
    if target.starts_with("..") {
        let ups = dir.split('/').filter(|s| !s.is_empty()).count();
        let mut out: Vec<&str> = std::iter::repeat_n("..", ups).collect();
        out.extend(target.split('/').filter(|s| !s.is_empty()));
        out.join("/")
    } else {
        relative_entry(dir, target)
    }
}

/// `journal:`'s value: a scalar for one entry, a flow list for several.
fn yaml_value(entries: &[String]) -> String {
    match entries {
        [one] => yaml_scalar(one),
        many => format!(
            "[{}]",
            many.iter()
                .map(|e| flow_item(e))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// An item of a flow list: plain unless it has a character the list's
/// syntax gives a meaning to.
fn flow_item(value: &str) -> String {
    let plain = yaml_scalar(value);
    if plain == value && !value.contains([',', '[', ']', '{', '}']) {
        plain
    } else {
        format!("'{}'", value.replace('\'', "''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str) -> VaultPath {
        if p.is_empty() {
            VaultPath::root()
        } else {
            VaultPath::new(p).expect("a path")
        }
    }

    #[test]
    fn entries_are_relative_to_the_report() {
        let journals = [path("all.journal"), path("books/habits.timedot")];
        assert_eq!(
            entries_for(&path("reports"), &journals),
            ["../all.journal", "../books/habits.timedot"]
        );
        assert_eq!(entries_for(&path(""), &journals[..1]), ["all.journal"]);
    }

    #[test]
    fn one_entry_is_a_scalar_several_a_flow_list_none_no_key() {
        let text = "---\ntype: report\ntitle: X\n---\nbody\n";
        assert_eq!(
            set_entries(text, &["../all.journal".to_string()]).unwrap(),
            "---\ntype: report\ntitle: X\njournal: ../all.journal\n---\nbody\n"
        );
        let two = set_entries(
            text,
            &["../a.journal".to_string(), "../b, c.journal".to_string()],
        )
        .unwrap();
        assert!(
            two.contains("journal: [../a.journal, '../b, c.journal']\n"),
            "{two}"
        );
        let back = set_entries(&two, &[]).unwrap();
        assert_eq!(back, text);
    }

    #[test]
    fn root_based_entries_are_found_and_made_relative() {
        let text =
            "---\ntype: report\njournal: [/main.journal, ../x.journal, //server/y.journal]\n---\n";
        let fm = Frontmatter::parse(text, &mut Vec::new());
        assert_eq!(root_based(&fm), ["/main.journal"]);
        let fixed = make_relative(text, &path("reports/q/health.md")).unwrap();
        let fm = Frontmatter::parse(&fixed, &mut Vec::new());
        assert_eq!(
            fm.journals,
            ["../../main.journal", "../x.journal", "//server/y.journal"]
        );
        // Nothing to do: the text is unchanged.
        let plain = "---\ntype: report\njournal: ../all.journal\n---\n";
        assert_eq!(make_relative(plain, &path("reports/h.md")).unwrap(), plain);
    }

    #[test]
    fn a_move_rewrites_relative_entries_to_the_same_files() {
        let text = "---\ntype: report\ntitle: H\njournal: [../all.journal, /main.journal, ~/b.journal, ../../out.journal]\n---\n";
        let moved = rebase(text, &path("reports"), &path("deep/er")).unwrap();
        let fm = Frontmatter::parse(&moved, &mut Vec::new());
        assert_eq!(
            fm.journals,
            [
                "../../all.journal",
                "/main.journal",
                "~/b.journal",
                "../../../out.journal"
            ]
        );
        // Back again is where it started.
        let back = rebase(&moved, &path("deep/er"), &path("reports")).unwrap();
        assert_eq!(
            Frontmatter::parse(&back, &mut Vec::new()).journals,
            [
                "../all.journal",
                "/main.journal",
                "~/b.journal",
                "../../out.journal"
            ]
        );
        assert_eq!(
            rebase(text, &path("reports"), &path("reports")).unwrap(),
            text
        );
        let to_root = rebase(
            "---\njournal: ../all.journal\n---\n",
            &path("reports"),
            &path(""),
        )
        .unwrap();
        assert!(to_root.contains("journal: all.journal\n"));
    }

    #[test]
    fn joins_are_lexical() {
        assert_eq!(join("reports", "../all.journal"), "all.journal");
        assert_eq!(join("", "../x.journal"), "../x.journal");
        assert_eq!(join("a/b", "./c/../d.journal"), "a/b/d.journal");
        assert_eq!(lexical_relative("a", "../x.journal"), "../../x.journal");
    }
}
