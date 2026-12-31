use super::*;
use crate::parse_journal;
use crate::qb_accounts::NameMode;
use crate::qb_journal::{ImportSource, ImportStatus, QbPosting};
use crate::rules::generate::DateFormatGuess;

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a number")
}

fn entry(id: usize, date: &str, lines: &[(&str, &str)]) -> QbTransaction {
    QbTransaction {
        id: id.to_string(),
        date: date.to_string(),
        transaction_type: String::new(),
        num: None,
        name: Some(format!("Payee {id}")),
        postings: lines
            .iter()
            .map(|(account, amount)| QbPosting::new(*account, dec(amount)))
            .collect(),
        status: ImportStatus::Unmarked,
    }
}

fn file(entries: Vec<QbTransaction>, sources: &[(&str, SourceAccount)]) -> QbJournal {
    let format = DateFormatGuess {
        format: "%m/%d/%Y".to_string(),
        confidence: 1.0,
        ambiguous: false,
    };
    QbJournal {
        sources: sources
            .iter()
            .map(|(name, source)| ((*name).to_string(), source.clone()))
            .collect(),
        ..QbJournal::new(entries, format, ImportSource::Qif)
    }
}

fn source(role: SourceRole, kind: SourceAccountKind, check: Option<CheckReason>) -> SourceAccount {
    SourceAccount::new(role, kind, check)
}

fn listed<'a>(
    parsed: &'a QbJournal,
    journal: &str,
    kinds: &[(&str, SourceAccountKind)],
) -> Vec<SourceUse<'a>> {
    let journal = parse_journal(journal, "t.journal").expect("parses");
    let kinds = kinds
        .iter()
        .map(|(name, kind)| ((*name).to_string(), *kind))
        .collect();
    let names = SourceNames::of(&journal, parsed, NameMode::Rename);
    let mapping = BTreeMap::new();
    let known = Known {
        names: &names,
        mapping: &mapping,
        kinds: &kinds,
    };
    uses(parsed, &journal, &known)
}

fn books() -> QbJournal {
    let category = |kind, check| source(SourceRole::Category, kind, check);
    file(
        vec![
            entry(
                1,
                "2026-01-05",
                &[("Checking", "-3"), ("Utilities:Phone", "3")],
            ),
            entry(
                2,
                "2025-12-31",
                &[("Checking", "-5"), ("utilities", "2"), ("utilities", "3")],
            ),
            entry(
                3,
                "2026-02-01",
                &[("Checking", "9.50"), ("xtransfer", "-9.50")],
            ),
        ],
        &[
            (
                "Checking",
                source(SourceRole::Account, SourceAccountKind::Bank, None),
            ),
            (
                "Utilities:Phone",
                category(SourceAccountKind::Expense, None),
            ),
            ("utilities", category(SourceAccountKind::Expense, None)),
            (
                "xtransfer",
                category(
                    SourceAccountKind::Transfers,
                    Some(CheckReason::LooksLikeTransfers),
                ),
            ),
            ("Never used", category(SourceAccountKind::Expense, None)),
        ],
    )
}

#[test]
fn every_name_in_use_is_listed_with_what_it_adds_up_to() {
    let parsed = books();
    let uses = listed(&parsed, "", &[]);
    let summary: Vec<_> = uses
        .iter()
        .map(|used| {
            let dates = (used.first_date, used.last_date);
            (used.name, used.entries, dates, used.total)
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "Checking",
                3,
                ("2025-12-31", "2026-02-01"),
                Some(dec("1.50"))
            ),
            // A parent first, whatever its case.
            ("utilities", 1, ("2025-12-31", "2025-12-31"), Some(dec("5"))),
            (
                "Utilities:Phone",
                1,
                ("2026-01-05", "2026-01-05"),
                Some(dec("3"))
            ),
            (
                "xtransfer",
                1,
                ("2026-02-01", "2026-02-01"),
                Some(dec("-9.50"))
            ),
        ]
    );
    assert_eq!(uses[0].group, SourceGroup::Accounts);
    assert_eq!(uses[0].account.as_deref(), Some("assets:bank:Checking"));
    assert_eq!(uses[0].answered_by, None, "only a suggestion");
    assert_eq!(uses[1].group, SourceGroup::Sure);
    assert_eq!(uses[3].group, SourceGroup::Check);
    assert_eq!(
        uses[3].check.as_ref().map(Check::code),
        Some("looks-like-transfers")
    );
    assert_eq!(
        uses[3].account.as_deref(),
        Some("equity:transfers:xtransfer")
    );
}

#[test]
fn what_is_answered_needs_no_look() {
    let parsed = books();
    let uses = listed(
        &parsed,
        "account equity:moving  ; original: xtransfer\n",
        &[],
    );
    assert_eq!(uses[3].check, None);
    assert_eq!(uses[3].group, SourceGroup::Sure);
    assert_eq!(uses[3].account.as_deref(), Some("equity:moving"));
    assert_eq!(uses[3].answered_by, Some(AnsweredBy::Original));

    let both = "account equity:moving  ; original: xtransfer\n\
                account equity:other  ; original: xtransfer\n";
    let uses = listed(&parsed, both, &[]);
    assert_eq!(uses[3].group, SourceGroup::Check);
    assert_eq!(
        uses[3].check,
        Some(Check::Claimed(vec![
            "equity:moving".to_string(),
            "equity:other".to_string()
        ]))
    );
}

#[test]
fn a_kind_the_user_chose_changes_what_is_suggested() {
    let parsed = books();
    let uses = listed(&parsed, "", &[("xtransfer", SourceAccountKind::CreditCard)]);
    assert_eq!(uses[3].kind, Some(SourceAccountKind::CreditCard));
    assert_eq!(uses[3].check, None);
    assert_eq!(
        uses[3].account.as_deref(),
        Some("liabilities:credit cards:xtransfer")
    );
}

#[test]
fn examples_are_the_newest_the_oldest_and_the_largest() {
    let entries = (1..=9)
        .map(|day| {
            let amount = match day {
                3 => "-500",
                4 => "70",
                day => ["1", "2"][day % 2],
            };
            entry(
                day,
                &format!("2026-01-0{day}"),
                &[("Food", amount), ("Checking", "0")],
            )
        })
        .chain([entry(
            10,
            "2026-01-09",
            &[("Checking", "1"), ("Rent", "-1")],
        )])
        .collect();
    let parsed = file(entries, &[]);
    let ids = |name: &str| -> Vec<&str> {
        examples(&parsed, name)
            .iter()
            .map(|example| example.entry.id.as_str())
            .collect()
    };
    assert_eq!(ids("Food"), ["9", "8", "4", "3", "1"]);
    assert_eq!(ids("Rent"), ["10"]);
    assert_eq!(ids("Nothing"), Vec::<&str>::new());
    let found = examples(&parsed, "Food");
    assert_eq!(found[3].amount, Some(dec("-500")));
    assert_eq!(found[3].others, ["Checking"]);
}

#[test]
fn examples_are_filled_up_when_the_picks_coincide() {
    let entries = (1..=6)
        .map(|day| entry(day, &format!("2026-01-0{day}"), &[("Food", "1")]))
        .collect();
    let parsed = file(entries, &[]);
    assert_eq!(examples(&parsed, "Food").len(), MAX_EXAMPLES);
}
