//! Encrypted Mac disk images, through Apple's `hdiutil`.
//!
//! `hdiutil` opens every kind Disk Utility makes except ASIF. It does say whether
//! one of those needs a password, and lists it once it is open; attaching and
//! ejecting it are `diskutil`'s, in `diskutil.rs`. macOS 27 calls `hdiutil`
//! deprecated, on stderr. What it does here was checked on macOS 27.3; the parts
//! worth knowing:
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
//! - It fails with "Resource temporarily unavailable" for an image of any kind that
//!   is attached, or that another program has locked. An ordinary read still
//!   works then, and finds the same `uuid` at the start of the image.
//! - `info` keeps listing an image under the name it was attached by, even once
//!   the file is renamed. The process serving it has the file open under its new
//!   one, which `lsof` sees unless that process is another user's, as it is for
//!   ASIF.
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
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use super::diskutil::{Diskutil, ENCRYPTED, is_encrypted, is_plain_asif};
use super::plist::Value;
use super::tool::{
    LONGEST_PASSWORD, attached_disks, command, device, is_in_use, last_message, property_list,
    refused, repeats, run, run_with_password,
};
use super::{
    Holder, Identity, LockError, Password, Process, ToolError, UnlockError, Unlocked, Unlocker,
    canonical, containing, has_extension, has_protected_name,
};

const NAME: &str = "hdiutil";
/// Where macOS puts the disks a person can see.
const VOLUMES: &str = "/Volumes";
/// `hdiutil detach`'s exit code when something is in use: `EBUSY`.
const BUSY: i32 = 16;
/// How long an eject somebody else began may take to finish.
const LEAVING: Duration = Duration::from_secs(3);
const BETWEEN_LOOKS: Duration = Duration::from_millis(50);
/// How long the programs may take. One that is stuck would keep all three apps
/// waiting: whoever runs it has the file's gate.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// To answer a question. They take a tenth of a second, more on a drive that
    /// has to wake up.
    answer: Duration,
    /// To attach an image: macOS first checks what is inside. Nobody is typing a
    /// password meanwhile, as that is asked for before.
    attach: Duration,
    /// To eject one, as for `diskutil`.
    detach: Duration,
}

const LIMITS: Limits = Limits {
    answer: Duration::from_secs(10),
    attach: Duration::from_secs(300),
    detach: Duration::from_secs(60),
};

/// What separates the parts of an [`Unlocked::instance`]: the device, the process
/// serving it, and [`NEWER`] for some.
const INSTANCE_SEPARATOR: char = '#';
/// The last part of an instance that macOS serves the way it does ASIF. `diskutil`
/// ejects those. It says nothing about the file's name, which can end in anything.
const NEWER: &str = "diskimages2";

/// `/usr/bin/hdiutil`, with `/usr/sbin/diskutil` for the images it can't open, and
/// `/usr/sbin/lsof` to say what holds a disk open.
#[derive(Debug, Clone)]
pub struct Hdiutil {
    hdiutil: PathBuf,
    lsof: PathBuf,
    /// `None`: ASIF images can't be opened.
    diskutil: Option<Diskutil>,
    /// Whether a `/dev/disk8` exists.
    is_there: fn(&str) -> bool,
    /// Whether a path is on the Mac's own disk, and so in no image.
    is_built_in: fn(&Path) -> bool,
    /// Whether a path is on another computer, and so in no image here.
    is_on_a_share: fn(&Path) -> bool,
    limits: Limits,
}

impl Hdiutil {
    /// The programs that came with macOS, by their full paths: a program of the
    /// same name earlier on `$PATH` would be handed the password.
    #[must_use]
    pub fn system() -> Self {
        Self::system_with_diskutil(PathBuf::from("/usr/sbin/diskutil"))
    }

    /// [`Self::system`] with another `diskutil`. The check of the real one, and
    /// the tests that must not run it, say which.
    #[must_use]
    pub fn system_with_diskutil(diskutil: PathBuf) -> Self {
        Self {
            diskutil: Some(Diskutil::at(diskutil)),
            ..Self::without_diskutil()
        }
    }

    /// [`Self::system`], but for ASIF images. For tests on real images.
    #[must_use]
    pub fn without_diskutil() -> Self {
        Self {
            diskutil: None,
            hdiutil: PathBuf::from("/usr/bin/hdiutil"),
            lsof: PathBuf::from("/usr/sbin/lsof"),
            is_there: |device| Path::new(device).exists(),
            is_built_in: is_on_the_macs_own_disk,
            is_on_a_share,
            limits: LIMITS,
        }
    }

    fn run(
        &self,
        args: &[&str],
        file: Option<&Path>,
        limit: Duration,
    ) -> Result<Output, ToolError> {
        run(command(&self.hdiutil).args(args).args(file), limit)
    }

    /// `hdiutil attach`, answering with the disks it made.
    fn attach(&self, file: &Path, password: Option<&Password>) -> Result<Vec<String>, UnlockError> {
        let output = run_with_password(
            command(&self.hdiutil)
                .args(["attach", "-plist", "-verbose", "-noautoopen", "-stdinpass"])
                .arg(file),
            password,
            self.limits.attach,
        )?;
        if !output.status.success() {
            return Err(attach_error(&output, password));
        }
        Ok(attached_disks(&property_list(NAME, &output)?))
    }

    /// [`Self::attach`] for the kinds only `diskutil` opens.
    fn attach_newer(
        &self,
        file: &Path,
        password: Option<&Password>,
    ) -> Result<Vec<String>, UnlockError> {
        self.diskutil
            .as_ref()
            .ok_or(UnlockError::Unsupported)?
            .attach(file, password)
    }

    /// Attach `file` with whichever program knows its kind.
    ///
    /// An ASIF image with a password starts like any other encrypted one, so
    /// under another name it is `hdiutil` that finds out, once the password is
    /// right. And a name can end in `.asif` over something else.
    fn attach_any(
        &self,
        file: &Path,
        password: Option<&Password>,
    ) -> Result<Vec<String>, UnlockError> {
        let is_other_kind = |error: &UnlockError| match error {
            UnlockError::Unsupported => true,
            // What is inside the encryption made no sense to it.
            UnlockError::NotRecognized => is_encrypted(file),
            _ => false,
        };
        let newer_first = has_extension(file, "asif") || is_plain_asif(file);
        let first = if newer_first {
            self.attach_newer(file, password)
        } else {
            self.attach(file, password)
        };
        match first {
            Err(error) if is_other_kind(&error) => {}
            answer => return answer,
        }
        let second = if newer_first {
            self.attach(file, password)
        } else {
            self.attach_newer(file, password)
        };
        match second {
            Err(UnlockError::NotRecognized) => Err(UnlockError::Unsupported),
            answer => answer,
        }
    }

    /// Where the file of `image` is now, when it was renamed or moved since it was
    /// attached: the process serving it still has it open.
    fn moved_to(&self, image: &Unlocked) -> Option<PathBuf> {
        let served_by = served_by(image)?;
        let output = run(
            command(&self.lsof).args(["-p", served_by, "-w", "-F0n"]),
            self.limits.answer,
        )
        .ok()?;
        open_files(&String::from_utf8_lossy(&output.stdout))
            .iter()
            .flat_map(|process| &process.paths)
            // Of a `.sparsebundle` it has the files in it open.
            .filter_map(|path| path.ancestors().find(|path| has_protected_name(path)))
            .find(|path| path.exists())
            .map(Path::to_path_buf)
    }

    /// Whether `path` is on a drive for certain, and so in no image. Slower than
    /// the list of images, which says more.
    fn is_on_a_drive(&self, path: &Path) -> bool {
        self.diskutil
            .as_ref()
            .zip(mounted_at(path))
            .is_some_and(|(diskutil, at)| diskutil.is_a_drive(at, self.limits.answer))
    }

    /// `hdiutil detach`.
    fn detach(&self, disk: &str) -> Result<(), LockError> {
        let output = self.run(&["detach", disk], None, self.limits.detach)?;
        if output.status.success() {
            return Ok(());
        }
        let message = last_message(NAME, &output);
        if output.status.code() == Some(BUSY) || message.contains("Resource busy") {
            return Err(LockError::Busy(Vec::new()));
        }
        Err(LockError::Failed(message))
    }
}

impl Unlocker for Hdiutil {
    fn identify(&self, file: &Path) -> Result<Identity, UnlockError> {
        if !file.exists() {
            return Err(UnlockError::Missing);
        }
        let output = self.run(
            &["isencrypted", "-plist", "-verbose"],
            Some(file),
            self.limits.answer,
        )?;
        if is_in_use(&output) {
            return Err(UnlockError::InUse);
        }
        let answer = property_list(NAME, &output)?;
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

    fn id_in(&self, file: &Path) -> Option<String> {
        id_in_header(file)
    }

    fn unlocked(&self) -> Result<Vec<Unlocked>, ToolError> {
        let output = self.run(&["info", "-plist"], None, self.limits.answer)?;
        let mut images = attached_images(&property_list(NAME, &output)?, self.is_there);
        for image in images.iter_mut().filter(|image| !image.file.exists()) {
            if let Some(now) = self.moved_to(image) {
                image.file = now;
            }
        }
        Ok(images)
    }

    fn unlock(&self, file: &Path, password: Option<&Password>) -> Result<Unlocked, UnlockError> {
        // It would stop reading at a NUL, and try a password nobody typed.
        if password.is_some_and(|password| {
            password.expose().contains('\0') || password.expose().len() > LONGEST_PASSWORD
        }) {
            return Err(UnlockError::WrongPassword);
        }
        let devices = self.attach_any(file, password)?;
        // Which image has these devices, rather than which has this name: a file
        // that was renamed while attached is still listed under its old one.
        self.unlocked()?
            .into_iter()
            .find(|image| devices.iter().any(|device| device == disk_of(image)))
            .ok_or_else(|| UnlockError::Failed("macOS opened it, then didn't list it".into()))
    }

    fn lock(&self, books: &Unlocked) -> Result<(), LockError> {
        let answer = match self.diskutil.as_ref().filter(|_| is_newer(books)) {
            Some(diskutil) => diskutil.eject(books, disk_of(books)),
            None => self.detach(disk_of(books)),
        };
        if let Err(LockError::Busy(_)) = answer {
            return answer;
        }
        // Finder may have ejected it a moment ago, or be doing so now. Then
        // neither answer says that it is gone.
        let give_up = Instant::now() + LEAVING;
        while self.unlocked()?.iter().any(|image| is_same(image, books)) {
            // `diskutil` may have said so in words that aren't known here.
            if answer.is_err() && !self.holders(books).is_empty() {
                return Err(LockError::Busy(Vec::new()));
            }
            if Instant::now() >= give_up {
                return answer.and(Err(LockError::Failed(
                    "it was ejected, and is still there".into(),
                )));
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
        let mut lsof = command(&self.lsof);
        lsof.args(["-w", "+c", "0", "-F0pRcn", "--"])
            .args(&books.folders);
        run(&mut lsof, self.limits.answer)
            .map(|output| open_files(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or_default()
    }

    fn holding(&self, path: &Path) -> Result<Option<Unlocked>, ToolError> {
        let path = canonical(path);
        // Every open asks this, and most books are nowhere near. An image is
        // usually in the folder for disks, but can be anywhere.
        if !path.starts_with(VOLUMES) && (self.is_built_in)(&path) {
            return Ok(None);
        }
        if (self.is_on_a_share)(&path) {
            return Ok(None);
        }
        match self.unlocked() {
            Ok(images) => Ok(containing(images, &path)),
            // Without it no image can be opened here.
            Err(_) if !self.hdiutil.exists() => Ok(None),
            // An ordinary drive opens all the same.
            Err(_) if self.is_on_a_drive(&path) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Whether `path` is on the disk macOS and the home folders are on. Those are two
/// volumes, and an image is never part of either. A path that isn't there is where
/// the folder above it is.
fn is_on_the_macs_own_disk(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let volume = |path: &Path| std::fs::metadata(path).map(|meta| meta.dev()).ok();
        let Some(this) = path.ancestors().find_map(volume) else {
            return false;
        };
        ["/", "/System/Volumes/Data"]
            .iter()
            .any(|own| volume(Path::new(own)) == Some(this))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}

/// Whether `path` is on a network share, by the kind of file system. One this
/// doesn't know counts as a disk.
fn is_on_a_share(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        const SHARES: [&[u8]; 5] = [b"smbfs", b"nfs", b"afpfs", b"webdav", b"ftp"];
        path.ancestors()
            .find_map(|path| rustix::fs::statfs(path).ok())
            .is_some_and(|disk| {
                let kind: Vec<u8> = disk
                    .f_fstypename
                    .iter()
                    .map(|letter| letter.to_ne_bytes()[0])
                    .take_while(|letter| *letter != 0)
                    .collect();
                SHARES.contains(&kind.as_slice())
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

/// The folder the disk `path` is on is at.
fn mounted_at(path: &Path) -> Option<&Path> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let disk = |path: &Path| std::fs::metadata(path).map(|meta| meta.dev()).ok();
        let there = path.ancestors().find(|path| disk(path).is_some())?;
        let this = disk(there);
        there
            .ancestors()
            .take_while(|path| disk(path) == this)
            .last()
    }
    #[cfg(not(unix))]
    {
        Some(path)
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

/// The process that serves `image`, by its number. Images macOS attached itself
/// have none.
fn served_by(image: &Unlocked) -> Option<&str> {
    image
        .instance
        .split(INSTANCE_SEPARATOR)
        .nth(1)
        .filter(|process| !process.is_empty())
}

/// The id of the encrypted image `file`, from its first bytes: [`ENCRYPTED`], the
/// version (2) in four bytes, and from byte 36 the id. `hdiutil isencrypted`
/// answers with the same one. A `.sparsebundle` keeps them in a file of their
/// own. The version before this has them at its end, and hasn't been made for
/// many years.
fn id_in_header(file: &Path) -> Option<String> {
    const VERSION: [u8; 4] = [0, 0, 0, 2];
    let header = if file.is_dir() {
        file.join("token")
    } else {
        file.to_path_buf()
    };
    let mut start = [0_u8; 52];
    File::open(header).ok()?.read_exact(&mut start).ok()?;
    let id = u128::from_be_bytes(start[36..].try_into().ok()?);
    // All zeros: a file that hasn't been copied whole.
    if !start.starts_with(ENCRYPTED) || start[8..12] != VERSION || id == 0 {
        return None;
    }
    let id = format!("{id:032X}");
    Some(format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    ))
}

/// Whether macOS serves `image` the way it does ASIF.
fn is_newer(image: &Unlocked) -> bool {
    image.instance.rsplit(INSTANCE_SEPARATOR).next() == Some(NEWER)
}

/// Whether `image` is the unlocking `books` names. While it is being ejected its
/// disks leave the list one by one, so the process serving it is what counts.
fn is_same(image: &Unlocked, books: &Unlocked) -> bool {
    image.instance == books.instance
        || (image.file == books.file
            && served_by(books).is_some_and(|process| served_by(image) == Some(process)))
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
            let served_by = image
                .get("hdid-pid")
                .and_then(Value::text)
                .unwrap_or_default();
            let newer = if image.get(NEWER).and_then(Value::bool) == Some(true) {
                format!("{INSTANCE_SEPARATOR}{NEWER}")
            } else {
                String::new()
            };
            Some(Unlocked {
                file: PathBuf::from(image.get("image-path")?.text()?),
                instance: format!("{disk}{INSTANCE_SEPARATOR}{served_by}{newer}"),
                folders: entities
                    .iter()
                    .filter_map(|entity| entity.get("mount-point")?.text())
                    .map(PathBuf::from)
                    .collect(),
                writable: image.get("writeable").and_then(Value::bool) == Some(true),
                // One that doesn't say may have one.
                needs_password: image.get("image-encrypted").and_then(Value::bool) != Some(false),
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

/// Why an `attach` failed.
fn attach_error(output: &Output, password: Option<&Password>) -> UnlockError {
    let message = last_message(NAME, output);
    let says = |text: &str| message.contains(text);
    if is_in_use(output) {
        return UnlockError::InUse;
    }
    match error_number(output) {
        Some(80) => refused(password),
        Some(111) => UnlockError::NotRecognized,
        Some(124) => UnlockError::Unsupported,
        Some(2) => UnlockError::Missing,
        // A version whose `-verbose` says less.
        _ if says("Authentication error") => refused(password),
        _ if says("not recognized") => UnlockError::NotRecognized,
        _ if says("format not supported") => UnlockError::Unsupported,
        _ if repeats(&message, password) => UnlockError::Failed("hdiutil refused the file".into()),
        _ => UnlockError::Failed(message),
    }
}

/// The number in `DIHLDiskImageAttach() returned 80`, which `-verbose` prints.
fn error_number(output: &Output) -> Option<i32> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter_map(|line| line.strip_prefix("DIHLDiskImageAttach() returned "))
        .find_map(|number| number.trim().parse().ok())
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
    use super::super::plist;
    #[cfg(unix)]
    use super::super::testdata::ASIF_INFO;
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
                needs_password: true,
            }
        );
        assert!(!images[1].needs_password);
        assert_eq!(images[1].instance, "/dev/disk12#51854");
        assert!(!images[1].writable);
        assert_eq!(images[1].folders, [PathBuf::from("/Volumes/Our Books 1")]);
        assert_eq!(images[2].folders, Vec::<PathBuf>::new());
        assert_eq!(images[3].instance, "/dev/disk4#");
        assert_eq!(images.len(), 4);
        assert_eq!(disk_of(&images[0]), "/dev/disk8");
    }

    /// Taken for one without, it would open as ordinary books.
    #[test]
    fn an_image_that_does_not_say_counts_as_one_with_a_password() {
        let silent = INFO.replace("<key>image-encrypted</key>", "<key>something-else</key>");
        let images = attached_images(&plist::parse(&silent).expect("a property list"), |_| true);
        assert_eq!(images.len(), 4);
        assert!(images.iter().all(|image| image.needs_password));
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
        use super::super::super::LockedBooks;
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        use tempfile::TempDir;

        const PASSWORD: &str = "four-unrelated-words";
        const ATTACHED: &str = "<plist version=\"1.0\"><dict><key>system-entities</key><array>\
            <dict><key>dev-entry</key><string>/dev/disk8s1</string></dict>\
            <dict><key>dev-entry</key><string>/dev/disk8</string></dict>\
            </array></dict></plist>";

        /// `info` answers with what is attached, and `isencrypted` refuses one of
        /// those as macOS does.
        const AS_THE_REAL_ONES: &str = r#"case "$1" in
            info) cat info.plist; exit 0;;
            isencrypted)
                for file; do :; done
                if grep -qF "<string>$file</string>" info.plist; then
                    echo 'hdiutil: isencrypted: result: 35' >&2
                    echo 'hdiutil: isencrypted failed - Resource temporarily unavailable' >&2
                    exit 1
                fi;;
            esac"#;

        /// A tool that notes its arguments, environment and stdin in the
        /// folder, then does as `script` says.
        fn stand_in(script: &str) -> (TempDir, Hdiutil) {
            let dir = tempfile::tempdir().expect("a scratch folder");
            std::fs::write(dir.path().join("info.plist"), INFO).expect("written");
            std::fs::write(dir.path().join("attached.plist"), ATTACHED).expect("written");
            let program = write_program(&dir, "tool", script);
            let tool = Hdiutil {
                hdiutil: program.clone(),
                lsof: program,
                diskutil: None,
                is_there: |_| true,
                is_built_in: |_| true,
                is_on_a_share: |_| false,
                limits: LIMITS,
            };
            (dir, tool)
        }

        fn write_program(dir: &TempDir, name: &str, script: &str) -> PathBuf {
            let at = dir.path().display();
            let program = dir.path().join(name);
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\ncd '{at}'\n[ \"$1\" = -p ] && {{ PATH='{path}'; cat \"served-by-$2\" 2>/dev/null; exit 0; }}\necho \"$@\" >> args\necho {name} \"$1\" >> ran\nexport -p >> env\nPATH='{path}'\n\
                     {AS_THE_REAL_ONES}\n{script}\n",
                    // It is started with none, and `cat` isn't in one place
                    // everywhere.
                    path = std::env::var("PATH").unwrap_or_default(),
                ),
            )
            .expect("written");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
                .expect("made executable");
            program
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
        }

        /// The start of an encrypted image with this id.
        fn encrypted(id: u128) -> Vec<u8> {
            let mut bytes = b"encrcdsa\0\0\0\x02".to_vec();
            bytes.resize(36, 7);
            bytes.extend(id.to_be_bytes());
            bytes
        }

        const ID: u128 = 0xD768_5D27_3AA3_43AD_9ADB_23BE_5104_5755;

        #[test]
        fn the_id_is_read_without_asking_macos() {
            let dir = tempfile::tempdir().expect("a scratch folder");
            let id_of = |name: &str, bytes: &[u8]| {
                let file = dir.path().join(name);
                std::fs::write(&file, bytes).expect("written");
                id_in_header(&file)
            };
            let id = Some("D7685D27-3AA3-43AD-9ADB-23BE51045755".to_string());
            assert_eq!(id_of("a.asif", &encrypted(ID)), id);
            let bundle = dir.path().join("b.sparsebundle");
            std::fs::create_dir(&bundle).expect("a folder");
            assert_eq!(id_in_header(&bundle), None);
            std::fs::write(bundle.join("token"), encrypted(ID)).expect("written");
            assert_eq!(id_in_header(&bundle), id);

            // Never half of one, or one that is something else.
            let whole = encrypted(ID);
            assert_eq!(id_of("a.asif", &whole[..51]), None);
            assert_eq!(id_of("a.asif", &encrypted(0)), None);
            assert_eq!(id_of("a.asif", &[b"shdw", &whole[4..]].concat()), None);
            let newer = [&whole[..11], &[3], &whole[12..]].concat();
            assert_eq!(id_of("a.asif", &newer), None);
            assert_eq!(id_in_header(&dir.path().join("gone.asif")), None);
        }

        /// macOS lists the ASIF image of [`ASIF_INFO`] as attached, with its file in
        /// the scratch folder.
        fn attached_asif() -> (TempDir, Hdiutil, PathBuf) {
            let (dir, tool) = stand_in("exit 1");
            let file = canonical(dir.path()).join("Our Books.asif");
            std::fs::write(&file, encrypted(ID)).expect("written");
            let info = ASIF_INFO.replace(
                "/Users/ann/Documents/Our Books.asif",
                file.to_str().expect("a plain path"),
            );
            std::fs::write(dir.path().join("info.plist"), info).expect("written");
            (dir, tool, file)
        }

        /// The app that has it open, and then a second one.
        #[test]
        fn an_attached_image_is_joined_without_asking_about_it() {
            let (dir, tool, file) = attached_asif();
            assert_eq!(tool.identify(&file), Err(UnlockError::InUse));
            let books = LockedBooks::new(dir.path().join("state"), Arc::new(tool), "One", |_| {
                Err(std::io::Error::other("no helper in this test"))
            });
            std::fs::remove_file(dir.path().join("args")).expect("forgotten");
            let open = [books.open(&file, None), books.open(&file, None)];
            for open in open {
                let open = open.expect("joined");
                assert_eq!(
                    *open.identity(),
                    Identity {
                        id: Some("D7685D27-3AA3-43AD-9ADB-23BE51045755".into()),
                        needs_password: true,
                    }
                );
                assert_eq!(open.folders(), [PathBuf::from("/Volumes/Our Books")]);
            }
            assert_eq!(read(&dir, "args"), "info -plist\ninfo -plist\n");
        }

        #[test]
        fn a_file_renamed_while_it_is_attached_is_listed_where_it_is() {
            let (dir, tool, file) = attached_asif();
            let renamed = file.with_file_name("Renamed.asif");
            std::fs::rename(&file, &renamed).expect("renamed");
            assert_eq!(tool.unlocked().expect("listed")[0].file, file, "unseen");
            let open = format!(
                "p46476\0\nf1\0n/usr/lib/x.loctable\0\nf4\0n{}\0\n",
                renamed.display()
            );
            std::fs::write(dir.path().join("served-by-46476"), open).expect("written");
            assert_eq!(tool.unlocked().expect("listed")[0].file, renamed);
        }

        #[test]
        fn a_file_another_program_has_open_is_in_use_and_not_broken() {
            let file = tempfile::Builder::new()
                .suffix(".dmg")
                .tempfile()
                .expect("a file");
            for said in [
                "hdiutil: x failed - Resource temporarily unavailable",
                "DIHLDiskImageAttach() returned 35",
                "hdiutil: isencrypted: result: 35",
            ] {
                let (_dir, tool) = stand_in(&format!("echo '{said}' >&2; exit 1"));
                assert_eq!(tool.identify(file.path()), Err(UnlockError::InUse));
                assert_eq!(
                    tool.unlock(file.path(), Some(&password())),
                    Err(UnlockError::InUse)
                );
            }
        }

        /// [`stand_in`] with one for `diskutil` too, on a Mac where the ASIF image
        /// of [`ASIF_INFO`] is attached.
        fn stand_ins(hdiutil: &str, diskutil: &str) -> (TempDir, Hdiutil) {
            let (dir, tool) = stand_in(hdiutil);
            std::fs::write(dir.path().join("info.plist"), ASIF_INFO).expect("written");
            let program = write_program(&dir, "diskutil", diskutil);
            let tool = Hdiutil {
                diskutil: Some(Diskutil::at(program)),
                ..tool
            };
            (dir, tool)
        }

        const REFUSES_ASIF: &str = "echo 'DIHLDiskImageAttach() returned 124' >&2; exit 1";
        const ATTACHES: &str = "cat > stdin; cat attached.plist";

        /// Attach a file called `name` that starts with `bytes`, and answer with
        /// what was run for it.
        fn attach(
            (dir, tool): &(TempDir, Hdiutil),
            name: &str,
            bytes: &str,
        ) -> (Result<String, UnlockError>, String) {
            let file = dir.path().join(name);
            std::fs::write(&file, bytes).expect("written");
            let answer = tool.unlock(&file, Some(&password()));
            (answer.map(|books| books.instance), read(dir, "ran"))
        }

        const ASIF_INSTANCE: &str = "/dev/disk8#46476#diskimages2";

        #[test]
        fn an_asif_image_is_known_by_its_name_or_its_first_bytes() {
            for (name, bytes) in [("b.asif", "encrcdsa"), ("b.ASIF", ""), ("b.dmg", "shdw")] {
                assert_eq!(
                    attach(&stand_ins("exit 1", ATTACHES), name, bytes),
                    (
                        Ok(ASIF_INSTANCE.into()),
                        "diskutil image\ntool info\n".into()
                    ),
                    "{name} {bytes}"
                );
            }
        }

        #[test]
        fn an_encrypted_asif_image_under_another_name_is_found_out() {
            let found = (
                Ok(ASIF_INSTANCE.into()),
                "tool attach\ndiskutil image\ntool info\n".to_string(),
            );
            let stands = stand_ins(REFUSES_ASIF, ATTACHES);
            assert_eq!(attach(&stands, "b.dmg", "encrcdsa"), found);
            assert_eq!(read(&stands.0, "stdin"), format!("{PASSWORD}\0"));
            // A version that doesn't know what to call it.
            let unknown = "echo 'DIHLDiskImageAttach() returned 111' >&2; exit 1";
            let stands = stand_ins(unknown, ATTACHES);
            assert_eq!(attach(&stands, "b.dmg", "encrcdsa"), found);
            // But any file at all can be "not recognized".
            let stands = stand_ins(unknown, ATTACHES);
            assert_eq!(
                attach(&stands, "b.dmg", "just text"),
                (Err(UnlockError::NotRecognized), "tool attach\n".into())
            );
            // And a wrong password is one, whatever is inside.
            let wrong = stand_ins(
                "echo 'DIHLDiskImageAttach() returned 80' >&2; exit 1",
                ATTACHES,
            );
            assert_eq!(
                attach(&wrong, "b.dmg", "encrcdsa"),
                (Err(UnlockError::WrongPassword), "tool attach\n".into())
            );
        }

        #[test]
        fn a_kind_neither_program_opens_is_unsupported() {
            let not_supported = "echo 'Error: The operation couldn’t be completed. \
                                 Operation not supported' >&2; exit 1";
            let stands = stand_ins(REFUSES_ASIF, not_supported);
            assert_eq!(
                attach(&stands, "b.asif", "encrcdsa").0,
                Err(UnlockError::Unsupported)
            );
            assert_eq!(
                attach(&stands, "b.dmg", "encrcdsa").0,
                Err(UnlockError::Unsupported)
            );
            // An older kind that was renamed.
            let stands = stand_ins(ATTACHES, not_supported);
            assert_eq!(
                attach(&stands, "b.asif", "encrcdsa").0,
                Ok(ASIF_INSTANCE.into())
            );
            let (dir, tool) = stand_in(REFUSES_ASIF);
            assert_eq!(
                attach(&(dir, tool), "b.asif", "encrcdsa").0,
                Err(UnlockError::Unsupported),
                "with no diskutil"
            );
        }

        #[test]
        fn diskutil_ejects_what_it_attached_whatever_the_name() {
            let gone = "echo '<plist><dict></dict></plist>' > info.plist";
            let (dir, tool) = stand_ins("exit 1", gone);
            let books = tool.unlocked().expect("listed").remove(0);
            assert_eq!(books.instance, ASIF_INSTANCE);
            assert_eq!(books.folders, [PathBuf::from("/Volumes/Our Books")]);
            assert_eq!(tool.lock(&books), Ok(()));
            assert!(read(&dir, "args").contains("eject /Volumes/Our Books\n"));
            assert!(!read(&dir, "ran").contains("detach"));
        }

        #[test]
        fn an_asif_image_in_use_is_busy_in_any_language() {
            let (_dir, tool) = stand_ins(
                "",
                "echo 'Unmount was dissented by PID 7 (/usr/bin/perl)' >&2; exit 1",
            );
            let books = tool.unlocked().expect("listed").remove(0);
            let Err(LockError::Busy(holders)) = tool.lock(&books) else {
                panic!("it is busy")
            };
            assert_eq!(holders[0].program, "perl");

            let lsof_finds_one =
                "printf 'p61\\0R1\\0cNumbers\\0\\nf3\\0n/Volumes/Our Books/a\\0\\n'";
            let (_dir, tool) = stand_ins(lsof_finds_one, "echo 'Geht nicht' >&2; exit 1");
            assert_eq!(tool.lock(&books), Err(LockError::Busy(Vec::new())));
            assert_eq!(tool.holders(&books)[0].program, "Numbers");

            let (_dir, tool) = stand_ins("", "echo 'Geht nicht' >&2; exit 1");
            assert_eq!(
                tool.lock(&books),
                Err(LockError::Failed("Geht nicht".into()))
            );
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

        /// `hdiutil attach -mountpoint` puts it in any folder.
        #[test]
        fn books_in_an_image_elsewhere_are_known_too() {
            let (dir, tool) = stand_in("exit 1");
            let at = canonical(dir.path()).join("vault");
            let info = INFO.replace("/Volumes/Our Books<", &format!("{}<", at.display()));
            std::fs::write(dir.path().join("info.plist"), info).expect("written");
            let journal = at.join("Books/main.journal");
            let on_its_own_disk = Hdiutil {
                is_built_in: |_| false,
                ..tool
            };
            let found = on_its_own_disk.holding(&journal).expect("asked");
            let file = found.map(|books| books.file);
            assert_eq!(file, Some("/Users/ann/Documents/Tom & Ann.dmg".into()));
        }

        /// Whether `/Volumes/USB stick/main.journal` counts as in no image, when
        /// `hdiutil` fails and `diskutil` answers `about`.
        fn is_ruled_out(about: &str) -> bool {
            let (dir, tool) = stand_in("");
            std::fs::remove_file(dir.path().join("info.plist")).expect("removed");
            let program = write_program(&dir, "diskutil", "");
            let script = format!("#!/bin/sh\necho \"$@\" > asked-about\n{about}\n");
            let script = script.replace(
                "asked-about",
                &dir.path().join("asked").display().to_string(),
            );
            std::fs::write(&program, script).expect("written");
            let tool = Hdiutil {
                diskutil: Some(Diskutil::at(program)),
                ..tool
            };
            let found = tool.holding(Path::new("/Volumes/USB stick/main.journal"));
            // Nothing is at that folder here, so what holds it is asked about.
            assert!(read(&dir, "asked").starts_with("info -plist /"));
            assert!(matches!(found, Ok(None) | Err(_)));
            found.is_ok()
        }

        #[test]
        fn a_drive_opens_when_the_images_cannot_be_listed() {
            let bus = |bus: &str| {
                format!(
                    "echo '<plist><dict><key>BusProtocol</key><string>{bus}</string></dict></plist>'"
                )
            };
            assert!(is_ruled_out(&bus("USB")));
            for unclear in [
                &bus("Disk Image"),
                &bus("Something New"),
                "exit 1",
                "echo hm",
            ] {
                assert!(!is_ruled_out(unclear), "{unclear}");
            }
        }

        #[test]
        fn books_on_a_share_or_without_the_program_are_in_no_image() {
            let journal = Path::new("/Volumes/Our Books/Books/main.journal");
            let (dir, tool) = stand_in("");
            let on_a_share = Hdiutil {
                is_on_a_share: |_| true,
                ..tool.clone()
            };
            assert_eq!(on_a_share.holding(journal), Ok(None));
            assert_eq!(read(&dir, "ran"), "");
            let without_it = Hdiutil {
                hdiutil: dir.path().join("no-such-program"),
                ..tool.clone()
            };
            assert_eq!(without_it.holding(journal), Ok(None));
            std::fs::remove_file(dir.path().join("info.plist")).expect("removed");
            assert!(tool.holding(journal).is_err(), "it is there, and failed");
        }

        /// Elsewhere `/dev` may be part of another file system.
        #[cfg(target_os = "macos")]
        #[test]
        fn the_folder_a_disk_is_at_is_found() {
            assert_eq!(mounted_at(Path::new("/dev/null")), Some(Path::new("/dev")));
            assert_eq!(
                mounted_at(Path::new("/dev/no/such")),
                Some(Path::new("/dev"))
            );
            assert!(!is_on_a_share(Path::new("/dev/null")));
            assert!(!is_on_a_share(&std::env::temp_dir()));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn the_macs_own_disk_is_told_from_others() {
            assert!(is_on_the_macs_own_disk(Path::new("/")));
            assert!(is_on_the_macs_own_disk(Path::new("/no-such-folder/a/b")));
            // Always a file system of its own.
            assert!(!is_on_the_macs_own_disk(Path::new("/dev/null")));
        }

        /// Whether `/Volumes/<folder>/main.journal` opens, with `tool`.
        fn opens(dir: &TempDir, tool: Hdiutil, folder: &str) -> bool {
            let dirs = crate::AppDirs::under(dir.path().join("app"));
            let books = LockedBooks::new(
                dir.path().join("state"),
                Arc::new(tool),
                "Ledgeline",
                |_| Err(std::io::Error::other("no helper")),
            );
            let journal = Path::new(VOLUMES).join(folder).join("main.journal");
            super::super::super::ProtectedBooks::new(Some(books), &dirs)
                .open_journal(&journal, |_| Ok::<_, String>(()))
                .is_ok()
        }

        /// It was deleted, or is on a share that dropped, or never was one: a disk
        /// made of memory. None of the files in the list are there.
        #[test]
        fn books_with_no_password_open_when_their_file_cannot_be_found() {
            let (dir, tool) = stand_in("");
            assert!(opens(&dir, tool.clone(), "Our Books 1"));
            assert!(!opens(&dir, tool, "Our Books"), "it has a password");
        }

        /// The names of open files, and what is attached, are never on the Mac's
        /// own disk. And a full one stops nobody from asking.
        #[test]
        fn answers_are_kept_in_memory() {
            let (dir, tool) = stand_in("");
            let script = std::fs::read_to_string(&tool.hdiutil).expect("read");
            let script = script.replace(
                "[ \"$1\" = -p ]",
                "[ -p /dev/fd/1 ] && [ -p /dev/fd/2 ] || echo \"$1\" >> not-piped\n[ \"$1\" = -p ]",
            );
            std::fs::write(&tool.hdiutil, script).expect("written");
            let file = dir.path().join("b.dmg");
            std::fs::write(&file, "").expect("written");
            let books = tool.unlocked().expect("listed").remove(0);
            let gone = Unlocked {
                instance: "/dev/disk8#9".into(),
                ..books.clone()
            };
            let _ = (tool.identify(&file), tool.lock(&gone), tool.holders(&books));
            let ran = read(&dir, "ran");
            for what in ["info", "isencrypted", "detach", "-w"] {
                assert!(ran.contains(&format!("tool {what}\n")), "{what}: {ran}");
            }
            assert_eq!(read(&dir, "not-piped"), "");
        }

        /// It has ended, but a program it started still has its output.
        #[test]
        fn an_answer_is_complete_when_the_program_has_ended() {
            let (_dir, tool) = stand_in("");
            let script = std::fs::read_to_string(&tool.hdiutil).expect("read");
            let script = script.replace("info) ", "info) sleep 20 & ");
            std::fs::write(&tool.hdiutil, script).expect("written");
            let began = Instant::now();
            assert_eq!(tool.unlocked().map(|images| images.len()), Ok(4));
            assert!(began.elapsed() < Duration::from_secs(9));
        }

        /// The programs never answer, and what they started goes on.
        #[test]
        fn a_program_that_is_stuck_is_given_up_on() {
            let (dir, mut tool) = stand_in("");
            let path = std::env::var("PATH").unwrap_or_default();
            let stuck = format!("#!/bin/sh\nPATH='{path}'\nsleep 60\n");
            std::fs::write(&tool.hdiutil, stuck).expect("written");
            let soon = Duration::from_millis(200);
            tool.limits = Limits {
                answer: soon,
                attach: soon,
                detach: soon,
            };
            let books = info().remove(0);
            let took_too_long = "macOS took too long to answer".to_string();
            let file = dir.path().join("b.dmg");
            std::fs::write(&file, "encrcdsa").expect("written");

            let began = Instant::now();
            assert_eq!(tool.unlocked(), Err(ToolError(took_too_long.clone())));
            let failed = Err(UnlockError::Failed(took_too_long.clone()));
            assert_eq!(tool.identify(&file), failed);
            assert_eq!(
                tool.unlock(&file, Some(&password())).map(|_| ()),
                Err(UnlockError::Failed(took_too_long.clone()))
            );
            assert_eq!(tool.lock(&books), Err(LockError::Failed(took_too_long)));
            assert_eq!(tool.holders(&books), Vec::new());
            assert_eq!(tool.moved_to(&books), None);
            assert!(began.elapsed() < Duration::from_secs(20));
        }
    }
}
