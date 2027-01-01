//! Running this test program again as an app with protected books open, or as
//! its helper.
//!
//! The child is one named test, which does nothing unless the variable that
//! names its scratch folder is set.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Set for a helper: the lease to wait for.
const LEASE_ENV: &str = "LEDGELINE_TEST_LOCKED_BOOKS_LEASE";
/// Set for an app: its own name in the scratch folder.
const APP_ENV: &str = "LEDGELINE_TEST_LOCKED_BOOKS_APP";
/// Long enough for a loaded machine. Nothing waits this long when it works.
const LONG_ENOUGH: Duration = Duration::from_secs(60);

/// Whether `happens` within a time that is long for this machine.
pub fn eventually(happens: impl Fn() -> bool) -> bool {
    let give_up = Instant::now() + LONG_ENOUGH;
    while Instant::now() < give_up {
        if happens() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    happens()
}

/// Whether `is` goes on being so for long enough that a helper would have acted.
pub fn stays(is: impl Fn() -> bool) -> bool {
    (0..40).all(|_| {
        std::thread::sleep(Duration::from_millis(25));
        is()
    })
}

fn again(test: &str) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["--exact", test, "--nocapture"]);
    Ok(command)
}

/// The command that runs the test called `test` as the helper for `lease`.
pub fn helper_command(test: &str, env: &str, root: &Path, lease: &Path) -> io::Result<Command> {
    let mut command = again(test)?;
    command.env(env, root).env(LEASE_ENV, lease);
    Ok(command)
}

/// The helper's side of [`helper_command`].
pub fn be_helper(env: &str, work: impl FnOnce(&Path, &Path)) {
    if let (Some(root), Some(lease)) = (std::env::var_os(env), std::env::var_os(LEASE_ENV)) {
        let lease = PathBuf::from(lease);
        let pid = lease.with_extension("helper");
        // Beside the scratch folder's other files, not among the leases.
        let root = PathBuf::from(root);
        let note = root.join(pid.file_name().expect("a name"));
        std::fs::write(note, std::process::id().to_string()).expect("noted");
        work(&root, &lease);
    }
}

/// Another process with the books open.
pub struct App {
    child: Child,
    ready: PathBuf,
    root: PathBuf,
}

impl App {
    /// Start one and wait until it has the books open.
    pub fn start(test: &str, env: &str, root: &Path) -> Self {
        let app = Self::start_only(test, env, root);
        assert!(eventually(|| app.ready.exists()), "the app opened them");
        app
    }

    /// Start one.
    pub fn start_only(test: &str, env: &str, root: &Path) -> Self {
        let name = format!(
            "app-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("after 1970")
                .as_nanos()
        );
        let ready = root.join(&name);
        let child = again(test)
            .expect("this program")
            .env(env, root)
            .env(APP_ENV, &ready)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("the app starts");
        Self {
            child,
            ready,
            root: root.to_path_buf(),
        }
    }

    /// The app's side: open the books, say so, and hold them until told to
    /// quit. Then end as a desktop app does, running no destructor.
    pub fn be<Books>(env: &str, open: impl FnOnce(&Path) -> Books) {
        if let (Some(root), Some(ready)) = (std::env::var_os(env), std::env::var_os(APP_ENV)) {
            let _books = open(Path::new(&root));
            std::fs::write(ready, "").expect("say so");
            let _ = io::stdin().read_line(&mut String::new());
            std::process::exit(0);
        }
    }

    pub fn quit(mut self) {
        drop(self.child.stdin.take());
        self.child.wait().expect("it ends");
    }

    /// As a crash or a force quit would end it.
    pub fn kill(mut self) {
        self.child.kill().expect("killed");
        self.child.wait().expect("it ends");
    }

    /// Kill the helpers of every app over this scratch folder.
    #[allow(dead_code, reason = "not every test program using this kills one")]
    pub fn kill_helper(&self) {
        let notes = || {
            std::fs::read_dir(&self.root)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|found| found == "helper"))
                .filter_map(|path| std::fs::read_to_string(path).ok())
                .filter(|pid| !pid.is_empty())
                .collect::<Vec<_>>()
        };
        assert!(eventually(|| !notes().is_empty()), "the helper started");
        for pid in notes() {
            // The shell's own `kill`: the Nix sandbox has no `/bin/kill`.
            let killed = Command::new("/bin/sh")
                .args(["-c", "kill -9 \"$0\"", &pid])
                .status();
            assert!(killed.is_ok_and(|status| status.success()), "{pid}");
        }
    }
}

impl Drop for App {
    /// A test that failed leaves no process behind.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
