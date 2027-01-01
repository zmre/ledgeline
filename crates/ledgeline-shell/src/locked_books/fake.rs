//! Made-up protected books, for tests and the browser tests.
//!
//! The whole world is one folder:
//!
//! | In it | |
//! | --- | --- |
//! | `Our Books.dmg` | a protected file: lines of `key = value`, see [`Facts`] |
//! | `.locked/Our Books/<folder>/…` | what is in it, while it is locked |
//! | `Volumes/<folder>/…` | the same, moved here, while it is unlocked |
//! | `.unlocked/Our Books` | which unlocking this is |
//! | `locked-books/…` | what the apps keep track of: see `session.rs` |
//!
//! So a journal in it is truly out of reach while it is locked, and every
//! process sees the same. Removing a folder from `Volumes` by hand is a disk
//! that was pulled out. A file renamed while it is unlocked is listed under its
//! new name, as the real one is. A file called `.broken` is a tool that fails.

use std::path::{Path, PathBuf};

use ledgeline_core::pinned::{FileIdentity, rename_replacing};

use super::{
    FAKE_ENV, Holder, Identity, LockError, Password, Process, ToolError, UnlockError, Unlocked,
    Unlocker, canonical, has_protected_name,
};

/// Where in the world a process on macOS notes where it was when the system stopped
/// it: see `stopped.rs`. Empty while none was.
pub(super) const STOPPED: &str = "stopped.txt";

/// Between which unlocking a note is about, and of which file.
const OF: &str = " of ";

/// What a made-up protected file says about itself.
#[derive(Debug, Default)]
struct Facts {
    /// `password = …`: none, and it opens without.
    password: Option<String>,
    /// `id = …`
    id: Option<String>,
    /// `read-only = yes`
    read_only: bool,
    /// `busy = Microsoft Excel|march.xlsx`: it can't be locked. A third part is the
    /// number of the process.
    busy: Option<(String, String, Option<u32>)>,
    /// `unsupported = yes`: of a kind that can't be opened here. With a password,
    /// that only shows once it is given.
    unsupported: bool,
    /// `in-use = yes`: another program has it open, so it can't be unlocked.
    in_use: bool,
    /// `left = 8000000`: the bytes that still fit.
    left: Option<u64>,
}

/// An [`Unlocker`] over a folder of made-up files.
#[derive(Debug, Clone)]
pub struct FakeUnlocker {
    world: PathBuf,
}

impl FakeUnlocker {
    #[must_use]
    pub fn new(world: &Path) -> Self {
        Self {
            world: canonical(world),
        }
    }

    /// The world the environment names, if it does.
    pub(super) fn world_from_env() -> Option<PathBuf> {
        std::env::var_os(FAKE_ENV)
            .filter(|world| !world.is_empty())
            .map(PathBuf::from)
    }

    /// The one the environment asks for. This process then also notes where it is
    /// stopped, if it is: see `stopped.rs`.
    pub(super) fn from_env() -> Option<Self> {
        let fake = Self::new(&Self::world_from_env()?);
        #[cfg(target_os = "macos")]
        super::stopped::note_stops(&fake.world);
        Some(fake)
    }

    fn facts(file: &Path) -> Result<Facts, UnlockError> {
        let text = std::fs::read_to_string(file).map_err(|_| UnlockError::Missing)?;
        Ok(text.lines().filter_map(|line| line.split_once('=')).fold(
            Facts::default(),
            |mut facts, (key, value)| {
                let value = value.trim();
                match key.trim() {
                    "password" => facts.password = Some(value.to_string()),
                    "id" => facts.id = Some(value.to_string()),
                    "read-only" => facts.read_only = value == "yes",
                    "unsupported" => facts.unsupported = value == "yes",
                    "in-use" => facts.in_use = value == "yes",
                    "busy" => {
                        let mut parts = value.split('|').map(ToString::to_string);
                        facts.busy = parts.next().zip(parts.next()).map(|(program, file)| {
                            let process = parts.next().and_then(|id| id.parse().ok());
                            (program, file, process)
                        });
                    }
                    "left" => facts.left = value.parse().ok(),
                    _ => {}
                }
                facts
            },
        ))
    }

    fn stem(file: &Path) -> String {
        file.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    /// Which file `file` is, whatever its name. Not known on Windows.
    fn which(file: &Path) -> Option<String> {
        let (device, inode) = FileIdentity::of(&std::fs::metadata(file).ok()?)?.to_raw();
        Some(format!("{device}:{inode}"))
    }

    /// Where the unlocking of `file` there is now is noted, and what that says:
    /// under the name it had then.
    fn note(&self, file: &Path) -> Option<(PathBuf, String)> {
        let which = Self::which(file);
        let read = |at: PathBuf| std::fs::read_to_string(&at).ok().map(|text| (at, text));
        let of = |text: &str| Some(text.lines().next()?.split_once(OF)?.1.to_string());
        let notes = self.world.join(".unlocked");
        read(notes.join(Self::stem(file)))
            .filter(|(_, text)| of(text).is_none_or(|other| Some(other) == which))
            .or_else(|| {
                std::fs::read_dir(&notes)
                    .ok()?
                    .flatten()
                    .filter_map(|entry| read(entry.path()))
                    .find(|(_, text)| which.is_some() && of(text) == which)
            })
    }

    /// `file` as it is unlocked now. Which folders are its own is in the note.
    fn listed(&self, file: &Path) -> Option<Unlocked> {
        let (_, note) = self.note(file)?;
        let mut lines = note.lines();
        let instance = lines.next()?.to_string();
        Some(Unlocked {
            file: file.to_path_buf(),
            instance,
            folders: lines
                .map(|name| self.world.join("Volumes").join(name))
                .filter(|folder| folder.is_dir())
                .collect(),
            writable: Self::facts(file).is_ok_and(|facts| !facts.read_only),
            needs_password: Self::facts(file).is_ok_and(|facts| facts.password.is_some()),
        })
    }

    fn files(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.world)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| has_protected_name(path))
            .collect()
    }

    /// Move each folder in `from` to `to`, and answer their names.
    fn move_all(from: &Path, to: &Path) -> std::io::Result<Vec<String>> {
        std::fs::create_dir_all(to)?;
        std::fs::read_dir(from)?
            .map(|entry| {
                let entry = entry?;
                rename_replacing(&entry.path(), &to.join(entry.file_name()))?;
                Ok(entry.file_name().to_string_lossy().into_owned())
            })
            .collect()
    }

    /// Unlock `file`, whatever it says about itself.
    pub(super) fn open(&self, file: &Path) -> Result<Unlocked, UnlockError> {
        let failed = |error: std::io::Error| UnlockError::Failed(error.to_string());
        let stem = Self::stem(file);
        let notes = self.world.join(".unlocked");
        std::fs::create_dir_all(&notes).map_err(failed)?;
        let mut names = Self::move_all(
            &self.world.join(".locked").join(&stem),
            &self.world.join("Volumes"),
        )
        .map_err(failed)?;
        names.sort();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let which = Self::which(file).map_or_else(String::new, |which| format!("{OF}{which}"));
        std::fs::write(
            notes.join(&stem),
            format!("{now}{which}\n{}", names.join("\n")),
        )
        .map_err(failed)?;
        self.listed(file).ok_or(UnlockError::Missing)
    }
}

impl Unlocker for FakeUnlocker {
    fn identify(&self, file: &Path) -> Result<Identity, UnlockError> {
        let facts = Self::facts(file)?;
        // As `hdiutil isencrypted`: macOS keeps a file it has open to itself.
        if facts.in_use || self.listed(file).is_some() {
            return Err(UnlockError::InUse);
        }
        Ok(Identity {
            needs_password: facts.password.is_some(),
            id: facts.id,
        })
    }

    fn id_in(&self, file: &Path) -> Option<String> {
        Self::facts(file).ok()?.id
    }

    fn unlocked(&self) -> Result<Vec<Unlocked>, ToolError> {
        if self.world.join(".broken").exists() {
            return Err(ToolError("the made-up tool is broken".into()));
        }
        Ok(self
            .files()
            .iter()
            .filter_map(|file| self.listed(file))
            .collect())
    }

    fn unlock(&self, file: &Path, password: Option<&Password>) -> Result<Unlocked, UnlockError> {
        if let Some(books) = self.listed(file) {
            return Ok(books);
        }
        let facts = Self::facts(file)?;
        if facts.in_use {
            return Err(UnlockError::InUse);
        }
        if facts.password.is_some() && facts.password.as_deref() != password.map(Password::expose) {
            return Err(UnlockError::WrongPassword);
        }
        if facts.unsupported {
            return Err(UnlockError::Unsupported);
        }
        self.open(file)
    }

    fn lock(&self, books: &Unlocked) -> Result<(), LockError> {
        if Self::facts(&books.file).is_ok_and(|facts| facts.busy.is_some()) {
            return Err(LockError::Busy(Vec::new()));
        }
        let failed = |error: std::io::Error| LockError::Failed(error.to_string());
        let (note, _) = self
            .note(&books.file)
            .ok_or_else(|| LockError::Failed("it isn't unlocked".into()))?;
        let inside = self.world.join(".locked").join(Self::stem(&books.file));
        std::fs::create_dir_all(&inside).map_err(failed)?;
        for folder in &books.folders {
            if let Some(name) = folder.file_name() {
                rename_replacing(folder, &inside.join(name)).map_err(failed)?;
            }
        }
        std::fs::remove_file(note).map_err(failed)
    }

    fn holders(&self, books: &Unlocked) -> Vec<Holder> {
        Self::facts(&books.file)
            .ok()
            .and_then(|facts| facts.busy)
            .map(|(program, file, process)| Holder {
                program,
                paths: books.folders.iter().map(|at| at.join(&file)).collect(),
                process: process.map(|id| Process {
                    id,
                    parent: std::process::id(),
                }),
            })
            .into_iter()
            .collect()
    }

    fn room(&self, folder: &Path) -> Option<u64> {
        self.unlocked()
            .ok()?
            .iter()
            .find(|books| books.folders.iter().any(|mine| mine == folder))
            .and_then(|books| Self::facts(&books.file).ok()?.left)
            .or_else(|| super::space::room(folder))
    }
}
