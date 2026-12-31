//! ASIF images, the kind a current Mac's Disk Utility makes, through Apple's
//! `diskutil`.
//!
//! `hdiutil` says whether one needs a password and lists it once it is open, but
//! can't open it. So this is only the other half, for [`Hdiutil`](super::Hdiutil).
//! What it does here was checked on macOS 27.3:
//!
//! - **`--stdinpassphrase` is always passed**, with nothing on stdin when there is
//!   no password. Without it the program waits for ever, and macOS puts up a
//!   password box of its own. There is a time limit too, in case it ever waits for
//!   something else.
//! - Every failure is exit code 1, so only its words tell one from another, and
//!   they can be in the user's language. English ones are recognised. Of any
//!   other, all that is known is that the file wasn't opened.
//! - A wrong password is refused even when the image is attached already. The
//!   right one is then answered with the same disks.
//! - Its answer says `disk8` where `hdiutil` says `/dev/disk8`.
//! - `eject` names the program that is in the way.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::plist::{self, Value};
use super::tool::{
    attached_disks, command, is_in_use, last_message, property_list, refused, repeats, run,
    run_with_password, starts_with,
};
use super::{Holder, LockError, Password, Process, UnlockError, Unlocked};

const NAME: &str = "diskutil";
/// How an ASIF image without a password starts. One with a password starts as
/// every encrypted image does.
const PLAIN_ASIF: &[u8] = b"shdw";
/// How any encrypted image that is one file starts.
pub(super) const ENCRYPTED: &[u8] = b"encrcdsa";
/// The first macOS with ASIF images.
const FIRST_WITH_ASIF: u32 = 26;
/// Far longer than it takes, even on a slow drive.
const LIMIT: Duration = Duration::from_secs(60);

/// How a drive can be connected, in `diskutil`'s words. Any other answer may be an
/// image.
const DRIVES: [&str; 9] = [
    "USB",
    "Thunderbolt",
    "FireWire",
    "Secure Digital",
    "SATA",
    "ATA",
    "SAS",
    "PCI-Express",
    "Apple Fabric",
];

/// `/usr/sbin/diskutil`.
#[derive(Debug, Clone)]
pub(super) struct Diskutil {
    pub(super) program: PathBuf,
    /// The property list that says which macOS this is.
    pub(super) system_version: PathBuf,
    pub(super) limit: Duration,
}

impl Diskutil {
    pub(super) fn at(program: PathBuf) -> Self {
        Self {
            program,
            system_version: PathBuf::from("/System/Library/CoreServices/SystemVersion.plist"),
            limit: LIMIT,
        }
    }

    /// Attach `file`, and answer with its disks.
    pub(super) fn attach(
        &self,
        file: &Path,
        password: Option<&Password>,
    ) -> Result<Vec<String>, UnlockError> {
        // It would stop reading at the newline, and try a password nobody typed.
        if password.is_some_and(|password| password.expose().contains('\n')) {
            return Err(UnlockError::WrongPassword);
        }
        let output = run_with_password(
            command(&self.program)
                .args(["image", "--stdinpassphrase", "--plist", "attach"])
                .arg(file),
            password,
            self.limit,
        )?;
        if output.status.success() {
            return Ok(attached_disks(&property_list(NAME, &output)?));
        }
        if is_in_use(&output) {
            return Err(UnlockError::InUse);
        }
        Err(self.attach_error(file, &last_message(NAME, &output), password))
    }

    fn attach_error(&self, file: &Path, message: &str, password: Option<&Password>) -> UnlockError {
        let is_corrupted = message.contains("is corrupted");
        if message.starts_with("Incorrect passphrase")
            || message.starts_with("Passphrase cannot be empty")
        {
            refused(password)
        } else if !file.exists() {
            UnlockError::Missing
        } else if message.contains("Operation not supported") || !self.knows_asif() {
            UnlockError::Unsupported
        } else if is_corrupted && !is_plain_asif(file) && !is_encrypted(file) {
            // It says so of any file that isn't an image.
            UnlockError::NotRecognized
        } else if repeats(message, password) {
            UnlockError::Failed("diskutil refused the file".into())
        } else if password.is_some() && !is_corrupted {
            UnlockError::Unclear(message.to_string())
        } else {
            UnlockError::Failed(message.to_string())
        }
    }

    /// Whether this macOS is new enough. Only asked when an image wasn't opened:
    /// one that was needs no more said.
    fn knows_asif(&self) -> bool {
        std::fs::read_to_string(&self.system_version)
            .ok()
            .and_then(|text| plist::parse(&text))
            .and_then(|about| {
                let version = about.get("ProductVersion").and_then(Value::text)?;
                version.split('.').next()?.parse::<u32>().ok()
            })
            .is_none_or(|major| major >= FIRST_WITH_ASIF)
    }

    /// Whether the disk at the folder `mounted_at` is a drive somebody plugged in,
    /// or one inside the Mac. `false` when it is an image, and when that isn't
    /// clear.
    pub(super) fn is_a_drive(&self, mounted_at: &Path, limit: Duration) -> bool {
        run(
            command(&self.program)
                .args(["info", "-plist"])
                .arg(mounted_at),
            limit,
        )
        .and_then(|output| property_list(NAME, &output))
        .is_ok_and(|about| {
            // An image says "Disk Image".
            about
                .get("BusProtocol")
                .and_then(Value::text)
                .is_some_and(|bus| DRIVES.contains(&bus))
        })
    }

    /// Eject `books`, or their `disk` when no folder of theirs is open. Never by
    /// force.
    pub(super) fn eject(&self, books: &Unlocked, disk: &str) -> Result<(), LockError> {
        let what = books
            .folders
            .first()
            .map_or(OsStr::new(disk), |folder| folder.as_os_str());
        let output = run(command(&self.program).arg("eject").arg(what), self.limit)?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        if let Some(holder) = dissenter(&said) {
            return Err(LockError::Busy(holder.into_iter().collect()));
        }
        Err(LockError::Failed(last_message(NAME, &output)))
    }
}

/// Whether `file` is an ASIF image without a password, whatever its name.
pub(super) fn is_plain_asif(file: &Path) -> bool {
    starts_with(file, PLAIN_ASIF)
}

/// Whether `file` is an encrypted image of some kind.
pub(super) fn is_encrypted(file: &Path) -> bool {
    starts_with(file, ENCRYPTED)
}

/// `None` unless `said` is that a program keeps a disk from being ejected. The
/// program is in the answer if it has a name:
///
/// ```text
/// Unmount was dissented by PID 47458 (/usr/bin/tail)
/// Dissenter parent PPID 43366 (/bin/bash)
/// ```
fn dissenter(said: &str) -> Option<Option<Holder>> {
    let after = |mark: &str| {
        said.lines().find_map(|line| {
            let (id, program) = line.split_once(mark)?.1.split_once(' ')?;
            let program = program.trim().strip_prefix('(')?.strip_suffix(')')?;
            Some((id.parse::<u32>().ok()?, program))
        })
    };
    if !said.contains("dissented by PID ") {
        return None;
    }
    // Process 0 is macOS itself.
    let named = after("dissented by PID ").filter(|(id, _)| *id != 0);
    Some(named.and_then(|(id, program)| {
        Some(Holder {
            program: Path::new(program)
                .file_name()?
                .to_string_lossy()
                .into_owned(),
            paths: Vec::new(),
            process: Some(Process {
                id,
                parent: after("parent PPID ").map_or(0, |(parent, _)| parent),
            }),
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_in_the_way_is_named() {
        let said = "Unmount of disk10 failed: at least one volume could not be unmounted\n\
                    Unmount was dissented by PID 47458 (/Applications/Numbers (old).app/Contents/MacOS/Numbers)\n\
                    Dissenter parent PPID 43366 (/sbin/launchd)\n";
        assert_eq!(
            dissenter(said),
            Some(Some(Holder {
                program: "Numbers".into(),
                paths: Vec::new(),
                process: Some(Process {
                    id: 47458,
                    parent: 43366
                }),
            }))
        );
        assert_eq!(
            dissenter("Unmount was dissented by PID 0 (kernel)"),
            Some(None)
        );
        assert_eq!(dissenter("Unmount was dissented by PID 12"), Some(None));
        assert_eq!(dissenter("Unmount of disk10 failed"), None);
    }

    /// The rest run a stand-in for the program: a shell script. No test but the
    /// one a person asks for (`just locked-books-check-asif`) runs the real one.
    #[cfg(unix)]
    mod with_a_stand_in {
        use super::super::super::testdata::ASIF_ATTACHED;
        use super::*;
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::Instant;
        use tempfile::TempDir;

        const PASSWORD: &str = "four-unrelated-words";

        struct Stand {
            dir: TempDir,
            tool: Diskutil,
            /// An encrypted image, by its first bytes.
            file: PathBuf,
        }

        /// A tool that notes its arguments, environment and stdin, then does as
        /// `script` says.
        fn stand_in(script: &str) -> Stand {
            let dir = tempfile::tempdir().expect("a scratch folder");
            let at = dir.path();
            let write = |name: &str, text: &str| {
                std::fs::write(at.join(name), text).expect("written");
                at.join(name)
            };
            write("attached.plist", ASIF_ATTACHED);
            let program = write(
                "tool",
                &format!(
                    "#!/bin/sh\ncd '{}'\necho \"$@\" >> args\nexport -p >> env\nPATH='{}'\n{script}\n",
                    at.display(),
                    std::env::var("PATH").unwrap_or_default(),
                ),
            );
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
                .expect("made executable");
            Stand {
                tool: Diskutil {
                    system_version: write("version.plist", &macos("27.3")),
                    ..Diskutil::at(program)
                },
                file: write("Our Books.asif", "encrcdsa\0\0"),
                dir,
            }
        }

        fn macos(version: &str) -> String {
            format!(
                "<plist><dict><key>ProductVersion</key><string>{version}</string></dict></plist>"
            )
        }

        fn password() -> Password {
            Password::new(PASSWORD.into())
        }

        impl Stand {
            fn read(&self, name: &str) -> String {
                std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
            }

            fn attach(&self, password: Option<&Password>) -> Result<Vec<String>, UnlockError> {
                self.tool.attach(&self.file, password)
            }
        }

        /// It fails with `said`, given `password`.
        fn failing(said: &str, password: Option<&Password>) -> UnlockError {
            stand_in(&format!(
                "cat > stdin\ncat >&2 <<'END'\n{said}\nEND\nexit 1"
            ))
            .attach(password)
            .expect_err("refused")
        }

        #[test]
        fn the_password_goes_in_on_stdin_and_nowhere_else() {
            let stand = stand_in("cat > stdin; cat attached.plist");
            assert_eq!(
                stand.attach(Some(&password())),
                Ok(["disk8", "disk8s1", "disk10", "disk10s1"]
                    .map(|disk| format!("/dev/{disk}"))
                    .to_vec())
            );
            assert_eq!(stand.read("stdin"), format!("{PASSWORD}\0"));
            let args = stand.read("args");
            assert_eq!(
                args.trim_end(),
                format!(
                    "image --stdinpassphrase --plist attach {}",
                    stand.file.display()
                )
            );
            let environment = stand.read("env");
            assert!(environment.contains("LC_ALL"), "it was noted");
            for text in [args, environment.clone()] {
                assert!(!text.contains(PASSWORD), "{text}");
            }
            assert!(!environment.contains("CARGO"), "{environment}");
        }

        /// Without the option it waits for ever, behind a box macOS puts up.
        #[test]
        fn it_is_always_told_not_to_ask() {
            let stand = stand_in("cat > stdin; cat attached.plist");
            stand.attach(None).expect("attached");
            assert_eq!(stand.read("stdin"), "");
            assert!(stand.read("args").contains("--stdinpassphrase"));
        }

        #[test]
        fn a_program_that_never_answers_is_stopped() {
            let mut stand = stand_in("echo $$ > pid; exec sleep 600");
            stand.tool.limit = Duration::from_millis(500);
            let began = Instant::now();
            assert_eq!(
                stand.attach(Some(&password())),
                Err(UnlockError::Failed("macOS took too long to answer".into()))
            );
            assert!(began.elapsed() < Duration::from_secs(30));
            let gone = std::process::Command::new("/bin/sh")
                .args(["-c", "kill -0 \"$0\" 2>/dev/null", stand.read("pid").trim()])
                .status()
                .expect("asked");
            assert!(!gone.success(), "it is still running");
        }

        /// The real one leaves a process serving the disk.
        #[test]
        fn a_process_it_leaves_behind_is_not_waited_for() {
            let stand = stand_in("sleep 20 & cat attached.plist");
            let began = Instant::now();
            stand.attach(None).expect("attached");
            assert!(began.elapsed() < Duration::from_secs(15));
        }

        #[test]
        fn what_it_says_in_english_is_told_apart() {
            let given = password();
            let given = Some(&given);
            assert_eq!(
                failing("Error: Incorrect passphrase", given),
                UnlockError::WrongPassword
            );
            assert_eq!(
                failing("Error: Passphrase cannot be empty", None),
                UnlockError::NeedsPassword
            );
            assert_eq!(
                failing(
                    "Error: The operation couldn’t be completed. Operation not supported",
                    given
                ),
                UnlockError::Unsupported
            );
            assert_eq!(
                failing("Error: The disk image is corrupted", given),
                UnlockError::Failed("The disk image is corrupted".into()),
                "it is an image, so it isn't empty of books"
            );
        }

        /// Every failure is exit code 1, and this one may be in another language.
        #[test]
        fn words_it_does_not_know_are_shown_and_never_called_a_wrong_password() {
            let said = "Falsches Kennwort";
            let error = failing(&format!("Error: {said}"), Some(&password()));
            assert_eq!(error, UnlockError::Unclear(said.into()));
            assert_eq!(
                error.to_string(),
                "the books couldn't be unlocked. The password may be wrong. macOS said: \
                 Falsches Kennwort"
            );
            assert_eq!(
                failing(&format!("Error: {said}"), None),
                UnlockError::Failed(said.into()),
                "none was given"
            );
        }

        #[test]
        fn a_file_another_program_has_open_says_so() {
            let said =
                "Error: The operation couldn’t be completed. Resource temporarily unavailable";
            assert_eq!(failing(said, Some(&password())), UnlockError::InUse);
        }

        #[test]
        fn files_that_are_not_images_or_not_there_say_so() {
            let mut stand = stand_in("echo 'Error: The disk image is corrupted' >&2; exit 1");
            std::fs::write(&stand.file, "just text").expect("written");
            assert_eq!(stand.attach(None), Err(UnlockError::NotRecognized));
            std::fs::write(&stand.file, "").expect("written");
            assert_eq!(stand.attach(None), Err(UnlockError::NotRecognized));
            stand.file = stand.dir.path().join("gone.asif");
            assert_eq!(stand.attach(None), Err(UnlockError::Missing));
        }

        #[test]
        fn a_macos_without_these_images_says_so() {
            let answer = |version: &str, said: &str| {
                let stand = stand_in(&format!("echo '{said}' >&2; exit 1"));
                std::fs::write(&stand.tool.system_version, macos(version)).expect("written");
                stand.attach(Some(&password()))
            };
            let said = "diskutil: did not recognize verb \"image\"";
            assert_eq!(answer("15.7.2", said), Err(UnlockError::Unsupported));
            assert!(matches!(answer("26.0", said), Err(UnlockError::Unclear(_))));
            // One that opens them all the same says when the password is wrong.
            assert_eq!(
                answer("15.7.2", "Error: Incorrect passphrase"),
                Err(UnlockError::WrongPassword)
            );
        }

        #[test]
        fn a_password_is_never_repeated_nor_sent_in_part() {
            let stand = stand_in("cat >&2; echo >&2; exit 1");
            let error = stand.attach(Some(&password())).expect_err("refused");
            let said = format!("{error} {error:?}");
            assert!(!said.contains(PASSWORD), "{said}");

            let stand = stand_in("cat attached.plist");
            assert_eq!(
                stand.attach(Some(&Password::new("right\nwrong".into()))),
                Err(UnlockError::WrongPassword)
            );
            assert_eq!(stand.read("args"), "");
        }

        #[test]
        fn eject_goes_by_the_folder_and_never_forces() {
            let books = |folders: &[&str]| Unlocked {
                file: "/x/b.asif".into(),
                instance: "/dev/disk8#1".into(),
                folders: folders.iter().map(PathBuf::from).collect(),
                writable: true,
                needs_password: true,
            };
            let stand = stand_in("");
            let open = books(&["/Volumes/Our Books"]);
            assert_eq!(stand.tool.eject(&open, "/dev/disk8"), Ok(()));
            assert_eq!(stand.tool.eject(&books(&[]), "/dev/disk8"), Ok(()));
            assert_eq!(
                stand.read("args"),
                "eject /Volumes/Our Books\neject /dev/disk8\n"
            );
            let stand = stand_in("echo 'Unmount of disk10 failed: no' >&2; exit 1");
            assert_eq!(
                stand.tool.eject(&open, "/dev/disk8"),
                Err(LockError::Failed("Unmount of disk10 failed: no".into()))
            );
            let stand =
                stand_in("echo 'Unmount was dissented by PID 7 (/usr/bin/perl)' >&2; exit 1");
            let Err(LockError::Busy(holders)) = stand.tool.eject(&open, "/dev/disk8") else {
                panic!("it is busy")
            };
            assert_eq!(holders[0].program, "perl");
        }
    }
}
