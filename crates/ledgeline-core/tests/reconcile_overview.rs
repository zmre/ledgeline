//! The accounts offered to reconcile: which, in what order, and how each
//! stands.

use ledgeline_core::model::Commodity;
use ledgeline_core::reconcile::periods::PeriodState;
use ledgeline_core::reconcile::{AccountKind, Draft, Drafts, Standing, overview};
use ledgeline_core::{Dec, parse_journal};

const BOOKS: &str = "\
account assets:bank:checking   ; type:C
account assets:bank:savings    ; type:C
account assets:broker          ; type:A
account assets:owed to me      ; type:A
account liabilities:visa       ; type:L
account liabilities:mortgage   ; type:L, bsterm:noncurrent

2026-01-05 Pay
    assets:bank:checking       $1000.00
    income:pay

2026-01-09 Grocer
    expenses:food                $40.00
    assets:bank:checking

2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:960.00
    assets:bank:checking          $0.00 = $960.00

2026-02-03 Grocer
    expenses:food                $20.00
    liabilities:visa

2026-02-04 Baker
    expenses:food                 $2.00
    liabilities:visa

2026-02-05 Shares
    assets:broker              10 XYZQ @ $5.00
    assets:bank:checking

2026-02-06 Lend
    assets:owed to me            $30.00
    assets:bank:savings

2026-02-07 House
    assets:house               $9000.00
    liabilities:mortgage

2026-02-08 Trip
    assets:bank:checking        EUR 50.00 @ $1.10
    assets:bank:checking

2027-01-01 Later
    expenses:food                 $2.00
    assets:bank:checking
";

fn standing(text: &str, drafts: &Drafts) -> Vec<Standing> {
    let journal = parse_journal(text, "overview.journal").expect("parses");
    overview(&journal, drafts, "2026-02-28").expect("adds up")
}

fn names(all: &[Standing]) -> Vec<String> {
    all.iter()
        .map(|one| format!("{} {}", one.account, one.commodity.0))
        .collect()
}

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a number")
}

#[test]
fn banks_and_cards_come_first_by_what_is_new_and_shares_not_at_all() {
    let all = standing(BOOKS, &Drafts::default());
    assert_eq!(
        names(&all),
        [
            "assets:bank:checking $",
            "liabilities:visa $",
            "assets:bank:checking EUR",
            "assets:bank:savings $",
            "assets:house $",
            "assets:owed to me $",
            "liabilities:mortgage $",
        ]
    );
    let kinds: Vec<_> = all.iter().map(|one| one.kind).collect();
    assert_eq!(
        kinds[..4]
            .iter()
            .filter(|kind| **kind == AccountKind::Bank)
            .count(),
        3
    );
    assert_eq!(kinds[1], AccountKind::Card);
    assert!(kinds[4..].iter().all(|kind| *kind == AccountKind::Other));

    let checking = &all[0];
    let newest = checking.reconciled.as_ref().expect("reconciled");
    assert_eq!(
        (newest.date.as_str(), newest.state),
        ("2026-01-31", PeriodState::Matches)
    );
    assert_eq!(newest.statement, Some(dec("960")));
    assert_eq!(
        (checking.since, checking.last.as_deref()),
        (2, Some("2026-02-08"))
    );
    assert_eq!(checking.balance, dec("855"), "nothing dated later counts");
    assert!(!checking.owed && all[1].owed && all[6].owed);
    assert_eq!((all[1].balance, all[1].since), (dec("-22"), 2));
    assert_eq!(all[1].reconciled, None);
}

#[test]
fn one_that_no_longer_matches_is_first_then_one_half_done() {
    let mut drafts = Drafts::default();
    drafts.put(Draft {
        account: "assets:owed to me".into(),
        commodity: Commodity("$".into()),
        date: "2026-01-31".into(),
        statement: None,
        inclusive: None,
        reopen: None,
        ticked: Vec::new(),
        lost: Vec::new(),
    });
    assert_eq!(standing(BOOKS, &drafts)[0].account, "assets:owed to me");

    let broken = BOOKS.replace("statement:960.00", "statement:950.00");
    let all = standing(&broken, &drafts);
    assert_eq!(
        names(&all)[..2],
        ["assets:bank:checking $", "assets:owed to me $"]
    );
    assert!(all[0].changed);
    let newest = all[0].reconciled.as_ref().expect("reconciled");
    assert_eq!(newest.state, PeriodState::Off(dec("10")));
}

/// One statement for all of the bank: its accounts are not offered too.
#[test]
fn what_a_parent_s_statement_takes_in_is_part_of_it() {
    let text = BOOKS.replace(
        "assets:bank:checking          $0.00 =",
        "assets:bank          $0.00 =*",
    );
    let all = standing(&text, &Drafts::default());
    assert_eq!(
        names(&all)
            .iter()
            .filter(|name| name.starts_with("assets:bank"))
            .collect::<Vec<_>>(),
        // Only its dollars were on the statement.
        ["assets:bank $", "assets:bank:checking EUR"]
    );
    let bank = all
        .iter()
        .find(|one| one.account == "assets:bank")
        .expect("there");
    assert_eq!((bank.since, bank.balance), (3, dec("825")));
}
