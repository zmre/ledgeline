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

    // A purchase and a fee that have the same sign as each other, or a fee with none,
    // show how the file writes what goes out.
    let bought = |total: &str| invested(5, "Buy", &format!("I10.00\nQ10\nT{total}\n"));
    let other = invested(7, "MargInt", "T7.00\n");
    for (records, comes_to, is_sure) in [
        (format!("{}{fee}", bought("-100.00")), "$-125.00", true),
        (format!("{}{fee}{other}", bought("100.00")), "$-82.00", true),
        // A program can write one on fees and none on a purchase.
        (format!("{}{fee}", bought("100.00")), "$-75.00", false),
        // All that goes out has one, and that may be how it writes money back.
        (
            invested(5, "XOut", "T-100.00\nL[Elsewhere]\n") + &fee,
            "$-125.00",
            false,
        ),
    ] {
        let tree = Tree::with_journal(&format!("alias Elsewhere = assets:other\n{ALIASES}"));
        let [before, after, _] = balances(&tree, &broker(&records)).await;
        for sums in [before, after] {
            assert_eq!(sums[0]["inBooks"], comes_to, "{sums:?}");
            assert_eq!(sums[0]["message"] == "", is_sure, "{records}{sums:?}");
        }
    }
}

/// Fees with a minus and one without. The one without is a fee, and the others are
/// listed.
#[tokio::test]
async fn a_fee_without_a_minus_is_a_fee() {
    let fees =
        ["-20.00", "-30.00", "100.00"].map(|fee| invested(6, "MiscExp", &format!("T{fee}\n")));
    let tree = Tree::with_journal(ALIASES);
    let [before, after, _] = balances(&tree, &broker(&fees.concat())).await;
    for sums in [before, after] {
        assert_eq!(sums[0]["difference"], Value::Null, "{sums:?}");
        assert_eq!(
            whys(&sums[0]),
            [("unsure", "$-20.00"), ("unsure", "$-30.00")],
            "{sums:?}"
        );
    }
    assert_eq!(held_in(&tree, "assets:broker"), "-150");
}

/// Version 0.5.1 dropped a minus, and wrote the entry that the record without one gets.
/// The record is still known as that entry, and the person can bring it up to date.
#[tokio::test]
async fn an_entry_from_before_minuses_were_read_is_known() {
    let linked = |action: &str, amount: &str, to: &str| {
        invested(5, action, &format!("T{amount}\nL[{to}]\n$10.00\n"))
    };
    let sale = |quantity: &str| invested(5, "Sell", &format!("I10.00\nQ{quantity}\nO15.00\n"));
    // A purchase without a minus shows that one is of money that comes back.
    let bought = invested(4, "Buy", "I1.00\nQ1\nT1.00\n");
    let out = |amount: &str| linked("XOut", amount, "Checking");
    let both = |first: &str| linked("XIn", first, "Checking") + &linked("XIn", "10.00", "Checking");
    for (was, now, comes_to, conflicts) in [
        (
            linked("XIn", "10.00", "Checking"),
            linked("XIn", "-10.00", "Checking"),
            "-10",
            1,
        ),
        (
            bought.clone() + &out("10.00"),
            bought + &out("-10.00"),
            "9",
            1,
        ),
        (
            linked("XIn", "10.00", "Joint A/B"),
            linked("XIn", "-10.00", "Joint A/B"),
            "-10",
            1,
        ),
        (both("10.00"), both("-10.00"), "0", 1),
        (sale("1"), sale("-1"), "-5", 0),
    ] {
        let tree = Tree::with_journal(&format!("alias Joint A/B = assets:joint\n{ALIASES}"));
        import_all(&tree, &[&broker(&was)]).await;
        let file = broker(&now);
        let stage_id = stage_text(&tree, &file).await;
        let shown = preview(&tree, &stage_id).await;
        assert_eq!(shown["idMatches"]["new"], 0, "{now}{shown}");
        let conflicting = shown["idMatches"]["conflicting"]
            .as_array()
            .expect("a list");
        assert_eq!(conflicting.len(), conflicts, "{now}{shown}");
        let update = [("updateChanged", json!(true))];
        let (status, said) = commit_with(&tree, &stage_id, &update).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(
            held_in(&tree, "assets:broker"),
            comes_to,
            "{now}{}",
            tree.journal_text()
        );
        assert_all_there(&tree, &[&file]).await;
    }
}

/// A transfer that is there, and a later file that has it with its reversal of the same day.
/// The one that is there stays itself, whichever the file lists first.
#[tokio::test]
async fn a_reversal_is_not_taken_for_the_transfer_it_reverses() {
    let bought = invested(4, "Buy", "I1.00\nQ1\nT1.00\n");
    for action in ["XIn", "XOut"] {
        let moved =
            |amount: &str| invested(5, action, &format!("T{amount}\nL[Checking]\n$10.00\n"));
        for later in [["-100.00", "100.00"], ["100.00", "-100.00"]] {
            let tree = Tree::with_journal(ALIASES);
            import_all(&tree, &[&broker(&(bought.clone() + &moved("100.00")))]).await;
            let file = broker(&(bought.clone() + &later.map(&moved).concat()));
            let stage_id = stage_text(&tree, &file).await;
            let shown = preview(&tree, &stage_id).await;
            assert_eq!(shown["idMatches"]["new"], 1, "{action} {later:?}{shown}");
            assert_eq!(shown["idMatches"]["conflicting"], json!([]), "{shown}");
            let said = commit(&tree, &stage_id).await;
            assert_eq!(held_in(&tree, "assets:broker"), "-1", "{action} {later:?}");
            let sums = &said["arrival"]["balances"];
            assert_eq!(
                sums[0]["difference"],
                Value::Null,
                "{action} {later:?}{sums}"
            );
            assert_all_there(&tree, &[&file]).await;
        }
    }
}

/// As above, but the entry that is there was written without its minus by version 0.5.1, and
/// brought up to date since or not. Later files know both it and its opposite.
#[tokio::test]
async fn an_updated_entry_stays_itself_beside_its_opposite() {
    let bought = invested(4, "Buy", "I1.00\nQ1\nT1.00\n");
    for action in ["XIn", "XOut"] {
        let moved =
            |amount: &str| invested(5, action, &format!("T{amount}\nL[Checking]\n$10.00\n"));
        for later in [["-100.00", "100.00"], ["100.00", "-100.00"]] {
            for is_updated in [true, false] {
                let case = format!("{action} {later:?} {is_updated}");
                let tree = Tree::with_journal(ALIASES);
                import_all(&tree, &[&broker(&(bought.clone() + &moved("100.00")))]).await;
                let read = broker(&(bought.clone() + &moved("-100.00")));
                let update = [("updateChanged", json!(is_updated))];
                let stage_id = stage_text(&tree, &read).await;
                let (status, said) = commit_with(&tree, &stage_id, &update).await;
                assert_eq!(status, StatusCode::OK, "{case}{said}");

                let file = broker(&(bought.clone() + &later.map(&moved).concat()));
                for new in [1, 0] {
                    let stage_id = stage_text(&tree, &file).await;
                    let shown = preview(&tree, &stage_id).await;
                    assert_eq!(shown["idMatches"]["new"], new, "{case}{shown}");
                    assert_eq!(shown["idMatches"]["conflicting"], json!([]), "{case}");
                    commit(&tree, &stage_id).await;
                    assert_eq!(held_in(&tree, "assets:broker"), "-1", "{case}");
                }
                assert_all_there(&tree, &[&file]).await;
            }
        }
    }
}

/// Every fee has a minus and the purchase has none. Each of them is listed.
#[tokio::test]
async fn fees_that_all_have_a_minus_are_listed() {
    let records = [
        invested(4, "Cash", "T5000.00\nL[Broker]\n"),
        invested(5, "Buy", "I10.00\nQ10\nT100.00\n"),
        invested(6, "MiscExp", "T-20.00\n"),
        invested(6, "MiscExp", "T-30.00\n"),
        invested(7, "MargInt", "T-7.00\n"),
    ];
    let journal = format!("alias Equity:Opening Balances = equity:opening\n{ALIASES}");
    let tree = Tree::with_journal(&journal);
    let [before, after, _] = balances(&tree, &broker(&records.concat())).await;
    for sums in [before, after] {
        let unsure = whys(&sums[0])
            .iter()
            .filter(|(why, _)| *why == "unsure")
            .count();
        assert_eq!(unsure, 3, "{sums:?}");
    }
}

/// Money goes both ways between two accounts in a few days, and a refund has a minus.
/// What has none goes the way its action says.
#[tokio::test]
async fn a_withdrawal_without_a_minus_is_one_whatever_else_is_near() {
    let linked =
        |day: usize, action: &str| invested(day, action, "T500.00\nL[Checking]\n$500.00\n");
    let refund = record("2/1/26", "-5.00", "", "Fee", "Fees").replacen('\n', "\nNMiscExp\n", 1);
    let moved = [linked(5, "XOut"), linked(6, "XIn")].concat();
    let out = record("1/6/26", "-500.00", "", "Broker", "[Broker]");
    let back = record("1/9/26", "500.00", "", "Broker", "[Broker]");
    for refund in ["", &refund] {
        let file = broker(&format!("{moved}{refund}"))
            + &registers(&[("Checking", &format!("{out}{back}"))]);
        let tree = Tree::with_journal(&format!("alias Fees = expenses:fees\n{ALIASES}"));
        let [_, after, _] = balances(&tree, &file).await;
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, CHECKING), "0", "{text}");
        let refunded = if refund.is_empty() { "0" } else { "5" };
        assert_eq!(held_in(&tree, "assets:broker"), refunded, "{text}");
        for sum in &after {
            assert_eq!(sum["difference"], Value::Null, "{sum}\n{text}");
        }
    }
}

/// One of an investment account and a bank account, from a program that writes money
/// that goes out without a sign, or with one, or with one only on what isn't a purchase.
struct Invested {
    broker: String,
    bank: String,
    /// What the two come to.
    totals: [i64; 2],
    has_purchase: bool,
    /// The bank can have money some days later, and much of it is alike.
    is_late: bool,
    /// The program writes a minus on fees and withdrawals, and none on a purchase.
    is_mixed: bool,
}

impl Invested {
    fn of(random: &mut Random) -> Self {
        let has_signs = random.one_in(3);
        let mut books = Self {
            broker: String::new(),
            bank: String::new(),
            totals: [0; 2],
            has_purchase: false,
            is_late: random.one_in(3),
            is_mixed: has_signs && random.one_in(3),
        };
        for _ in 0..=random.below(7) {
            books.add(random, has_signs);
        }
        books
    }

    fn add(&mut self, random: &mut Random, has_signs: bool) {
        let day = 5 + random.below(4);
        let sizes = if self.is_late { 2 } else { 9 };
        let size = 10 * (1 + random.below(sizes) as i64);
        // Three in ten are money that goes the other way than the action says. A fee
        // without a sign is only one of those when something else has a sign.
        let can_be_other = (self.has_purchase && !self.is_mixed) || !has_signs;
        let is_other = random.below(10) < 3 && can_be_other;
        let amount = if is_other { -size } else { size };
        let out = |amount: i64| if has_signs { -amount } else { amount };
        let shares = format!("I10.00\nQ{}\n", size / 10);
        let linked = |total: i64| format!("T{total}.00\nL[Checking]\n${}.00\n", total.abs());
        // The action and its lines, and what it does to each account.
        let (action, fields, moved) = match random.below(10) {
            0 | 1 => {
                self.has_purchase = true;
                let paid = if self.is_mixed { size } else { out(size) };
                ("Buy", format!("{shares}T{paid}.00\n"), [-size, 0])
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
            let later = if self.is_late { random.below(4) } else { 0 };
            let day = day + later;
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
                held == total || !books.has_purchase || books.is_late || books.is_mixed,
                "{held}, not {total}: {}",
                why()
            );
        }
    })
    .await;
}
