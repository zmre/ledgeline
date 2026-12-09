//! The sample folders and the gallery (plan 57 §12).
//!
//! **What they are.** `reporter/samples/` holds one folder per kind of
//! books: journals and `type: report` reports. "Open sample…" writes a
//! folder out and opens it; the New report dialog's gallery is the same
//! reports, and "From gallery" copies one into the user's folder with
//! `journal:` rewritten ([`gallery_copy`](crate::edit::gallery_copy)).
//!
//! **The journals are generated, the reports are not.** Reports use
//! relative periods (`-b "12 weeks ago"`), so they never go stale; they are
//! hand-written files embedded here. The journals are written by the
//! generators in this module back from a given day, so the samples always
//! end today: [`files`] as of the user's today is what "Open sample…"
//! writes. Generation is pure and deterministic: the same day gives the
//! same bytes, and a later day keeps the same history (see `common`).
//!
//! **The checked-in journals** under `reporter/samples/` are the output as
//! of [`REFERENCE_DATE`], for reading on GitHub, for `ledgeline-reporter
//! check` and for the gallery tests. `just reporter-samples` rewrites them
//! (`cargo run -p ledgeline-reporter-core --example samples`), and a test
//! fails when they drift from what the generators write. Like the other
//! generated fixtures, regenerate them deliberately, not on every build.
//!
//! All the data is invented. The money sample starts from a frozen copy of
//! Ledgeline's sample books (see `money`), never from the shared files.

mod common;
mod food;
mod github;
mod habits;
mod health;
mod money;
mod reading;

use serde::Serialize;

/// The day the checked-in journals were generated as of.
pub const REFERENCE_DATE: &str = "2026-12-08";

/// The file that marks a folder as a written-out sample (so writing one
/// again may overwrite its files; a folder without it is never touched).
pub const MARKER: &str = ".ledgeline-reporter-sample";

/// A generated file: its path in the folder, and its text as of a day.
type Generator = (&'static str, fn(&str) -> String);

/// A sample folder.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleFolder {
    /// Its folder name under `reporter/samples/`.
    pub id: &'static str,
    /// What it's called in "Open sample…".
    pub title: &'static str,
    /// What's in it.
    pub description: &'static str,
    /// The report it opens on (relative to the folder).
    pub opens: &'static str,
    /// The journals, generated as of a day.
    #[serde(skip)]
    generated: &'static [Generator],
    /// Hand-written files (reports, a settings file), as they are.
    #[serde(skip)]
    authored: &'static [(&'static str, &'static str)],
}

/// A report in the gallery (one of the samples' reports).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Its id: its file name without `.md`, unique across the samples.
    pub id: &'static str,
    /// The sample folder it comes from.
    pub folder: &'static str,
    /// Its group (plan 57 §12).
    pub group: &'static str,
    /// Its title.
    pub title: &'static str,
    /// What it shows.
    pub description: &'static str,
    /// The report.
    #[serde(skip)]
    pub text: &'static str,
}

macro_rules! report {
    ($folder:literal, $id:literal) => {
        (
            concat!("reports/", $id, ".md"),
            include_str!(concat!(
                "../../../../samples/",
                $folder,
                "/reports/",
                $id,
                ".md"
            )),
        )
    };
}

/// Every sample folder, in "Open sample…" order.
pub static FOLDERS: &[SampleFolder] = &[
    SampleFolder {
        id: "money",
        title: "A household and its side business",
        description: "Juniper Studio's invoices, bills, sales tax and hours, the household's spending and net worth, and a standup deck",
        opens: "reports/business-snapshot.md",
        generated: &[
            ("money.journal", money::money_journal),
            ("books.journal", money::books_journal),
            ("studio.journal", money::studio_journal),
            ("time.journal", money::time_journal),
            ("time.timedot", money::time_timedot),
            ("git.journal", |today| {
                github::git_journal(today, &github::SHOPFRONT, 8 * 7)
            }),
        ],
        authored: &[
            (
                "ledgeline.toml",
                include_str!("../../../../samples/money/ledgeline.toml"),
            ),
            report!("money", "business-snapshot"),
            report!("money", "business-overview"),
            report!("money", "who-owes-you"),
            report!("money", "what-you-owe"),
            report!("money", "sales-and-expenses"),
            report!("money", "for-my-accountant"),
            report!("money", "spending"),
            report!("money", "net-worth"),
            report!("money", "time"),
            report!("money", "weekly-standup"),
        ],
    },
    SampleFolder {
        id: "health",
        title: "Health",
        description: "Runs by type, lifting progress by exercise and muscle, and weight toward a goal",
        opens: "reports/fitness.md",
        generated: &[("health.journal", health::health_journal)],
        authored: &[
            report!("health", "fitness"),
            report!("health", "lifting"),
            report!("health", "body"),
        ],
    },
    SampleFolder {
        id: "habits",
        title: "Habits",
        description: "Daily habits in a timedot file: streaks, a calendar, weekly completion",
        opens: "reports/habits.md",
        generated: &[
            ("habits.journal", habits::habits_journal),
            ("habits.timedot", habits::habits_timedot),
        ],
        authored: &[report!("habits", "habits")],
    },
    SampleFolder {
        id: "github",
        title: "A GitHub repository",
        description: "An open-source repository's commits, issues, pull requests, stars, traffic and lines of code",
        opens: "reports/repository.md",
        generated: &[("git.journal", |today| {
            github::git_journal(today, &github::MARIGOLD, 26 * 7)
        })],
        authored: &[
            report!("github", "repository"),
            report!("github", "contributors"),
        ],
    },
    SampleFolder {
        id: "nutrition",
        title: "Nutrition",
        description: "Meals in grams of protein, carbohydrate and fat, converted to calories by prices",
        opens: "reports/nutrition.md",
        generated: &[("food.journal", food::food_journal)],
        authored: &[report!("nutrition", "nutrition")],
    },
    SampleFolder {
        id: "reading",
        title: "Reading",
        description: "Finished books with their pages or minutes, by format and author, toward a yearly goal",
        opens: "reports/reading.md",
        generated: &[("reading.journal", reading::reading_journal)],
        authored: &[report!("reading", "reading")],
    },
];

macro_rules! sample {
    ($folder:literal, $id:literal, $group:literal, $title:literal, $description:literal) => {
        Sample {
            id: $id,
            folder: $folder,
            group: $group,
            title: $title,
            description: $description,
            text: include_str!(concat!(
                "../../../../samples/",
                $folder,
                "/reports/",
                $id,
                ".md"
            )),
        }
    };
}

/// The gallery: every sample report, in plan 57 §12's group order.
pub static GALLERY: &[Sample] = &[
    sample!(
        "money",
        "business-snapshot",
        "Business overview",
        "Business snapshot",
        "A dashboard: revenue, profit, cash, what's owed both ways"
    ),
    sample!(
        "money",
        "business-overview",
        "Business overview",
        "Business overview",
        "P&L by month, year to date, % of income and by customer; balance sheet; cash flows; budget vs actuals"
    ),
    sample!(
        "money",
        "who-owes-you",
        "Who owes you",
        "Who owes you",
        "A/R aging summary and detail, open invoices, customer balances, collections"
    ),
    sample!(
        "money",
        "what-you-owe",
        "What you owe",
        "What you owe",
        "A/P aging summary and detail, unpaid bills, vendor balances, 1099 contractors"
    ),
    sample!(
        "money",
        "sales-and-expenses",
        "Sales and expenses",
        "Sales and expenses",
        "Sales by customer and product, expenses by vendor, deposits, sales tax"
    ),
    sample!(
        "money",
        "for-my-accountant",
        "For my accountant",
        "For my accountant",
        "Trial balance, general ledger and journal"
    ),
    sample!(
        "money",
        "spending",
        "Personal finance",
        "Spending",
        "Spending by category and month, top payees, subscriptions"
    ),
    sample!(
        "money",
        "net-worth",
        "Personal finance",
        "Net worth",
        "Net worth now, its change and trend; income against spending"
    ),
    sample!(
        "health",
        "fitness",
        "Health",
        "Fitness",
        "Miles toward a weekly goal, runs by type, lifting volume by muscle"
    ),
    sample!(
        "health",
        "lifting",
        "Health",
        "Lifting",
        "Working weight per exercise, volume and reps"
    ),
    sample!(
        "health",
        "body",
        "Health",
        "Body",
        "Weight: its level, change, weekly average and goal"
    ),
    sample!(
        "habits",
        "habits",
        "Habits",
        "Habits",
        "Streaks, a calendar and weekly completion from a timedot file"
    ),
    sample!(
        "github",
        "repository",
        "GitHub",
        "Repository activity",
        "Commits per week, open issues, merged pull requests, stars, traffic"
    ),
    sample!(
        "github",
        "contributors",
        "GitHub",
        "Code and contributors",
        "Lines of code by extension, commits by user, AI co-author share"
    ),
    sample!(
        "money",
        "time",
        "Time",
        "Time",
        "Hours by project, the week against its goal, unbilled time"
    ),
    sample!(
        "nutrition",
        "nutrition",
        "Nutrition",
        "Nutrition",
        "Calories from macros with prices as conversions (-X kcal)"
    ),
    sample!(
        "reading",
        "reading",
        "Reading",
        "Reading",
        "Books toward a yearly goal, by format and author; pages and minutes"
    ),
    sample!(
        "money",
        "weekly-standup",
        "Slides",
        "Weekly standup",
        "A slide deck mixing the business and its repository"
    ),
];

/// The gallery report with this id.
#[must_use]
pub fn sample(id: &str) -> Option<&'static Sample> {
    GALLERY.iter().find(|s| s.id == id)
}

/// The sample folder with this id.
#[must_use]
pub fn folder(id: &str) -> Option<&'static SampleFolder> {
    FOLDERS.iter().find(|f| f.id == id)
}

impl SampleFolder {
    /// Every file of the folder as of `today` (`YYYY-MM-DD`): the journals
    /// generated, then the hand-written files. `None` when `today` isn't an
    /// ISO date.
    #[must_use]
    pub fn files(&self, today: &str) -> Option<Vec<(String, String)>> {
        if !is_day(today) {
            return None;
        }
        Some(
            self.generated
                .iter()
                .map(|(path, generate)| ((*path).to_string(), generate(today)))
                .chain(
                    self.authored
                        .iter()
                        .map(|(path, text)| ((*path).to_string(), (*text).to_string())),
                )
                .collect(),
        )
    }

    /// The generated journals only, as of `today` (what `just
    /// reporter-samples` writes; the rest are checked in by hand).
    #[must_use]
    pub fn generated(&self, today: &str) -> Vec<(&'static str, String)> {
        self.generated
            .iter()
            .map(|(path, generate)| (*path, generate(today)))
            .collect()
    }
}

/// A real `YYYY-MM-DD` day.
fn is_day(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && common::Day::of(text).iso() == text
}

#[cfg(test)]
mod tests;
