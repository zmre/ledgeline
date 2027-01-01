use super::*;
use crate::parse_journal;

const DAY: &str = "2024-03-05";

/// `date payee amount` as an entry of checking.
fn entries(rows: &[(&str, &str, &str)]) -> Vec<Transaction> {
    let text: String = rows
        .iter()
        .map(|(date, payee, amount)| {
            format!("{date} {payee}\n    assets:checking  {amount}\n    expenses:x\n\n")
        })
        .collect();
    parse_journal(&text, "journal")
        .expect("it reads")
        .transactions
}

/// Which of `new` look like which of `held`, and in what.
fn pairs(
    new: &[(&str, &str, &str)],
    held: &[(&str, &str, &str)],
) -> Vec<(usize, usize, Vec<Same>)> {
    let (new, held) = (entries(new), entries(held));
    let found = find(
        &new.iter().collect::<Vec<_>>(),
        &held.iter().collect::<Vec<_>>(),
        &|account| account.starts_with("assets"),
    );
    found
        .into_iter()
        .map(|pair| (pair.new, pair.held, pair.same))
        .collect()
}

#[test]
fn the_amount_and_either_the_day_or_the_payee_have_to_agree() {
    use Same::{Amount, Date, Payee};
    let new = [(DAY, "Garden Shop", "$-30.00")];
    let with = |held| {
        pairs(&new, &[held])
            .into_iter()
            .next()
            .map(|(.., same)| same)
    };
    assert_eq!(
        with((DAY, "Garden Shop 0042", "$-30")),
        Some(vec![Payee, Date, Amount])
    );
    assert_eq!(with((DAY, "POS 1182", "$-30.00")), Some(vec![Date, Amount]));
    assert_eq!(
        with(("2024-03-10", "GARDEN 0042", "$-30.00")),
        Some(vec![Payee, Amount])
    );
    assert_eq!(
        with(("2024-02-29", "garden shop", "$-30.00")),
        Some(vec![Payee, Amount])
    );

    assert_eq!(with(("2024-03-11", "Garden Shop", "$-30.00")), None);
    assert_eq!(with(("2024-03-06", "Corner Cafe", "$-30.00")), None);
    // Whatever else agrees, another amount is another entry.
    for amount in ["$-31.00", "$-300.00", "$30.00", "30.00 EUR"] {
        assert_eq!(with((DAY, "Garden Shop", amount)), None, "{amount}");
    }
}

/// Many equal amounts, a day apart: a bus fare for years.
#[test]
fn many_equal_amounts_are_compared_by_day_first() {
    let days = |payee: &'static str| -> Vec<Transaction> {
        let text: String = (0..6000)
            .map(|at| {
                let (year, month, day) = (2000 + at / 336, at / 28 % 12 + 1, at % 28 + 1);
                format!(
                    "{year}-{month:02}-{day:02} {payee} {at}\n    assets:checking  $-2.75\n    \
                     expenses:x\n\n"
                )
            })
            .collect();
        parse_journal(&text, "journal")
            .expect("it reads")
            .transactions
    };
    let (new, held) = (days("FARE"), days("Bus fare"));
    let started = std::time::Instant::now();
    let found = find(
        &new.iter().collect::<Vec<_>>(),
        &held.iter().collect::<Vec<_>>(),
        &|account| account.starts_with("assets"),
    );
    assert_eq!(found.len(), 6000);
    assert!(found.iter().all(|pair| pair.new == pair.held));
    let took = started.elapsed();
    assert!(took.as_secs() < 5, "{took:?}");
}

#[test]
fn each_entry_is_in_one_pair_the_most_alike() {
    let new = [
        ("2024-03-07", "Garden Shop", "$-30"),
        (DAY, "Garden Shop", "$-30"),
        (DAY, "Garden Shop", "$-30"),
    ];
    let held = [(DAY, "Garden Shop", "$-30"), (DAY, "Garden", "$-30")];
    let found: Vec<_> = pairs(&new, &held)
        .into_iter()
        .map(|(new, held, _)| (new, held))
        .collect();
    assert_eq!(found, [(1, 0), (2, 1)]);
}

#[test]
fn only_an_account_of_the_persons_own_is_compared() {
    let new = entries(&[(DAY, "Garden Shop", "$-30")]);
    let held = parse_journal(
        "2024-03-05 Garden Shop\n    assets:savings  $-30\n    expenses:x\n",
        "journal",
    )
    .expect("it reads")
    .transactions;
    let found = find(&[&new[0]], &[&held[0]], &|account| {
        account.starts_with("assets")
    });
    assert_eq!(found, []);
}

#[test]
fn either_side_of_a_transfer_is_enough() {
    let read = |text: &str| {
        parse_journal(text, "journal")
            .expect("it reads")
            .transactions
    };
    let new = read("2024-03-05 To savings\n    assets:savings  $200\n    assets:checking  $-200\n");
    let held = read("2024-03-05 XFER 88\n    assets:savings  $200\n    equity:transfers\n");
    let found = find(&[&new[0]], &[&held[0]], &|account| {
        account.starts_with("assets")
    });
    assert_eq!(found.len(), 1);
}
