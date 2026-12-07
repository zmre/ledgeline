//! Rewriting the absolute paths we know about out of text a report shows:
//! hledger's stderr and the journal parser's errors name files by absolute
//! path, and a report's error callout can end up in a snapshot committed to a
//! repository (plan 57 §3 "stderr is redacted", §5).
//!
//! MERGE SEAM(R2): `ledgeline-server`'s `redact::Redactor` is the same idea,
//! but it is `pub(crate)` and built from the server's `AppState`. This is its
//! path-only core (longest first, whole path components only), with no
//! filesystem access: the caller hands in the spellings it knows. When the
//! assistant extraction moves shared code into core, the two should become
//! one.

use std::path::Path;

/// An ordered set of `(absolute spelling, replacement)` swaps.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Redactor {
    swaps: Vec<(String, String)>,
}

impl Redactor {
    /// Replace a directory prefix: `dir/x` becomes `x`, and a bare mention of
    /// the directory becomes `.`. Both the path as given and its
    /// `dunce`-simplified form (Windows' `\\?\C:\…` is printed as `C:\…`).
    #[must_use]
    pub fn hide_prefix(self, dir: &Path) -> Self {
        self.swap_dir(dir, "")
    }

    /// Replace the home directory with `~`: `~/x` for anything below it.
    #[must_use]
    pub fn hide_home(self, home: &Path) -> Self {
        self.swap_dir(home, "~/")
    }

    /// Replace one file's absolute path with `shown`: how a file read from
    /// outside the root is named (its spelling from the root, plan 57 §3), so
    /// hledger's stderr names it as the notice does.
    #[must_use]
    pub fn rename(mut self, path: &Path, shown: &str) -> Self {
        for spelling in spellings(path) {
            self.swaps.push((spelling, shown.to_string()));
        }
        self
    }

    fn swap_dir(mut self, dir: &Path, replacement: &str) -> Self {
        let bare = if replacement.is_empty() {
            "."
        } else {
            replacement.trim_end_matches('/')
        };
        for spelling in spellings(dir) {
            for separator in separators() {
                self.swaps
                    .push((format!("{spelling}{separator}"), replacement.to_string()));
            }
            self.swaps.push((spelling, bare.to_string()));
        }
        self
    }

    /// `text` with every known path rewritten, longest spelling first, so a
    /// root inside the home directory is made relative rather than `~/…`.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        let mut swaps: Vec<&(String, String)> = self.swaps.iter().collect();
        swaps.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        swaps.iter().fold(text.to_string(), |redacted, (from, to)| {
            replace_components(&redacted, from, to)
        })
    }
}

/// `/`, plus the platform's own separator when it differs (Windows: hledger
/// and the parser join with `\`).
fn separators() -> Vec<char> {
    if std::path::MAIN_SEPARATOR == '/' {
        vec!['/']
    } else {
        vec!['/', std::path::MAIN_SEPARATOR]
    }
}

/// A path as given and `dunce`-simplified, without repeats or empties (an
/// empty `from` would match everywhere).
fn spellings(path: &Path) -> Vec<String> {
    [path, dunce::simplified(path)]
        .into_iter()
        .map(|p| {
            p.to_string_lossy()
                .trim_end_matches(['/', std::path::MAIN_SEPARATOR])
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .fold(Vec::new(), |mut seen, s| {
            if !seen.contains(&s) {
                seen.push(s);
            }
            seen
        })
}

/// `text` with each occurrence of `from` that ends on a path-component
/// boundary replaced by `to`; `/u/fin` inside `/u/finances2` is left alone.
fn replace_components(text: &str, from: &str, to: &str) -> String {
    let (mut out, last) = text.match_indices(from).fold(
        (String::with_capacity(text.len()), 0),
        |(mut out, last), (start, _)| {
            let end = start + from.len();
            if start < last || !ends_component(from, &text[end..]) {
                return (out, last);
            }
            out.push_str(&text[last..start]);
            out.push_str(to);
            (out, end)
        },
    );
    out.push_str(&text[last..]);
    out
}

/// Whether a match of `from` followed by `rest` ends a path component: a
/// `from` ending in a separator always does; otherwise the next character
/// must not continue a file name (a letter, digit, `_`, `-`, or a `.`
/// followed by one).
fn ends_component(from: &str, rest: &str) -> bool {
    let continues = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    if from.ends_with(['/', std::path::MAIN_SEPARATOR]) {
        return true;
    }
    let mut chars = rest.chars();
    match chars.next() {
        None => true,
        Some('.') => !chars.next().is_some_and(continues),
        Some(c) => !continues(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_becomes_relative_and_home_becomes_a_tilde() {
        let redactor = Redactor::default()
            .hide_prefix(Path::new("/Users/me/books"))
            .hide_home(Path::new("/Users/me"));
        assert_eq!(
            redactor.apply(
                "hledger: Error: /Users/me/books/all.journal:3: bad; see /Users/me/notes.txt"
            ),
            "hledger: Error: all.journal:3: bad; see ~/notes.txt"
        );
        assert_eq!(redactor.apply("in /Users/me/books."), "in ..");
        assert_eq!(redactor.apply("cwd /Users/me"), "cwd ~");
    }

    #[test]
    fn a_file_outside_the_root_is_named_by_its_spelling() {
        let redactor = Redactor::default()
            .hide_prefix(Path::new("/u/books"))
            .rename(Path::new("/u/shared/x.journal"), "../shared/x.journal");
        assert_eq!(
            redactor.apply("/u/shared/x.journal:2: bad, from /u/books/all.journal"),
            "../shared/x.journal:2: bad, from all.journal"
        );
        assert_eq!(
            redactor.apply("/u/shared/x.journals"),
            "/u/shared/x.journals"
        );
    }

    #[test]
    fn only_whole_components_are_swapped() {
        let redactor = Redactor::default().hide_prefix(Path::new("/u/fin"));
        assert_eq!(redactor.apply("/u/finances2/x"), "/u/finances2/x");
        assert_eq!(redactor.apply("/u/fin/x and /u/fin"), "x and .");
    }
}
