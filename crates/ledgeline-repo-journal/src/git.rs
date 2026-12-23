//! The git half: what's on the ref, the commits not yet recorded (with their
//! `--numstat`), and the ref's tree total for the LOC true-up. Everything that
//! turns git's text into data is a pure function, tested below.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{Error, Result};

/// git's well-known empty tree: `git diff --numstat EMPTY REF` lists every
/// file of REF as all-added, which is the tree's line total per file.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// One `--numstat` row that counts (binary `-` rows are dropped at parse).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumStat {
    pub added: i64,
    pub removed: i64,
    /// The file's path after the change (a rename resolves to the new path).
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: usize,
    /// Committer time, Unix seconds.
    pub ct: i64,
    pub author_name: String,
    pub author_email: String,
    pub subject: String,
    /// Names from `Co-authored-by:` trailers.
    pub coauthors: Vec<String>,
    pub files: Vec<NumStat>,
}

impl Commit {
    pub fn is_merge(&self) -> bool {
        self.parents > 1
    }
}

/// The ref's tip, for the true-up's date and description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tip {
    pub hash: String,
    pub short: String,
    pub ct: i64,
}

/// Field and record separators for `git log --format`. Neither occurs in a
/// subject or a name in practice, and both survive `%s`'s line folding.
const RECORD: char = '\u{1e}';
const FIELD: char = '\u{1f}';
const TRAILER_SEP: char = '\u{1d}';

/// `--format` for [`parse_log`]: hash, parents, committer time, author name,
/// author email, subject, co-author trailer values.
const LOG_FORMAT: &str = "%x1e%H%x1f%P%x1f%ct%x1f%an%x1f%ae%x1f%s%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1d)";

pub struct Git {
    dir: PathBuf,
}

impl Git {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        // Unquoted non-ASCII paths, and no signature blocks or pagers in the
        // middle of output we parse.
        cmd.arg("-C")
            .arg(&self.dir)
            .args([
                "-c",
                "core.quotePath=false",
                "-c",
                "log.showSignature=false",
            ])
            .args(["--no-pager"]);
        cmd
    }

    /// Run git with `args`, feeding `stdin` if given, and return stdout.
    pub fn run(&self, args: &[&str], stdin: Option<&str>) -> Result<String> {
        let mut cmd = self.command();
        cmd.args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| Error::new(format!("couldn't run git: {e}")))?;
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(input.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            return Err(Error::new(format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or_default(),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn remote_url(&self, remote: &str) -> Result<String> {
        self.run(&["remote", "get-url", remote], None)
            .map(|s| s.trim().to_string())
    }

    /// `origin/HEAD`'s target as a remote-tracking name (`origin/main`), if
    /// the clone recorded one.
    pub fn origin_head(&self) -> Option<String> {
        self.run(
            &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"],
            None,
        )
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    }

    pub fn fetch(&self, branch: &str) -> Result<()> {
        self.run(&["fetch", "--quiet", "origin", branch], None)
            .map(|_| ())
    }

    /// Every commit reachable from `rev`.
    pub fn rev_list(&self, rev: &str) -> Result<Vec<String>> {
        Ok(self
            .run(&["rev-list", rev, "--"], None)?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect())
    }

    /// The listed commits only (`--no-walk`), with numstat. Merges get no
    /// numstat rows, which is what the journal wants for them.
    pub fn log_commits(&self, hashes: &[String]) -> Result<Vec<Commit>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let format = format!("--format={LOG_FORMAT}");
        let stdin = hashes.join("\n") + "\n";
        let out = self.run(
            &[
                "log",
                "--no-walk=unsorted",
                "--stdin",
                "--numstat",
                "--no-color",
                "--no-ext-diff",
                &format,
            ],
            Some(&stdin),
        )?;
        parse_log(&out)
    }

    pub fn tip(&self, rev: &str) -> Result<Tip> {
        let out = self.run(&["log", "-1", "--format=%H%x1f%h%x1f%ct", rev, "--"], None)?;
        let fields: Vec<&str> = out.trim().split(FIELD).collect();
        match fields.as_slice() {
            [hash, short, ct] => Ok(Tip {
                hash: hash.to_string(),
                short: short.to_string(),
                ct: ct
                    .parse()
                    .map_err(|_| Error::new(format!("bad commit time for {rev}: {ct}")))?,
            }),
            _ => Err(Error::new(format!("couldn't read the tip of {rev}"))),
        }
    }

    /// The repository's top folder (`git rev-parse --show-toplevel`).
    pub fn toplevel(&self) -> Result<PathBuf> {
        Ok(PathBuf::from(
            self.run(&["rev-parse", "--show-toplevel"], None)?.trim(),
        ))
    }

    /// Lines per extension in `rev`'s tree, without the file at `exclude`
    /// (repo-relative), if given.
    pub fn tree_lines(&self, rev: &str, exclude: Option<&str>) -> Result<BTreeMap<String, i64>> {
        let out = self.run(
            &[
                "diff",
                "--numstat",
                "--no-renames",
                "--no-color",
                "--no-ext-diff",
                EMPTY_TREE,
                rev,
                "--",
            ],
            None,
        )?;
        Ok(tree_lines_from_numstat(&out, exclude))
    }

    /// Every file path in `rev`'s tree (`-z`, so any name comes through
    /// whole).
    pub fn files_at(&self, rev: &str) -> Result<Vec<String>> {
        Ok(split_nul(
            &self.run(&["ls-tree", "-r", "-z", "--name-only", rev], None)?,
        ))
    }

    /// The text of the file at `path` in `rev`'s tree.
    pub fn show_file(&self, rev: &str, path: &str) -> Result<String> {
        self.run(&["show", &format!("{rev}:{path}")], None)
    }
}

/// `owner/repo` of a GitHub remote URL, in any of the forms git accepts:
/// `git@github.com:o/r.git`, `ssh://git@github.com/o/r`,
/// `https://[user@]github.com/o/r[.git]`.
pub fn parse_github_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let after_host = ["github.com:", "github.com/"]
        .iter()
        .filter_map(|host| url.find(host).map(|i| &url[i + host.len()..]))
        .next()?;
    let path = after_host.trim_start_matches('/').trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(repo), None) if !owner.is_empty() && !repo.is_empty() => {
            Some((owner.to_string(), repo.to_string()))
        }
        _ => None,
    }
}

/// The path a numstat row describes after the change. Renames come as
/// `old => new` or, sharing a prefix and suffix, `dir/{old => new}/rest`
/// (either side of the braces may be empty).
pub fn resolve_rename(path: &str) -> String {
    if let Some(open) = path.find('{')
        && let Some(close) = path[open..].find('}').map(|i| open + i)
        && let Some((_, new)) = path[open + 1..close].split_once(" => ")
    {
        let joined = format!("{}{}{}", &path[..open], new, &path[close + 1..]);
        return joined
            .replace("//", "/")
            .trim_start_matches('/')
            .to_string();
    }
    match path.split_once(" => ") {
        Some((_, new)) => new.to_string(),
        None => path.to_string(),
    }
}

/// One `--numstat` row. `None` for binary files (`-\t-\tpath`) and for
/// anything that isn't a numstat row.
pub fn parse_numstat_line(line: &str) -> Option<NumStat> {
    let mut parts = line.splitn(3, '\t');
    let added = parts.next()?.parse().ok()?;
    let removed = parts.next()?.parse().ok()?;
    let raw = parts.next()?;
    // A quoted path (only with control characters once quotePath is off).
    let raw = raw
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .unwrap_or(raw);
    Some(NumStat {
        added,
        removed,
        path: resolve_rename(raw),
    })
}

/// The account segment for a file: the lowercased extension
/// of its final name; `noext` without one; a pure dot-file such as
/// `.gitignore` uses its name. Characters an account can't hold are dropped.
pub fn ext_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let bare = name.trim_start_matches('.');
    let raw = match bare.rsplit_once('.') {
        Some((_, ext)) => ext,
        None if bare.len() < name.len() => bare,
        None => "",
    };
    let ext: String = raw
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if ext.is_empty() {
        "noext".to_string()
    } else {
        ext
    }
}

/// Sum numstat rows by extension: `(added, removed)`.
pub fn lines_by_ext(files: &[NumStat]) -> BTreeMap<String, (i64, i64)> {
    files.iter().fold(BTreeMap::new(), |mut acc, f| {
        let e = acc.entry(ext_of(&f.path)).or_insert((0, 0));
        e.0 += f.added;
        e.1 += f.removed;
        acc
    })
}

/// A tree's lines per extension, from `git diff --numstat EMPTY REF`.
pub fn tree_lines_from_numstat(text: &str, exclude: Option<&str>) -> BTreeMap<String, i64> {
    let rows: Vec<NumStat> = text
        .lines()
        .filter_map(parse_numstat_line)
        .filter(|row| Some(row.path.as_str()) != exclude)
        .collect();
    lines_by_ext(&rows)
        .into_iter()
        .map(|(ext, (added, removed))| (ext, added - removed))
        .collect()
}

/// The name in a `Name <email>` trailer value (or the whole value).
fn trailer_name(value: &str) -> String {
    let name = value.split('<').next().unwrap_or(value).trim();
    if name.is_empty() {
        value.trim().trim_matches(['<', '>']).to_string()
    } else {
        name.to_string()
    }
}

/// Parse [`LOG_FORMAT`] output with `--numstat` rows after each header.
pub fn parse_log(text: &str) -> Result<Vec<Commit>> {
    text.split(RECORD)
        .filter(|r| !r.trim().is_empty())
        .map(parse_log_record)
        .collect()
}

fn parse_log_record(record: &str) -> Result<Commit> {
    let (header, body) = record.split_once('\n').unwrap_or((record, ""));
    let fields: Vec<&str> = header.split(FIELD).collect();
    let [hash, parents, ct, name, email, subject, trailers] = fields.as_slice() else {
        return Err(Error::new(format!(
            "unexpected git log record: {}",
            header.chars().take(80).collect::<String>()
        )));
    };
    Ok(Commit {
        hash: hash.to_string(),
        parents: parents.split_whitespace().count(),
        ct: ct
            .trim()
            .parse()
            .map_err(|_| Error::new(format!("bad commit time in {hash}: {ct}")))?,
        author_name: name.to_string(),
        author_email: email.to_string(),
        subject: subject.to_string(),
        coauthors: trailers
            .split([TRAILER_SEP, '\n'])
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(trailer_name)
            .collect(),
        files: body.lines().filter_map(parse_numstat_line).collect(),
    })
}

/// The entries of a `-z` listing.
pub fn split_nul(listing: &str) -> Vec<String> {
    listing
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_urls() {
        let want = Some(("zmre".to_string(), "ledgeline".to_string()));
        for url in [
            "git@github.com:zmre/ledgeline.git",
            "git@github.com:zmre/ledgeline",
            "ssh://git@github.com/zmre/ledgeline.git",
            "https://github.com/zmre/ledgeline",
            "https://github.com/zmre/ledgeline.git",
            "https://user@github.com/zmre/ledgeline.git/",
        ] {
            assert_eq!(parse_github_remote(url), want, "{url}");
        }
        assert_eq!(
            parse_github_remote("git@gitlab.com:zmre/ledgeline.git"),
            None
        );
        assert_eq!(parse_github_remote("https://github.com/zmre"), None);
        assert_eq!(parse_github_remote("https://github.com/a/b/c"), None);
    }

    #[test]
    fn numstat_plain_and_binary() {
        assert_eq!(
            parse_numstat_line("12\t3\tsrc/main.rs"),
            Some(NumStat {
                added: 12,
                removed: 3,
                path: "src/main.rs".into()
            })
        );
        assert_eq!(parse_numstat_line("-\t-\tassets/icon.png"), None);
        assert_eq!(parse_numstat_line(""), None);
        assert_eq!(parse_numstat_line("not a row"), None);
        // A tab inside the path stays in the path.
        assert_eq!(
            parse_numstat_line("1\t0\ta\tb.txt").map(|n| n.path),
            Some("a\tb.txt".into())
        );
        assert_eq!(
            parse_numstat_line("1\t0\t\"we\\\"ird.md\"").map(|n| n.path),
            Some("we\\\"ird.md".into())
        );
    }

    #[test]
    fn numstat_renames() {
        let path = |line: &str| parse_numstat_line(line).unwrap().path;
        assert_eq!(path("0\t0\told.js => new.ts"), "new.ts");
        assert_eq!(path("3\t1\tsrc/{a.js => b.ts}"), "src/b.ts");
        assert_eq!(path("3\t1\t{old => new}/file.rs"), "new/file.rs");
        assert_eq!(path("3\t1\tdir/{ => sub}/f.rs"), "dir/sub/f.rs");
        assert_eq!(path("3\t1\tdir/{sub => }/f.rs"), "dir/f.rs");
        assert_eq!(path("3\t1\ta/{b => c}/d/{e}.rs"), "a/c/d/{e}.rs");
        assert_eq!(resolve_rename("lib/{x}.rs"), "lib/{x}.rs");
    }

    #[test]
    fn extensions() {
        assert_eq!(ext_of("src/main.rs"), "rs");
        assert_eq!(ext_of("web/App.SVELTE"), "svelte");
        assert_eq!(ext_of("archive.tar.gz"), "gz");
        assert_eq!(ext_of("Makefile"), "noext");
        assert_eq!(ext_of("bin/run"), "noext");
        assert_eq!(ext_of(".gitignore"), "gitignore");
        assert_eq!(ext_of("web/.prettierrc"), "prettierrc");
        assert_eq!(ext_of(".eslintrc.json"), "json");
        assert_eq!(ext_of("trailing."), "noext");
        assert_eq!(ext_of("odd.c++"), "c");
        assert_eq!(ext_of("odd.a b"), "ab");
        assert_eq!(ext_of("x.ü"), "noext");
        assert_eq!(ext_of("dir.d/file"), "noext");
    }

    #[test]
    fn by_ext_and_tree() {
        let tree = "10\t0\ta.rs\n5\t0\tb.rs\n-\t-\tlogo.png\n7\t0\tREADME\n3\t0\t.gitignore\n";
        let got = tree_lines_from_numstat(tree, None);
        assert_eq!(
            got,
            BTreeMap::from([
                ("gitignore".to_string(), 3),
                ("noext".to_string(), 7),
                ("rs".to_string(), 15),
            ])
        );
        // The journal itself, kept in the repo, is not code.
        let own = "9\t0\tgit.journal\n2\t0\tdocs/x.journal\n";
        assert_eq!(
            tree_lines_from_numstat(own, Some("git.journal")),
            BTreeMap::from([("journal".to_string(), 2)])
        );
    }

    #[test]
    fn log_records() {
        let text = format!(
            "{r}aaa{f}p1{f}1700000000{f}Ann Lee{f}ann@x.org{f}Fix it{f}Claude <noreply@anthropic.com>{t}Bob <b@x>\n\n12\t3\tsrc/a.rs\n-\t-\timg.png\n1\t0\tdocs/{{x.md => y.md}}\n\
             {r}bbb{f}p1 p2{f}1700000100{f}Ann Lee{f}ann@x.org{f}Merge branch 'x'{f}\n",
            r = RECORD,
            f = FIELD,
            t = TRAILER_SEP
        );
        let commits = parse_log(&text).unwrap();
        assert_eq!(commits.len(), 2);
        let c = &commits[0];
        assert_eq!(c.hash, "aaa");
        assert_eq!(c.parents, 1);
        assert!(!c.is_merge());
        assert_eq!(c.ct, 1_700_000_000);
        assert_eq!(c.author_name, "Ann Lee");
        assert_eq!(c.coauthors, vec!["Claude", "Bob"]);
        assert_eq!(c.files.len(), 2);
        assert_eq!(c.files[1].path, "docs/y.md");
        let m = &commits[1];
        assert!(m.is_merge());
        assert!(m.files.is_empty());
        assert!(m.coauthors.is_empty());
    }

    #[test]
    fn log_record_errors() {
        assert!(parse_log(&format!("{RECORD}only{FIELD}three{FIELD}fields\n")).is_err());
        assert!(parse_log("").unwrap().is_empty());
    }

    #[test]
    fn trailer_names() {
        assert_eq!(trailer_name("Claude <noreply@anthropic.com>"), "Claude");
        assert_eq!(trailer_name("<only@mail>"), "only@mail");
        assert_eq!(trailer_name("Plain"), "Plain");
    }

    #[test]
    fn nul_listings() {
        assert_eq!(
            split_nul("Cargo.toml\0dir/odd\nname.rs\0"),
            vec!["Cargo.toml", "dir/odd\nname.rs"]
        );
        assert!(split_nul("").is_empty());
    }
}
