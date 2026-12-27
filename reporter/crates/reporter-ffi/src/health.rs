//! Apple Health for the app: `reporter_core::health` over the granted folder.
//!
//! No server and no runtime, so that a wake-up in the background can write a
//! day's figures in a moment. Every call does its work on a thread of its own
//! that fails fast on files that aren't downloaded; call it off the main
//! thread.

use std::collections::HashMap;
use std::sync::Arc;

use ledgeline_ffi::{FileCoordinator, MobileError, iopolicy};
use ledgeline_reporter::mobile::health as core;

use crate::{journal_path, open_folder};

/// Units for distance and temperature. Fixed at setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum HealthUnits {
    /// Kilometres, Celsius.
    Metric,
    /// Miles, Fahrenheit.
    Us,
}

impl From<HealthUnits> for core::Units {
    fn from(units: HealthUnits) -> Self {
        match units {
            HealthUnits::Metric => Self::Metric,
            HealthUnits::Us => Self::Us,
        }
    }
}

impl From<core::Units> for HealthUnits {
    fn from(units: core::Units) -> Self {
        match units {
            core::Units::Metric => Self::Metric,
            core::Units::Us => Self::Us,
        }
    }
}

/// How the rows get into the books.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum HealthFeed {
    /// The books include the CSV: today counts.
    Include,
    /// Ledgeline's sync imports it. Hand over only days that have settled.
    Import,
}

impl From<HealthFeed> for core::Feed {
    fn from(feed: HealthFeed) -> Self {
        match feed {
            HealthFeed::Include => Self::Include,
            HealthFeed::Import => Self::Import,
        }
    }
}

impl From<core::Feed> for HealthFeed {
    fn from(feed: core::Feed) -> Self {
        match feed {
            core::Feed::Include => Self::Include,
            core::Feed::Import => Self::Import,
        }
    }
}

/// One choice in setup.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HealthDataType {
    pub id: String,
    pub title: String,
    /// The heading it is listed under.
    pub group: String,
    /// Ticked when setup opens.
    pub suggested: bool,
}

/// What the user chose. See `reporter_core::health::Setup`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HealthSetup {
    pub folder: String,
    pub journal: String,
    pub data: Vec<String>,
    pub units: HealthUnits,
    pub start: String,
    pub steps_goal: Option<u32>,
    pub exercise_goal: Option<u32>,
    pub writer: String,
    pub feed: HealthFeed,
}

/// What setup would write.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HealthPlan {
    /// The files it creates, `YEAR` standing for each year.
    pub creates: Vec<String>,
    /// The line it adds to the journal.
    pub include: String,
    /// What Ledgeline's sync will watch, when it imports.
    pub source: Option<String>,
}

/// What the books say about Health.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HealthSettings {
    pub folder: String,
    pub journal: String,
    pub data: Vec<String>,
    pub units: HealthUnits,
    pub start: String,
    /// The one device that writes.
    pub writer: String,
    pub feed: HealthFeed,
}

impl From<core::Settings> for HealthSettings {
    fn from(settings: core::Settings) -> Self {
        Self {
            folder: settings.folder,
            journal: settings.journal,
            data: settings.data.into_iter().map(str::to_string).collect(),
            units: settings.units.into(),
            start: settings.start,
            writer: settings.writer,
            feed: settings.feed.into(),
        }
    }
}

/// One figure of one day.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HealthRow {
    pub metric: String,
    pub day: String,
    /// A workout's start, `YYYY-MM-DDTHH:MM:SS`.
    pub start: Option<String>,
    pub value: f64,
    pub note: String,
}

/// All there is of one choice over some days.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HealthPart {
    pub data: String,
    pub from: String,
    pub through: String,
    pub rows: Vec<HealthRow>,
}

impl From<HealthPart> for core::Part {
    fn from(part: HealthPart) -> Self {
        Self {
            data: part.data,
            from: part.from,
            through: part.through,
            rows: part
                .rows
                .into_iter()
                .map(|row| core::Row {
                    metric: row.metric,
                    day: row.day,
                    start: row.start,
                    value: row.value,
                    note: row.note,
                })
                .collect(),
        }
    }
}

/// Why nothing was done, in words, and the two cases the app acts on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Error))]
pub enum HealthError {
    /// Another device writes to these books.
    #[error("{writer} writes Health data to these books")]
    OtherDevice { writer: String },
    /// Files still in the cloud; their download was asked for. Try again.
    #[error("not downloaded yet: {}", paths.join(", "))]
    NotDownloaded { paths: Vec<String> },
    /// The books have no `[health]` (any more).
    #[error("Apple Health isn't set up in these books")]
    NotSetUp,
    /// Health returned no data at all: perhaps access was refused.
    #[error("Health returned nothing to write")]
    Nothing,
    #[error("{message}")]
    Failed { message: String },
}

impl From<core::HealthError> for HealthError {
    fn from(error: core::HealthError) -> Self {
        match error {
            core::HealthError::OtherDevice(writer) => Self::OtherDevice { writer },
            core::HealthError::NotDownloaded(paths) => Self::NotDownloaded { paths },
            core::HealthError::NotSetUp => Self::NotSetUp,
            core::HealthError::Nothing => Self::Nothing,
            other => Self::Failed {
                message: other.to_string(),
            },
        }
    }
}

/// Every choice, in setup's order.
#[cfg_attr(target_vendor = "apple", uniffi::export)]
#[must_use]
pub fn health_data_types() -> Vec<HealthDataType> {
    core::DATA
        .iter()
        .map(|data| HealthDataType {
            id: data.id.to_string(),
            title: data.title.to_string(),
            group: data.group.to_string(),
            suggested: data.suggested,
        })
        .collect()
}

/// The Health side of one set of books.
#[derive(Debug)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Object))]
pub struct HealthBooks {
    books: core::HealthBooks,
}

impl HealthBooks {
    /// `work` on a thread that fails fast on files that aren't downloaded.
    fn work<T: Send>(
        &self,
        work: impl FnOnce(&core::HealthBooks) -> Result<T, core::HealthError> + Send,
    ) -> Result<T, HealthError> {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    iopolicy::apply_to_current_thread();
                    work(&self.books)
                })
                .join()
        })
        .map_err(|_| HealthError::Failed {
            message: "Something went wrong in the app.".to_string(),
        })?
        .map_err(HealthError::from)
    }
}

#[cfg_attr(target_vendor = "apple", uniffi::export)]
impl HealthBooks {
    /// The books at `root_path`; the arguments are [`crate::ReporterApp::open`]'s.
    ///
    /// # Errors
    /// [`MobileError::Open`] when the folder can't be used.
    #[cfg_attr(target_vendor = "apple", uniffi::constructor)]
    pub fn open(
        root_path: String,
        main_file: String,
        coordinator: Option<Arc<dyn FileCoordinator>>,
        located: HashMap<String, String>,
    ) -> Result<Arc<Self>, MobileError> {
        let vault = open_folder(&root_path, coordinator, &located)?;
        let main = journal_path(&main_file)?;
        Ok(Arc::new(Self {
            books: core::HealthBooks::new(Arc::new(vault), main),
        }))
    }

    /// `None` when Health isn't set up in them.
    ///
    /// # Errors
    /// `ledgeline.toml` can't be read.
    pub fn settings(&self) -> Result<Option<HealthSettings>, HealthError> {
        self.work(|books| Ok(books.settings()?.map(Into::into)))
    }

    /// The journals setup can use, the main one first.
    ///
    /// # Errors
    /// The books can't be read.
    pub fn journals(&self) -> Result<Vec<String>, HealthError> {
        self.work(core::HealthBooks::journals)
    }

    /// What `setup` would write. Writes nothing.
    ///
    /// # Errors
    /// Why it can't be done, for the user.
    pub fn plan(&self, setup: HealthSetup) -> Result<HealthPlan, HealthError> {
        self.work(|books| {
            let plan = books.plan(&setup.into())?;
            Ok(HealthPlan {
                creates: plan.creates,
                include: plan.include,
                source: plan.source,
            })
        })
    }

    /// Set Health up with what it returned from the start date on. All or
    /// nothing.
    ///
    /// # Errors
    /// [`HealthError::Nothing`] without a single row, or why it can't be done.
    pub fn set_up(
        &self,
        setup: HealthSetup,
        parts: Vec<HealthPart>,
    ) -> Result<HealthSettings, HealthError> {
        let parts: Vec<core::Part> = parts.into_iter().map(Into::into).collect();
        self.work(|books| Ok(books.set_up(&setup.into(), &parts)?.into()))
    }

    /// Replace `parts`' days. Returns whether a file changed.
    ///
    /// # Errors
    /// [`HealthError::OtherDevice`], [`HealthError::NotDownloaded`], or why.
    pub fn write(&self, writer: String, parts: Vec<HealthPart>) -> Result<bool, HealthError> {
        let parts: Vec<core::Part> = parts.into_iter().map(Into::into).collect();
        self.work(|books| Ok(!books.write(&writer, &parts)?.changed.is_empty()))
    }

    /// Make `writer` the device that writes.
    ///
    /// # Errors
    /// [`HealthError::NotSetUp`], or `ledgeline.toml` can't be written.
    pub fn take_over(&self, writer: String) -> Result<HealthSettings, HealthError> {
        self.work(|books| Ok(books.take_over(&writer)?.into()))
    }

    /// The last day the books have a figure for: where a device that starts
    /// writing, or starts again, picks up.
    ///
    /// # Errors
    /// As [`Self::take_over`], or [`HealthError::NotDownloaded`].
    pub fn last_day(&self) -> Result<Option<String>, HealthError> {
        self.work(core::HealthBooks::last_day)
    }

    /// Write `data` from now on.
    ///
    /// # Errors
    /// As [`Self::take_over`].
    pub fn choose(&self, data: Vec<String>) -> Result<HealthSettings, HealthError> {
        self.work(|books| Ok(books.choose(&data)?.into()))
    }

    /// Take Health and its files out of the books.
    ///
    /// # Errors
    /// As [`Self::take_over`], or why a file can't be removed.
    pub fn remove(&self) -> Result<(), HealthError> {
        self.work(core::HealthBooks::remove)
    }
}

impl From<HealthSetup> for core::Setup {
    fn from(setup: HealthSetup) -> Self {
        Self {
            folder: setup.folder,
            journal: setup.journal,
            data: setup.data,
            units: setup.units.into(),
            start: setup.start,
            steps_goal: setup.steps_goal,
            exercise_goal: setup.exercise_goal,
            writer: setup.writer,
            feed: setup.feed.into(),
        }
    }
}
