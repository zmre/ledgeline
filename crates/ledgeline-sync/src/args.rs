//! hledger-style args files: one argument per line, `#` comment lines,
//! blank lines ignored, no quoting. An argument that is exactly `@path` is
//! replaced by that file's arguments, recursively; the path resolves against
//! the directory of the file that names it (or the working directory for
//! command-line arguments).

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// One expanded argument and the directory of the file it came from, so
/// paths inside it (`--body=@query.json`, `--spec=api.json`) can resolve
/// against the file that wrote them rather than whichever file included it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    pub value: String,
    pub dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    pub args: Vec<Arg>,
    /// Directory of the first args file, else the working directory.
    pub base_dir: PathBuf,
}

impl Expanded {
    pub fn values(&self) -> Vec<String> {
        self.args.iter().map(|a| a.value.clone()).collect()
    }
}

/// Expand every whole-argument `@path`, recursively, refusing cycles.
pub fn expand(args: &[String], cwd: &Path) -> Result<Expanded> {
    let expanded = expand_in(args, cwd, &[])?;
    let base_dir = args
        .iter()
        .find_map(|a| include_target(a))
        .map(|p| resolve(cwd, p))
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| cwd.to_path_buf());
    Ok(Expanded {
        args: expanded,
        base_dir,
    })
}

/// The arguments of one args file, before expansion.
pub fn parse_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn include_target(arg: &str) -> Option<&str> {
    arg.strip_prefix('@').filter(|p| !p.is_empty())
}

fn resolve(dir: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    }
}

/// `stack` holds the canonical paths of the files currently being expanded.
fn expand_in(args: &[String], dir: &Path, stack: &[PathBuf]) -> Result<Vec<Arg>> {
    args.iter()
        .map(|arg| match include_target(arg) {
            Some(target) => expand_file(&resolve(dir, target), stack),
            None => Ok(vec![Arg {
                value: arg.clone(),
                dir: dir.to_path_buf(),
            }]),
        })
        .collect::<Result<Vec<_>>>()
        .map(|nested| nested.into_iter().flatten().collect())
}

fn expand_file(path: &Path, stack: &[PathBuf]) -> Result<Vec<Arg>> {
    let canonical = fs::canonicalize(path)
        .map_err(|e| Error::Recipe(format!("args file {}: {e}", path.display())))?;
    if stack.contains(&canonical) {
        let chain = stack
            .iter()
            .chain(std::iter::once(&canonical))
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(Error::Recipe(format!(
            "args files include each other: {chain}"
        )));
    }
    let text = fs::read_to_string(&canonical)
        .map_err(|e| Error::Recipe(format!("args file {}: {e}", path.display())))?;
    let dir = canonical
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let next: Vec<PathBuf> = stack.iter().cloned().chain([canonical]).collect();
    expand_in(&parse_lines(&text), &dir, &next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn lines_trim_and_skip_comments() {
        let text = "# head\n\n  --url=https://x/y  \n\t# indented comment\n--param=q=a b \"c\"\n";
        assert_eq!(
            parse_lines(text),
            strings(&["--url=https://x/y", "--param=q=a b \"c\""])
        );
    }

    #[test]
    fn no_files_keeps_args_and_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let got = expand(&strings(&["--url=x", "--body=@q.json"]), dir.path()).unwrap();
        assert_eq!(got.values(), strings(&["--url=x", "--body=@q.json"]));
        assert_eq!(got.base_dir, dir.path());
        assert_eq!(got.args[0].dir, dir.path());
    }

    #[test]
    fn nested_relative_includes() {
        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join("recipes");
        let shared = root.path().join("shared");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("svc.args"), "--auth=svc\n@more.args\n").unwrap();
        fs::write(shared.join("more.args"), "--rate=1/sec\n").unwrap();
        fs::write(sub.join("r.args"), "@../shared/svc.args\n--url=u\n").unwrap();
        let got = expand(&strings(&["@recipes/r.args", "--since=all"]), root.path()).unwrap();
        assert_eq!(
            got.values(),
            strings(&["--auth=svc", "--rate=1/sec", "--url=u", "--since=all"])
        );
        let canon_sub = fs::canonicalize(&sub).unwrap();
        let canon_shared = fs::canonicalize(&shared).unwrap();
        assert_eq!(got.base_dir, root.path().join("recipes"));
        assert_eq!(got.args[0].dir, canon_shared);
        assert_eq!(got.args[2].dir, canon_sub);
        assert_eq!(got.args[3].dir, root.path());
    }

    #[test]
    fn cycles_are_refused() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("a.args"), "@b.args\n").unwrap();
        fs::write(root.path().join("b.args"), "--x=1\n@a.args\n").unwrap();
        let err = expand(&strings(&["@a.args"]), root.path()).unwrap_err();
        assert!(err.to_string().contains("include each other"), "{err}");
    }

    #[test]
    fn same_file_twice_is_not_a_cycle() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("s.args"), "--param=a=1\n").unwrap();
        fs::write(root.path().join("r.args"), "@s.args\n@s.args\n").unwrap();
        let got = expand(&strings(&["@r.args"]), root.path()).unwrap();
        assert_eq!(got.values(), strings(&["--param=a=1", "--param=a=1"]));
    }

    #[test]
    fn missing_file_names_it() {
        let root = tempfile::tempdir().unwrap();
        let err = expand(&strings(&["@nope.args"]), root.path()).unwrap_err();
        assert!(err.to_string().contains("nope.args"), "{err}");
    }

    #[test]
    fn bare_at_is_an_ordinary_argument() {
        let root = tempfile::tempdir().unwrap();
        let got = expand(&strings(&["@"]), root.path()).unwrap();
        assert_eq!(got.values(), strings(&["@"]));
    }
}
