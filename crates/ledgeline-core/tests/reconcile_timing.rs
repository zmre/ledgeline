//! How long reconciling takes in books of 50,000 entries, against its budgets.
//! Generated books, so it needs nothing but time:
//!
//! ```text
//! cargo test --release -p ledgeline-core --test reconcile_timing -- --ignored --nocapture --test-threads=1
//! ```

use ledgeline_core::reconcile::Checkpoints;
use ledgeline_core::reconcile::periods::{PeriodState, check_periods};
use ledgeline_core::reports::periods::{add_days, iso_from_days};
use ledgeline_core::{Dec, Journal, parse_journal};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const ENTRIES: usize = 50_000;
const DAYS: usize = 3_650;
const FIRST_DAY: i64 = 16_801; // 2016-01-01

/// Ten years of a checking account and a card, `ENTRIES` in all, both
/// reconciled at the end of every month through `months`.
fn books(months: usize) -> String {
    let mut text = String::new();
    let mut held = [0i64; 2];
    let mut closed = 0;
    let accounts = ["assets:bank:checking", "liabilities:visa"];
    for day in 0..DAYS {
        let date = iso_from_days(FIRST_DAY + i64::try_from(day).expect("small"));
        for at in (day * ENTRIES / DAYS)..((day + 1) * ENTRIES / DAYS) {
            let side = at % 2;
            let cents = i64::try_from(at * 7919 % 9000).expect("small") + 100;
            held[side] -= cents;
            writeln!(
                text,
                "{date} * Shop {}\n    expenses:food:{}    ${}.{:02}\n    {}\n",
                at % 997,
                at % 23,
                cents / 100,
                cents % 100,
                accounts[side]
            )
            .expect("written");
        }
        if closed < months && add_days(&date, 1).ends_with("-01") {
            closed += 1;
            for (account, held) in accounts.iter().zip(held) {
                let figure = Dec::new(i128::from(held), 2);
                writeln!(
                    text,
                    "{date} * Statement balance  ; assert:, reconciled:{date}, statement:{}\n    \
                     {account}    $0.00 = ${}\n",
                    plain(figure),
                    plain(figure)
                )
                .expect("written");
            }
        }
    }
    text
}

fn plain(value: Dec) -> String {
    let cents = value.mantissa.unsigned_abs();
    let sign = if value.mantissa < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

/// The best of a few runs, printed beside its budget.
fn timed<T>(what: &str, budget: Duration, mut run: impl FnMut() -> T) -> T {
    let mut best = Duration::MAX;
    let mut last = None;
    for _ in 0..5 {
        let start = Instant::now();
        last = Some(std::hint::black_box(run()));
        best = best.min(start.elapsed());
    }
    println!("{what}: {best:?} (budget {budget:?})");
    assert!(best <= budget, "{what} took {best:?}, over {budget:?}");
    last.expect("ran")
}

fn parse(text: &str) -> Journal {
    parse_journal(text, "timing.journal").expect("parses")
}

#[test]
#[ignore = "needs a release build"]
fn every_load_checks_the_statements() {
    let journal = parse(&books(120));
    let checkpoints = Checkpoints::find(&journal);
    assert!(checkpoints.all().len() >= 236);
    let budget = Duration::from_millis(10);
    let changed = timed("checking every period", budget, || {
        let checkpoints = Checkpoints::find(&journal);
        check_periods(&journal, &checkpoints)
            .iter()
            .filter(|period| period.state != PeriodState::Matches)
            .count()
    });
    assert_eq!(changed, 0);
    let none = parse(&books(0));
    timed("with no statements", Duration::from_millis(1), || {
        let checkpoints = Checkpoints::find(&none);
        check_periods(&none, &checkpoints).len()
    });
}
