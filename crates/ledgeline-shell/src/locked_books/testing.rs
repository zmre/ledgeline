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
use std::time::Duration;

use super::fake::FAKE_ENV;
use super::{BookDirs, FakeUnlocker, LockedBooks, ProtectedBooks, canonical};
use crate::AppDirs;

/// The password of every made-up file here.
pub const PASSWORD: &str = "four unrelated words";
const WRONG_PASSWORD: &str = "a mistyped sentence";
const TOKEN: &str = "a-token-for-the-tests";
/// How long a server may take to come up or answer, on a busy computer.
const PATIENCE: Duration = Duration::from_secs(60);

/// Set up an external editor in `dirs` that does nothing but note its working
/// folder. Answers with how to read that, once the app has started it.
#[cfg(unix)]
pub fn editor_that_notes_its_folder(dirs: &AppDirs) -> impl Fn() -> String + use<> {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Instant;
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

    /// Protected books of this world, for an app called `app`.
    #[must_use]
    pub fn protected(&self, app: &'static str, dirs: &AppDirs) -> ProtectedBooks {
        ProtectedBooks::new(
            Some(LockedBooks::new(
                self.root.join("state"),
                std::sync::Arc::new(FakeUnlocker::new(&self.root)),
                app,
                |_| Err(std::io::Error::other("no helper in these tests")),
            )),
            dirs,
        )
    }
}

/// The folders of protected books unlocked as `folder`, whose largest journal
/// has as many bytes as `largest` makes of those that still fit.
#[must_use]
pub fn book_dirs_in(folder: &Path, largest: impl FnOnce(u64) -> u64) -> BookDirs {
    let left = super::space::room(folder).expect("a folder on a disk");
    BookDirs::in_books(folder, largest(left))
}

/// Everything `server` prints while its unlock page is given a wrong password, the
/// right one, and one in a request it can't read. `server` is an app's own
/// command for `--server` with the most talkative log it has; its token is
/// read from `token_env`. It opens `world`'s [`FakeWorld::our_books`].
#[must_use]
pub fn log_of_an_unlock(mut server: Command, token_env: &str, world: &FakeWorld) -> String {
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
    let mut server = Server(child);
    let (said, lines) = mpsc::channel();
    let readers = [
        server
            .0
            .stdout
            .take()
            .map(|from| read_lines(from, said.clone())),
        server.0.stderr.take().map(|from| read_lines(from, said)),
    ];

    let mut log = Vec::new();
    let port = loop {
        let line: String = lines.recv_timeout(PATIENCE).expect("the server comes up");
        let port = line
            .split_once("listening on http://127.0.0.1:")
            .and_then(|(_, rest)| rest.split('/').next()?.parse::<u16>().ok());
        log.push(line);
        if let Some(port) = port {
            break port;
        }
    };

    let body = |password: &str| format!(r#"{{"password":"{password}"}}"#);
    let wrong = post(port, "unlock", &body(WRONG_PASSWORD));
    assert!(wrong.contains(r#""result":"wrongPassword""#), "{wrong}");
    let unreadable = post(port, "unlock", &format!(r#"{{"password":["{PASSWORD}"]}}"#));
    assert!(unreadable.starts_with("HTTP/1.1 400"), "{unreadable}");
    let cut_short = post(port, "unlock", &format!(r#"{{"password":"{PASSWORD}"#));
    assert!(cut_short.starts_with("HTTP/1.1 400"), "{cut_short}");
    let too_long = post(port, "unlock", &body(&PASSWORD.repeat(2000)));
    assert!(too_long.starts_with("HTTP/1.1 413"), "{too_long}");
    let right = post(port, "unlock", &body(PASSWORD));
    assert!(right.contains(r#""result":"ok""#), "{right}");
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

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn read_lines(
    from: impl std::io::Read + Send + 'static,
    to: mpsc::Sender<String>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        BufReader::new(from)
            .lines()
            .map_while(Result::ok)
            .for_each(|line| {
                let _ = to.send(line);
            });
    })
}

/// The whole answer to `POST /api/locked-books/{route}`.
fn post(port: u16, route: &str, body: &str) -> String {
    let mut server = TcpStream::connect(("127.0.0.1", port)).expect("connected");
    server.set_read_timeout(Some(PATIENCE)).expect("set");
    let request = format!(
        "POST /api/locked-books/{route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // A body that is refused for its length may be cut off half-way.
    let _ = server.write_all(request.as_bytes());
    let mut answer = Vec::new();
    let _ = server.read_to_end(&mut answer);
    String::from_utf8_lossy(&answer).into_owned()
}
