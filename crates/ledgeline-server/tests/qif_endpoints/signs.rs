//! What a minus on an investment's amount means.

use super::balances::balances;
use super::*;

const ALIASES: &str = "commodity $1000.00\nalias Broker = assets:broker\nalias Checking = assets:bank:checking\n\
    alias Investment Income = income:investments\nalias Broker:ACME = assets:broker:acme\n\
    alias Investment Expenses = expenses:investments\n\n";

/// A record of `action`, of `day` of January.
fn invested(day: usize, action: &str, fields: &str) -> String {
    format!("D1/{day}/26\nN{action}\nYACME\n{fields}^\n")
}

fn whys(sum: &Value) -> Vec<(&str, &str)> {
    let records = sum["records"].as_array().expect("records").iter();
    records
        .filter_map(|odd| odd["why"].as_str().zip(odd["amount"].as_str()))
        .collect()
}

/// A dividend that is corrected takes money back.
#[tokio::test]
async fn a_corrected_dividend_takes_money_from_the_account() {
    let file = broker(
        &[
            invested(5, "Div", "U50.00\nT50.00\n"),
            invested(6, "Div", "U-10.00\nT-10.00\n"),
        ]
        .concat(),
    );
    let tree = Tree::with_journal(ALIASES);
    for sums in balances(&tree, &file).await {
        assert_eq!(sums[0]["inFile"], "$40.00", "{sums:?}");
        assert_eq!(sums[0]["message"], "", "{sums:?}");
    }
    assert_eq!(
        held_in(&tree, "assets:broker"),
        "40",
        "{}",
        tree.journal_text()
    );
}

/// An earlier version wrote it without its minus. The entry is known, and can be
/// brought up to date.
#[tokio::test]
async fn a_minus_that_an_earlier_version_dropped_is_put_right() {
    let file = broker(&invested(6, "Div", "T-10.00\n"));
    let tree = Tree::with_journal(ALIASES);
    import_all(&tree, &[&file]).await;
    let turned = |line: &str| match line.contains("$-10.00") {
        true => line.replace("$-10.00", "$10.00"),
        false => line.replace("$10.00", "$-10.00"),
    };
    let earlier: Vec<String> = tree.journal_text().lines().map(turned).collect();
    let tree = Tree::with_journal(&format!("{}\n", earlier.join("\n")));
    assert_eq!(held_in(&tree, "assets:broker"), "10");
    let stage_id = stage_text(&tree, &file).await;
    let shown = preview(&tree, &stage_id).await;
    assert_eq!(shown["idMatches"]["new"], 0, "{shown}");
    let conflicting = shown["idMatches"]["conflicting"].as_array();
    assert_eq!(conflicting.map(Vec::len), Some(1), "{shown}");
    let body = json!({"stageId": stage_id, "updateChanged": true});
    let (status, said) = with_json(&tree, "POST", "/api/import/qb-journal/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(held_in(&tree, "assets:broker"), "-10");
}

/// Nothing says what it is, so the person is asked to look, once.
#[tokio::test]
async fn a_minus_that_nothing_explains_is_listed() {
    let fee = invested(6, "MiscExp", "T-25.00\n");
    let tree = Tree::with_journal(ALIASES);
    let [before, after, again] = balances(&tree, &broker(&fee)).await;
    for sums in [before, after] {
        let sum = &sums[0];
        assert_eq!(sum["difference"], Value::Null, "{sum}");
        assert_eq!(sum["isKnown"], false, "{sum}");
        assert_eq!(whys(sum), [("unsure", "$-25.00")], "{sum}");
        let message = sum["message"].as_str().expect("words");
        assert!(message.contains("money out or money back"), "{message}");
    }
    assert_eq!(again[0]["message"], "", "{again:?}");

    // A purchase shows how the file writes what goes out.
    for (bought, comes_to) in [("100.00", "$-75.00"), ("-100.00", "$-125.00")] {
        let buy = invested(5, "Buy", &format!("I10.00\nQ10\nT{bought}\n"));
        let tree = Tree::with_journal(ALIASES);
        for sums in balances(&tree, &broker(&format!("{buy}{fee}"))).await {
            assert_eq!(sums[0]["inBooks"], comes_to, "{sums:?}");
            assert_eq!(sums[0]["message"], "", "{sums:?}");
        }
    }
}

/// One of an investment account and a bank account, from a program that writes money
/// that goes out without a sign, or with one.
struct Invested {
    broker: String,
    bank: String,
    /// What the two come to.
    totals: [i64; 2],
    has_purchase: bool,
}

impl Invested {
    fn of(random: &mut Random) -> Self {
        let has_signs = random.one_in(3);
        let mut books = Self {
            broker: String::new(),
            bank: String::new(),
            totals: [0; 2],
            has_purchase: false,
        };
        for _ in 0..=random.below(7) {
            books.add(random, has_signs);
        }
        books
    }

    fn add(&mut self, random: &mut Random, has_signs: bool) {
        let day = 5 + random.below(4);
        let size = 10 * (1 + random.below(9) as i64);
        // Three in ten are money that goes the other way than the action says. A fee
        // without a sign is only one of those when something else has a sign.
        let is_other = random.below(10) < 3 && (self.has_purchase || !has_signs);
        let amount = if is_other { -size } else { size };
        let out = |amount: i64| if has_signs { -amount } else { amount };
        let shares = format!("I10.00\nQ{}\n", size / 10);
        let linked = |total: i64| format!("T{total}.00\nL[Checking]\n${}.00\n", total.abs());
        // The action and its lines, and what it does to each account.
        let (action, fields, moved) = match random.below(10) {
            0 | 1 => {
                self.has_purchase = true;
                ("Buy", format!("{shares}T{}.00\n", out(size)), [-size, 0])
            }
            2 => {
                let fee = if random.one_in(3) { size + 5 } else { 5 };
                let net = size - fee;
                ("Sell", format!("{shares}O{fee}.00\nT{net}.00\n"), [net, 0])
            }
            3 | 4 => {
                let actions = [
                    "Div", "IntInc", "CGLong", "CGMid", "CGShort", "MiscInc", "RtrnCap",
                ];
                let action = actions[random.below(actions.len())];
                (action, format!("T{amount}.00\n"), [amount, 0])
            }
            5 | 6 => {
                let action = ["MiscExp", "MargInt"][random.below(2)];
                (action, format!("T{}.00\n", out(amount)), [-amount, 0])
            }
            7 => match random.below(2) {
                0 => ("XIn", linked(amount), [amount, -amount]),
                _ => ("XOut", linked(out(amount)), [-amount, amount]),
            },
            8 => {
                let action = ["DivX", "IntIncX", "RtrnCapX"][random.below(3)];
                (action, linked(amount), [0, amount])
            }
            _ => ("MiscExpX", linked(out(amount)), [0, -amount]),
        };
        self.broker += &invested(day, action, &fields);
        if moved[1] != 0 {
            self.bank += &record(
                &format!("1/{day}/26"),
                &format!("{}.00", moved[1]),
                "",
                "Broker",
                "[Broker]",
            );
        }
        for (total, moved) in self.totals.iter_mut().zip(moved) {
            *total += moved;
        }
    }
}

/// Set `LEDGELINE_SIGNS_RUNS` for more: 3000 take a minute.
#[tokio::test]
async fn an_account_with_investments_comes_to_what_it_should_or_the_import_says_so() {
    for_seeds("LEDGELINE_SIGNS", 60, |seed| async move {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let books = Invested::of(&mut random);
        let mut file = broker(&books.broker);
        if !books.bank.is_empty() {
            file += &registers(&[("Checking", &books.bank)]);
        }
        let tree = Tree::with_journal(ALIASES);
        let [_, after, _] = balances(&tree, &file).await;
        let accounts = ["assets:broker", CHECKING];
        for (account, total) in accounts.into_iter().zip(books.totals) {
            let held: i64 = held_in(&tree, account).parse().expect("whole dollars");
            let sum = after.iter().find(|sum| sum["account"] == account);
            let is_said = sum.is_some_and(|sum| sum["message"] != "");
            let why = || {
                format!(
                    "seed {seed}: {account}\n{file}\n{after:#?}\n{}",
                    tree.journal_text()
                )
            };
            assert!(held == total || is_said, "{held}, not {total}: {}", why());
            assert!(
                held == total || !books.has_purchase,
                "{held}, not {total}: {}",
                why()
            );
        }
    })
    .await;
}
