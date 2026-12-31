//! Encrypted Mac disk images, through Apple's `hdiutil`.
//!
//! `hdiutil` opens every kind Disk Utility makes except ASIF. macOS 27 calls it
//! deprecated, on stderr, and names a successor. What it does here was checked
//! on macOS 27.3; the parts worth knowing:
//!
//! - **The password goes in on stdin**, ended by a NUL, never as an argument.
//!   `-stdinpass` is passed even when there is none, because without it
//!   `hdiutil` puts up a password box of its own.
//! - `attach` leaves a process running that serves the disk, with the same
//!   stderr.
//! - `attach` on an image that is attached already succeeds whatever the
//!   password.
//! - `isencrypted` succeeds for any file at all, so its answer counts and not its
//!   exit code. Only an encrypted image has a `uuid`.
//! - `info` keeps listing an image under the name it was attached by, even once
//!   the file is renamed.
//! - After a `detach` that succeeds the image is no longer listed, and can be
//!   attached again at once. While one is under way, another for the same disk
//!   may fail straight away with "Bad file descriptor", or succeed too early. The
//!   image is then listed with fewer and fewer disks, at last with none, until it
//!   is gone. Attaching it before that fails, or answers with disks that go.
//!   After two at once it can stay listed for seconds with none of its disks
//!   there, and its disks' names can be given to the next one meanwhile.
//! - Messages can be in the user's language. The numbers `-verbose` prints
//!   aren't, so those are read first.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::plist::{self, Value};
use super::{
    Holder, Identity, LockError, Password, Process, ToolError, UnlockError, Unlocked, Unlocker,
    canonical, containing, has_extension,
};

/// Where macOS puts the disks a person can see.
const VOLUMES: &str = "/Volumes";
/// Longer than any password that works, and short enough to fit in a pipe, so
/// writing it can't wait on the tool.
const LONGEST_PASSWORD: usize = 4096;
/// `hdiutil detach`'s exit code when something is in use: `EBUSY`.
const BUSY: i32 = 16;
/// How long an eject somebody else began may take to finish.
const LEAVING: Duration = Duration::from_secs(3);
const BETWEEN_LOOKS: Duration = Duration::from_millis(50);
/// What separates the device from the process serving it in an
/// [`Unlocked::instance`].
const INSTANCE_SEPARATOR: char = '#';

/// `/usr/bin/hdiutil`, and `/usr/sbin/lsof` to say what holds a disk open.
#[derive(Debug, Clone)]
pub struct Hdiutil {
    hdiutil: PathBuf,
    lsof: PathBuf,
    /// Whether a `/dev/disk8` exists.
    is_there: fn(&str) -> bool,
}

impl Hdiutil {
    /// The programs that came with macOS, by their full paths: a program of the
    /// same name earlier on `$PATH` would be handed the password.
    #[must_use]
    pub fn system() -> Self {
        Self {
            hdiutil: PathBuf::from("/usr/bin/hdiutil"),
            lsof: PathBuf::from("/usr/sbin/lsof"),
            is_there: |device| Path::new(device).exists(),
        }
    }

    /// `program`, with nothing of ours in its environment, and working outside
    /// the books: a program's working folder keeps a disk from being ejected.
    fn command(program: &Path) -> Command {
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

    fn run(&self, args: &[&str], file: Option<&Path>) -> Result<Output, ToolError> {
        Self::command(&self.hdiutil)
            .args(args)
            .args(file)
            .output()
            .map_err(|error| self.not_started(&error))
    }

    fn not_started(&self, error: &std::io::Error) -> ToolError {
        ToolError(format!("{} didn't run: {error}", self.hdiutil.display()))
    }

    /// `hdiutil attach`, with the password on its stdin.
    ///
    /// Its output goes to files, not pipes. The process it leaves behind to serve
    /// the disk keeps its stderr for as long as the disk is attached, so a pipe
    /// would never end, and that process could be stopped by writing to one we
    /// had closed.
    fn attach(&self, file: &Path, password: Option<&Password>) -> Result<Output, ToolError> {
        let not_kept = |error: std::io::Error| {
            ToolError(format!("there is nowhere to keep its answer: {error}"))
        };
        let (mut stdout, mut stderr) = (
            tempfile::tempfile().map_err(not_kept)?,
            tempfile::tempfile().map_err(not_kept)?,
        );
        let mut child = Self::command(&self.hdiutil)
            .args(["attach", "-plist", "-verbose", "-noautoopen", "-stdinpass"])
            .arg(file)
            .stdin(Stdio::piped())
            .stdout(stdout.try_clone().map_err(not_kept)?)
            .stderr(stderr.try_clone().map_err(not_kept)?)
            .spawn()
            .map_err(|error| self.not_started(&error))?;
        if let Some(mut stdin) = child.stdin.take()
            && let Some(password) = password
        {
            let mut line = Zeroizing::new(Vec::with_capacity(LONGEST_PASSWORD + 1));
            line.extend_from_slice(password.expose().as_bytes());
            line.push(0);
            // It can stop reading, for a file it has already refused. What it
            // says then is the answer.
            let _ = stdin.write_all(&line);
        }
        let status = child.wait().map_err(|error| self.not_started(&error))?;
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
}

impl Unlocker for Hdiutil {
    fn identify(&self, file: &Path) -> Result<Identity, UnlockError> {
        if !file.exists() {
            return Err(UnlockError::Missing);
        }
        if has_extension(file, "asif") {
            return Err(UnlockError::Unsupported);
        }
        let output = self.run(&["isencrypted", "-plist"], Some(file))?;
        let answer = property_list(&output)?;
        Ok(Identity {
            id: answer
                .get("uuid")
                .and_then(Value::text)
                .map(ToString::to_string),
            needs_password: answer
                .get("encrypted")
                .and_then(Value::bool)
                .ok_or_else(|| ToolError("hdiutil didn't say if there is a password".into()))?,
        })
    }

    fn unlocked(&self) -> Result<Vec<Unlocked>, ToolError> {
        let output = self.run(&["info", "-plist"], None)?;
        Ok(attached_images(&property_list(&output)?, self.is_there))
    }

    fn unlock(&self, file: &Path, password: Option<&Password>) -> Result<Unlocked, UnlockError> {
        // It would stop reading at a NUL, and try a password nobody typed.
        if password.is_some_and(|password| {
            password.expose().contains('\0') || password.expose().len() > LONGEST_PASSWORD
        }) {
            return Err(UnlockError::WrongPassword);
        }
        let output = self.attach(file, password)?;
        if !output.status.success() {
            return Err(attach_error(&output, password));
        }
        let devices: Vec<String> = property_list(&output)?
            .get("system-entities")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .filter_map(device)
            .map(ToString::to_string)
            .collect();
        // Which image has these devices, rather than which has this name: a file
        // that was renamed while attached is still listed under its old one.
        self.unlocked()?
            .into_iter()
            .find(|image| devices.iter().any(|device| device == disk_of(image)))
            .ok_or_else(|| UnlockError::Failed("hdiutil opened it, then didn't list it".into()))
    }

    fn lock(&self, books: &Unlocked) -> Result<(), LockError> {
        let output = self.run(&["detach", disk_of(books)], None)?;
        let refused = (!output.status.success()).then(|| last_message(&output));
        if output.status.code() == Some(BUSY)
            || refused
                .as_ref()
                .is_some_and(|m| m.contains("Resource busy"))
        {
            return Err(LockError::Busy(Vec::new()));
        }
        // Finder may have ejected it a moment ago, or be doing so now. Then
        // neither answer says that it is gone.
        let give_up = Instant::now() + LEAVING;
        while self.unlocked()?.iter().any(|image| is_same(image, books)) {
            if Instant::now() >= give_up {
                return Err(LockError::Failed(
                    refused.unwrap_or_else(|| "it was ejected, and is still there".into()),
                ));
            }
            std::thread::sleep(BETWEEN_LOOKS);
        }
        Ok(())
    }

    fn holders(&self, books: &Unlocked) -> Vec<Holder> {
        if books.folders.is_empty() {
            return Vec::new();
        }
        // Given the folder a disk is at, it lists everything open on the disk.
        // The exit code only says whether it could look at every process.
        Self::command(&self.lsof)
            .args(["-w", "+c", "0", "-F0pRcn", "--"])
            .args(&books.folders)
            .output()
            .map(|output| open_files(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or_default()
    }

    fn holding(&self, path: &Path) -> Result<Option<Unlocked>, ToolError> {
        let path = canonical(path);
        // Every open asks this, and most books are nowhere near.
        if !path.starts_with(VOLUMES) {
            return Ok(None);
        }
        Ok(containing(self.unlocked()?, &path))
    }
}

/// The disk to detach.
fn disk_of(image: &Unlocked) -> &str {
    image
        .instance
        .split(INSTANCE_SEPARATOR)
        .next()
        .unwrap_or_default()
}

/// Whether `image` is the unlocking `books` names. While it is being ejected its
/// disks leave the list one by one, so the process serving it is what counts.
fn is_same(image: &Unlocked, books: &Unlocked) -> bool {
    let served_by = |of: &Unlocked| {
        of.instance
            .split_once(INSTANCE_SEPARATOR)
            .map(|(_, process)| process.to_string())
            .filter(|process| !process.is_empty())
    };
    image.instance == books.instance
        || (image.file == books.file
            && served_by(books).is_some_and(|process| served_by(image) == Some(process)))
}

/// What `output` says, if the tool succeeded.
fn property_list(output: &Output) -> Result<Value, ToolError> {
    if !output.status.success() {
        return Err(ToolError(last_message(output)));
    }
    std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(plist::parse)
        .ok_or_else(|| ToolError("hdiutil's answer couldn't be read".into()))
}

/// The images `hdiutil info -plist` lists, but for those that are gone.
fn attached_images(info: &Value, is_there: fn(&str) -> bool) -> Vec<Unlocked> {
    let listed: Vec<Unlocked> = info
        .get("images")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|image| {
            let entities = image
                .get("system-entities")
                .map(Value::items)
                .unwrap_or_default();
            // `/dev/disk8` before `/dev/disk8s1`. An APFS image has a second
            // whole disk for what is inside, which came later. Detaching either
            // ejects the image. At the end of an eject there is none, and the
            // image is still there.
            let disk = entities
                .iter()
                .filter_map(device)
                .min_by_key(|device| (device.len(), *device))
                .unwrap_or_default();
            if !disk.is_empty() && !entities.iter().filter_map(device).any(is_there) {
                return None;
            }
            // The process serving it. Images macOS attached itself have none.
            let served_by = image
                .get("hdid-pid")
                .and_then(Value::text)
                .unwrap_or_default();
            Some(Unlocked {
                file: PathBuf::from(image.get("image-path")?.text()?),
                instance: format!("{disk}{INSTANCE_SEPARATOR}{served_by}"),
                folders: entities
                    .iter()
                    .filter_map(|entity| entity.get("mount-point")?.text())
                    .map(PathBuf::from)
                    .collect(),
                writable: image.get("writeable").and_then(Value::bool) == Some(true),
            })
        })
        .collect();
    let has_its_disk = |other: &Unlocked, image: &Unlocked| {
        !other.folders.is_empty() && disk_of(other) == disk_of(image)
    };
    listed
        .iter()
        .filter(|image| {
            !image.folders.is_empty() || !listed.iter().any(|other| has_its_disk(other, image))
        })
        .cloned()
        .collect()
}

fn device(entity: &Value) -> Option<&str> {
    entity.get("dev-entry")?.text()
}

/// Why an `attach` failed.
fn attach_error(output: &Output, password: Option<&Password>) -> UnlockError {
    let message = last_message(output);
    let says = |text: &str| message.contains(text);
    match error_number(output) {
        Some(80) => refused(password),
        Some(111) => UnlockError::NotRecognized,
        Some(124) => UnlockError::Unsupported,
        Some(2) => UnlockError::Missing,
        // A version whose `-verbose` says less.
        _ if says("Authentication error") => refused(password),
        _ if says("not recognized") => UnlockError::NotRecognized,
        _ if says("format not supported") => UnlockError::Unsupported,
        // It has no reason to repeat the password. If it ever does, it goes no
        // further.
        _ if password.is_some_and(|p| !p.expose().is_empty() && says(p.expose())) => {
            UnlockError::Failed("hdiutil refused the file".into())
        }
        _ => UnlockError::Failed(message),
    }
}

fn refused(password: Option<&Password>) -> UnlockError {
    if password.is_some() {
        UnlockError::WrongPassword
    } else {
        UnlockError::NeedsPassword
    }
}

/// The number in `DIHLDiskImageAttach() returned 80`, which `-verbose` prints.
fn error_number(output: &Output) -> Option<i32> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter_map(|line| line.strip_prefix("DIHLDiskImageAttach() returned "))
        .find_map(|number| number.trim().parse().ok())
}

/// The last thing the tool said, without its name or its deprecation warning.
fn last_message(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty() && !line.contains("WARNING:"))
        .map_or_else(
            || format!("hdiutil stopped with {}", output.status),
            |line| line.trim_start_matches("hdiutil: ").to_string(),
        )
}

/// The programs in `lsof -F0pRcn`'s answer. Each field starts with its letter
/// and ends in a NUL: `p` starts a process, `R` is its parent, `c` names it, `n`
/// is one open file.
fn open_files(listing: &str) -> Vec<Holder> {
    listing
        .split(['\0', '\n'])
        .fold(Vec::new(), |mut holders: Vec<Holder>, field| {
            if let Some(id) = field.strip_prefix('p') {
                holders.push(Holder {
                    process: id.parse().ok().map(|id| Process { id, parent: 0 }),
                    ..Holder::default()
                });
            } else if let Some(holder) = holders.last_mut() {
                if let Some(parent) = field.strip_prefix('R') {
                    if let (Some(process), Ok(parent)) = (&mut holder.process, parent.parse()) {
                        process.parent = parent;
                    }
                } else if let Some(name) = field.strip_prefix('c') {
                    holder.program = name.to_string();
                } else if let Some(path) = field.strip_prefix('n') {
                    holder.paths.push(PathBuf::from(path));
                }
            }
            holders
        })
}

#[cfg(test)]
mod tests {
    use super::super::testdata::INFO;
    use super::*;

    fn info() -> Vec<Unlocked> {
        attached_images(&plist::parse(INFO).expect("a property list"), |_| true)
    }

    #[test]
    fn info_goes_on_listing_what_is_gone() {
        let info = plist::parse(INFO).expect("a property list");
        let left = attached_images(&info, |device| device.starts_with("/dev/disk1"));
        assert_eq!(
            left.iter().map(disk_of).collect::<Vec<_>>(),
            // Of the first, one of its two disks is still there.
            ["/dev/disk8", "/dev/disk12", "/dev/disk14"]
        );
        // Its name was given to the next one.
        let again = INFO.replace("disk14", "disk8").replace("disk15", "disk10");
        let left = attached_images(&plist::parse(&again).expect("a property list"), |_| true);
        assert_eq!(left.len(), 3);
        assert_eq!(left[0].folders, [PathBuf::from("/Volumes/Our Books")]);
    }

    #[test]
    fn info_lists_what_is_attached() {
        let images = info();
        assert_eq!(
            images[0],
            Unlocked {
                file: "/Users/ann/Documents/Tom & Ann.dmg".into(),
                instance: "/dev/disk8#44048".into(),
                folders: vec!["/Volumes/Our Books".into()],
                writable: true,
            }
        );
        assert_eq!(images[1].instance, "/dev/disk12#51854");
        assert!(!images[1].writable);
        assert_eq!(images[1].folders, [PathBuf::from("/Volumes/Our Books 1")]);
        assert_eq!(images[2].folders, Vec::<PathBuf>::new());
        assert_eq!(images[3].instance, "/dev/disk4#");
        assert_eq!(images.len(), 4);
        assert_eq!(disk_of(&images[0]), "/dev/disk8");
    }

    #[test]
    fn open_files_are_grouped_by_program() {
        assert_eq!(
            open_files(
                "p61\0R1\0cMicrosoft Excel\0\nf3\0n/Volumes/B/märz 1.xlsx\0\nf9\0n/Volumes/B/x\0\n\
                 p7\0R6\0czsh\0\nfcwd\0n/Volumes/B\0\n"
            ),
            [
                Holder {
                    program: "Microsoft Excel".into(),
                    paths: vec!["/Volumes/B/märz 1.xlsx".into(), "/Volumes/B/x".into()],
                    process: Some(Process { id: 61, parent: 1 }),
                },
                Holder {
                    program: "zsh".into(),
                    paths: vec!["/Volumes/B".into()],
                    process: Some(Process { id: 7, parent: 6 }),
                },
            ]
        );
        assert!(open_files("").is_empty());
    }

    /// The rest run stand-ins for the two programs: shell scripts.
    #[cfg(unix)]
    mod with_a_stand_in {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        const PASSWORD: &str = "four-unrelated-words";
        const ATTACHED: &str = "<plist version=\"1.0\"><dict><key>system-entities</key><array>\
            <dict><key>dev-entry</key><string>/dev/disk8s1</string></dict>\
            <dict><key>dev-entry</key><string>/dev/disk8</string></dict>\
            </array></dict></plist>";

        /// A tool that notes its arguments, environment and stdin in the
        /// folder, then does as `script` says.
        fn stand_in(script: &str) -> (TempDir, Hdiutil) {
            let dir = tempfile::tempdir().expect("a scratch folder");
            let at = dir.path().display();
            std::fs::write(dir.path().join("info.plist"), INFO).expect("written");
            std::fs::write(dir.path().join("attached.plist"), ATTACHED).expect("written");
            let program = dir.path().join("tool");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\ncd '{at}'\necho \"$@\" >> args\nexport -p >> env\nPATH='{path}'\n\
                     case \"$1\" in info) cat info.plist; exit 0;; esac\n{script}\n",
                    // It is started with none, and `cat` isn't in one place
                    // everywhere.
                    path = std::env::var("PATH").unwrap_or_default(),
                ),
            )
            .expect("written");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
                .expect("made executable");
            let tool = Hdiutil {
                hdiutil: program.clone(),
                lsof: program,
                is_there: |_| true,
            };
            (dir, tool)
        }

        fn read(dir: &TempDir, name: &str) -> String {
            std::fs::read_to_string(dir.path().join(name)).unwrap_or_default()
        }

        fn password() -> Password {
            Password::new(PASSWORD.into())
        }

        #[test]
        fn the_password_goes_in_on_stdin_and_nowhere_else() {
            let (dir, tool) = stand_in("cat > stdin; cat attached.plist");
            let books = tool
                .unlock(Path::new("/x/Our Books.dmg"), Some(&password()))
                .expect("unlocked");
            assert_eq!(books.instance, "/dev/disk8#44048");
            assert_eq!(read(&dir, "stdin"), format!("{PASSWORD}\0"));
            let args = read(&dir, "args");
            assert_eq!(
                args.lines().next(),
                Some("attach -plist -verbose -noautoopen -stdinpass /x/Our Books.dmg")
            );
            let environment = read(&dir, "env");
            assert!(environment.contains("LC_ALL"), "it was noted");
            for text in [args, environment.clone(), format!("{books:?}")] {
                assert!(!text.contains(PASSWORD), "{text}");
            }
            // Nor is anything else of ours handed on.
            assert!(!environment.contains("CARGO"), "{environment}");
        }

        #[test]
        fn with_no_password_it_is_still_told_not_to_ask() {
            let (dir, tool) = stand_in("cat > stdin; cat attached.plist");
            tool.unlock(Path::new("/x/b.dmg"), None).expect("unlocked");
            assert_eq!(read(&dir, "stdin"), "");
            assert!(read(&dir, "args").contains("-stdinpass"));
        }

        /// The real one leaves a process serving the disk, which holds on to
        /// its output.
        #[test]
        fn a_process_it_leaves_behind_is_not_waited_for() {
            let (_dir, tool) = stand_in("sleep 20 & cat attached.plist");
            let began = std::time::Instant::now();
            tool.unlock(Path::new("/x/b.dmg"), None).expect("unlocked");
            assert!(began.elapsed() < std::time::Duration::from_secs(15));
        }

        #[test]
        fn failures_are_told_apart_by_number_then_by_words() {
            let cases = [
                (
                    "DIHLDiskImageAttach() returned 80",
                    UnlockError::WrongPassword,
                ),
                (
                    "DIHLDiskImageAttach() returned 111",
                    UnlockError::NotRecognized,
                ),
                (
                    "DIHLDiskImageAttach() returned 124",
                    UnlockError::Unsupported,
                ),
                ("DIHLDiskImageAttach() returned 2", UnlockError::Missing),
                (
                    "hdiutil: attach failed - Authentication error",
                    UnlockError::WrongPassword,
                ),
                (
                    "hdiutil: attach failed - image not recognized",
                    UnlockError::NotRecognized,
                ),
                (
                    "hdiutil: attach failed - no space",
                    UnlockError::Failed("attach failed - no space".into()),
                ),
            ];
            for (said, expected) in cases {
                let (_dir, tool) = stand_in(&format!(
                    "echo 'hdiutil: WARNING: deprecated.' >&2; echo '{said}' >&2; exit 1"
                ));
                assert_eq!(
                    tool.unlock(Path::new("/x/b.dmg"), Some(&password())),
                    Err(expected),
                    "{said}"
                );
            }
            let (_dir, tool) = stand_in("echo 'DIHLDiskImageAttach() returned 80' >&2; exit 1");
            assert_eq!(
                tool.unlock(Path::new("/x/b.dmg"), None),
                Err(UnlockError::NeedsPassword)
            );
        }

        #[test]
        fn a_tool_that_repeats_the_password_is_not_quoted() {
            let (_dir, tool) = stand_in("cat >&2; echo >&2; exit 1");
            let error = tool
                .unlock(Path::new("/x/b.dmg"), Some(&password()))
                .expect_err("refused");
            let said = format!("{error} {error:?}");
            assert!(!said.contains(PASSWORD), "{said}");
        }

        #[test]
        fn a_password_it_could_not_read_whole_is_never_sent() {
            let (dir, tool) = stand_in("cat attached.plist");
            for odd in ["right\0wrong".to_string(), "x".repeat(LONGEST_PASSWORD + 1)] {
                assert_eq!(
                    tool.unlock(Path::new("/x/b.dmg"), Some(&Password::new(odd))),
                    Err(UnlockError::WrongPassword)
                );
            }
            assert_eq!(read(&dir, "args"), "");
        }

        #[test]
        fn a_busy_disk_is_told_from_one_that_is_gone() {
            let books = info().remove(0);
            let (dir, tool) = stand_in("exit 16");
            assert_eq!(tool.lock(&books), Err(LockError::Busy(Vec::new())));
            assert_eq!(read(&dir, "args"), "detach /dev/disk8\n");

            let (_dir, tool) = stand_in("echo 'hdiutil: detach failed - no' >&2; exit 1");
            assert_eq!(
                tool.lock(&books),
                Err(LockError::Failed("detach failed - no".into())),
                "it is still listed"
            );
            let gone = Unlocked {
                instance: "/dev/disk8#9".into(),
                ..books
            };
            assert_eq!(tool.lock(&gone), Ok(()));
        }

        /// Ejecting a disk that something else is ejecting fails at once, and the
        /// disk is still listed for a moment.
        #[test]
        fn a_disk_somebody_else_is_ejecting_is_waited_for() {
            let books = info().remove(0);
            let (dir, tool) = stand_in(
                "echo '<plist><dict></dict></plist>' > later\n\
                 (sleep 0.3; mv later info.plist) >/dev/null 2>&1 &\n\
                 echo 'hdiutil: couldn'\\''t eject \"(null)\" - Bad file descriptor' >&2; exit 3",
            );
            assert_eq!(tool.lock(&books), Ok(()));
            assert_eq!(read(&dir, "args").matches("detach").count(), 1);
        }

        /// The second of two ejects may succeed first, with the image still there.
        #[test]
        fn an_eject_is_over_when_the_disk_is_gone() {
            let books = info().remove(0);
            let served_by = books.instance.split_once('#').expect("two parts").1;
            for left in ["/dev/disk10", ""] {
                let (dir, tool) = stand_in("(sleep 0.3; mv later info.plist) >/dev/null 2>&1 &");
                let list = |images: &str| {
                    format!("<plist><dict><key>images</key><array>{images}</array></dict></plist>")
                };
                let entity = format!("<dict><key>dev-entry</key><string>{left}</string></dict>");
                let leaving = list(&format!(
                    "<dict><key>image-path</key><string>{}</string>\
                     <key>hdid-pid</key><integer>{served_by}</integer>\
                     <key>system-entities</key><array>{}</array></dict>",
                    books.file.display().to_string().replace('&', "&amp;"),
                    if left.is_empty() { "" } else { &entity },
                ));
                std::fs::write(dir.path().join("info.plist"), leaving).expect("written");
                std::fs::write(dir.path().join("later"), list("")).expect("written");
                assert_eq!(tool.lock(&books), Ok(()));
                assert_eq!(tool.unlocked(), Ok(Vec::new()), "it waited: {left:?}");
            }
        }

        #[test]
        fn identify_goes_by_the_answer() {
            let file = tempfile::Builder::new()
                .suffix(".dmg")
                .tempfile()
                .expect("a file");
            let answer = |inside: &str| {
                stand_in(&format!(
                    "echo '<plist version=\"1.0\"><dict>{inside}</dict></plist>'"
                ))
            };
            let (_dir, tool) =
                answer("<key>encrypted</key><true/><key>uuid</key><string>61A98545</string>");
            assert_eq!(
                tool.identify(file.path()),
                Ok(Identity {
                    id: Some("61A98545".into()),
                    needs_password: true
                })
            );
            let (_dir, tool) = answer("<key>encrypted</key><false/>");
            assert_eq!(
                tool.identify(file.path()),
                Ok(Identity {
                    id: None,
                    needs_password: false
                })
            );
            assert_eq!(
                tool.identify(Path::new("/nowhere/b.dmg")),
                Err(UnlockError::Missing)
            );
            let (dir, tool) = answer("");
            let asif = dir.path().join("b.asif");
            std::fs::write(&asif, "").expect("a file");
            assert_eq!(tool.identify(&asif), Err(UnlockError::Unsupported));
        }

        #[test]
        fn books_outside_volumes_cost_nothing_to_ask_about() {
            let (dir, tool) = stand_in("exit 1");
            assert_eq!(tool.holding(dir.path()), Ok(None));
            assert_eq!(read(&dir, "args"), "");
            let inside = Path::new("/Volumes/Our Books/Books/main.journal");
            let found = tool.holding(inside).expect("asked").expect("found");
            assert_eq!(found.file, Path::new("/Users/ann/Documents/Tom & Ann.dmg"));
        }
    }
}
