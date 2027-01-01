//! What every app's tests of protected books share: made-up files, and the
//! check that no password reaches a log.
//!
//! # Panics
//! Everything here panics when something it needs fails: it is for tests.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::fake::STOPPED;
use super::session::{MARKER_FILE, STATE_DIR};
use super::{BookDirs, FAKE_ENV, FakeUnlocker, HELPER_ARG, LockedBooks, ProtectedBooks, canonical};
use crate::AppDirs;

/// The password of every made-up file here.
pub const PASSWORD: &str = "four unrelated words";
const WRONG_PASSWORD: &str = "a mistyped sentence";
const TOKEN: &str = "a-token-for-the-tests";
/// How long a server may take to come up or answer, on a busy computer.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long one that stopped answering may take to end: a crash report comes first.
const TO_END: Duration = Duration::from_secs(5);

/// Set up an external editor in `dirs` that does nothing but note its working
/// folder. Answers with how to read that, once the app has started it.
#[cfg(unix)]
pub fn editor_that_notes_its_folder(dirs: &AppDirs) -> impl Fn() -> String + use<> {
    use std::os::unix::fs::PermissionsExt as _;
    let prefs = dirs.config_file("ui-prefs.toml").expect("a config folder");
    let beside = |name: &str| prefs.with_file_name(name);
    let (editor, noted) = (beside("editor"), beside("editor-folder"));
    let script = format!(
        "#!/bin/sh\npwd > '{0}.new'\nmv '{0}.new' '{0}'\n",
        noted.display()
    );
    std::fs::write(&editor, script).expect("written");
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755))
        .expect("made executable");
    let settings = format!(
        "externalEditor = true\nexternalEditorCommand = \"'{}'\"\n",
        editor.display()
    );
    std::fs::write(&prefs, settings).expect("written");
    move || {
        let give_up = Instant::now() + PATIENCE;
        loop {
            if let Ok(folder) = std::fs::read_to_string(&noted) {
                return folder.trim_end().to_string();
            }
            assert!(Instant::now() < give_up, "it never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A folder of made-up protected files: see `fake.rs` for what is in it.
#[derive(Debug, Clone)]
pub struct FakeWorld {
    root: PathBuf,
}

impl FakeWorld {
    /// In `root`, a scratch folder.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: canonical(root),
        }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where the folders of unlocked files are.
    #[must_use]
    pub fn volumes(&self) -> PathBuf {
        self.root.join("Volumes")
    }

    /// `name.dmg`, which says `facts` about itself, with `files` in it: the
    /// first part of each path is the folder it is unlocked as.
    pub fn file(&self, name: &str, facts: &str, files: &[(&str, &str)]) -> PathBuf {
        let inside = self.root.join(".locked").join(name);
        std::fs::create_dir_all(&inside).expect("a folder");
        files.iter().for_each(|(at, text)| {
            let at = inside.join(at);
            std::fs::create_dir_all(at.parent().expect("a folder")).expect("a folder");
            std::fs::write(at, text).expect("a file");
        });
        let file = self.root.join(format!("{name}.dmg"));
        std::fs::write(&file, facts).expect("a file");
        file
    }

    /// `Our Books.dmg`, which [`PASSWORD`] opens, holding `Books/main.journal`.
    pub fn our_books(&self, journal: &str) -> PathBuf {
        self.file(
            "Our Books",
            &format!("password = {PASSWORD}\nid = one"),
            &[("Books/main.journal", journal)],
        )
    }

    /// Unlock `file` as Finder would, behind the apps' backs.
    pub fn open_elsewhere(&self, file: &Path) {
        FakeUnlocker::new(&self.root).open(file).expect("unlocked");
    }

    fn locked_books(&self, app: &'static str) -> LockedBooks {
        LockedBooks::new(
            self.root.join("state"),
            std::sync::Arc::new(FakeUnlocker::new(&self.root)),
            app,
            |_| Err(std::io::Error::other("no helper in these tests")),
        )
    }

    /// Protected books of this world, for an app called `app`.
    #[must_use]
    pub fn protected(&self, app: &'static str, dirs: &AppDirs) -> ProtectedBooks {
        ProtectedBooks::new(Some(self.locked_books(app)), dirs)
    }

    /// What the helper does once an app has let go of books: lock those an app
    /// unlocked and none has open.
    pub fn lock_what_nobody_uses(&self) {
        self.locked_books("the helper").lock_abandoned();
    }
}

/// The folders of protected books unlocked as `folder`, whose largest journal
/// has as many bytes as `largest` makes of those that still fit.
#[must_use]
pub fn book_dirs_in(folder: &Path, largest: impl FnOnce(u64) -> u64) -> BookDirs {
    let left = super::space::room(folder).expect("a folder on a disk");
    BookDirs::in_books(folder, largest(left))
}

/// `server`, started on `world`'s [`FakeWorld::our_books`] with the most talkative
/// log it has. It is an app's own command for `--server`, and reads its token from
/// `token_env`.
fn start(mut server: Command, token_env: &str, world: &FakeWorld) -> Server {
    let file = world.our_books("2026-01-01 Opening\n");
    let folder = |name: &str| {
        let folder = world.root.join(name);
        std::fs::create_dir_all(&folder).expect("a folder");
        folder
    };
    let child = server
        .arg(&file)
        .env(FAKE_ENV, &world.root)
        .env(token_env, TOKEN)
        .env(crate::logging::LOG_ENV, "trace")
        .env(crate::app_dirs::CONFIG_DIR_ENV, folder("config"))
        .env(crate::app_dirs::DATA_DIR_ENV, folder("data"))
        .env("TMPDIR", folder("temp"))
        // What Windows calls it.
        .env("TMP", folder("temp"))
        .env("TEMP", folder("temp"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the server starts");
    Server(child)
}

/// The port `server` says it is on, and what it said until then.
fn port_of(lines: &mpsc::Receiver<String>) -> (u16, Vec<String>) {
    let mut log = Vec::new();
    loop {
        let line: String = lines.recv_timeout(PATIENCE).expect("the server comes up");
        let port = line
            .split_once("listening on http://127.0.0.1:")
            .and_then(|(_, rest)| rest.split('/').next()?.parse::<u16>().ok());
        log.push(line);
        if let Some(port) = port {
            return (port, log);
        }
    }
}

fn with_password(password: &str) -> String {
    format!(r#"{{"password":"{password}"}}"#)
}

/// Unlock the books of `server` (see [`start`]) once nobody reads what it logs any
/// more, as when the terminal it was started from is closed. Panics unless it
/// answers, and goes on.
pub fn unlock_with_nobody_reading(server: Command, token_env: &str, world: &FakeWorld) {
    let mut server = start(server, token_env, world);
    let (said, lines) = mpsc::channel();
    let stdout = server.0.stdout.take().expect("piped");
    let reader = read_lines(stdout, said);
    let (port, mut log) = port_of(&lines);
    drop(server.0.stderr.take());
    for (route, body) in [("unlock", with_password(PASSWORD)), ("lock", "{}".into())] {
        let answer = post(port, &format!("/api/locked-books/{route}"), &body);
        if !answer.contains(r#""result":"ok""#) || !matches!(server.0.try_wait(), Ok(None)) {
            let ended = server.how_it_ended(world);
            log.extend(lines.try_iter());
            panic!("{route}: {answer}\n{ended}\n{}", log.join("\n"));
        }
    }
    drop(server);
    reader.join().expect("read");
}

/// Assert that `server` (see [`start`]) forgets nothing about the user's own protected
/// books. It knows only made-up ones, so to it those in the data folder are gone.
pub fn assert_leaves_the_data_folder_alone(server: Command, token_env: &str, world: &FakeWorld) {
    let unlocked_by_us = |state: PathBuf| {
        let books = state.join("some-books");
        std::fs::create_dir_all(&books).expect("a folder");
        let marker = books.join(MARKER_FILE);
        std::fs::write(&marker, r#"{"file":"/gone.dmg","instance":"1"}"#).expect("a file");
        marker
    };
    let theirs = unlocked_by_us(world.root.join("data").join(STATE_DIR));
    let made_up = unlocked_by_us(world.root.join(STATE_DIR));
    let mut server = start(server, token_env, world);
    let (said, lines) = mpsc::channel();
    let readers = [
        server
            .0
            .stdout
            .take()
            .map(|from| read_lines(from, said.clone())),
        server.0.stderr.take().map(|from| read_lines(from, said)),
    ];
    let _ = port_of(&lines);
    // It looks for what was left unlocked on a thread of its own.
    let give_up = Instant::now() + PATIENCE;
    while theirs.exists() && made_up.exists() {
        assert!(Instant::now() < give_up, "it never looked");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(theirs.exists(), "it looked in the data folder");
    drop(server);
    readers.into_iter().flatten().for_each(|reader| {
        reader.join().expect("read");
    });
}

/// Assert that `program`, started as the helper that locks books after the app has
/// gone, does that and nothing else: it doesn't refuse the hidden argument or open a
/// window. `scratch` has no books.
pub fn assert_helper_runs_first(mut program: Command, scratch: &Path) {
    let output = program
        .arg(HELPER_ARG)
        .arg(scratch.join("no-such-books/x.lease"))
        .env(FAKE_ENV, scratch.join("no-protected-files"))
        .output()
        .expect("the program runs");
    let said = [output.stdout, output.stderr].concat();
    assert_eq!(String::from_utf8_lossy(&said), "");
    assert!(output.status.success());
}

/// Assert that macOS lists `server` (see [`start`]) as a program in the background: it
/// never becomes the active app, which takes the keyboard from the one in use and ends
/// the process of a user who isn't logged in. Such a user's isn't listed at all.
#[cfg(target_os = "macos")]
pub fn assert_in_background(server: Command, token_env: &str, world: &FakeWorld) {
    let mut server = start(server, token_env, world);
    let (said, lines) = mpsc::channel();
    let readers = [
        server
            .0
            .stdout
            .take()
            .map(|from| read_lines(from, said.clone())),
        server.0.stderr.take().map(|from| read_lines(from, said)),
    ];
    // Until tao has done what it does for any app, which includes making it active.
    while !lines
        .recv_timeout(PATIENCE)
        .expect("the app launches")
        .contains("Completed `applicationDidFinishLaunching`")
    {}
    let asked = |arguments: &[&str]| {
        let answer = Command::new("/usr/bin/lsappinfo").args(arguments).output();
        String::from_utf8_lossy(&answer.expect("macOS has it").stdout).into_owned()
    };
    let found = asked(&["find", &format!("pid={}", server.0.id())]);
    if let Some((app, _)) = found.split_once("-\"") {
        let listed = asked(&["info", app]);
        assert!(listed.contains(r#"type="BackgroundOnly""#), "{listed}");
    }
    drop(server);
    readers.into_iter().flatten().for_each(|reader| {
        reader.join().expect("read");
    });
}

/// Everything `server` (see [`start`]) prints while its unlock page is given a wrong
/// password, the right one, and one in a request it can't read.
#[must_use]
pub fn log_of_an_unlock(server: Command, token_env: &str, world: &FakeWorld) -> String {
    log_of_an_unlock_at("/api/locked-books/unlock", None, server, token_env, world)
}

/// [`log_of_an_unlock`] for another route that takes a password, once `first` was
/// asked for.
#[must_use]
pub fn log_of_an_unlock_at(
    route: &str,
    first: Option<&str>,
    server: Command,
    token_env: &str,
    world: &FakeWorld,
) -> String {
    let mut server = start(server, token_env, world);
    let (said, lines) = mpsc::channel();
    let readers = [
        server
            .0
            .stdout
            .take()
            .map(|from| read_lines(from, said.clone())),
        server.0.stderr.take().map(|from| read_lines(from, said)),
    ];
    let (port, mut log) = port_of(&lines);

    if let Some(first) = first {
        let answer = post(port, first, "{}");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }
    let wrong = post(port, route, &with_password(WRONG_PASSWORD));
    assert!(wrong.contains(r#""result":"wrongPassword""#), "{wrong}");
    let unreadable = post(port, route, &format!(r#"{{"password":["{PASSWORD}"]}}"#));
    assert!(unreadable.starts_with("HTTP/1.1 400"), "{unreadable}");
    let cut_short = post(port, route, &format!(r#"{{"password":"{PASSWORD}"#));
    assert!(cut_short.starts_with("HTTP/1.1 400"), "{cut_short}");
    let too_long = post(port, route, &with_password(&PASSWORD.repeat(2000)));
    assert!(too_long.starts_with("HTTP/1.1 413"), "{too_long}");
    let right = post(port, route, &with_password(PASSWORD));
    if !right.contains(r#""result":"ok""#) {
        let ended = server.how_it_ended(world);
        log.extend(lines.try_iter());
        panic!("{right}\n{ended}\n{}", log.join("\n"));
    }
    let answers = [wrong, unreadable, cut_short, too_long, right];

    drop(server);
    readers.into_iter().flatten().for_each(|reader| {
        reader.join().expect("read");
    });
    log.extend(lines.try_iter());
    log.extend(answers);
    log.join("\n")
}

/// Assert that `log` ([`log_of_an_unlock`]) holds no password that was typed,
/// nor any word of one.
pub fn assert_no_password(log: &str) {
    for secret in ["unrelated", "mistyped"] {
        assert!(!log.contains(secret), "{secret:?} is in:\n{log}");
    }
}

/// A server that ends with the test, also when that fails.
struct Server(Child);

impl Server {
    /// Whether it ended, given time to, how, and on macOS where it was when the
    /// system stopped it.
    fn how_it_ended(&mut self, world: &FakeWorld) -> String {
        let give_up = Instant::now() + TO_END;
        let ended = loop {
            match self.0.try_wait() {
                Ok(None) if Instant::now() < give_up => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                ended => break ended,
            }
        };
        let stopped = std::fs::read_to_string(world.root.join(STOPPED)).unwrap_or_default();
        format!("the server: {ended:?}\nwhere it was stopped, if noted: {stopped}")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Send `to` each line there is, until the end. One that isn't text goes too: a
/// reader that stopped would close the pipe on the server.
fn read_lines(
    from: impl std::io::Read + Send + 'static,
    to: mpsc::Sender<String>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        BufReader::new(from)
            .split(b'\n')
            .map_while(Result::ok)
            .for_each(|line| {
                let _ = to.send(String::from_utf8_lossy(&line).into_owned());
            });
    })
}

/// The whole answer to `POST {route}`, or why there is none.
fn post(port: u16, route: &str, body: &str) -> String {
    let mut server = TcpStream::connect(("127.0.0.1", port)).expect("connected");
    server.set_read_timeout(Some(PATIENCE)).expect("set");
    let request = format!(
        "POST {route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let sent = server.write_all(request.as_bytes());
    let mut answer = Vec::new();
    let read = server.read_to_end(&mut answer);
    if answer.is_empty() {
        return format!("no answer: sent {sent:?}, read {read:?}");
    }
    String::from_utf8_lossy(&answer).into_owned()
}
