//! `locked-books.toml`: which protected books this computer has opened, and
//! which journal in each is the main one. Never a password.
//!
//! # Knowing a file again
//!
//! A file with a password carries an id, which goes where the file goes. A copy
//! has the same id, so an entry is looked for by id and place first, then by id
//! alone: a copy starts from the original's answer, and keeps its own once it
//! is asked again.
//!
//! A file without a password carries nothing. Its place on the disk is its path,
//! so moving or renaming it forgets the answer, and a copy is a new file. All
//! that costs is being asked once more, and only when no journal in it is
//! clearly the main one. (Its inode would survive a rename, but a disk's number
//! can change from one start of the computer to the next, and another file could
//! then get this one's answer.)

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const HEADER: &str = "# Password-protected books this computer has opened. No passwords here.\n\n";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Remembered {
    #[serde(default)]
    books: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// What the file says it is. Missing for a file without a password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// Where it was last time.
    image: PathBuf,
    /// The folder of it the main journal is in, when it holds several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    /// The main journal, below that folder.
    main: String,
}

/// The main journal of a protected file: its name inside the file, which is
/// the same wherever the file appears next time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MainJournal {
    pub folder: Option<String>,
    pub path: String,
}

fn read(store: &Path) -> Remembered {
    std::fs::read_to_string(store)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn place_of(entries: &[Entry], file: &Path, id: Option<&str>) -> Option<usize> {
    let same = |entry: &Entry| entry.id.as_deref() == id;
    let here = |entry: &Entry| entry.image == file;
    entries
        .iter()
        .position(|entry| same(entry) && here(entry))
        .or_else(|| id.and_then(|_| entries.iter().position(same)))
}

/// The answer given for `file` last time.
pub(super) fn main_of(store: &Path, file: &Path, id: Option<&str>) -> Option<MainJournal> {
    let remembered = read(store);
    place_of(&remembered.books, file, id).map(|at| MainJournal {
        folder: remembered.books[at].folder.clone(),
        path: remembered.books[at].main.clone(),
    })
}

/// The id the file at `file` had last time.
pub(super) fn id_at(store: &Path, file: &Path) -> Option<String> {
    read(store)
        .books
        .into_iter()
        .find(|entry| entry.image == file)
        .and_then(|entry| entry.id)
}

/// Remember `main` for `file`. `id` is `None` for a file without a password, and
/// for no other. Failing costs a question next time, so it is
/// only logged.
pub(super) fn remember(store: &Path, file: &Path, id: Option<&str>, main: &MainJournal) {
    let mut remembered = read(store);
    let entry = Entry {
        id: id.map(ToString::to_string),
        image: file.to_path_buf(),
        folder: main.folder.clone(),
        main: main.path.clone(),
    };
    // A copy that is somewhere else while the original is still there is a
    // second entry; a file that moved keeps its own.
    let at = place_of(&remembered.books, file, id)
        .filter(|at| remembered.books[*at].image == file || !remembered.books[*at].image.exists());
    match at {
        Some(at) if remembered.books[at] == entry => return,
        Some(at) => remembered.books[at] = entry,
        None => {
            // Another file was here before.
            remembered.books.retain(|old| old.image != file);
            remembered.books.push(entry);
        }
    }
    let written = toml::to_string(&remembered)
        .map_err(std::io::Error::other)
        .and_then(|text| {
            if let Some(folder) = store.parent() {
                std::fs::create_dir_all(folder)?;
            }
            ledgeline_core::edit::atomic_write(store, format!("{HEADER}{text}").as_bytes())
        });
    if let Err(error) = written {
        eprintln!("{}: not saved: {error}", store.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main(path: &str) -> MainJournal {
        MainJournal {
            folder: None,
            path: path.into(),
        }
    }

    struct Computer {
        dir: tempfile::TempDir,
    }

    impl Computer {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().expect("a scratch folder"),
            }
        }

        fn store(&self) -> PathBuf {
            self.dir.path().join("config/locked-books.toml")
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.dir.path().join(name);
            std::fs::write(&path, "").expect("a file");
            path
        }
    }

    #[test]
    fn a_moved_file_with_an_id_is_known_again() {
        let mac = Computer::new();
        let (old, new) = (mac.file("a.dmg"), mac.dir.path().join("b.dmg"));
        remember(&mac.store(), &old, Some("61A9"), &main("Books/x.journal"));
        std::fs::rename(&old, &new).expect("moved");
        assert_eq!(
            main_of(&mac.store(), &new, Some("61A9")),
            Some(main("Books/x.journal"))
        );
        remember(&mac.store(), &new, Some("61A9"), &main("Books/x.journal"));
        assert_eq!(read(&mac.store()).books.len(), 1);
    }

    #[test]
    fn a_copy_starts_from_the_originals_answer_and_then_has_its_own() {
        let mac = Computer::new();
        let (one, copy) = (mac.file("a.dmg"), mac.file("copy.dmg"));
        remember(&mac.store(), &one, Some("61A9"), &main("x.journal"));
        assert_eq!(
            main_of(&mac.store(), &copy, Some("61A9")),
            Some(main("x.journal"))
        );
        remember(&mac.store(), &copy, Some("61A9"), &main("y.journal"));
        assert_eq!(
            main_of(&mac.store(), &one, Some("61A9")),
            Some(main("x.journal"))
        );
        assert_eq!(
            main_of(&mac.store(), &copy, Some("61A9")),
            Some(main("y.journal"))
        );
    }

    #[test]
    fn the_id_a_file_had_is_known_by_its_place() {
        let mac = Computer::new();
        let (one, plain) = (mac.file("a.dmg"), mac.file("plain.dmg"));
        remember(&mac.store(), &one, Some("61A9"), &main("x.journal"));
        remember(&mac.store(), &plain, None, &main("x.journal"));
        assert_eq!(id_at(&mac.store(), &one).as_deref(), Some("61A9"));
        assert_eq!(id_at(&mac.store(), &plain), None);
        assert_eq!(id_at(&mac.store(), Path::new("/x/other.dmg")), None);
    }

    #[test]
    fn a_file_without_an_id_goes_by_its_place() {
        let mac = Computer::new();
        let (one, copy) = (mac.file("a.dmg"), mac.file("copy.dmg"));
        remember(&mac.store(), &one, None, &main("x.journal"));
        assert_eq!(main_of(&mac.store(), &one, None), Some(main("x.journal")));
        assert_eq!(main_of(&mac.store(), &copy, None), None);
        // One with an id that took its place is not it.
        assert_eq!(main_of(&mac.store(), &one, Some("61A9")), None);
        remember(&mac.store(), &one, Some("61A9"), &main("y.journal"));
        assert_eq!(read(&mac.store()).books.len(), 1);
    }

    #[test]
    fn the_file_reads_as_it_is_described() {
        let mac = Computer::new();
        let file = mac.file("Our Books.dmg");
        let answer = MainJournal {
            folder: Some("Our Books".into()),
            path: "Books/main.journal".into(),
        };
        remember(&mac.store(), &file, Some("61A9"), &answer);
        let text = std::fs::read_to_string(mac.store()).expect("written");
        assert!(text.starts_with(HEADER), "{text}");
        assert!(text.contains("[[books]]\nid = \"61A9\"\n"), "{text}");
        assert!(text.contains("main = \"Books/main.journal\""), "{text}");
        assert_eq!(main_of(&mac.store(), &file, Some("61A9")), Some(answer));
        // Something unreadable is no answer, and is replaced.
        std::fs::write(mac.store(), "[[books").expect("broken");
        assert_eq!(main_of(&mac.store(), &file, Some("61A9")), None);
    }
}
