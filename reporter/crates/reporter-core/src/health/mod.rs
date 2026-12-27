//! Apple Health data in the books: what the iPhone app writes, and where.
//!
//! ```text
//! health/
//!   health.journal          accounts, trackers and goals; includes the CSVs
//!   health-2026.csv         one row per figure per day, one file per year
//!   health-2026.csv.rules   `include health.rules`
//!   health.rules            how a row becomes an entry
//!   health.md               a dashboard
//! ```
//!
//! The books include the CSV rather than import it, so today's row moves as
//! the day goes on and no journal is written after setup. Entries are
//! one-sided: they can't disturb a balance sheet.
//!
//! Or Ledgeline's sync imports it ([`Feed::Import`]): then nothing includes the
//! CSV, a `[[sync.source]]` watches it, and today never counts.
//!
//! **What is written when.** [`HealthBooks::set_up`] writes everything above
//! once, plus one `include` in a journal and `[health]` in `ledgeline.toml`.
//! After that [`HealthBooks::write`] only touches CSVs (and a new year's
//! rules), and only for the device `[health]` names. The journal, the rules
//! and the dashboard are the user's.
//!
//! **Order.** hledger refuses a wildcard `include` that matches nothing, so
//! the CSV comes first and the line that makes the books read it last. A setup
//! that fails takes back what it created.
//!
//! No HealthKit here, and no process: the app reads Health and hands over
//! [`Part`]s.

mod data;
mod files;
mod rows;
mod settings;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use ledgeline_core::feeds::config::{self, SourceKind, SourceLink};
use ledgeline_core::journals::targets_in;
use ledgeline_core::ledger_file::{self, LEDGER_FILE, LedgerEditError, LedgerFile};
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::time::book::with_include;
use ledgeline_core::vault::{Revision, Vault, VaultError, VaultPath, portability_problem};
use thiserror::Error;
use toml_edit::DocumentMut;

pub use data::{DATA, DataType, Declared, Metric, Unit, Units, data_type, metric};
pub use files::{ACCOUNT, DASHBOARD, JOURNAL, RULES};
pub use rows::{Part, Row};
pub use settings::{Feed, Settings, TABLE};

use crate::edit::frontmatter::relative_entry;

/// The `[[sync.source]]` of [`Feed::Import`].
pub const SOURCE: &str = "health";

/// How often a write is tried again after another writer got there first.
const ATTEMPTS: usize = 3;

/// Why nothing was done.
#[derive(Debug, Error)]
pub enum HealthError {
    /// `ledgeline.toml` can't be used.
    #[error("{LEDGER_FILE}: {0} can't be read, so it wasn't changed")]
    Settings(String),
    /// These books have no `[health]`.
    #[error("Apple Health isn't set up in these books")]
    NotSetUp,
    /// They have one already.
    #[error("Apple Health is already set up in these books")]
    AlreadySetUp,
    /// Another device writes.
    #[error("{0} writes Health data to these books")]
    OtherDevice(String),
    /// What was chosen in setup can't be done.
    #[error("{0}")]
    Choice(String),
    /// Setup had nothing to write.
    #[error("Health returned nothing to write")]
    Nothing,
    /// A row the app read makes no sense: a bug in the app.
    #[error("a Health row can't be written: {0}")]
    Row(String),
    /// The books wouldn't read back.
    #[error("the books couldn't be read with Health data in them: {0}")]
    WouldNotRead(String),
    /// Files that are still in the cloud. Their download was asked for.
    #[error("not downloaded yet: {}", .0.join(", "))]
    NotDownloaded(Vec<String>),
    /// Reading or writing failed.
    #[error(transparent)]
    Vault(VaultError),
}

impl From<VaultError> for HealthError {
    fn from(error: VaultError) -> Self {
        match error {
            VaultError::NotDownloaded { path } => Self::NotDownloaded(vec![path]),
            other => Self::Vault(other),
        }
    }
}

/// What the user chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    /// A new folder, or one with none of our files in it, relative to the
    /// main journal's.
    pub folder: String,
    /// The journal to add the `include` to: one of [`HealthBooks::journals`].
    pub journal: String,
    /// [`DataType`] ids.
    pub data: Vec<String>,
    pub units: Units,
    /// The first day, `YYYY-MM-DD`.
    pub start: String,
    /// Daily goals; `None` or 0 for none.
    pub steps_goal: Option<u32>,
    pub exercise_goal: Option<u32>,
    /// This device.
    pub writer: String,
    pub feed: Feed,
}

/// What setup would do, to show before it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The files it creates (this year's CSV standing for them all), relative
    /// to the main journal's folder.
    pub creates: Vec<String>,
    /// The line it adds to [`Setup::journal`].
    pub include: String,
    /// The watched source it adds to `ledgeline.toml`, for [`Feed::Import`].
    pub source: Option<String>,
}

/// What a write did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Written {
    /// The CSVs that changed, relative to the main journal's folder.
    pub changed: Vec<String>,
}

/// The Health side of one set of books.
#[derive(Debug)]
pub struct HealthBooks {
    vault: Arc<dyn Vault>,
    main: VaultPath,
}

/// A setup that was checked.
struct Checked {
    folder: VaultPath,
    journal: VaultPath,
    data: Vec<&'static str>,
}

impl HealthBooks {
    /// The books whose main journal is `main`.
    #[must_use]
    pub fn new(vault: Arc<dyn Vault>, main: VaultPath) -> Self {
        Self { vault, main }
    }

    fn base(&self) -> VaultPath {
        self.main.parent().unwrap_or_default()
    }

    /// `path` as `ledgeline.toml` and the app name it.
    fn relative(&self, path: &VaultPath) -> String {
        relative_entry(self.base().as_str(), path.as_str())
    }

    fn at(&self, relative: &str) -> Result<VaultPath, HealthError> {
        self.base()
            .join(relative)
            .map_err(|e| HealthError::Choice(e.to_string()))
    }

    fn within(folder: &VaultPath, name: &str) -> Result<VaultPath, HealthError> {
        folder
            .child(name)
            .map_err(|e| HealthError::Choice(e.to_string()))
    }

    fn settings_path(&self) -> Result<VaultPath, HealthError> {
        Ok(ledger_file::ledger_path(&self.main)?)
    }

    /// What these books say about Health; `None` when it isn't set up.
    ///
    /// # Errors
    /// [`HealthError::Settings`], or the file isn't on the device yet.
    pub fn settings(&self) -> Result<Option<Settings>, HealthError> {
        let path = self.settings_path()?;
        match ledger_file::read(&*self.vault, &path) {
            LedgerFile::Missing => Ok(None),
            LedgerFile::Present { document, .. } => Settings::read(&document),
            LedgerFile::Unusable(why) => {
                // Said in words there; here it is something that will pass.
                if self.away(&path) {
                    return Err(self.fetch(vec![path]));
                }
                Err(HealthError::Settings(format!("the file {why}")))
            }
        }
    }

    fn away(&self, path: &VaultPath) -> bool {
        self.vault.availability(path) != ledgeline_core::vault::Availability::Local
    }

    fn fetch(&self, paths: Vec<VaultPath>) -> HealthError {
        self.vault.request_download(&paths);
        HealthError::NotDownloaded(paths.iter().map(ToString::to_string).collect())
    }

    /// The journals setup can add the `include` to, the main one first.
    ///
    /// # Errors
    /// The books can't be read.
    pub fn journals(&self) -> Result<Vec<String>, HealthError> {
        let parsed = self.parse(&HashMap::new())?;
        let mut targets: Vec<_> = targets_in(&*self.vault, &parsed)
            .into_iter()
            .filter(|t| t.writable)
            .collect();
        targets.sort_by_key(|t| !t.is_root);
        Ok(targets.into_iter().map(|t| t.id).collect())
    }

    fn parse(
        &self,
        overrides: &HashMap<VaultPath, String>,
    ) -> Result<ledgeline_core::model::Journal, HealthError> {
        parse_journal_in(&*self.vault, &self.main, overrides)
            .map(|parsed| parsed.journal)
            .map_err(|e| HealthError::WouldNotRead(e.to_string()))
    }

    fn check(&self, setup: &Setup) -> Result<Checked, HealthError> {
        let choice = |message: String| Err(HealthError::Choice(message));
        if self.settings()?.is_some() {
            return Err(HealthError::AlreadySetUp);
        }
        let folder = self.at(setup.folder.trim())?;
        if folder == self.base() || folder.is_outside() || !folder.starts_with(&self.base()) {
            return choice("Choose a folder inside the books for Health data.".into());
        }
        if folder.segments().any(|s| s.starts_with('.')) {
            return choice("The folder's name can't start with a dot.".into());
        }
        if let Some(why) = folder.segments().find_map(portability_problem) {
            return choice(format!("That folder name can't be used: it {why}."));
        }
        let (data, unknown) = settings::known(&setup.data);
        if let Some(id) = unknown.first() {
            return choice(format!("There is no Health data called {id}."));
        }
        if data.is_empty() {
            return choice("Choose at least one kind of data.".into());
        }
        if !rows::is_day(&setup.start) {
            return choice(format!("{} is not a date.", setup.start));
        }
        if setup.writer.trim().is_empty() {
            return choice("This device has no name.".into());
        }
        if !self.journals()?.contains(&setup.journal) {
            return choice(format!(
                "{} is not one of these books' journals.",
                setup.journal
            ));
        }
        match setup.feed {
            Feed::Include => self.check_not_there(&data, &setup.start)?,
            Feed::Import => self.check_no_source()?,
        }
        match self.vault.list_dir(&folder, None) {
            Ok(entries) => {
                let taken = entries
                    .iter()
                    .map(ledgeline_core::vault::Entry::name)
                    .find(|name| {
                        [JOURNAL, RULES, DASHBOARD].contains(name) || files::is_csv_or_rules(name)
                    });
                if let Some(name) = taken {
                    return choice(format!(
                        "{} is already in the books. Choose another folder, or move it away.",
                        self.relative(&Self::within(&folder, name)?)
                    ));
                }
            }
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(error.into()),
        }
        Ok(Checked {
            folder,
            journal: self.at(&setup.journal)?,
            data,
        })
    }

    /// Days that were imported, or logged by hand, would count twice.
    fn check_not_there(&self, data: &[&'static str], start: &str) -> Result<(), HealthError> {
        let journal = self.parse(&HashMap::new())?;
        let there = journal
            .transactions
            .iter()
            .filter(|t| t.date.as_str() >= start)
            .flat_map(|t| t.postings.iter().map(move |p| (&t.date, &p.account.0)))
            .find(|(_, account)| {
                account
                    .strip_prefix(ACCOUNT)
                    .and_then(|rest| rest.strip_prefix(':'))
                    .and_then(metric)
                    .is_some_and(|(owner, _)| data.contains(&owner.id))
            });
        match there {
            None => Ok(()),
            Some((day, account)) => Err(HealthError::Choice(format!(
                "The books already have {account} on {day}, which would count twice. \
                 Choose a later start, or take those entries out first."
            ))),
        }
    }

    fn check_no_source(&self) -> Result<(), HealthError> {
        let path = self.settings_path()?;
        let LedgerFile::Present { document, .. } = ledger_file::read(&*self.vault, &path) else {
            return Ok(());
        };
        let (sync, _) = config::parse(&document.to_string());
        match sync.source(SOURCE) {
            None => Ok(()),
            Some(_) => Err(HealthError::Choice(format!(
                "{LEDGER_FILE} already has a sync source called {SOURCE}. Rename it or take it out first."
            ))),
        }
    }

    /// What has Ledgeline's sync import the CSVs of `folder` into `journal`.
    fn source(&self, folder: &VaultPath, journal: &VaultPath) -> Result<SourceLink, HealthError> {
        Ok(SourceLink {
            id: SOURCE.into(),
            kind: SourceKind::Csv,
            label: "Apple Health".into(),
            recipe: None,
            // A pattern, not a path: `*` can't be in a name on Windows.
            watch: Some(format!("{}/{}", self.relative(folder), files::csv("*"))),
            rules: self.relative(&Self::within(folder, RULES)?),
            target: self.relative(journal),
            enabled: true,
            currency: None,
        })
    }

    /// The line that makes `journal` read the health folder.
    fn include_line(journal: &VaultPath, folder: &VaultPath) -> Result<String, HealthError> {
        let from = journal.parent().unwrap_or_default();
        let to = Self::within(folder, JOURNAL)?;
        Ok(format!(
            "include {}",
            relative_entry(from.as_str(), to.as_str())
        ))
    }

    /// Check `setup` and say what it would do.
    ///
    /// # Errors
    /// [`HealthError::Choice`] in words for the user, and as [`Self::settings`].
    pub fn plan(&self, setup: &Setup) -> Result<Plan, HealthError> {
        let checked = self.check(setup)?;
        let year_rules = (setup.feed == Feed::Include).then(|| files::csv_rules("YEAR"));
        let creates = [JOURNAL.to_string(), files::csv("YEAR")]
            .into_iter()
            .chain(year_rules)
            .chain([RULES.to_string(), DASHBOARD.to_string()])
            .map(|name| Ok(self.relative(&Self::within(&checked.folder, &name)?)))
            .collect::<Result<_, HealthError>>()?;
        let source = match setup.feed {
            Feed::Include => None,
            Feed::Import => self.source(&checked.folder, &checked.journal)?.watch,
        };
        Ok(Plan {
            creates,
            include: Self::include_line(&checked.journal, &checked.folder)?,
            source,
        })
    }

    /// Write everything, with what Health returned from [`Setup::start`] on.
    /// All or nothing: a failure takes back the files it created.
    ///
    /// # Errors
    /// [`HealthError::Nothing`] when `parts` has no rows: that may be a refused
    /// permission, which iOS doesn't tell. Else as [`Self::plan`], or why the
    /// files can't be written.
    pub fn set_up(&self, setup: &Setup, parts: &[Part]) -> Result<Settings, HealthError> {
        let checked = self.check(setup)?;
        if parts.iter().all(|p| p.rows.is_empty()) {
            return Err(HealthError::Nothing);
        }
        let mut created = Vec::new();
        let done = self.create(setup, &checked, parts, &mut created);
        if done.is_err() {
            for path in created.iter().rev() {
                let _ = self.vault.remove_file(path);
            }
            let _ = self.vault.remove_dir(&checked.folder);
        }
        done
    }

    fn create(
        &self,
        setup: &Setup,
        checked: &Checked,
        parts: &[Part],
        created: &mut Vec<VaultPath>,
    ) -> Result<Settings, HealthError> {
        let Checked {
            folder,
            journal,
            data,
        } = checked;
        self.vault.create_dir_all(folder)?;
        let mut create = |name: &str, text: &str| -> Result<(), HealthError> {
            let path = Self::within(folder, name)?;
            self.vault.create_new_shared(&path, text.as_bytes())?;
            created.push(path);
            Ok(())
        };
        create(RULES, &files::rules(setup.feed))?;
        let mut entries = 0;
        for year in rows::years(parts)? {
            let text = rows::merge("", &year, parts, setup.units)?;
            if text.is_empty() {
                continue;
            }
            if setup.feed == Feed::Include {
                entries += text.lines().count();
                create(&files::csv_rules(&year), &files::csv_rules_text())?;
            }
            create(&files::csv(&year), &text)?;
        }
        create(JOURNAL, &files::journal(setup, data))?;
        let from = relative_entry(folder.as_str(), journal.as_str());
        create(DASHBOARD, &files::dashboard(setup, data, &from))?;

        // The books have to read, and hold every row, before they are touched.
        let (text, revision) = self.text_of(journal)?;
        let line = Self::include_line(journal, folder)?;
        let with = with_include(&text, &line);
        let before = self.parse(&HashMap::new())?.transactions.len();
        let after = self.parse(&HashMap::from([(journal.clone(), with.clone())]))?;
        if after.transactions.len() != before + entries {
            let why = after
                .findings
                .iter()
                .find(|f| f.source_file.starts_with(self.vault.key(folder)))
                .or_else(|| after.findings.last())
                .map_or_else(|| format!("{line} added no entries"), |f| f.message.clone());
            return Err(HealthError::WouldNotRead(why));
        }

        let settings = Settings {
            folder: self.relative(folder),
            journal: self.relative(journal),
            data: data.clone(),
            units: setup.units,
            start: setup.start.clone(),
            writer: setup.writer.trim().to_string(),
            feed: setup.feed,
        };
        let source = self.source(folder, journal)?;
        self.edit_settings(|document| {
            if document.contains_key(TABLE) {
                return Err(HealthError::AlreadySetUp);
            }
            if setup.feed == Feed::Import {
                *document = config::upsert_source(&document.to_string(), &source)
                    .map_err(|e| HealthError::Settings(e.to_string()))?
                    .parse()
                    .map_err(|_| HealthError::Settings("the file".into()))?;
            }
            settings.write(document)
        })?;
        if let Err(error) = self.vault.replace(journal, with.as_bytes(), &revision) {
            // As it was: nothing reads the folder yet.
            let _ = self.forget(setup.feed);
            return Err(error.into());
        }
        Ok(settings)
    }

    /// Edit `ledgeline.toml`, making it when it is missing.
    fn edit_settings(
        &self,
        edit: impl Fn(&mut DocumentMut) -> Result<(), HealthError>,
    ) -> Result<(), HealthError> {
        let path = self.settings_path()?;
        ledger_file::edit(&*self.vault, &path, settings::HEADER, |text| {
            let mut document: DocumentMut = text
                .parse()
                .map_err(|_| HealthError::Settings("the file".into()))?;
            edit(&mut document)?;
            Ok(document.to_string())
        })
        .map(|_| ())
        .map_err(|error| match error {
            LedgerEditError::Edit(error) => error,
            LedgerEditError::Unusable(_) if self.away(&path) => self.fetch(vec![path.clone()]),
            other => HealthError::Settings(other.to_string()),
        })
    }

    /// Take `[health]`, and the source that goes with it, out of the settings.
    fn forget(&self, feed: Feed) -> Result<(), HealthError> {
        self.edit_settings(|document| {
            document.remove(TABLE);
            if feed == Feed::Import {
                *document = config::remove_source(&document.to_string(), SOURCE)
                    .map_err(|e| HealthError::Settings(e.to_string()))?
                    .parse()
                    .map_err(|_| HealthError::Settings("the file".into()))?;
            }
            Ok(())
        })?;
        // Setup may have made the file. Nothing else is in it: no loss if it stays.
        let path = self.settings_path()?;
        if let Ok(text) = self.vault.read(&path)
            && text.trim_ascii().is_empty()
        {
            let _ = self.vault.remove_file(&path);
        }
        Ok(())
    }

    /// A file to change: its text, only when it can be written back whole.
    fn text_of(&self, path: &VaultPath) -> Result<(String, Revision), HealthError> {
        let (bytes, revision) = self.vault.read_pinned(path, None)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| HealthError::WouldNotRead(format!("{path} is not UTF-8")))?;
        Ok((text, revision))
    }

    fn set_up_already(&self) -> Result<Settings, HealthError> {
        self.settings()?.ok_or(HealthError::NotSetUp)
    }

    fn save(&self, settings: Settings) -> Result<Settings, HealthError> {
        self.edit_settings(|document| settings.write(document))?;
        Ok(settings)
    }

    /// Make `writer` the device that writes.
    ///
    /// # Errors
    /// As [`Self::settings`], or [`HealthError::NotSetUp`].
    pub fn take_over(&self, writer: &str) -> Result<Settings, HealthError> {
        let settings = self.set_up_already()?;
        self.save(Settings {
            writer: writer.to_string(),
            ..settings
        })
    }

    /// The last day the CSVs have a figure for: where a device that starts
    /// writing, or starts again, picks up. `None` when they have none.
    ///
    /// # Errors
    /// As [`Self::settings`], [`HealthError::NotSetUp`] or
    /// [`HealthError::NotDownloaded`].
    pub fn last_day(&self) -> Result<Option<String>, HealthError> {
        let folder = self.at(&self.set_up_already()?.folder)?;
        let mut files: Vec<VaultPath> = self
            .vault
            .list_dir(&folder, None)?
            .into_iter()
            .filter(|entry| files::is_csv(entry.name()))
            .map(|entry| entry.path)
            .collect();
        // One per year: the latest year's first.
        files.sort_by(|a, b| b.as_str().cmp(a.as_str()));
        for path in files {
            let bytes = match self.vault.read_pinned(&path, None) {
                Ok((bytes, _)) => bytes,
                Err(VaultError::NotDownloaded { .. }) => return Err(self.fetch(vec![path])),
                Err(error) => return Err(error.into()),
            };
            if let Some(day) = rows::last_day(&String::from_utf8_lossy(&bytes)) {
                return Ok(Some(day.to_string()));
            }
        }
        Ok(None)
    }

    /// Write `data` from now on. What is new gets its commodities and
    /// trackers in the health journal, above the line that includes the CSVs;
    /// what is dropped keeps its rows and its declarations.
    ///
    /// # Errors
    /// As [`Self::settings`], or [`HealthError::NotSetUp`].
    pub fn choose(&self, data: &[String]) -> Result<Settings, HealthError> {
        let settings = self.set_up_already()?;
        let (data, _) = settings::known(data);
        if data.is_empty() {
            return Err(HealthError::Choice(
                "Choose at least one kind of data.".into(),
            ));
        }
        let folder = self.at(&settings.folder)?;
        let journal = Self::within(&folder, JOURNAL)?;
        let (text, revision) = self.text_of(&journal)?;
        let missing: Vec<String> = files::declarations(&data, settings.units)
            .into_iter()
            .filter(|line| !declares(&text, line))
            .collect();
        if !missing.is_empty() {
            let after = with_lines_before_csv(&text, &missing);
            self.vault.replace(&journal, after.as_bytes(), &revision)?;
        }
        self.save(Settings { data, ..settings })
    }

    /// Replace `parts`' days in the CSVs. Only what changed is written; a year
    /// that is new gets its rules file first.
    ///
    /// # Errors
    /// [`HealthError::OtherDevice`] when another one writes to these books,
    /// [`HealthError::NotDownloaded`], or why it can't be written. A year may
    /// have been written before another failed; writing again is safe.
    pub fn write(&self, writer: &str, parts: &[Part]) -> Result<Written, HealthError> {
        let settings = self.set_up_already()?;
        if settings.writer != writer {
            return Err(HealthError::OtherDevice(settings.writer));
        }
        let folder = self.at(&settings.folder)?;
        let mut written = Written::default();
        for year in rows::years(parts)? {
            let path = Self::within(&folder, &files::csv(&year))?;
            if self.write_year(&folder, &path, &year, parts, &settings)? {
                written.changed.push(self.relative(&path));
            }
        }
        Ok(written)
    }

    fn write_year(
        &self,
        folder: &VaultPath,
        path: &VaultPath,
        year: &str,
        parts: &[Part],
        settings: &Settings,
    ) -> Result<bool, HealthError> {
        let units = settings.units;
        for attempt in 1.. {
            let tried = match self.vault.read_pinned(path, None) {
                Ok((bytes, revision)) => {
                    let text = String::from_utf8(bytes)
                        .map_err(|_| HealthError::WouldNotRead(format!("{path} is not UTF-8")))?;
                    let after = rows::merge(&text, year, parts, units)?;
                    if after == text {
                        return Ok(false);
                    }
                    self.vault.replace(path, after.as_bytes(), &revision)
                }
                Err(error) if error.is_not_found() => {
                    let text = rows::merge("", year, parts, units)?;
                    if text.is_empty() {
                        return Ok(false);
                    }
                    if settings.feed == Feed::Include {
                        let rules = Self::within(folder, &files::csv_rules(year))?;
                        match self
                            .vault
                            .create_new_shared(&rules, files::csv_rules_text().as_bytes())
                        {
                            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                                return Err(e.into());
                            }
                            _ => {}
                        }
                    }
                    self.vault.create_new_shared(path, text.as_bytes())
                }
                Err(VaultError::NotDownloaded { .. }) => {
                    return Err(self.fetch(vec![path.clone()]));
                }
                Err(error) => return Err(error.into()),
            };
            match tried {
                Ok(_) => return Ok(true),
                Err(error) => {
                    let raced = matches!(error, VaultError::Changed { .. })
                        || error.kind() == std::io::ErrorKind::AlreadyExists;
                    if !raced || attempt >= ATTEMPTS {
                        return Err(error.into());
                    }
                }
            }
        }
        unreachable!("the loop returns")
    }

    /// Take Health out of the books: the `include`, `[health]`, the source and
    /// the files setup makes, edited or not. Anything else in the folder
    /// stays, and so does the folder then; so do entries that were imported.
    /// What was taken out by hand already is no error.
    ///
    /// # Errors
    /// As [`Self::settings`], or why a file can't be changed.
    pub fn remove(&self) -> Result<(), HealthError> {
        let settings = self.set_up_already()?;
        let folder = self.at(&settings.folder)?;
        let journal = self.at(&settings.journal)?;
        // The line first: without it nothing reads the rest.
        let line = Self::include_line(&journal, &folder)?;
        match self.text_of(&journal) {
            Ok((text, revision)) => {
                let after: String = text
                    .split_inclusive('\n')
                    .filter(|l| l.trim_end() != line)
                    .collect();
                if after != text {
                    self.vault.replace(&journal, after.as_bytes(), &revision)?;
                }
            }
            // Renamed or deleted since: whatever the books read now decides.
            Err(HealthError::Vault(error)) if error.is_not_found() => {}
            Err(error) => return Err(error),
        }
        if self
            .parse(&HashMap::new())?
            .source_files
            .contains(&self.vault.key(&Self::within(&folder, JOURNAL)?))
        {
            return Err(HealthError::Choice(format!(
                "The books still include {}, so its files were left. Take that line out first.",
                self.relative(&Self::within(&folder, JOURNAL)?)
            )));
        }
        let entries = match self.vault.list_dir(&folder, None) {
            Err(error) if error.is_not_found() => Vec::new(),
            listed => listed?,
        };
        for entry in entries {
            let name = entry.name();
            if [JOURNAL, RULES, DASHBOARD].contains(&name) || files::is_csv_or_rules(name) {
                self.vault.remove_file(&entry.path)?;
            }
        }
        let _ = self.vault.remove_dir(&folder);
        self.forget(settings.feed)
    }
}

/// Whether `text` has a directive for what `line` declares, tags or look aside.
fn declares(text: &str, line: &str) -> bool {
    let subject = |line: &str| -> Option<(bool, String)> {
        if let Some(rest) = line.strip_prefix("account ") {
            let name = rest.split("  ").next().unwrap_or(rest).trim();
            return Some((true, name.to_string()));
        }
        let rest = line.strip_prefix("commodity ")?;
        let symbol = rest.split(';').next()?.split_whitespace().last()?;
        Some((false, symbol.to_string()))
    };
    let wanted = subject(line);
    text.lines().any(|l| subject(l) == wanted)
}

/// `text` with `lines` above the `include` of the CSVs, or at the end.
fn with_lines_before_csv(text: &str, lines: &[String]) -> String {
    let added: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_end() == files::INCLUDE_CSV {
            return format!("{}{added}\n{}", &text[..at], &text[at..]);
        }
        at += line.len();
    }
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{text}{gap}{added}")
}
