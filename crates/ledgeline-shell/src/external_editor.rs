//! Opening a book's file, at a line, in the user's own text editor: the launch
//! rules every app shares behind `GET /api/external-editor` and
//! `POST /api/external-editor/open`.
//!
//! - The command is the `externalEditorCommand` preference, a program and its
//!   arguments split POSIX-shell style (`shlex`). No shell ever runs, so
//!   nothing in the command or the file name is interpreted.
//! - `{filename}` and `{linenum}` are replaced anywhere inside an argument
//!   (`{filename}:{linenum}` works). A command without `{filename}` gets the
//!   path as its last argument.
//! - No command: `$VISUAL`, split the same way, with the path appended and no
//!   line (the syntax for one is the editor's).
//! - The program is an absolute path, a `~/` path, or a bare name searched
//!   for in the ABSOLUTE entries of `PATH` only, as the hledger runner
//!   searches: a relative entry would resolve against the child's working
//!   directory, which is the books folder, and a folder someone else wrote
//!   could then ship its own `vim`. On Windows the `PATHEXT` suffixes are
//!   tried too.
//! - The child gets null stdio, the file's directory as its working
//!   directory (the root folder for protected books) and this process's
//!   environment, and is reaped on a thread.
//!
//! Nothing here reads the preferences: the app reads both keys from its own
//! context and hands them over as [`EditorPrefs`], every call, so a change in
//! Settings applies at once. Nothing reads the process environment either,
//! except [`Environment::current`], so the rules are testable without it.
//!
//! The iOS build compiles this module and reports itself unsupported: an app
//! there can't start another program.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ledgeline_core::hledger::check_executable;
use ledgeline_core::ui_prefs::{EXTERNAL_EDITOR, EXTERNAL_EDITOR_COMMAND};
use serde::Serialize;
use serde_json::Value as Json;

/// Replaced by the absolute path of the file to open.
pub const FILE_PLACEHOLDER: &str = "{filename}";

/// Replaced by the line to open at (1 when there is no better one).
pub const LINE_PLACEHOLDER: &str = "{linenum}";

/// Whether this build can start programs at all: never on iOS.
pub const SUPPORTED_ON_THIS_PLATFORM: bool = !cfg!(target_os = "ios");

/// The two preferences, as the app read them for this call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorPrefs {
    /// `externalEditor`.
    pub enabled: bool,
    /// `externalEditorCommand`; `None` (or blank) means `$VISUAL`.
    pub command: Option<String>,
}

impl EditorPrefs {
    /// From the effective preferences' wire JSON
    /// ([`ledgeline_core::ui_prefs::WireUiPrefs::prefs`]).
    #[must_use]
    pub fn from_prefs(prefs: &Json) -> Self {
        Self {
            enabled: prefs
                .get(EXTERNAL_EDITOR.key)
                .and_then(Json::as_bool)
                .unwrap_or(false),
            command: prefs
                .get(EXTERNAL_EDITOR_COMMAND.key)
                .and_then(Json::as_str)
                .map(str::to_string),
        }
    }
}

/// The parts of the process environment the rules read. [`Self::current`] in
/// the apps; a hand-made one in tests, which never touch the real environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// `$PATH`.
    pub path: Option<OsString>,
    /// `$VISUAL`.
    pub visual: Option<OsString>,
    /// The user's home directory, for `~/`.
    pub home: Option<PathBuf>,
    /// `%PATHEXT%`; read on Windows only.
    pub path_ext: Option<OsString>,
}

impl Environment {
    /// This process's.
    #[must_use]
    pub fn current() -> Self {
        Self {
            path: std::env::var_os("PATH"),
            visual: std::env::var_os("VISUAL"),
            home: std::env::home_dir().filter(|home| home.is_absolute()),
            path_ext: std::env::var_os("PATHEXT"),
        }
    }
}

/// The `GET /api/external-editor` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorStatus {
    /// This copy of the app can start programs: not iOS, and the preferences
    /// are not kept in the browser (the e2e harness), so a test never spawns
    /// anything.
    pub supported: bool,
    /// The `externalEditor` preference.
    pub enabled: bool,
    /// Supported, enabled and the program was found.
    pub available: bool,
    /// The program that would run, when it was found, enabled or not (so
    /// Settings can say what would run).
    pub program: Option<String>,
    /// Why it isn't available although enabled, as a sentence.
    pub problem: Option<String>,
}

/// Why a command can't be run, as the sentence the user reads.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Problem(String);

/// Why an open did nothing.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// Not supported, off, or the command doesn't resolve: the apps answer
    /// `409` with the sentence.
    #[error("{0}")]
    Unavailable(String),
    /// The program was found but didn't start: a `500`.
    #[error("Couldn't start {program}: {source}", program = program.display())]
    Spawn {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// What to run: the program found and the arguments, still holding their
/// placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launcher {
    program: PathBuf,
    args: Vec<String>,
    /// Whether the arguments are a template (the preference) rather than
    /// `$VISUAL`'s words, which are passed as they are.
    template: bool,
    /// See [`Self::outside_the_books`].
    outside: bool,
}

impl Launcher {
    /// With `yes`, the editor works in the root folder and not beside the file. For
    /// protected books: a program's working folder keeps them from being locked
    /// for as long as it runs, whatever it has open.
    #[must_use]
    pub fn outside_the_books(self, yes: bool) -> Self {
        Self {
            outside: yes,
            ..self
        }
    }

    /// The command for `prefs.command`, else `$VISUAL`.
    ///
    /// # Errors
    /// The [`Problem`] sentence: nothing to run, an unclosed quote, a program
    /// that can't be found or run.
    pub fn resolve(command: Option<&str>, env: &Environment) -> Result<Self, Problem> {
        match command.filter(|text| !text.trim().is_empty()) {
            Some(text) => {
                let words = shlex::split(text)
                    .ok_or_else(|| Problem("The command has an unclosed quote.".into()))?;
                Self::from_words(words, true, env)
            }
            None => {
                let visual = env
                    .visual
                    .as_deref()
                    .and_then(OsStr::to_str)
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| Problem("No command is set and $VISUAL is empty.".into()))?;
                let words = shlex::split(visual)
                    .ok_or_else(|| Problem("$VISUAL has an unclosed quote.".into()))?;
                Self::from_words(words, false, env)
            }
        }
    }

    fn from_words(words: Vec<String>, template: bool, env: &Environment) -> Result<Self, Problem> {
        let mut words = words.into_iter();
        let program = words
            .next()
            .filter(|word| !word.is_empty())
            .ok_or_else(|| Problem("The command names no program.".into()))?;
        Ok(Self {
            program: find_program(&program, env)?,
            args: words.collect(),
            template,
            outside: false,
        })
    }

    /// The program that runs (an absolute path).
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The arguments for opening `file` at `line`: the template's with the
    /// placeholders replaced, and the path appended when no argument names
    /// it.
    #[must_use]
    pub fn args_for(&self, file: &Path, line: u32) -> Vec<OsString> {
        let file = file.as_os_str();
        if !self.template {
            return self
                .args
                .iter()
                .map(OsString::from)
                .chain([file.to_os_string()])
                .collect();
        }
        let names_file = self.args.iter().any(|arg| arg.contains(FILE_PLACEHOLDER));
        let line = line.max(1).to_string();
        let substituted = self.args.iter().map(|arg| substitute(arg, file, &line));
        if names_file {
            substituted.collect()
        } else {
            substituted.chain([file.to_os_string()]).collect()
        }
    }

    /// The [`Command`] that opens `file` at `line`: null stdio, the file's
    /// directory as its working directory (but see
    /// [`Self::outside_the_books`]), and (on Windows) no console window of its
    /// own.
    #[must_use]
    pub fn command(&self, file: &Path, line: u32) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(self.args_for(file, line))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if self.outside {
            command.current_dir("/");
        } else if let Some(dir) = file.parent().filter(|dir| dir.is_dir()) {
            command.current_dir(dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // `CREATE_NO_WINDOW`: a `.cmd` launcher (VS Code's `code.cmd`)
            // runs under `cmd.exe`, which would otherwise flash a console.
            command.creation_flags(0x0800_0000);
        }
        command
    }

    /// Start the editor on `file` at `line`, without waiting for it.
    ///
    /// # Errors
    /// [`OpenError::Spawn`] when the program doesn't start;
    /// [`OpenError::Unavailable`] on iOS.
    pub fn launch(&self, file: &Path, line: u32) -> Result<u32, OpenError> {
        if !SUPPORTED_ON_THIS_PLATFORM {
            return Err(OpenError::Unavailable(UNSUPPORTED.into()));
        }
        crate::child::spawn_reaped(&mut self.command(file, line)).map_err(|source| {
            OpenError::Spawn {
                program: self.program.clone(),
                source,
            }
        })
    }
}

/// The refusal when this copy can't start programs.
const UNSUPPORTED: &str = "This copy of the app can't open an external editor.";

/// The refusal when the preference is off.
const OFF: &str = "The external editor is off.";

/// `arg` with [`LINE_PLACEHOLDER`] and [`FILE_PLACEHOLDER`] replaced. The
/// line goes first: it is digits, so it can't form a file placeholder, and
/// the path (which may not be UTF-8) is spliced in as an [`OsStr`].
fn substitute(arg: &str, file: &OsStr, line: &str) -> OsString {
    let arg = arg.replace(LINE_PLACEHOLDER, line);
    let mut out = OsString::with_capacity(arg.len());
    for (i, piece) in arg.split(FILE_PLACEHOLDER).enumerate() {
        if i > 0 {
            out.push(file);
        }
        out.push(piece);
    }
    out
}

/// The absolute path `word` names, checked to be an executable file.
fn find_program(word: &str, env: &Environment) -> Result<PathBuf, Problem> {
    let not_runnable = |path: &Path, why: &str| {
        Problem(format!(
            "Can't run `{}`: it {why}.",
            dunce::simplified(path).display()
        ))
    };
    if let Some(rest) = word.strip_prefix("~/") {
        let home = env
            .home
            .as_deref()
            .ok_or_else(|| Problem(format!("Can't find `{word}`: there is no home directory.")))?;
        let path = home.join(rest);
        return check_executable(&path)
            .map(|()| path.clone())
            .map_err(|why| not_runnable(&path, why));
    }
    let path = Path::new(word);
    if path.is_absolute() {
        return check_executable(path)
            .map(|()| path.to_path_buf())
            .map_err(|why| not_runnable(path, why));
    }
    if word.contains(std::path::is_separator) || word.starts_with('~') {
        return Err(Problem(format!("Can't find `{word}`: give its full path.")));
    }
    search_path(word, env)
        .ok_or_else(|| Problem(format!("Can't find `{word}`: give its full path.")))
}

/// `name` in the absolute entries of `PATH`, as `hledger/process.rs` searches
/// for hledger; relative entries (`.`, an empty entry) are skipped.
fn search_path(name: &str, env: &Environment) -> Option<PathBuf> {
    let suffixes = name_suffixes(env);
    std::env::split_paths(env.path.as_deref()?)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            suffixes
                .iter()
                .map(move |suffix| dir.join(format!("{name}{suffix}")))
        })
        .find(|candidate| check_executable(candidate).is_ok())
}

/// The endings to try on a bare name: just the name, and on Windows the
/// `PATHEXT` suffixes after it (`code` → `code.cmd`).
fn name_suffixes(env: &Environment) -> Vec<String> {
    let as_given = std::iter::once(String::new());
    if !cfg!(windows) {
        return as_given.collect();
    }
    let path_ext = env
        .path_ext
        .as_deref()
        .and_then(OsStr::to_str)
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(".COM;.EXE;.BAT;.CMD");
    as_given
        .chain(
            path_ext
                .split(';')
                .map(str::trim)
                .filter(|ext| ext.starts_with('.'))
                .map(str::to_ascii_lowercase),
        )
        .collect()
}

/// The status `GET /api/external-editor` answers. `in_browser`: the session
/// keeps preferences in the browser, which makes the feature unsupported.
#[must_use]
pub fn status(prefs: &EditorPrefs, in_browser: bool, env: &Environment) -> EditorStatus {
    let supported = SUPPORTED_ON_THIS_PLATFORM && !in_browser;
    if !supported {
        return EditorStatus {
            enabled: prefs.enabled,
            ..EditorStatus::default()
        };
    }
    let resolved = Launcher::resolve(prefs.command.as_deref(), env);
    let program = resolved
        .as_ref()
        .ok()
        .map(|launcher| launcher.program().display().to_string());
    EditorStatus {
        supported,
        enabled: prefs.enabled,
        available: prefs.enabled && resolved.is_ok(),
        program,
        problem: resolved
            .err()
            .filter(|_| prefs.enabled)
            .map(|problem| problem.to_string()),
    }
}

/// The editor `prefs` name, when it can run: what an open route checks
/// before it resolves its target, so a refusal says "turn it on" rather than
/// which file it would have been.
///
/// # Errors
/// [`OpenError::Unavailable`] when unsupported, off or unresolved, with the
/// sentence [`status`] would give.
pub fn launcher(
    prefs: &EditorPrefs,
    in_browser: bool,
    env: &Environment,
) -> Result<Launcher, OpenError> {
    if !SUPPORTED_ON_THIS_PLATFORM || in_browser {
        return Err(OpenError::Unavailable(UNSUPPORTED.into()));
    }
    if !prefs.enabled {
        return Err(OpenError::Unavailable(OFF.into()));
    }
    Launcher::resolve(prefs.command.as_deref(), env)
        .map_err(|problem| OpenError::Unavailable(problem.to_string()))
}

/// Open `file` at `line` (1-based; 0 is read as 1) in the editor `prefs`
/// name: [`launcher`], then [`Launcher::launch`]. Answers the child's
/// process id once it has started.
///
/// # Errors
/// As [`launcher`]; [`OpenError::Spawn`] when it won't start.
pub fn open(
    prefs: &EditorPrefs,
    in_browser: bool,
    env: &Environment,
    file: &Path,
    line: u32,
) -> Result<u32, OpenError> {
    launcher(prefs, in_browser, env)?.launch(file, line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A scratch directory with an executable `name` in it.
    #[cfg(unix)]
    fn bin_dir(names: &[&str]) -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().expect("temp dir");
        for name in names {
            let path = dir.path().join(name);
            std::fs::write(&path, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    #[cfg(unix)]
    fn env_with_path(dir: &Path) -> Environment {
        Environment {
            path: Some(dir.as_os_str().to_os_string()),
            ..Environment::default()
        }
    }

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn launcher(args: &[&str], template: bool) -> Launcher {
        Launcher {
            program: PathBuf::from("/bin/ed"),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            template,
            outside: false,
        }
    }

    #[test]
    fn the_prefs_are_read_from_the_wire_json() {
        let prefs = EditorPrefs::from_prefs(&json!({
            "externalEditor": true, "externalEditorCommand": "nvim +{linenum}"
        }));
        assert!(prefs.enabled);
        assert_eq!(prefs.command.as_deref(), Some("nvim +{linenum}"));
        assert_eq!(
            EditorPrefs::from_prefs(&json!({"externalEditorCommand": null})),
            EditorPrefs::default()
        );
    }

    #[test]
    fn placeholders_are_replaced_anywhere_in_an_argument() {
        let file = Path::new("/books/2026/main.journal");
        let args =
            launcher(&["--goto", "{filename}:{linenum}", "-l{linenum}"], true).args_for(file, 42);
        assert_eq!(args, os(&["--goto", "/books/2026/main.journal:42", "-l42"]));
        let twice = launcher(&["{filename}{filename}"], true).args_for(file, 1);
        assert_eq!(
            twice,
            os(&["/books/2026/main.journal/books/2026/main.journal"])
        );
    }

    #[test]
    fn without_a_file_placeholder_the_path_is_appended() {
        let file = Path::new("/books/main.journal");
        assert_eq!(
            launcher(&["+{linenum}"], true).args_for(file, 7),
            os(&["+7", "/books/main.journal"])
        );
        assert_eq!(
            launcher(&[], true).args_for(file, 7),
            os(&["/books/main.journal"])
        );
        assert_eq!(
            launcher(&["{filename}"], true).args_for(file, 0),
            os(&["/books/main.journal"]),
            "named once, not appended"
        );
        assert_eq!(
            launcher(&["+{linenum}"], true).args_for(file, 0),
            os(&["+1", "/books/main.journal"]),
            "line 0 is read as 1"
        );
    }

    #[test]
    fn visual_words_pass_as_they_are_with_the_path_appended() {
        let file = Path::new("/books/main.journal");
        assert_eq!(
            launcher(&["-f", "{linenum}"], false).args_for(file, 7),
            os(&["-f", "{linenum}", "/books/main.journal"])
        );
    }

    #[test]
    fn a_blank_command_and_no_visual_is_a_problem() {
        for command in [None, Some(""), Some("   ")] {
            let problem = Launcher::resolve(command, &Environment::default()).unwrap_err();
            assert_eq!(
                problem.to_string(),
                "No command is set and $VISUAL is empty."
            );
        }
        let blank = Environment {
            visual: Some(" ".into()),
            ..Environment::default()
        };
        assert!(Launcher::resolve(None, &blank).is_err());
    }

    #[test]
    fn an_unclosed_quote_is_a_problem() {
        let problem =
            Launcher::resolve(Some("'/bin/ed {filename}"), &Environment::default()).unwrap_err();
        assert_eq!(problem.to_string(), "The command has an unclosed quote.");
        let env = Environment {
            visual: Some("\"ed".into()),
            ..Environment::default()
        };
        assert_eq!(
            Launcher::resolve(None, &env).unwrap_err().to_string(),
            "$VISUAL has an unclosed quote."
        );
    }

    #[test]
    fn an_empty_program_word_is_a_problem() {
        let problem =
            Launcher::resolve(Some("'' {filename}"), &Environment::default()).unwrap_err();
        assert_eq!(problem.to_string(), "The command names no program.");
    }

    #[test]
    fn a_bare_name_that_is_nowhere_is_a_problem() {
        let problem =
            Launcher::resolve(Some("neovide {filename}"), &Environment::default()).unwrap_err();
        assert_eq!(
            problem.to_string(),
            "Can't find `neovide`: give its full path."
        );
    }

    #[test]
    fn a_relative_program_path_is_refused() {
        for word in ["./ed", "bin/ed", "~someone/ed"] {
            let problem = Launcher::resolve(Some(word), &Environment::default()).unwrap_err();
            assert_eq!(
                problem.to_string(),
                format!("Can't find `{word}`: give its full path.")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn quoted_words_split_like_a_shell() {
        let bin = bin_dir(&["my editor"]);
        let program = bin.path().join("my editor");
        let command = format!("'{}' --title \"two words\" {{filename}}", program.display());
        let launcher =
            Launcher::resolve(Some(&command), &Environment::default()).expect("resolves");
        assert_eq!(launcher.program(), program);
        assert_eq!(
            launcher.args_for(Path::new("/b/x y.journal"), 3),
            os(&["--title", "two words", "/b/x y.journal"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_bare_name_is_found_on_the_absolute_path_entries() {
        let bin = bin_dir(&["myed"]);
        let env = env_with_path(bin.path());
        let launcher = Launcher::resolve(Some("myed +{linenum}"), &env).expect("found");
        assert_eq!(launcher.program(), bin.path().join("myed"));
    }

    /// A relative `PATH` entry resolves against the working directory, which
    /// is the books folder: never searched.
    #[cfg(unix)]
    #[test]
    fn relative_path_entries_are_skipped() {
        let bin = bin_dir(&["myed"]);
        let cwd = std::env::current_dir().unwrap();
        let relative = pathdiff(bin.path(), &cwd);
        let env = Environment {
            path: Some(std::env::join_paths([relative, PathBuf::from(".")]).unwrap()),
            ..Environment::default()
        };
        assert!(Launcher::resolve(Some("myed"), &env).is_err());
    }

    /// `to` relative to `from` (both absolute), by enough `..`s.
    #[cfg(unix)]
    fn pathdiff(to: &Path, from: &Path) -> PathBuf {
        let ups = from.components().count() - 1;
        let mut out: PathBuf = std::iter::repeat_n("..", ups).collect();
        out.extend(to.components().skip(1));
        assert!(out.is_relative());
        out
    }

    #[cfg(unix)]
    #[test]
    fn visual_is_the_fallback_and_is_searched_too() {
        let bin = bin_dir(&["myed"]);
        let env = Environment {
            visual: Some("myed -w".into()),
            ..env_with_path(bin.path())
        };
        let launcher = Launcher::resolve(None, &env).expect("found");
        assert_eq!(launcher.program(), bin.path().join("myed"));
        assert_eq!(
            launcher.args_for(Path::new("/b/m.journal"), 9),
            os(&["-w", "/b/m.journal"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_tilde_path_expands_to_home() {
        let home = bin_dir(&[]);
        std::fs::create_dir(home.path().join("bin")).unwrap();
        let bin = bin_dir(&["ed"]);
        std::fs::rename(bin.path().join("ed"), home.path().join("bin/ed")).unwrap();
        let env = Environment {
            home: Some(home.path().to_path_buf()),
            ..Environment::default()
        };
        let launcher = Launcher::resolve(Some("~/bin/ed"), &env).expect("expands");
        assert_eq!(launcher.program(), home.path().join("bin/ed"));
        let problem = Launcher::resolve(Some("~/bin/ed"), &Environment::default()).unwrap_err();
        assert!(
            problem.to_string().contains("no home directory"),
            "{problem}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_run_is_a_problem() {
        let dir = tempfile::TempDir::new().unwrap();
        let plain = dir.path().join("notes.txt");
        std::fs::write(&plain, "").unwrap();
        let problem =
            Launcher::resolve(Some(plain.to_str().unwrap()), &Environment::default()).unwrap_err();
        assert!(
            problem.to_string().ends_with("it is not executable."),
            "{problem}"
        );
        let missing = dir.path().join("nope");
        let problem = Launcher::resolve(Some(missing.to_str().unwrap()), &Environment::default())
            .unwrap_err();
        assert!(
            problem.to_string().ends_with("it does not exist."),
            "{problem}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_status_reports_the_program_and_the_problem() {
        let bin = bin_dir(&["myed"]);
        let env = env_with_path(bin.path());
        let on = |command: &str| EditorPrefs {
            enabled: true,
            command: Some(command.to_string()),
        };
        let found = status(&on("myed"), false, &env);
        assert_eq!(
            found,
            EditorStatus {
                supported: true,
                enabled: true,
                available: true,
                program: Some(bin.path().join("myed").display().to_string()),
                problem: None,
            }
        );
        let off = status(
            &EditorPrefs {
                enabled: false,
                command: Some("myed".into()),
            },
            false,
            &env,
        );
        assert!(!off.available);
        assert!(off.program.is_some(), "shown even while off");
        assert_eq!(off.problem, None, "no problem while off");
        let missing = status(&on("neovide"), false, &env);
        assert!(!missing.available);
        assert_eq!(
            missing.problem.as_deref(),
            Some("Can't find `neovide`: give its full path.")
        );
        let browser = status(&on("myed"), true, &env);
        assert_eq!(
            browser,
            EditorStatus {
                enabled: true,
                ..EditorStatus::default()
            }
        );
    }

    #[test]
    fn the_status_serializes_to_the_contract() {
        let body = serde_json::to_value(EditorStatus {
            supported: true,
            enabled: true,
            available: false,
            program: None,
            problem: Some("The command has an unclosed quote.".into()),
        })
        .unwrap();
        assert_eq!(
            body,
            json!({"supported": true, "enabled": true, "available": false,
                   "program": null, "problem": "The command has an unclosed quote."})
        );
    }

    #[test]
    fn open_refuses_when_off_or_in_the_browser() {
        let env = Environment::default();
        let file = Path::new("/books/main.journal");
        let off = EditorPrefs {
            enabled: false,
            command: Some("/bin/sh".into()),
        };
        let refused = open(&off, false, &env, file, 1).unwrap_err();
        assert!(
            matches!(&refused, OpenError::Unavailable(m) if m == OFF),
            "{refused}"
        );
        let on = EditorPrefs {
            enabled: true,
            ..off
        };
        let refused = open(&on, true, &env, file, 1).unwrap_err();
        assert!(
            matches!(&refused, OpenError::Unavailable(m) if m == UNSUPPORTED),
            "{refused}"
        );
        let unresolved = EditorPrefs {
            enabled: true,
            command: None,
        };
        let refused = open(&unresolved, false, &env, file, 1).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "No command is set and $VISUAL is empty."
        );
    }

    /// A real, harmless program: the child starts in the file's directory
    /// and is told the file and line.
    #[cfg(unix)]
    #[test]
    fn open_spawns_the_program_with_the_file_and_line() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("argv.txt");
        let script = dir.path().join("fake-editor");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n{{ pwd; for a in \"$@\"; do echo \"$a\"; done; }} > '{}.tmp'\nmv '{0}.tmp' '{0}'\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let books = dir.path().join("books");
        std::fs::create_dir(&books).unwrap();
        let file = books.join("main.journal");
        std::fs::write(&file, "").unwrap();
        let prefs = EditorPrefs {
            enabled: true,
            command: Some(format!("'{}' {{filename}} +{{linenum}}", script.display())),
        };
        open(&prefs, false, &Environment::default(), &file, 12).expect("spawns");
        let written = (0..500).find_map(|_| {
            std::fs::read_to_string(&out).ok().or_else(|| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                None
            })
        });
        let written = written.expect("the program ran");
        let lines: Vec<&str> = written.lines().collect();
        let cwd = std::fs::canonicalize(&books).unwrap();
        assert_eq!(
            std::fs::canonicalize(lines[0]).unwrap(),
            cwd,
            "runs in the file's directory"
        );
        assert_eq!(lines[1..], [file.to_str().unwrap(), "+12"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_will_not_start_is_a_spawn_error() {
        // Executable, but its interpreter doesn't exist, so the exec fails.
        let bin = bin_dir(&[]);
        let path = bin.path().join("broken");
        std::fs::write(&path, "#!/nonexistent/interpreter\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let launcher = Launcher::resolve(Some(path.to_str().unwrap()), &Environment::default())
            .expect("an executable file");
        let error = launcher.launch(Path::new("/tmp/x.journal"), 1).unwrap_err();
        assert!(matches!(error, OpenError::Spawn { .. }));
        assert!(
            error
                .to_string()
                .starts_with(&format!("Couldn't start {}: ", path.display())),
            "{error}"
        );
    }
}
