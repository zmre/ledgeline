//! Where new books go when that is in a protected file: the file itself, unlocked
//! for them, or a folder in one that is unlocked already.
//!
//! None of it touches the books that are open or what the unlock page asks. The
//! user may still change their mind.

use super::{
    Arc, OpenBooks, Outcome, Password, Path, PathBuf, ProtectedBooks, Question, StateName, Status,
    UnlockError, canonical, cloud, fetch, folder_of, in_full, is_protected_file, lock, name_of,
    not_enough_room,
};

/// A place for new books in a protected file, which stays unlocked while this is
/// held. Dropping the last of its clones locks the file again, if an app of ours
/// unlocked it and none has it open.
#[derive(Debug, Clone)]
pub struct PlaceForNew {
    books: Arc<OpenBooks>,
    folder: PathBuf,
}

impl PlaceForNew {
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// What the user calls the protected file.
    #[must_use]
    pub fn name(&self) -> String {
        name_of(self.books.file())
    }

    /// Whether the file has a password. One of the right kind may have none.
    #[must_use]
    pub fn has_password(&self) -> bool {
        self.books.identity().needs_password
    }

    /// Whether this is all of the file, not a folder in it.
    #[must_use]
    pub fn is_top(&self) -> bool {
        self.books.folders().contains(&self.folder)
    }

    /// Whether `bytes` can be saved here now. Ask before saving anything.
    ///
    /// # Errors
    /// Why not, for the user.
    pub fn check(&self, bytes: u64) -> Result<(), String> {
        if !self.folder.is_dir() {
            return Err(format!(
                "{} was locked in the meantime, so nothing was saved. Please choose it again.",
                self.name()
            ));
        }
        if !self.books.writable() {
            return Err(
                "This protected file is read-only, so nothing can be saved in it. Choose another \
                 place for the new books."
                    .into(),
            );
        }
        let top = folder_of(self.books.folders(), &self.folder);
        match self.books.room(top) {
            Some(left) if bytes > left => Err(not_enough_room(bytes, left)),
            _ => Ok(()),
        }
    }
}

/// A protected file that was chosen for new books and isn't unlocked yet.
#[derive(Debug, Clone)]
pub struct StillLocked {
    file: PathBuf,
    question: Question,
}

/// Why there is no [`PlaceForNew`] yet.
#[derive(Debug)]
pub enum NoPlace {
    /// The user has something to answer first:
    /// [`ProtectedBooks::status_for_new`] says what.
    StillLocked(StillLocked),
    /// For the user.
    Refused(String),
}

/// Why a file wasn't unlocked: for the page, and as it was.
type NotUnlocked = (Outcome, UnlockError);

impl ProtectedBooks {
    /// `chosen` as the place for new books: a protected file, unlocked if that takes
    /// no password, or a folder in one. `None` for an ordinary folder.
    ///
    /// # Errors
    /// See [`NoPlace`].
    pub fn place_for_new(&self, chosen: &Path) -> Result<Option<PlaceForNew>, NoPlace> {
        let _work = lock(&self.inner.work);
        if self.inner.locked.is_none() {
            return Ok(None);
        }
        let chosen = canonical(chosen);
        if !is_protected_file(&chosen) {
            let held = self.hold(&chosen).map_err(NoPlace::Refused)?;
            return Ok(held.map(|held| PlaceForNew {
                books: held.books,
                folder: chosen,
            }));
        }
        self.unlock_as_a_place(&chosen, None)
            .map(Some)
            .map_err(
                |(outcome, error)| match (Question::about(&chosen, &error), outcome) {
                    (Some(question), _) => NoPlace::StillLocked(StillLocked {
                        file: chosen,
                        question,
                    }),
                    (None, Outcome::Failed { message, detail }) => {
                        NoPlace::Refused(in_full(message, detail))
                    }
                    _ => NoPlace::Refused("This file isn't there any more.".into()),
                },
            )
    }

    /// Unlock `asked` with a password, or try again without one.
    ///
    /// # Errors
    /// Why not, and what to ask next.
    pub fn unlock_for_new(
        &self,
        asked: &StillLocked,
        password: Option<&Password>,
    ) -> Result<PlaceForNew, (Outcome, StillLocked)> {
        let _work = lock(&self.inner.work);
        self.unlock_as_a_place(&asked.file, password)
            .map_err(|(outcome, error)| {
                let mut asked = asked.clone();
                if let Some(question) = Question::after(Some(&asked.question), &asked.file, &error)
                {
                    asked.question = question;
                }
                (outcome, asked)
            })
    }

    /// What the page shows about `asked`. Runs a program, as [`Self::status`] does.
    #[must_use]
    pub fn status_for_new(&self, asked: &StillLocked) -> Status {
        let status = asked.question.status(Status::default());
        let locked = self.inner.locked.as_ref();
        Status {
            open_elsewhere: matches!(status.state, StateName::Locked | StateName::InUse)
                && locked.is_some_and(|locked| locked.is_unlocked(&asked.file)),
            ..status
        }
    }

    fn unlock_as_a_place(
        &self,
        file: &Path,
        password: Option<&Password>,
    ) -> Result<PlaceForNew, NotUnlocked> {
        let ours = lock(&self.inner.state)
            .open
            .as_ref()
            .filter(|open| open.books.file() == file)
            .map(|open| Arc::clone(&open.books));
        let books = match (ours, &self.inner.locked) {
            // Not opened twice: this app would seem to be another one that has it
            // open.
            (Some(books), _) => books,
            (None, None) => return Err((Outcome::Unsupported, UnlockError::Unsupported)),
            (None, Some(_)) if cloud::is_only_in_the_cloud(file) => {
                fetch(file);
                return Err((Outcome::Downloading, UnlockError::NeedsPassword));
            }
            (None, Some(locked)) => locked
                .open(file, password)
                .map(Arc::new)
                .map_err(|error| (outcome_of(&error), error))?,
        };
        match books.folders().first().cloned() {
            Some(folder) => Ok(PlaceForNew { books, folder }),
            None => Err((
                outcome_of(&UnlockError::NotRecognized),
                UnlockError::NotRecognized,
            )),
        }
    }
}

fn outcome_of(error: &UnlockError) -> Outcome {
    match error {
        // Not that there are none in it, which is what is wanted here.
        UnlockError::NotRecognized => Outcome::failed("Books can't be kept in this file."),
        error => error.clone().into(),
    }
}
