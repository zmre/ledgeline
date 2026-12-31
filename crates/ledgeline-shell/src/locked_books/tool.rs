//! Running the programs of macOS that open protected files, and reading what they
//! say. The rules here are what keeps a password safe on its way to one.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::plist::{self, Value};
use super::{Password, ToolError, UnlockError};

/// Longer than any password that works, and short enough to fit in a pipe, so
/// writing it can't wait on the tool.
pub(super) const LONGEST_PASSWORD: usize = 4096;
/// How often to look whether a program with a time limit has finished.
const BETWEEN_LOOKS: Duration = Duration::from_millis(20);

/// `program`, with nothing of ours in its environment, and working outside the
/// books: a program's working folder keeps a disk from being ejected.
pub(super) fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("LC_ALL", "en_US.UTF-8")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Run `command` with `password` on its stdin, ended by a NUL, or an empty stdin
/// without one. A program still running after `limit` is stopped.
///
/// Its output goes to files, not pipes. A process it leaves behind to serve the
/// disk keeps its stderr for as long as the disk is attached, so a pipe would
/// never end, and that process could be stopped by writing to one we had
/// closed.
pub(super) fn run_with_password(
    command: &mut Command,
    password: Option<&Password>,
    limit: Duration,
) -> Result<Output, ToolError> {
    let not_kept =
        |error: std::io::Error| ToolError(format!("there is nowhere to keep its answer: {error}"));
    let (mut stdout, mut stderr) = (
        tempfile::tempfile().map_err(not_kept)?,
        tempfile::tempfile().map_err(not_kept)?,
    );
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(stdout.try_clone().map_err(not_kept)?)
        .stderr(stderr.try_clone().map_err(not_kept)?)
        .spawn()
        .map_err(|error| not_started(&program, &error))?;
    if let Some(mut stdin) = child.stdin.take()
        && let Some(password) = password
    {
        let mut line = Zeroizing::new(Vec::with_capacity(LONGEST_PASSWORD + 1));
        line.extend_from_slice(password.expose().as_bytes());
        line.push(0);
        // It can stop reading, for a file it has already refused. What it says
        // then is the answer.
        let _ = stdin.write_all(&line);
    }
    let Some(status) = wait(&mut child, limit).map_err(|error| not_started(&program, &error))?
    else {
        stop(child);
        return Err(ToolError("macOS took too long to answer".into()));
    };
    let all_of = |file: &mut File| -> std::io::Result<Vec<u8>> {
        let mut said = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut said)?;
        Ok(said)
    };
    Ok(Output {
        status,
        stdout: all_of(&mut stdout).map_err(not_kept)?,
        stderr: all_of(&mut stderr).map_err(not_kept)?,
    })
}

/// [`run_with_password`] for a program that has nothing to read.
pub(super) fn run(command: &mut Command, limit: Duration) -> Result<Output, ToolError> {
    run_with_password(command, None, limit)
}

/// End `child` without waiting for that: one that is stuck in the system, on a
/// drive that doesn't answer say, only ends when that does.
fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = std::thread::Builder::new()
        .name("reap-stuck-tool".to_string())
        .spawn(move || {
            let _ = child.wait();
        });
}

/// How `child` ended. `None`: it is still running after `limit`.
fn wait(child: &mut Child, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    let give_up = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= give_up {
            return Ok(None);
        }
        std::thread::sleep(BETWEEN_LOOKS);
    }
}

pub(super) fn not_started(program: &str, error: &std::io::Error) -> ToolError {
    ToolError(format!("{program} didn't run: {error}"))
}

/// What `output` of `tool` says, if it succeeded.
pub(super) fn property_list(tool: &str, output: &Output) -> Result<Value, ToolError> {
    if !output.status.success() {
        return Err(ToolError(last_message(tool, output)));
    }
    std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(plist::parse)
        .ok_or_else(|| ToolError(format!("{tool}'s answer couldn't be read")))
}

/// Whether a tool failed because another program has the file open. macOS lets
/// only one at a time open an image it may write to, and an image that is
/// attached counts. `EAGAIN` is 35: `-verbose` says the number, in any language.
pub(super) fn is_in_use(output: &Output) -> bool {
    !output.status.success()
        && String::from_utf8_lossy(&output.stderr)
            .lines()
            .map(str::trim)
            .any(|line| {
                line.contains("Resource temporarily unavailable")
                    || line.ends_with("() returned 35")
                    || line.ends_with("result: 35")
            })
}

/// The last thing `tool` said, without its name or a deprecation warning.
pub(super) fn last_message(tool: &str, output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty() && !line.contains("WARNING:"))
        .map_or_else(
            || format!("{tool} stopped with {}", output.status),
            |line| {
                line.trim_start_matches(&format!("{tool}: "))
                    .trim_start_matches("Error: ")
                    .to_string()
            },
        )
}

/// The disks an `attach` says it made, as `/dev/disk8`.
pub(super) fn attached_disks(answer: &Value) -> Vec<String> {
    answer
        .get("system-entities")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(device)
        // `diskutil` says `disk8`.
        .map(|disk| {
            if disk.starts_with('/') {
                disk.to_string()
            } else {
                format!("/dev/{disk}")
            }
        })
        .collect()
}

pub(super) fn device(entity: &Value) -> Option<&str> {
    entity.get("dev-entry")?.text()
}

/// The tool didn't take `password`.
pub(super) fn refused(password: Option<&Password>) -> UnlockError {
    if password.is_some() {
        UnlockError::WrongPassword
    } else {
        UnlockError::NeedsPassword
    }
}

/// Whether `message` repeats `password`. No tool has a reason to. If one ever
/// does, the message goes no further.
pub(super) fn repeats(message: &str, password: Option<&Password>) -> bool {
    password.is_some_and(|given| !given.expose().is_empty() && message.contains(given.expose()))
}

/// Whether `file` starts with `bytes`.
pub(super) fn starts_with(file: &Path, bytes: &[u8]) -> bool {
    let mut found = vec![0; bytes.len()];
    File::open(file)
        .and_then(|mut file| file.read_exact(&mut found))
        .is_ok_and(|()| found == bytes)
}
