//! A tracker as a report ("Save as report"): the
//! `ledgeline-report` blocks the tracker detail shows, and the `type:
//! report` markdown that holds them. The app renders the same text in memory
//! for the detail view and writes it when the user saves, so the saved
//! report shows exactly what the detail did.
//!
//! | Block | Source | Displays |
//! | --- | --- | --- |
//! | Summary | `bal ACCOUNT -W -b "12 weeks ago"` (a level `-H`) | Value, Average (a level: Value, ValueChange) |
//! | Trend | the same | Bar (a level and a score: Line), with the goal as a line at its interval |
//! | Goal | `bal ACCOUNT -W --budget` at the goal's interval | ActualVsGoal (only with a goal) |
//! | Streaks | `bal ACCOUNT -D -b "26 weeks ago"` | Streak, Calendar (not for a level) |
//! | Recent entries | `reg ACCOUNT -b …` | a table |
//!
//! By week or month (not a level), the Summary is the trailing 7 or 30 days
//! (`bal ACCOUNT -b "6 days ago" -e tomorrow`, today included) rather than the
//! calendar period so far, which on a Monday or the 1st is just today; its
//! "Average per" moves to the Trend block, whose source has the periods.
//!
//! The goal is the card's ([`super::summary`]): the one in force today, with
//! the others of its period added.
//!
//! The account is matched exactly (and its subaccounts, summed with
//! `--depth`), so `fitness:run` never picks up `fitness:running`. A score
//! is shown by day: hledger sums per period and can't average.

use super::goals::{GoalPeriod, Goals};
use super::model::{Kind, Tracker};
use super::summary::goal_in_force;
use crate::render::dates::Day;
use ledgeline_core::model::PeriodExpr;

/// The detail's D/W/M/Y switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    /// By day, the last 30 days.
    Day,
    /// By week, the last 12 weeks.
    Week,
    /// By month, the last 12 months.
    Month,
    /// By year, the last 5 years.
    Year,
}

impl Interval {
    /// `D`, `W`, `M` or `Y` (any case).
    #[must_use]
    pub fn parse(letter: &str) -> Option<Self> {
        match letter.trim().to_ascii_uppercase().as_str() {
            "D" => Some(Self::Day),
            "W" => Some(Self::Week),
            "M" => Some(Self::Month),
            "Y" => Some(Self::Year),
            _ => None,
        }
    }

    /// The letter.
    #[must_use]
    pub fn letter(self) -> &'static str {
        match self {
            Self::Day => "D",
            Self::Week => "W",
            Self::Month => "M",
            Self::Year => "Y",
        }
    }

    /// hledger's interval flag.
    fn flag(self) -> &'static str {
        match self {
            Self::Day => "-D",
            Self::Week => "-W",
            Self::Month => "-M",
            Self::Year => "-Y",
        }
    }

    /// How far back the charts start, as hledger reads it.
    fn since(self) -> &'static str {
        match self {
            Self::Day => "30 days ago",
            Self::Week => "12 weeks ago",
            Self::Month => "12 months ago",
            Self::Year => "5 years ago",
        }
    }

    /// `day`, `week`, …
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    /// The trailing window the Summary reads instead of the period so far:
    /// its length in days. None: the period itself (a day is already whole
    /// today; a year so far is the useful reading).
    fn trailing_days(self) -> Option<u32> {
        match self {
            Self::Week => Some(7),
            Self::Month => Some(30),
            Self::Day | Self::Year => None,
        }
    }

    /// The interval a goal of `period` is a line at; none for a quarterly
    /// goal, which hledger puts whole in the quarter's first month.
    fn of_goal(period: GoalPeriod) -> Option<Self> {
        match period {
            GoalPeriod::Every(PeriodExpr::Daily) | GoalPeriod::Weekdays => Some(Self::Day),
            GoalPeriod::Every(PeriodExpr::Weekly) => Some(Self::Week),
            GoalPeriod::Every(PeriodExpr::Monthly) => Some(Self::Month),
            GoalPeriod::Every(PeriodExpr::Quarterly) => None,
            GoalPeriod::Every(PeriodExpr::Yearly) => Some(Self::Year),
        }
    }
}

/// One block of a tracker's report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerBlock {
    /// The heading above it.
    pub title: String,
    /// The fence's body: source, a blank line, displays.
    pub body: String,
}

/// `account` as an hledger query matching it and its subaccounts only,
/// quoted for the block grammar's shell-style split.
pub(crate) fn account_query(account: &str) -> String {
    let escaped: String = account
        .chars()
        .flat_map(|c| {
            let special = "\\.+*?()|[]{}^$".contains(c);
            special
                .then_some('\\')
                .into_iter()
                .chain(std::iter::once(c))
        })
        .collect();
    quote(&format!("^{escaped}(:|$)"))
}

/// Single-quoted for a shell-style split (`'` written as `'\''`).
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// A `title=` option value, double-quoted.
fn title(text: &str) -> String {
    format!("title=\"{}\"", text.replace(['"', '\n', '\r'], ""))
}

/// The blocks `tracker`'s detail shows by `interval`, with the goal in force
/// on `today`.
#[must_use]
pub fn blocks(
    tracker: &Tracker,
    goals: &Goals,
    interval: Interval,
    today: Day,
) -> Vec<TrackerBlock> {
    let query = account_query(&tracker.account);
    let depth = tracker.account.split(':').count();
    let level = tracker.kind == Kind::Level;
    let score = tracker.kind == Kind::Score;
    // A score is shown by day: hledger sums per period.
    let shown = if score { Interval::Day } else { interval };
    let history = if level { " -H" } else { "" };
    let source = format!(
        "bal {query} {flag} -b \"{since}\" --depth {depth}{history}",
        flag = shown.flag(),
        since = interval.since(),
    );
    let per = shown.word();
    let mut out = Vec::new();

    // A day a score wasn't given isn't a score of 0.
    let skip = if score { "skip-empty=yes " } else { "" };
    let average = format!("Average\n  {skip}{}", title(&format!("Average per {per}")));
    // By week or month, the trailing days: the period so far is only today
    // on its first day. Its average then reads with the Trend's periods.
    let trailing = if level { None } else { shown.trailing_days() };
    let summary = match trailing {
        _ if level => format!(
            "{source}\n\nValue\n  of=last {}\n\nValueChange\n  compare=previous {}",
            title("Latest"),
            title(&format!("Change on the previous {per}"))
        ),
        Some(days) => format!(
            "bal {query} -b \"{back} days ago\" -e tomorrow --depth {depth}\n\nValue\n  of=total {}",
            title(&format!("Last {days} days")),
            back = days - 1,
        ),
        None => format!(
            "{source}\n\nValue\n  of=last {}\n\n{average}",
            title(&format!("This {per}")),
        ),
    };
    out.push(TrackerBlock {
        title: "Summary".to_string(),
        body: summary,
    });

    let at_interval = |period| Interval::of_goal(period) == Some(shown);
    let goal_line = goal_in_force(tracker, goals, today, at_interval)
        .map(|(_, _, amount)| format!(" goal-line={}", super::entry::plain(amount)))
        .unwrap_or_default();
    let trend = if level || score {
        format!("Line\n  points {}{goal_line}", title(&format!("By {per}")))
    } else {
        format!("Bar\n  {}{goal_line}", title(&format!("By {per}")))
    };
    let trend = if trailing.is_some() {
        format!("{average}\n\n{trend}")
    } else {
        trend
    };
    out.push(TrackerBlock {
        title: "Trend".to_string(),
        body: format!("{source}\n\n{trend}"),
    });

    if !level && let Some((period, ..)) = goal_in_force(tracker, goals, today, |_| true) {
        let (flag, since) = match Interval::of_goal(period) {
            Some(by) => (by.flag(), by.since()),
            None => ("-Q", "4 quarters ago"),
        };
        out.push(TrackerBlock {
            title: "Goal".to_string(),
            body: format!(
                "bal {query} {flag} -b \"{since}\" --depth {depth} --budget\n\nActualVsGoal\n  {}",
                title(&format!("Against the {} goal", period.words())),
            ),
        });
    }

    if !level {
        out.push(TrackerBlock {
            title: "Streaks".to_string(),
            body: format!(
                "bal {query} -D -b \"26 weeks ago\" --depth {depth}\n\nStreak\n  show=both {}\n\nCalendar\n  weeks=26 {}",
                title("Streak"),
                title("Last 26 weeks")
            ),
        });
    }

    out.push(TrackerBlock {
        title: "Recent entries".to_string(),
        body: format!("reg {query} -b \"{}\"", interval.since()),
    });
    out
}

/// The `type: report` markdown for `tracker` by `interval`. `journal` is the
/// frontmatter's `journal:` entry (`/main.journal`), or `None` to leave it
/// out (the report then reads the folder's default journal).
#[must_use]
pub fn report_text(
    tracker: &Tracker,
    goals: &Goals,
    interval: Interval,
    today: Day,
    journal: Option<&str>,
) -> String {
    let fence = crate::report::FENCE_LANGUAGE;
    let unit = tracker
        .unit
        .as_deref()
        .map(|u| format!(", {u}"))
        .unwrap_or_default();
    let mut text = format!(
        "---\ntype: report\ntitle: {}\n",
        yaml_string(&tracker.account)
    );
    if let Some(journal) = journal {
        text.push_str(&format!("journal: {}\n", yaml_string(journal)));
    }
    text.push_str(&format!(
        "---\n\nThe {kind} tracker `{account}`{unit}, by {per}. Made from Track in Ledgeline Reporter.\n",
        kind = tracker.kind,
        account = tracker.account,
        per = interval.word(),
    ));
    for block in blocks(tracker, goals, interval, today) {
        text.push_str(&format!(
            "\n## {}\n\n```{fence}\n{}\n```\n",
            block.title, block.body
        ));
    }
    text
}

/// A YAML scalar: plain when that reads back as itself, else double-quoted.
fn yaml_string(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "/._- ".contains(c))
        && !text.starts_with([' ', '-'])
        && !text.ends_with(' ');
    if plain {
        text.to_string()
    } else {
        format!(
            "\"{}\"",
            text.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace(['\n', '\r'], " ")
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ledgeline_core::parse::parse_journal_in;
    use ledgeline_core::vault::{MemVault, VaultPath};

    use super::*;
    use crate::report::Report;
    use crate::track::Trackers;
    use crate::track::goals::goals;

    const BOOKS: &str = "\
commodity 1.0 mi
commodity 1.0 lb
account fitness:run  ; track: sum, unit: mi
account body:weight  ; track: level, unit: lb
account expenses:café (x)  ; track: check
~ weekly
    (fitness:run)  20 mi
2026-12-01
    (fitness:run)  3 mi
2026-12-01
    (body:weight)  = 180 lb
2026-12-01
    (expenses:café (x))  1
";

    fn today() -> Day {
        Day::parse("2026-12-07").expect("a date")
    }

    fn setup() -> (Trackers, ledgeline_core::model::Journal) {
        let vault = Arc::new(MemVault::new().with_file("main.journal", BOOKS));
        let journal = parse_journal_in(
            &*vault,
            &VaultPath::new("main.journal").unwrap(),
            &Default::default(),
        )
        .unwrap()
        .journal;
        (Trackers::read(&journal), journal)
    }

    #[test]
    fn a_sum_with_a_goal_gets_every_block_and_parses_back() {
        let (trackers, journal) = setup();
        let run = trackers.get("fitness:run").unwrap();
        let text = report_text(
            run,
            &goals(&journal, run),
            Interval::Week,
            today(),
            Some("/main.journal"),
        );
        assert!(
            text.starts_with(
                "---\ntype: report\ntitle: \"fitness:run\"\njournal: /main.journal\n---\n"
            ),
            "{text}"
        );
        let report = Report::parse(&text);
        assert!(report.frontmatter.is_report());
        let titles: Vec<String> = blocks(run, &goals(&journal, run), Interval::Week, today())
            .into_iter()
            .map(|b| b.title)
            .collect();
        assert_eq!(
            titles,
            ["Summary", "Trend", "Goal", "Streaks", "Recent entries"]
        );
        assert_eq!(report.blocks.len(), 5);
        for block in &report.blocks {
            assert!(block.body.warnings.is_empty(), "{:?}", block.body.warnings);
        }
        assert!(
            text.contains("bal '^fitness:run(:|$)' -W -b \"12 weeks ago\" --depth 2\n"),
            "{text}"
        );
        assert!(text.contains("goal-line=20"), "{text}");
        assert!(text.contains("--budget"), "{text}");
    }

    /// By week or month the Summary is the trailing 7 or 30 days, today
    /// included, so a Monday or the 1st doesn't read as just today; the
    /// average per period moves to the Trend, over its weekly/monthly source.
    #[test]
    fn week_and_month_summaries_read_the_trailing_days() {
        let (trackers, journal) = setup();
        let run = trackers.get("fitness:run").unwrap();
        for (interval, back, days, per) in [
            (Interval::Week, 6, 7, "week"),
            (Interval::Month, 29, 30, "month"),
        ] {
            let blocks = blocks(run, &goals(&journal, run), interval, today());
            let summary = &blocks[0].body;
            assert!(
                summary.starts_with(&format!(
                    "bal '^fitness:run(:|$)' -b \"{back} days ago\" -e tomorrow --depth 2\n"
                )),
                "{summary}"
            );
            assert!(
                summary.contains(&format!("of=total title=\"Last {days} days\"")),
                "{summary}"
            );
            assert!(!summary.contains("Average"), "{summary}");
            let trend = &blocks[1].body;
            assert!(trend.contains(&format!("Average per {per}")), "{trend}");
            assert!(trend.contains("Bar"), "{trend}");
        }
        // A day and a year keep the period itself.
        for interval in [Interval::Day, Interval::Year] {
            let summary = &blocks(run, &goals(&journal, run), interval, today())[0].body;
            assert!(summary.contains("of=last title=\"This "), "{summary}");
            assert!(summary.contains("Average per"), "{summary}");
        }
    }

    #[test]
    fn a_level_is_historical_and_has_no_streak_or_goal_block() {
        let (trackers, journal) = setup();
        let weight = trackers.get("body:weight").unwrap();
        let blocks = blocks(weight, &goals(&journal, weight), Interval::Month, today());
        let titles: Vec<&str> = blocks.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, ["Summary", "Trend", "Recent entries"]);
        assert!(
            blocks[0]
                .body
                .contains(" -M -b \"12 months ago\" --depth 2 -H"),
            "{}",
            blocks[0].body
        );
        assert!(blocks[1].body.contains("Line"));
    }

    fn block(books: &str, account: &str, interval: Interval, title: &str) -> Option<String> {
        let journal = ledgeline_core::parse::parse_journal(books, "main.journal").unwrap();
        let trackers = Trackers::read(&journal);
        let tracker = trackers.get(account).expect("a tracker");
        blocks(tracker, &goals(&journal, tracker), interval, today())
            .into_iter()
            .find(|b| b.title == title)
            .map(|b| b.body)
    }

    #[test]
    fn a_quarterly_goal_is_measured_by_the_quarter() {
        let books = "\
account run  ; track: sum, unit: mi
~ quarterly
    (run)  300 mi
2026-12-01
    (run)  40 mi
";
        let trend = block(books, "run", Interval::Month, "Trend").expect("a trend");
        assert!(!trend.contains("goal-line"), "{trend}");
        let goal = block(books, "run", Interval::Month, "Goal").expect("a goal");
        assert!(goal.contains(" -Q -b \"4 quarters ago\" "), "{goal}");
    }

    #[test]
    fn the_goal_is_the_one_in_force_as_on_the_card() {
        let books = "\
account run  ; track: sum, unit: mi
~ weekly from 2026-06-01 to 2026-11-30
    (run)  5 mi
~ weekly from 2026-11-30
    (run)  10 mi
~ weekly
    (run)  2 mi
~ monthly to 2026-06-01
    (run)  30 mi
2026-12-01
    (run)  4 mi
";
        let trend = block(books, "run", Interval::Week, "Trend").expect("a trend");
        assert!(trend.contains("goal-line=12"), "{trend}");
        let ended = block(books, "run", Interval::Month, "Trend").expect("a trend");
        assert!(!ended.contains("goal-line"), "{ended}");
        let ended = "\
account run  ; track: sum, unit: mi
~ weekly to 2026-06-01
    (run)  5 mi
2026-12-01
    (run)  4 mi
";
        assert_eq!(block(ended, "run", Interval::Week, "Goal"), None);
    }

    #[test]
    fn a_scores_average_leaves_out_the_days_without_one() {
        let books = "\
account mood  ; track: score, scale: 1-5
2026-12-01
    (mood)  4
";
        let summary = block(books, "mood", Interval::Week, "Summary").expect("a summary");
        assert!(summary.contains("Average\n  skip-empty=yes "), "{summary}");
    }

    #[test]
    fn account_names_are_escaped_as_regexes() {
        let (trackers, journal) = setup();
        let cafe = trackers.get("expenses:café (x)").unwrap();
        let text = report_text(cafe, &goals(&journal, cafe), Interval::Day, today(), None);
        assert!(text.contains("'^expenses:café \\(x\\)(:|$)'"), "{text}");
        assert!(!text.contains("journal:"));
        let report = Report::parse(&text);
        assert_eq!(report.blocks.len(), 4);
    }

    #[test]
    fn intervals_read_their_letters() {
        assert_eq!(Interval::parse("w"), Some(Interval::Week));
        assert_eq!(Interval::parse("Y").map(Interval::letter), Some("Y"));
        assert_eq!(Interval::parse("x"), None);
        assert_eq!(yaml_string("/books/main.journal"), "/books/main.journal");
        assert_eq!(yaml_string("a \"b\""), "\"a \\\"b\\\"\"");
    }
}
