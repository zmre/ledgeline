//! A dropped statement never outlives the app in the temp folder: `ledgeline
//! --server` removes its own staging folder on SIGTERM and Ctrl-C, and the next
//! start removes the one a killed server left, but not a running one's.
//!
//! These run the real binary, which sweeps its temp folder as it starts. Every
//! child gets a `$TMPDIR` made for the test: the machine's own may hold a real
//! user's statements.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;

const TOKEN: &str = "staging-cleanup-test-token";
const PATIENCE: Duration = Duration::from_secs(60);

/// A machine of its own: home, settings, books and temp folder.
struct Machine {
    dir: TempDir,
}

impl Machine {
    fn new() -> Self {
        let dir = TempDir::new().expect("a scratch folder");
        for name in ["home", "tmp"] {
            std::fs::create_dir(dir.path().join(name)).expect("its folders");
        }
        std::fs::write(
            dir.path().join("main.journal"),
            "2026-01-02 Example Shop\n    expenses:food    $5.00\n    assets:checking\n",
        )
        .expect("a journal");
        Self { dir }
    }

    fn temp(&self) -> PathBuf {
        self.dir.path().join("tmp")
    }

    /// Start `ledgeline --server`; `in_test_harness` as the e2e suite does.
    fn serve(&self, in_test_harness: bool) -> Server {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ledgeline"));
        command
            .args(["--server", "--port", "0"])
            .arg(self.dir.path().join("main.journal"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.path().join("home"))
            .env("TMPDIR", self.temp())
            .env("LEDGELINE_CONFIG_DIR", self.dir.path().join("config"))
            .env("LEDGELINE_DATA_DIR", self.dir.path().join("data"))
            .env("LEDGELINE_IGNORE_USER_HLEDGER_CONF", "1")
            .env("LEDGELINE_TOKEN", TOKEN)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if in_test_harness {
            command.env("LEDGELINE_UI_PREFS_IN_BROWSER", "1");
        }
        let mut child = command.spawn().expect("the server starts");
        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        let port = lines
            .by_ref()
            .map_while(Result::ok)
            .find_map(|line| {
                let rest = line.split_once("listening on http://127.0.0.1:")?.1;
                rest.split_once('/')?.0.parse().ok()
            })
            .expect("it says which port");
        // Keep reading, so the server never writes to a closed pipe.
        std::thread::spawn(move || lines.for_each(drop));
        Server { child, port }
    }

    /// The staging folders in the temp folder, by name.
    fn staged(&self) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.temp())
            .expect("readable")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| name_of(path).starts_with("ledgeline-stage-"))
            .collect();
        found.sort();
        found
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// A running server, killed if the test ends without stopping it.
struct Server {
    child: Child,
    port: u16,
}

impl Server {
    /// Drop a statement on Imports.
    fn stage(&self) {
        let csv = "Date,Description,Amount\n2026-01-03,Invented Cafe,-4.00\n";
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).expect("connect");
        write!(
            stream,
            "POST /api/import/stage HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
             Authorization: Bearer {TOKEN}\r\nx-ledgeline-filename: bank.csv\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{csv}",
            self.port,
            csv.len(),
        )
        .expect("send");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("answer");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    fn stop(mut self, signal: Signal) -> ExitStatus {
        let pid = Pid::from_child(&self.child);
        kill_process(pid, signal).expect("signalled");
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().expect("waitable") {
                return status;
            }
            assert!(Instant::now() < until, "still running after {signal:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_stopped_server_removes_what_it_staged() {
    for signal in [Signal::TERM, Signal::INT] {
        let machine = Machine::new();
        let server = machine.serve(false);
        server.stage();
        assert_eq!(machine.staged().len(), 1);
        assert_eq!(server.stop(signal).code(), Some(0), "{signal:?}");
        assert_eq!(machine.staged(), Vec::<PathBuf>::new(), "{signal:?}");
    }
}

#[test]
fn the_next_start_removes_a_killed_servers_folder_and_only_that() {
    let machine = Machine::new();
    let killed = machine.serve(false);
    killed.stage();
    let left_behind = machine.staged();
    assert_eq!(left_behind.len(), 1);
    assert_eq!(killed.stop(Signal::KILL).signal(), Some(9));
    assert_eq!(machine.staged(), left_behind, "a kill leaves it");

    // The e2e harness's servers never sweep: they run in the real temp folder.
    let running = machine.serve(true);
    running.stage();
    assert_eq!(machine.staged().len(), 2);
    assert!(left_behind[0].exists());

    let _next = machine.serve(false);
    let until = Instant::now() + PATIENCE;
    while left_behind[0].exists() {
        assert!(Instant::now() < until, "the next start sweeps it");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(machine.staged().len(), 1, "the running server's stays");
    assert_eq!(running.stop(Signal::TERM).code(), Some(0));
    assert_eq!(machine.staged(), Vec::<PathBuf>::new());
}
