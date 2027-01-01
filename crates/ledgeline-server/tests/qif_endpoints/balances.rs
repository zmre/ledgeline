//! Whether each account comes to what it does in the app its file is from.

use super::*;

const EQUITY: &str = "alias Equity:Opening Balances = equity:opening\n\
    alias Equity:Balance Adjustments = equity:adjustments\n\n";

fn aliases() -> String {
    format!("{RECONCILE_ALIASES}{EQUITY}")
}

/// What is said of each account's balance before `file` is imported, after it, and
/// when it is read again.
pub(crate) async fn balances(tree: &Tree, file: &str) -> [Vec<Value>; 3] {
    let of = |answer: &Value| {
        let balances = answer["arrival"]["balances"].as_array();
        balances.expect("a list").clone()
    };
    let stage_id = stage_text(tree, file).await;
    let before = of(&preview(tree, &stage_id).await);
    let after = of(&commit(tree, &stage_id).await);
    sound(tree);
    let stage_id = stage_text(tree, file).await;
    [before, after, of(&preview(tree, &stage_id).await)]
}

/// Those that differ.
fn off(sums: &[Value]) -> Vec<&Value> {
    let sums = sums.iter();
    sums.filter(|sum| sum["difference"] != Value::Null)
        .collect()
}

fn whys(sum: &Value) -> Vec<&str> {
    let records = sum["records"].as_array().expect("records").iter();
    records.filter_map(|odd| odd["why"].as_str()).collect()
}

fn opening(name: &str, amount: &str) -> String {
    record(
        "1/1/26",
        amount,
        "X",
        "Opening Balance",
        &format!("[{name}]"),
    )
}

/// What closes a statement moves no money. Neither the entries an import closes
/// one with nor a person's own are a difference, nor is a later record of a day
/// that a statement covers.
#[tokio::test]
async fn statements_are_no_difference() {
    let checking = [
        opening("Checking", "1000.00"),
        record("1/8/26", "-40.00", "", "Groceries", "Food"),
        record("1/12/26", "-200.00", "X", "To savings", "[Savings]"),
    ]
    .concat();
    let savings = record("1/12/26", "200.00", "X", "To savings", "[Checking]");
    let file = registers(&[("Checking", &checking), ("Savings", &savings)]);
    let tree = Tree::with_journal(&aliases());
    for sums in balances(&tree, &file).await {
        assert_eq!(sums.len(), 2, "{sums:?}");
        assert_eq!(off(&sums), Vec::<&Value>::new());
    }
    let text = tree.journal_text();
    assert!(text.contains("statement:800.00, from-import:"), "{text}");

    let theirs = Tree::with_journal(&text.replace(", from-import:", ""));
    let late = record("1/9/26", "-7.00", "", "Late", "Food");
    let more = registers(&[
        ("Checking", &format!("{checking}{late}")),
        ("Savings", &savings),
    ]);
    for sums in balances(&theirs, &more).await {
        assert_eq!(off(&sums), Vec::<&Value>::new());
        assert_eq!(sums[0]["inBooks"], "$753.00");
    }
    let text = theirs.journal_text();
    assert!(text.contains("outstanding:2026-01-12"), "{text}");
}

/// A transfer whose two halves the file says differently is written twice. Both
/// accounts are off by it, though every record is there.
#[tokio::test]
async fn a_transfer_that_is_written_twice_is_said_of_both_accounts() {
    let out = record("1/5/26", "-200.00", "X", "Transfer", "[Savings]");
    // A month later, so nothing shows that they are one.
    let back = record("2/7/26", "200.00", "X", "Transfer", "[Checking]");
    let file = registers(&[
        (
            "Checking",
            &format!("{}{out}", opening("Checking", "1000.00")),
        ),
        ("Savings", &format!("{}{back}", opening("Savings", "50.00"))),
    ]);
    let tree = Tree::with_journal(&aliases());
    let [before, after, again] = balances(&tree, &file).await;
    for (sums, verb) in [(&before, "will show"), (&after, "shows")] {
        let [checking, savings] = off(sums)[..] else {
            panic!("{sums:?}");
        };
        assert_eq!(checking["account"], CHECKING);
        assert_eq!(checking["names"], json!(["Checking"]));
        assert_eq!(
            [
                &checking["inFile"],
                &checking["inBooks"],
                &checking["difference"]
            ],
            ["$800.00", "$600.00", "$-200.00"]
        );
        assert_eq!(
            [
                &savings["inFile"],
                &savings["inBooks"],
                &savings["difference"]
            ],
            ["$250.00", "$450.00", "$200.00"]
        );
        assert_eq!(
            checking["message"],
            format!(
                "Checking {verb} $200.00 less than in the app it came from. 1 transfer is in it \
                 twice, because its two halves are more than two weeks apart."
            )
        );
        assert_eq!(checking["isKnown"], false);
        assert_eq!(whys(checking), ["twice"]);
        assert_eq!(checking["records"][0]["date"], "2/7/26");
        assert_eq!(savings["records"][0]["date"], "1/5/26");
    }
    assert_eq!(off(&again).len(), 2, "{again:?}");
}

/// The bank took a fee, or the other account has other money, so the halves differ.
/// That they are near each other shows what they are.
#[tokio::test]
async fn halves_of_two_amounts_are_said_to_be_one_transfer() {
    let out = |day: u32, amount: &str| {
        record(&format!("1/{day}/26"), amount, "", "Transfer", "[Savings]")
    };
    let back = |day: u32, amount: &str| {
        record(&format!("1/{day}/26"), amount, "", "Transfer", "[Checking]")
    };
    let of = |checking: &[String], savings: &[String]| {
        registers(&[
            ("Checking", &checking.concat()),
            ("Savings", &savings.concat()),
        ])
    };
    let different = "its two halves have different amounts.";
    for (file, whys_of, words) in [
        (
            of(&[out(5, "-100.00")], &[back(7, "85.00")]),
            "twice",
            different,
        ),
        // Too far from each other to be one.
        (
            of(&[out(5, "-100.00")], &[back(25, "85.00")]),
            "one-sided",
            "own list in the file.",
        ),
        // One goes out and one comes back.
        (
            of(&[out(5, "-100.00")], &[back(7, "-85.00")]),
            "one-sided",
            "own list in the file.",
        ),
    ] {
        let tree = Tree::with_journal(&aliases());
        for sums in balances(&tree, &file).await {
            assert_eq!(off(&sums).len(), 2, "{sums:?}");
            for sum in &sums {
                assert_eq!(whys(sum), [whys_of], "{sum}");
                let message = sum["message"].as_str().expect("words");
                assert!(message.ends_with(words), "{message}");
            }
        }
    }
}

/// `count` transfers to savings of one amount, `step` days apart, that each take `lag`
/// days: the two registers, a file each.
fn regular(count: usize, step: usize, lag: usize) -> [String; 2] {
    let day = |at: usize| {
        let day = at * step + 1;
        format!("{}/{}/26", 1 + day / 28, 1 + day % 28)
    };
    let all = |late: usize, amount: &str, to: &str| -> String {
        (0..count)
            .map(|at| {
                let whole = day(at);
                let (month, rest) = whole.split_once('/').expect("a day");
                let (days, year) = rest.split_once('/').expect("a year");
                let days = days.parse::<usize>().expect("a number") + late;
                record(&format!("{month}/{days}/{year}"), amount, "", "Save", to)
            })
            .collect()
    };
    [
        registers(&[("Checking", &all(0, "-100.00", "[Savings]"))]),
        registers(&[("Savings", &all(lag, "100.00", "[Checking]"))]),
    ]
}

/// A weekly transfer that takes some days has another one's half nearer than its own.
#[tokio::test]
async fn regular_transfers_are_there_once_from_one_file_or_two() {
    for (count, step, lag) in [(4, 7, 4), (4, 7, 6), (3, 7, 8), (2, 14, 13)] {
        let [checking, savings] = regular(count, step, lag);
        let all = format!("{checking}{savings}");
        for files in [
            vec![&all],
            vec![&checking, &savings],
            vec![&savings, &checking],
        ] {
            let tree = Tree::with_journal(&aliases());
            for file in files {
                import_all(&tree, &[file]).await;
            }
            let what = format!("every {step} days, {lag} later\n{}", tree.journal_text());
            let total = (100 * count).to_string();
            assert_eq!(held_in(&tree, SAVINGS), total, "{what}");
            assert_eq!(held_in(&tree, CHECKING), format!("-{total}"), "{what}");
            assert_eq!(sound(&tree).transactions.len(), count, "{what}");
            assert_all_there(&tree, &[&all, &checking, &savings]).await;
        }
    }
}

/// `file` with the records of one account that are `at` these places reconciled.
fn reconciled_at(file: &str, at: &[usize]) -> String {
    let mut records = file.split("\nC\n").enumerate();
    let (_, first) = records.next().expect("a file");
    records.fold(first.to_string(), |text, (place, rest)| {
        let mark = if at.contains(&(place - 1)) { "X" } else { "" };
        format!("{text}\nC{mark}\n{rest}")
    })
}

/// A weekly transfer that takes exactly a week comes on the day that the next one
/// goes. Those of one day are one, so the first and the last are left, and the
/// balances say so. A later export marks each on its own day.
#[tokio::test]
async fn a_transfer_that_takes_as_long_as_its_period_keeps_its_day() {
    let [checking, savings] = regular(4, 7, 7);
    let all = format!("{checking}{savings}");
    for files in [
        vec![&all],
        vec![&checking, &savings],
        vec![&savings, &checking],
    ] {
        for (at, day, statement) in [
            (&[0, 1][..], "2026-01-09", "statement:-200.00,"),
            (&[1], "2026-01-09", "statement:-100.00,"),
            (&[3], "2026-01-23", "statement:-100.00,"),
        ] {
            let tree = Tree::with_journal(&aliases());
            for file in &files {
                import_all(&tree, &[file]).await;
            }
            let text = tree.journal_text();
            assert!(!text.contains("date:"), "{text}");
            assert_eq!(sound(&tree).transactions.len(), 5, "{text}");
            let marked = format!("{}{savings}", reconciled_at(&checking, at));
            let said = import_and_fill(&tree, &marked).await;
            for sum in said["arrival"]["balances"].as_array().expect("sums") {
                assert_eq!(whys(sum), ["twice"], "{sum}\n{text}");
            }
            let text = tree.journal_text();
            let written = text.lines().find(|line| line.contains("Statement balance"));
            let written = written.expect("a statement");
            assert!(written.starts_with(day), "{at:?}\n{text}");
            assert!(written.contains(statement), "{at:?}\n{text}");
        }
    }
}

/// Savings begins a week later than checking, and checking ends a week before it. What
/// each has on the days of both stays together.
#[tokio::test]
async fn a_day_that_one_register_lacks_moves_no_other_transfer() {
    let [checking, savings] = regular(5, 7, 0);
    let without = |file: &str, at: usize| {
        let (start, records) = file.split_at(file.find("\nD1/").expect("a record") + 1);
        let mut records: Vec<&str> = records.split_inclusive("^\n").collect();
        records.remove(at);
        format!("{start}{}", records.concat())
    };
    let file = format!("{}{}", without(&checking, 4), without(&savings, 0));
    let tree = Tree::with_journal(&aliases());
    import_all(&tree, &[&file]).await;
    let text = tree.journal_text();
    assert_eq!(sound(&tree).transactions.len(), 5, "{text}");
    assert!(!text.contains("date:"), "{text}");
}

/// Two transfers of a day, one of them in a paycheck. Each record of savings is known
/// as the one it is, so a mark on either is on one line.
#[tokio::test]
async fn each_of_a_days_equal_transfers_has_an_id_of_its_own() {
    let paycheck = "D1/5/26\nT900.00\nPAcme Payroll\nS[Savings]\n$-100.00\nSSalary\n\
                    $1000.00\n^\n";
    let out = record("1/5/26", "-100.00", "", "Save", "[Savings]");
    let back = |mark: &str| record("1/5/26", "100.00", mark, "Save", "[Checking]");
    let file = |records: &str, marks: &[&str]| {
        let came: String = marks.iter().map(|mark| back(mark)).collect();
        [("Checking", records), ("Savings", &came)].map(|one| registers(&[one]))
    };
    for records in [format!("{paycheck}{out}"), format!("{out}{paycheck}")] {
        for (before, after, count) in [
            (&["", ""][..], &["X", ""][..], 1),
            (&["", ""], &["", "X"], 1),
            (&["", ""], &["X", "X"], 2),
            (&["X", ""], &["X", "X"], 2),
            (&[""], &["X"], 1),
        ] {
            let [checking, came] = file(&records, before);
            let whole = format!("{checking}{came}");
            for files in [vec![&whole], vec![&checking, &came], vec![&came, &checking]] {
                let tree = Tree::with_journal(&aliases());
                for file in &files {
                    import_all(&tree, &[file]).await;
                }
                let first = tree.journal_text();
                let [_, came] = file(&records, after);
                // The same from a file of savings alone.
                for file in [&format!("{checking}{came}"), &came] {
                    import_and_fill(&tree, file).await;
                }
                let text = tree.journal_text();
                let what = format!("{before:?} {after:?}\n{first}\n{text}");
                let reconciled = later::reconciled_in(&tree, SAVINGS);
                let sum = 100 * i64::try_from(count).expect("small");
                assert_eq!(reconciled, (count, sum), "{what}");
                assert_eq!(held_in(&tree, SAVINGS), "200", "{what}");
                let ids = text.match_indices("qif-").map(|(at, _)| &text[at..at + 20]);
                let all: Vec<&str> = ids.collect();
                let once: std::collections::HashSet<&&str> = all.iter().collect();
                assert_eq!(all.len(), once.len(), "{what}");
            }
        }
    }
}

/// Money goes to savings and comes back, and each half is weeks from the other. What
/// the accounts come to is right, and what they had in between isn't.
#[tokio::test]
async fn transfers_that_are_written_twice_are_said_when_they_cancel_out() {
    let file = registers(&[
        (
            "Checking",
            &[
                opening("Checking", "1000.00"),
                record("2/1/26", "-300.00", "", "Transfer", "[Savings]"),
                record("6/1/26", "300.00", "", "Transfer", "[Savings]"),
            ]
            .concat(),
        ),
        (
            "Savings",
            &[
                opening("Savings", "500.00"),
                record("2/21/26", "300.00", "", "Transfer", "[Checking]"),
                record("6/21/26", "-300.00", "", "Transfer", "[Checking]"),
            ]
            .concat(),
        ),
    ]);
    let tree = Tree::with_journal(&aliases());
    for sums in balances(&tree, &file).await {
        assert_eq!(sums.len(), 2, "{sums:?}");
        for sum in &sums {
            assert_eq!(sum["difference"], Value::Null, "{sum}");
            assert_eq!(sum["isKnown"], false, "{sum}");
            assert_eq!(whys(sum), ["twice", "twice"], "{sum}");
            assert_eq!(
                sum["message"],
                "2 transfers are in it twice, because their two halves are more than two \
                 weeks apart. They cancel out, so what it comes to is right, but not what it had \
                 in between."
            );
        }
    }
}

/// A file that is imported again says what it did the first time: the person changed
/// nothing.
#[tokio::test]
async fn a_difference_the_import_made_is_not_the_persons() {
    let paycheck = "D1/5/26\nT800.00\nPAcme Payroll\nS[Savings]\n$-100.00\nS[Savings]\n\
                    $-100.00\nSSalary\n$1000.00\n^\n";
    let file = registers(&[
        (
            "Checking",
            &format!("{}{paycheck}", opening("Checking", "1000.00")),
        ),
        (
            "Savings",
            &format!("{}{}", opening("Savings", "50.00"), into_savings("")),
        ),
    ]);
    let tree = Tree::with_journal(&aliases());
    let [before, after, again] = balances(&tree, &file).await;
    for sums in [&before, &after, &again] {
        let [savings] = off(sums)[..] else {
            panic!("{sums:?}");
        };
        assert_eq!(savings["account"], SAVINGS);
        assert_eq!(savings["difference"], "$100.00", "{savings}");
        assert_eq!(savings["isKnown"], false, "{savings}");
        assert_eq!(whys(savings), ["one-sided"], "{savings}");
        let message = savings["message"].as_str().expect("words");
        assert!(!message.contains("you changed"), "{message}");
    }
}

/// The other account's register doesn't have the transfer.
#[tokio::test]
async fn a_transfer_that_one_register_lacks_is_said_of_that_account() {
    let out = record("1/5/26", "-200.00", "", "Transfer", "[Savings]");
    let file = registers(&[
        (
            "Checking",
            &format!("{}{out}", opening("Checking", "1000.00")),
        ),
        ("Savings", &opening("Savings", "50.00")),
    ]);
    let tree = Tree::with_journal(&aliases());
    for sums in balances(&tree, &file).await {
        let [savings] = off(&sums)[..] else {
            panic!("{sums:?}");
        };
        assert_eq!(savings["difference"], "$200.00");
        assert_eq!(savings["isKnown"], false);
        assert_eq!(whys(savings), ["one-sided"]);
    }
}

/// What a person typed, and the file has too: money that is there twice though
/// nothing of the file is missing.
#[tokio::test]
async fn what_was_there_already_counts() {
    let typed = format!(
        "{}2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    \
         income:salary\n\n2026-01-06 deposit\n    {SAVINGS}  $100.00\n    income:salary\n",
        aliases()
    );
    let file = registers(&[
        (
            "Checking",
            &format!("{}{}", opening("Checking", "10.00"), split_paycheck("")),
        ),
        (
            "Savings",
            &format!(
                "{}{}{}",
                opening("Savings", "5.00"),
                into_savings(""),
                record("1/20/26", "1.00", "", "Interest", "Salary")
            ),
        ),
    ]);
    // By default the paycheck is the typed one, and the deposit is its transfer.
    let tree = Tree::with_journal(&typed);
    let stage_id = stage_text(&tree, &file).await;
    let shown = preview(&tree, &stage_id).await;
    let sums = shown["arrival"]["balances"]
        .as_array()
        .expect("sums")
        .clone();
    assert!(off(&sums).is_empty(), "{sums:?}");

    // Added all the same, each is there twice.
    let result = commit(&tree, &stage_id).await;
    let sums = result["arrival"]["balances"]
        .as_array()
        .expect("sums")
        .clone();
    let [checking, savings] = off(&sums)[..] else {
        panic!("{sums:?}");
    };
    assert_eq!(checking["difference"], "$900.00");
    assert_eq!(savings["difference"], "$100.00");
    assert_eq!(savings["isKnown"], false);
    assert_eq!(
        savings["records"],
        json!([{
            "line": null, "date": "2026-01-06", "payee": "deposit", "amount": "$100.00",
            "why": "again",
        }])
    );

    // What the file doesn't have is the person's to know.
    let other = format!(
        "{}2026-01-10 Cash back\n    {SAVINGS}  $3.00\n    income:salary\n",
        aliases()
    );
    let tree = Tree::with_journal(&other);
    for sums in balances(&tree, &file).await {
        let [savings] = off(&sums)[..] else {
            panic!("{sums:?}");
        };
        assert_eq!(savings["isKnown"], true, "{savings}");
        assert_eq!(whys(savings), ["other"]);
        let message = savings["message"].as_str().expect("words");
        assert!(
            message.ends_with("1 entry in it isn't in the file."),
            "{message}"
        );
    }
}

/// A register that starts with its opening balance has nothing before that, so what the
/// journal has there counts. Without one it starts somewhere, and nothing is known of
/// the time before.
#[tokio::test]
async fn what_is_before_an_opening_balance_counts() {
    let typed = format!(
        "{}2025-12-20 Before\n    {SAVINGS}  $7.00\n    income:salary\n",
        aliases()
    );
    let saved = record("1/20/26", "1.00", "", "Interest", "Salary");
    let whole = format!("{}{saved}", opening("Savings", "5.00"));
    for (records, extra) in [(&whole, Some("$7.00")), (&saved, None)] {
        let tree = Tree::with_journal(&typed);
        for sums in balances(&tree, &registers(&[("Savings", records)])).await {
            assert_eq!(sums[0]["difference"].as_str(), extra, "{sums:?}");
            assert_eq!(sums[0]["isKnown"], true, "{sums:?}");
        }
    }
}

/// Of two files that don't have the same days, the second can't show that it has the
/// other half of a transfer in the first: that is from before or after all it has. The
/// account has the money twice then, so the page says what it can't tell.
#[tokio::test]
async fn a_half_from_days_that_the_file_has_nothing_of_is_said() {
    let out = |day: u32| {
        let save = record(&format!("1/{day}/26"), "-100.00", "", "Save", "[Savings]");
        registers(&[("Checking", &save)])
    };
    let back = |day: u32, amount: &str| {
        let save = record(&format!("1/{day}/26"), amount, "", "Save", "[Checking]");
        registers(&[("Savings", &save)])
    };
    for (first, second, held, amount) in [
        // Too far from each other to be joined, with the other half after or before.
        (back(25, "100.00"), out(5), "-200", "$-100.00"),
        (out(5), back(25, "100.00"), "200", "$100.00"),
        // Near, but the bank kept a fee.
        (back(7, "98.00"), out(5), "-198", "$-98.00"),
    ] {
        let tree = Tree::with_journal(&aliases());
        import_all(&tree, &[&first]).await;
        let [before, after, again] = balances(&tree, &second).await;
        let account = before[0]["account"].as_str().expect("an account");
        assert_eq!(held_in(&tree, account), held, "{}", tree.journal_text());
        for sums in [before, after, again] {
            assert_eq!(sums[0]["difference"], Value::Null, "{sums:?}");
            assert_eq!(whys(&sums[0]), ["outside"], "{sums:?}");
            assert_eq!(sums[0]["records"][0]["amount"], amount, "{sums:?}");
            assert_eq!(
                sums[0]["message"],
                "1 entry from before or after the days in this file looks like one in it, or \
                 like the other half of a transfer in it. If it is, it is there twice."
            );
        }
    }
}

/// A bank has a payment some days later than the person wrote it down, and that can be
/// after the last day in the file.
#[tokio::test]
async fn an_entry_of_the_bank_from_after_the_last_day_is_said() {
    let file = registers(&[("Checking", &record("1/5/26", "-30.00", "", "Cafe", "Food"))]);
    for (id, day, amount, is_said) in [
        ("", "07", "-30.00", true),
        ("  ; id:FIT-1", "07", "-30.00", true),
        ("  ; id:FIT-1", "11", "-30.00", false),
        ("  ; id:FIT-1", "07", "-31.00", false),
        // An earlier file's is another coffee.
        ("  ; id:qif-0123456789abcdef", "07", "-30.00", false),
    ] {
        let tree = Tree::with_journal(&format!(
            "{}2026-01-{day} CAFE 0042{id}\n    {CHECKING}  ${amount}\n    unknown\n",
            aliases()
        ));
        for sums in balances(&tree, &file).await {
            let whys = whys(&sums[0]);
            assert_eq!(whys == ["outside"], is_said, "{id} {day}: {sums:?}");
            assert_eq!(sums[0]["difference"], Value::Null, "{sums:?}");
        }
    }
}

/// What a file of the account itself had is known, so the next month's says nothing of
/// it, whichever account comes first. The days it had are those of its own records.
#[tokio::test]
async fn a_half_that_an_earlier_file_had_is_not_said_again() {
    let month = |month: u32| {
        let of = |amount: &str, other: &str| {
            let on = |day: u32, amount: &str, payee: &str, other: &str| {
                record(&format!("{month}/{day}/26"), amount, "", payee, other)
            };
            let save = [3, 17].map(|day| on(day, amount, "Save", other)).concat();
            let bonus = [1, 28].map(|day| on(day, "1.00", "Bonus", "Salary"));
            format!("{}{save}{}", bonus[0], bonus[1])
        };
        let checking = registers(&[("Checking", &of("-100.00", "[Savings]"))]);
        let savings = registers(&[("Savings", &of("100.00", "[Checking]"))]);
        [checking, savings]
    };
    let [[checking, savings], [checking_2, savings_2]] = [month(1), month(2)];
    for files in [
        [&checking, &savings, &checking_2, &savings_2],
        [&savings, &checking, &savings_2, &checking_2],
        [&savings, &checking, &checking_2, &savings_2],
    ] {
        let tree = Tree::with_journal(&aliases());
        for file in files {
            for sums in balances(&tree, file).await {
                assert_eq!(sums[0]["message"], "", "{sums:?}");
            }
        }
        assert_eq!(held_in(&tree, SAVINGS), "404", "{}", tree.journal_text());
    }
}

/// A file with a bit of everything that is right says nothing.
#[tokio::test]
async fn nothing_is_said_of_accounts_that_are_right() {
    let journal = format!(
        "{EQUITY}commodity $1000.00\n\
                   alias Checking = assets:bank:checking\n\
                   alias Old = assets:bank:checking\n\
                   alias Savings = assets:bank:savings\n\
                   alias Closed = assets:closed\n\
                   alias Broker = assets:broker\n\
                   alias Salary = income:salary\n\
                   alias Food = expenses:food\n\
                   alias Broker:ACME = assets:broker:acme\n\
                   alias Investment Income:Dividends = income:dividends\n\
                   alias Investment Expenses:Commissions = expenses:commissions\n\n"
    );
    let checking = [
        opening("Checking", "1000.00"),
        split_paycheck("X"),
        // Two equal lines for one account.
        "D1/6/26\nT-20.00\nPTwo pots\nS[Savings]\n$-10.00\nS[Savings]\n$-10.00\n^\n".to_string(),
        // A correction, which names its own account.
        record("1/7/26", "-3.00", "", "Balance Adjustment", "[Checking]"),
        record("1/8/26", "-40.00", "", "To closed", "[Closed]"),
        record("1/9/26", "-500.00", "", "To broker", "[Broker]"),
        record("1/10/26", "-60.00", "", "Market", "Food"),
        record("1/11/26", "-15.00", "", "Over", "[Old]"),
        record("1/12/26", "25.00", "", "Dividend", "[Broker]"),
        record("1/13/26", "-100.00", "", "Bought", "[Broker]"),
    ];
    let old = [
        opening("Old", "15.00"),
        record("1/11/26", "15.00", "", "Over", "[Checking]"),
    ];
    let savings = [
        opening("Savings", "5.00"),
        into_savings("X"),
        record("1/6/26", "10.00", "", "Two pots", "[Checking]"),
        record("1/6/26", "10.00", "", "Two pots", "[Checking]"),
    ];
    let broker = "!Account\nNBroker\nTInvst\n^\n!Type:Invst\n\
        D1/9/26\nNXIn\nT500.00\nL[Checking]\n^\n\
        D1/10/26\nNBuy\nYACME\nI10.00\nQ20\nT204.95\nO4.95\n^\n\
        D1/13/26\nNBuyX\nYACME\nI10.00\nQ10\nT100.00\nL[Checking]\n$100.00\n^\n\
        D1/14/26\nNSell\nYACME\nI11.00\nQ1\nT11.00\n^\n\
        D1/15/26\nNDiv\nYACME\nT5.00\n^\n\
        D1/12/26\nNDivX\nYACME\nT25.00\nL[Checking]\n$25.00\n^\n\
        D1/16/26\nNReinvDiv\nYACME\nI10.00\nQ1\nT10.00\n^\n\
        D1/17/26\nNMiscExp\nT1.50\nLFood\n^\n\
        D1/18/26\nNShrsIn\nYACME\nQ5\nI10.00\n^\n";
    let file = format!(
        "{}{broker}",
        registers(&[
            ("Checking", &checking.concat()),
            ("Old", &old.concat()),
            ("Savings", &savings.concat()),
        ])
    );
    let tree = Tree::with_journal(&journal);
    for sums in balances(&tree, &file).await {
        assert!(off(&sums).is_empty(), "{:?}", off(&sums));
        assert!(sums.iter().all(|sum| sum["message"] == ""), "{sums:?}");
        assert_eq!(sums.len(), 3, "{sums:?}");
        let broker = sums.iter().find(|sum| sum["account"] == "assets:broker");
        assert_eq!(broker.expect("broker")["inFile"], "$309.55");
    }
}

/// A person who changes an entry, or leaves out what can't be read, knows that.
#[tokio::test]
async fn what_a_person_knows_of_is_said_and_is_no_fault() {
    let records = [
        opening("Checking", "1000.00"),
        record("1/5/26", "-10.00", "", "Market", "Food"),
    ];
    let file = registers(&[("Checking", &records.concat())]);
    let tree = Tree::with_journal(&aliases());
    import_all(&tree, &[&file]).await;
    let changed = tree.journal_text().replace("$-10.00", "$-12.00");
    let changed = changed.replace("$10.00", "$12.00");
    let tree = Tree::with_journal(&changed);
    let shown = preview(&tree, &stage_text(&tree, &file).await).await;
    let sum = &shown["arrival"]["balances"][0];
    assert_eq!(sum["difference"], "$-2.00", "{shown}\n{changed}");
    assert_eq!(sum["isKnown"], true, "{sum}");
    let message = sum["message"].as_str().expect("words");
    assert!(message.contains("what you changed"), "{message}");
}

/// A file of one month says nothing of the rest of the account.
#[tokio::test]
async fn a_part_of_a_register_is_compared_with_its_own_days() {
    let january = registers(&[(
        "Checking",
        &[
            opening("Checking", "1000.00"),
            record("1/5/26", "-10.00", "", "Market", "Food"),
        ]
        .concat(),
    )]);
    let february = registers(&[(
        "Checking",
        &record("2/5/26", "-10.00", "", "Market", "Food"),
    )]);
    let tree = Tree::with_journal(&aliases());
    for file in [&january, &february] {
        for sums in balances(&tree, file).await {
            assert_eq!(sums.len(), 1, "{sums:?}");
            assert!(off(&sums).is_empty(), "{sums:?}");
        }
    }
}

/// An entry of one account in a category that goes to another account's.
#[tokio::test]
async fn a_category_that_goes_to_an_account_with_a_register_is_said() {
    let journal = format!("{}alias Set aside = assets:bank:savings\n\n", aliases());
    let file = registers(&[
        (
            "Checking",
            &record("1/5/26", "-10.00", "", "Pot", "Set aside"),
        ),
        ("Savings", &opening("Savings", "5.00")),
    ]);
    let tree = Tree::with_journal(&journal);
    for sums in balances(&tree, &file).await {
        let [savings] = off(&sums)[..] else {
            panic!("{sums:?}");
        };
        assert_eq!(whys(savings), ["category"], "{savings}");
        assert_eq!(savings["difference"], "$10.00");
    }
}

/// The savings register of [`days_apart`], and the checking one.
fn days_apart(mark: &str) -> (String, String) {
    let out = record("1/5/26", "-200.00", mark, "To savings", "[Savings]");
    let back = record("1/7/26", "200.00", mark, "From checking", "[Checking]");
    let end = |amount| record("1/20/26", amount, "", "Interest", "Salary");
    (
        [opening("Checking", "1000.00"), out, end("1.00")].concat(),
        [opening("Savings", "50.00"), back, end("2.00")].concat(),
    )
}

/// What each account comes to by a day, as hledger says it.
fn by_day(tree: &Tree, before: &str) {
    for hledger in HLEDGERS {
        for (account, sum) in [(CHECKING, "$801.00"), (SAVINGS, "$252.00")] {
            let said = hledger_says(tree, hledger, &["bal", "-N", account]);
            assert!(said.is_none_or(|said| said.contains(sum)), "{account}");
        }
        let said = hledger_says(tree, hledger, &["bal", "-N", "-e", before, SAVINGS]);
        let had = said.is_none_or(|said| said.contains("$50.00") && !said.contains("$250.00"));
        assert!(had, "savings has it on its own day");
    }
}

/// The bank has the second half of a transfer days after the first.
#[tokio::test]
async fn halves_of_other_days_are_one_entry() {
    for mark in ["X", ""] {
        let (checking, savings) = days_apart(mark);
        for names in [["Checking", "Savings"], ["Savings", "Checking"]] {
            let of = |name| {
                if name == "Checking" {
                    &checking
                } else {
                    &savings
                }
            };
            let file = registers(&names.map(|name| (name, of(name).as_str())));
            let tree = Tree::with_journal(&aliases());
            for sums in balances(&tree, &file).await {
                assert_eq!(sums.len(), 2);
                assert!(off(&sums).is_empty(), "{sums:?}");
            }
            let text = tree.journal_text();
            assert_eq!(text.matches("200.00").count(), 2, "{text}");
            assert!(text.contains("date:2026-01-07"), "{text}");
            by_day(&tree, "2026-01-07");

            // Each register by itself has nothing new after that.
            for name in names {
                let shown = preview(
                    &tree,
                    &stage_text(&tree, &registers(&[(name, of(name))])).await,
                )
                .await;
                assert_eq!(shown["idMatches"]["new"], 0, "{name} {shown}");
            }
            // The statement of each has what its register says is on it.
            if mark == "X" {
                let through: Vec<&str> = text.lines().filter(|line| line.contains("= $")).collect();
                assert_eq!(through.len(), 2, "{text}");
                assert!(
                    through.iter().any(|line| line.contains("= $800.00")),
                    "{text}"
                );
                assert!(
                    through.iter().any(|line| line.contains("= $250.00")),
                    "{text}"
                );
            }
        }
    }
}

/// The same, with the registers in files of their own.
#[tokio::test]
async fn halves_of_other_days_from_two_files_are_one_entry() {
    for mark in ["X", ""] {
        let (checking, savings) = days_apart(mark);
        let checking = registers(&[("Checking", &checking)]);
        let savings = registers(&[("Savings", &savings)]);
        let both = format!("{checking}{savings}");
        for files in [
            [&checking, &savings],
            [&savings, &checking],
            [&checking, &both],
            [&savings, &both],
        ] {
            let tree = Tree::with_journal(&aliases());
            import_all(&tree, &files.map(String::as_str)).await;
            sound(&tree);
            let text = tree.journal_text();
            assert_eq!(text.matches("200.00").count(), 2, "{text}");
            // One that was there keeps what it has.
            if files != [&checking, &both] {
                assert!(text.contains("date:"), "{text}");
            }
            for file in [&checking, &savings, &both] {
                let shown = preview(&tree, &stage_text(&tree, file).await).await;
                assert_eq!(shown["idMatches"]["new"], 0, "{shown}\n{text}");
                let sums = shown["arrival"]["balances"].as_array().expect("sums");
                assert!(off(sums).is_empty(), "{sums:?}\n{text}");
            }
        }
    }
}

/// A paycheck puts two equal amounts in savings, which come on two days. Only the second
/// is on the statement, whichever of them the file has first.
#[tokio::test]
async fn each_half_keeps_its_own_line_of_a_split() {
    let paycheck = "D1/5/26\nT800.00\nPAcme Payroll\nS[Savings]\n$-100.00\nS[Savings]\n\
                    $-100.00\nSSalary\n$1000.00\n^\n";
    let first = record("1/5/26", "100.00", "", "Pay", "[Checking]");
    let second = record("1/8/26", "100.00", "X", "Pay", "[Checking]");
    let end = record("1/20/26", "1.00", "", "Interest", "Salary");
    for savings in [[&first, &second, &end], [&second, &first, &end]] {
        let savings = registers(&[("Savings", &savings.map(String::as_str).concat())]);
        let checking = registers(&[("Checking", paycheck)]);
        let tree = Tree::with_journal(&aliases());
        import_all(&tree, &[&checking, &savings]).await;
        let text = tree.journal_text();
        let of_savings = text
            .lines()
            .filter(|line| line.contains("savings   $100.00"));
        // The one that is left open is the one that came first.
        let open = |line: &str| line.contains("outstanding:") && !line.contains("date: 2026-01-08");
        assert_eq!(
            of_savings.map(open).collect::<Vec<_>>(),
            [true, false],
            "{text}"
        );
        assert_all_there(&tree, &[&savings, &checking, &savings]).await;
    }
}

/// A paycheck goes over two transfers of two days. The one on a statement stays on it,
/// whatever day the other one has, and the entry has each id once.
#[tokio::test]
async fn a_statement_keeps_its_line_when_the_other_transfer_has_another_day() {
    let paycheck = "D1/5/26\nT700.00\nPAcme Payroll\nS[Visa]\n$-200.00\nS[Savings]\n\
                    $-100.00\nSSalary\n$1000.00\n^\n";
    let days = [
        record("1/2/26", "1.00", "", "Start", "Salary"),
        record("1/12/26", "200.00", "", "Pay", "[Checking]"),
    ];
    let visa = registers(&[("Visa", &days.concat())]);
    let end = record("1/6/26", "1.00", "", "Interest", "Salary");
    let saved = record("1/5/26", "100.00", "X", "Pay", "[Checking]");
    let savings = registers(&[("Savings", &format!("{saved}{end}"))]);
    let checking = registers(&[("Checking", paycheck)]);
    let all = format!("{visa}{savings}{checking}");
    let tree = Tree::with_journal(&format!("alias Visa = liabilities:visa\n{}", aliases()));
    import_all(&tree, &[&visa, &savings, &all]).await;
    let text = tree.journal_text();
    let saved = text
        .lines()
        .find(|line| line.contains("savings") && line.contains("$100.00"));
    assert!(!saved.expect("a line").contains("outstanding"), "{text}");
    let paycheck = text.lines().find(|line| line.contains("Acme Payroll"));
    let mut ids: Vec<&str> = paycheck.expect("an entry").split("id:").skip(1).collect();
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup_by_key(|id| id.trim_matches([' ', ',']));
    assert_eq!((count, ids.len()), (3, 3), "{text}");
    assert_all_there(&tree, &[&savings, &visa, &all]).await;
}

/// A transfer that is there twice is on the statement once: the file of both accounts,
/// which knows that they are one, doesn't mark the other entry too.
#[tokio::test]
async fn a_transfer_that_is_there_twice_is_reconciled_once() {
    let paycheck = "D1/5/26\nT900.00\nPAcme Payroll\nS[Savings]\n$-100.00\nSSalary\n\
                    $1000.00\n^\n";
    let checking = registers(&[("Checking", paycheck)]);
    let pay = record("1/14/26", "100.00", "X", "Pay", "[Checking]");
    let savings = registers(&[("Savings", &pay)]);
    let all = format!("{checking}{savings}");
    let tree = Tree::with_journal(&aliases());
    import_all(&tree, &[&checking, &savings]).await;
    assert_eq!(held_in(&tree, SAVINGS), "200", "{}", tree.journal_text());
    assert_nothing_new(&tree, &[&all, &savings, &checking], false).await;
}

/// The mark of one that is there twice goes to the entry that is the record's own.
#[tokio::test]
async fn a_later_mark_of_a_transfer_that_is_there_twice_is_kept() {
    let paycheck = "D1/5/26\nT900.00\nPAcme Payroll\nS[Savings]\n$-100.00\nSSalary\n\
                    $1000.00\n^\n";
    let checking = registers(&[("Checking", paycheck)]);
    let savings = |mark: &str| {
        let pay = record("1/14/26", "100.00", mark, "Pay", "[Checking]");
        registers(&[("Savings", &pay)])
    };
    let tree = Tree::with_journal(&aliases());
    import_all(&tree, &[&checking, &savings("")]).await;
    let all = format!("{checking}{}", savings("X"));
    import_and_fill(&tree, &all).await;
    let text = tree.journal_text();
    assert!(text.contains("2026-01-14 * Statement balance"), "{text}");
    assert!(text.contains("statement:100.00"), "{text}");
    assert_nothing_new(&tree, &[&all, &savings("X"), &checking], false).await;
}

/// A file of one account can't see how another spells its name: `L[checking]`.
#[tokio::test]
async fn a_name_in_other_letters_is_the_same_account() {
    let journal = format!("{}alias checking = {CHECKING}\n", aliases());
    let out = record("1/5/26", "-100.00", "", "Save", "[Savings]");
    let back = record("1/5/26", "100.00", "", "Save", "[checking]");
    let paycheck = "D1/5/26\nT900.00\nPAcme Payroll\nS[Savings]\n$-100.00\nSSalary\n\
                    $1000.00\n^\n";
    for (checking, savings) in [(&*out, &back), (paycheck, &back)] {
        let checking = registers(&[("Checking", checking)]);
        let savings = registers(&[("Savings", savings)]);
        let all = format!("{checking}{savings}");
        for files in [
            [&checking, &savings],
            [&savings, &checking],
            [&all, &savings],
        ] {
            let tree = Tree::with_journal(&journal);
            import_all(&tree, &files.map(String::as_str)).await;
            let text = tree.journal_text();
            assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
            assert_eq!(sound(&tree).transactions.len(), 1, "{text}");
            assert_all_there(&tree, &[&savings, &checking, &all]).await;
        }
    }
}

/// Where neither file has the other's day, nothing says that they are the same. One that
/// does has no other transfer that it could be.
#[tokio::test]
async fn a_half_of_another_day_that_can_be_another_transfer_is_asked_about() {
    let (checking, _) = days_apart("");
    let out = record("1/5/26", "-200.00", "", "To savings", "[Savings]");
    let back = record("1/7/26", "200.00", "", "From checking", "[Checking]");
    for (first, counts) in [(out, [1, 1]), (checking, [0, 0])] {
        let tree = Tree::with_journal(&aliases());
        import_all(&tree, &[&registers(&[("Checking", &first)])]).await;
        let stage_id = stage_text(&tree, &registers(&[("Savings", &back)])).await;
        let shown = preview(&tree, &stage_id).await;
        let said = [&shown["idMatches"]["new"], &shown["similar"]];
        assert_eq!(said, counts, "{shown}");
    }
}

/// Each half was an entry by itself in books that an earlier version wrote.
#[tokio::test]
async fn halves_that_are_there_twice_are_named() {
    let (checking, savings) = days_apart("");
    let tree = Tree::with_journal(&aliases());
    let mut texts = Vec::new();
    for file in [("Checking", &checking), ("Savings", &savings)] {
        let one = Tree::with_journal(&aliases());
        import_all(&one, &[&registers(&[(file.0, file.1)])]).await;
        texts.push(one.journal_text().replacen(&aliases(), "", 1));
    }
    let tree = {
        drop(tree);
        Tree::with_journal(&format!("{}{}", aliases(), texts.concat()))
    };
    let file = registers(&[("Checking", &checking), ("Savings", &savings)]);
    let shown = preview(&tree, &stage_text(&tree, &file).await).await;
    let sums = shown["arrival"]["balances"].as_array().expect("sums");
    let [checking, savings] = off(sums)[..] else {
        panic!("{sums:?}");
    };
    assert_eq!(
        [whys(checking), whys(savings)],
        [["again"], ["again"]],
        "{shown}"
    );
}

/// A person can copy an entry, id and all.
#[tokio::test]
async fn an_entry_that_is_there_twice_with_one_id_is_named() {
    let (checking, _) = days_apart("");
    let file = registers(&[("Checking", &checking)]);
    let one = Tree::with_journal(&aliases());
    import_all(&one, &[&file]).await;
    let text = one.journal_text().replacen(&aliases(), "", 1);
    let copied = text.split("\n\n").last().expect("an entry");
    let tree = Tree::with_journal(&format!("{}{text}\n{copied}", aliases()));
    let shown = preview(&tree, &stage_text(&tree, &file).await).await;
    let sums = shown["arrival"]["balances"].as_array().expect("sums");
    let [checking] = off(sums)[..] else {
        panic!("{sums:?}\n{}", tree.journal_text());
    };
    assert_eq!(whys(checking), ["again"], "{shown}");
}

/// A person can copy an entry and then change the first of the two.
#[tokio::test]
async fn an_entry_that_is_there_twice_does_not_stop_an_import() {
    let (checking, savings) = days_apart("");
    let one = Tree::with_journal(&aliases());
    import_all(&one, &[&registers(&[("Savings", &savings)])]).await;
    let text = one.journal_text();
    let transfer = text.split("\n\n").find(|entry| entry.contains("From"));
    let transfer = transfer.expect("the transfer");
    let changed = transfer
        .replacen("$200.00", "$201.00", 1)
        .replace("$-200.00", "$-201.00");
    let tree = Tree::with_journal(&text.replace(transfer, &format!("{changed}\n\n{transfer}")));
    let file = registers(&[("Checking", &checking), ("Savings", &savings)]);
    import_all(&tree, &[&file]).await;
    let text = tree.journal_text();
    assert_eq!(text.matches("200.00").count(), 2, "{text}");
    assert_eq!(text.matches("201.00").count(), 2, "{text}");
}

/// An entry of the same day that a person changed is more like it than one of
/// another day that nobody did.
#[tokio::test]
async fn a_changed_half_of_the_same_day_is_asked_about_first() {
    let moved = |day: &str| record(day, "-200.00", "", "To savings", "[Savings]");
    let tree = Tree::with_journal(&aliases());
    let checking = [moved("1/5/26"), moved("1/7/26")].concat();
    import_all(&tree, &[&registers(&[("Checking", &checking)])]).await;
    let text = tree.journal_text();
    let changed = text.replacen("$200.00", "$199.00\n    expenses:food  $1.00", 1);
    let tree = Tree::with_journal(&changed);
    let end = |day: &str| record(day, "2.00", "", "Interest", "Salary");
    // Split in one part, it has an id of its own.
    let back = "D1/5/26\nT200.00\nPFrom checking\nS[Checking]\n$200.00\n^\n";
    let savings = format!("{}{back}{}", end("1/1/26"), end("1/20/26"));
    let stage_id = stage_text(&tree, &registers(&[("Savings", &savings)])).await;
    let shown = preview(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert_eq!(shown["similar"], 1, "{shown}\n{text}");
}

/// An export of some days starts with no opening balance, whatever its first record is.
/// What is from before that is none of its.
#[tokio::test]
async fn an_export_of_some_days_says_nothing_of_what_was_before() {
    let correction = record("3/1/26", "50.00", "", "Balance Adjustment", "[Checking]");
    let shares = |action: &str| {
        format!(
            "!Account\nNBroker\nTInvst\n^\n!Type:Invst\n\
             D3/1/26\nN{action}\nYACME\nQ5\nI10.00\n^\nD3/2/26\nNMiscExp\nT2.00\nLFood\n^\n"
        )
    };
    for (account, file) in [
        (CHECKING, registers(&[("Checking", &correction)])),
        ("assets:broker", shares("ShrsIn")),
        ("assets:broker", shares("ShrsOut")),
    ] {
        let tree = Tree::with_journal(&format!(
            "{}alias Broker = assets:broker\nalias Broker:ACME = assets:broker:acme\n\n\
             2026-01-05 Before\n    {account}  $70.00\n    income:salary\n",
            aliases()
        ));
        for sums in balances(&tree, &file).await {
            assert_eq!(sums.len(), 1, "{sums:?}");
            assert!(off(&sums).is_empty(), "{sums:?}");
            assert_eq!(sums[0]["fromStart"], false, "{sums:?}");
        }
    }
}

/// One register lacks two transfers, one each way. What it comes to is right.
#[tokio::test]
async fn transfers_that_one_register_lacks_are_said_when_they_cancel_out() {
    let checking = [
        opening("Checking", "1000.00"),
        record("2/1/26", "-300.00", "", "Transfer", "[Savings]"),
        record("6/1/26", "300.00", "", "Transfer", "[Savings]"),
    ];
    let file = registers(&[
        ("Checking", &checking.concat()),
        ("Savings", &opening("Savings", "500.00")),
    ]);
    let tree = Tree::with_journal(&aliases());
    for sums in balances(&tree, &file).await {
        assert!(off(&sums).is_empty(), "{sums:?}");
        let savings = sums.iter().find(|sum| sum["account"] == SAVINGS);
        let savings = savings.expect("savings");
        assert_eq!(whys(savings), ["one-sided", "one-sided"], "{savings}");
        assert_eq!(savings["isKnown"], false, "{savings}");
        assert_eq!(
            savings["message"],
            "2 transfers that other accounts have with it aren't in its own list in the \
             file. They cancel out, so what it comes to is right, but not what it had in between."
        );
    }
}

/// A transfer that its other register lacks, and an entry of the person's that makes up for
/// it. The balance is right because they saw to it, so there is nothing to say.
#[tokio::test]
async fn a_transfer_that_the_person_made_up_for_is_not_said() {
    let moved =
        |day: u32, amount: &str| record(&format!("1/{day}/26"), amount, "", "Moved", "[Savings]");
    let interest = |day: u32| record(&format!("1/{day}/26"), "7.00", "", "Interest", "Salary");
    let savings = interest(2) + &interest(28);
    let correction = "2026-01-06 My correction\n    assets:bank:savings  $-100.00\n    \
                      equity:adjust\n\n";
    for (checking, is_said) in [
        (moved(5, "-100.00"), false),
        // Together they are what the person made up for.
        (moved(5, "-60.00") + &moved(20, "-40.00"), false),
        // Two others that cancel out are still said.
        (
            moved(5, "-100.00") + &moved(9, "-30.00") + &moved(20, "30.00"),
            true,
        ),
    ] {
        let file = registers(&[("Checking", &checking), ("Savings", &savings)]);
        let tree = Tree::with_journal(&format!("{}{correction}", aliases()));
        for sums in balances(&tree, &file).await {
            let sum = sums.iter().find(|sum| sum["account"] == SAVINGS);
            let sum = sum.expect("savings");
            assert_eq!(sum["difference"], Value::Null, "{sum}");
            assert_eq!(sum["isKnown"], !is_said, "{checking}{sum}");
            let whys = whys(sum);
            if is_said {
                assert_eq!(whys, ["one-sided", "one-sided"], "{sum}");
            } else {
                assert!(whys.is_empty() && sum["message"] == "", "{checking}{sum}");
            }
        }
    }
}

/// A fee that is read as money out and is money back, and a transfer that the register
/// lacks. They cancel out, and the person did neither.
#[tokio::test]
async fn a_transfer_that_another_fault_cancels_out_is_said() {
    let invested = |day: u32, action: &str, fields: &str| {
        format!("D1/{day}/26\nN{action}\nYACME\n{fields}^\n")
    };
    let linked = "T-20.00\nL[Checking]\n$20.00\n";
    let out = invested(6, "MiscExpX", linked) + &invested(8, "XOut", linked);
    let fee = invested(8, "MargInt", "T10.00\n");
    let bank = record("1/9/26", "20.00", "", "Broker", "[Broker]")
        + &record("1/11/26", "-20.00", "", "Broker", "[Broker]");
    let file = broker(&(out + &fee)) + &registers(&[("Checking", &bank)]);
    let tree = Tree::with_journal(&format!(
        "{}alias Broker = assets:broker\nalias Investment Expenses = expenses:investments\n\n",
        aliases()
    ));
    let [_, after, _] = balances(&tree, &file).await;
    let sum = after.iter().find(|sum| sum["account"] == "assets:broker");
    let sum = sum.expect("the broker");
    assert_eq!(sum["difference"], Value::Null, "{sum}");
    assert!(whys(sum).contains(&"one-sided"), "{sum}");
    assert_eq!(sum["isKnown"], false, "{sum}");
}

/// What the person typed is there beside the file's own, once in and once out.
#[tokio::test]
async fn entries_that_are_there_again_are_said_when_they_cancel_out() {
    let typed = "2026-01-06 deposit\n    assets:bank:savings  $100.00\n    income:salary\n\n\
                 2026-01-21 groceries\n    assets:bank:savings  $-100.00\n    expenses:food\n\n";
    let savings = [
        record("1/2/26", "1.00", "", "Interest", "Salary"),
        record("1/5/26", "100.00", "", "Gift", "Salary"),
        record("1/20/26", "-100.00", "", "Market", "Food"),
        record("1/28/26", "1.00", "", "Interest", "Salary"),
    ];
    let file = registers(&[("Savings", &savings.concat())]);
    let tree = Tree::with_journal(&format!("{}{typed}", aliases()));
    let said = commit(&tree, &stage_text(&tree, &file).await).await;
    assert_eq!(held_in(&tree, SAVINGS), "2", "{}", tree.journal_text());
    let sum = &said["arrival"]["balances"][0];
    assert_eq!(sum["difference"], Value::Null, "{sum}");
    assert_eq!(sum["isKnown"], false, "{sum}");
    assert_eq!(whys(sum), ["again", "again"], "{sum}");
    assert_eq!(
        sum["message"],
        "2 entries that aren't from the file have the amounts of ones that are, so they may be \
         in it twice. They cancel out, so what it comes to is right, but not what it had in \
         between."
    );
}

/// Ten years of one account, and then a file of another with one transfer between them.
#[tokio::test]
async fn transfers_of_other_years_are_not_halves_of_the_files_one() {
    let save = |(year, month): (u32, u32)| {
        let amount = format!("-{}.00", 100 + month + year % 10);
        record(
            &format!("{month}/5/{year}"),
            &amount,
            "",
            "Save",
            "[Savings]",
        )
    };
    let back = record("12/5/2025", "117.00", "", "Save", "[Checking]");
    let savings = registers(&[("Savings", &back)]);
    let months = (2016..2026).flat_map(|year| (1..=12).map(move |month| (year, month)));
    let of = |months: Vec<(u32, u32)>| months.into_iter().map(save).collect::<String>();
    // The last is the other half of the file's, and isn't there the second time.
    let all: Vec<(u32, u32)> = months.collect();
    for checking in [of(all.clone()), of(all[..119].to_vec())] {
        let tree = Tree::with_journal(&aliases());
        import_all(&tree, &[&registers(&[("Checking", &checking)])]).await;
        for sums in balances(&tree, &savings).await {
            assert_eq!(sums[0]["message"], "", "{}", sums[0]);
        }
    }
}

/// The same amount goes over each month. What has its other half already can be no other's,
/// and a month is too long for a transfer.
#[tokio::test]
async fn the_same_transfer_of_other_months_is_not_a_half() {
    let save = |month: u32| {
        let on = format!("{month}/5/26");
        record(&on, "-100.00", "", "Save", "[Savings]")
    };
    let back =
        |day: &str| registers(&[("Savings", &record(day, "100.00", "", "Save", "[Checking]"))]);
    let checking: String = (1..=6).map(save).collect();
    for (day, is_said) in [("6/5/26", false), ("7/3/26", false), ("6/22/26", true)] {
        let tree = Tree::with_journal(&aliases());
        import_all(&tree, &[&registers(&[("Checking", &checking)])]).await;
        for sums in balances(&tree, &back(day)).await {
            let whys = whys(&sums[0]);
            assert_eq!(whys == ["outside"], is_said, "{day}{}", sums[0]);
        }
    }
}

/// Two entries can be the other half of a transfer that lost a fee on its way. The person is
/// told to delete one, so it has to be the nearest in days.
#[tokio::test]
async fn the_nearest_of_two_halves_is_said() {
    let save = |day: &str| record(day, "-100.00", "", "Save", "[Savings]");
    let first = registers(&[("Checking", &(save("6/19/26") + &save("6/26/26")))]);
    let back = record("7/3/26", "98.00", "", "Save", "[Checking]")
        + &record("7/9/26", "1.00", "", "Interest", "Salary");
    let back = registers(&[("Savings", &back)]);
    let tree = Tree::with_journal(&aliases());
    import_all(&tree, &[&first]).await;
    for sums in balances(&tree, &back).await {
        assert_eq!(whys(&sums[0]), ["outside"], "{sums:?}");
        assert_eq!(sums[0]["records"][0]["date"], "2026-06-26", "{sums:?}");
    }
}

/// So it is for two that look like the one in the file, wherever they are in the journal.
#[tokio::test]
async fn the_nearest_of_two_that_look_like_one_is_said() {
    let typed = |day: &str| format!("{day} Lunch\n    {CHECKING}  $-30.00\n    unknown\n\n");
    let (far, near) = (typed("2026-01-01"), typed("2026-01-03"));
    let file = registers(&[("Checking", &record("1/5/26", "-30.00", "", "Cafe", "Food"))]);
    for typed in [far.clone() + &near, near + &far] {
        let tree = Tree::with_journal(&(aliases() + "\n" + &typed));
        for sums in balances(&tree, &file).await {
            assert_eq!(whys(&sums[0]), ["outside"], "{typed}{sums:?}");
            let date = &sums[0]["records"][0]["date"];
            assert_eq!(date, "2026-01-03", "{typed}{sums:?}");
        }
    }
}

/// `LFees/Home|[Checking]/Work`: a fee and the account that paid it have a class each.
#[tokio::test]
async fn the_classes_of_a_fee_and_of_its_account_are_both_there() {
    let journal = format!(
        "{}alias Broker = assets:broker\nalias Fees = expenses:fees\n\n",
        aliases()
    );
    for (category, classes) in [
        ("Fees/Home|[Checking]", &["Home"][..]),
        ("Fees|[Checking]/Work", &["Work"]),
        ("Fees/Home|[Checking]/Work", &["Home", "Work"]),
        ("Fees/Home|[Checking]/Home", &["Home"]),
    ] {
        let tree = Tree::with_journal(&journal);
        let file = format!(
            "!Account\nNBroker\nTInvst\n^\n!Type:Invst\n\
             D3/2/26\nNMiscExpX\nT2.00\nL{category}\n$2.00\n^\n"
        );
        let result = commit(&tree, &stage_text(&tree, &file).await).await;
        assert_eq!(result["arrival"]["missing"], json!([]), "{category}");
        let text = tree.journal_text();
        let there: Vec<&str> = ["Home", "Work"]
            .into_iter()
            .filter(|class| text.contains(&format!("class: {class}")))
            .collect();
        assert_eq!(there, classes, "{category}\n{text}");
    }
}

/// Two paychecks and their two halves are one amount and one day. One file pairs them
/// another way than the register that comes after it, and one of them is reconciled.
#[tokio::test]
async fn a_mark_that_is_there_is_not_given_to_another_entry() {
    let paycheck = |payee: &str| {
        format!("D1/5/26\nT900.00\nP{payee}\nS[Savings]\n$-100.00\nSSalary\n$1000.00\n^\n")
    };
    let checking = paycheck("Acme") + &paycheck("Shop");
    let savings = |mark: &str| {
        let pay = format!("D1/5/26\nT100.00\nC{mark}\nPPay\nS[Checking]\n$100.00\n^\n");
        pay + &record("1/5/26", "100.00", "X", "Moved", "[Checking]")
    };
    let all = |mark: &str| registers(&[("Checking", &checking), ("Savings", &savings(mark))]);
    let only = |mark: &str| registers(&[("Savings", &savings(mark))]);
    let tree = Tree::with_journal(&aliases());
    import_all(&tree, &[&all(""), &only("")]).await;
    let text = tree.journal_text();
    assert!(text.contains("statement:100.00"), "{text}");
    assert_nothing_new(&tree, &[&all(""), &only(""), &all("")], false).await;
    // Then the other one is as well.
    import_and_fill(&tree, &all("X")).await;
    let text = tree.journal_text();
    assert_eq!(text.matches("reconciled:2026-01-06").count(), 1, "{text}");
    assert!(!text.contains("outstanding:"), "{text}");
    assert_nothing_new(&tree, &[&all("X"), &only("X")], false).await;
}

/// A file pairs two paychecks with their halves another way than one that came before it, and
/// has all of Savings' as reconciled. Checking's own lines are open, and stay so.
#[tokio::test]
async fn a_mark_on_another_entry_leaves_its_other_lines_open() {
    let paycheck = |payee: &str| {
        format!("D1/5/26\nT900.00\nP{payee}\nS[Savings]\n$-100.00\nSSalary\n$1000.00\n^\n")
    };
    let checking = |mark: &str| {
        // More of it is reconciled than isn't, so what isn't is what gets a tag.
        let food = |amount: &str| record("1/6/26", amount, mark, "Cafe", "Food");
        let food = ["-5.00", "-6.00", "-7.00", "-8.00"].map(food).concat();
        paycheck("Acme") + &paycheck("Shop") + &food
    };
    let savings = |mark: &str| {
        let pay = format!("D1/5/26\nT100.00\nC{mark}\nPPay\nS[Checking]\n$100.00\n^\n");
        pay + &record("1/5/26", "100.00", "X", "Moved", "[Checking]")
    };
    let all = |mark: &str| registers(&[("Checking", &checking(mark)), ("Savings", &savings(mark))]);
    for is_read_alone in [false, true] {
        let tree = Tree::with_journal(&aliases());
        import_all(&tree, &[&all("")]).await;
        if is_read_alone {
            import_all(&tree, &[&registers(&[("Savings", &savings(""))])]).await;
        }
        import_and_fill(&tree, &all("X")).await;
        let text = tree.journal_text();
        let open = text.lines().filter(|line| line.contains("outstanding:"));
        let open: Vec<&str> = open.collect();
        assert_eq!(open.len(), 2, "{is_read_alone}\n{text}");
        let is_checking = |line: &&str| line.contains(CHECKING);
        assert!(open.iter().all(is_checking), "{text}");
    }
}

/// Three equal transfers of one day and the paychecks that have them, with one of them
/// reconciled. Then all are, in a file that pairs them another way. Each mark needs a line.
#[tokio::test]
async fn each_mark_of_equal_transfers_gets_a_line_of_its_own() {
    let paycheck = |mark: &str, amount: &str, lines: &str| {
        format!("D1/3/26\nT{amount}\nC{mark}\nPMoved\n{lines}SSalary\n$1000.00\n^\n")
    };
    let line = "S[Checking]\n$-100.00\n";
    let savings = |mark: &str| {
        paycheck(mark, "900.00", line)
            + &paycheck("", "800.00", &line.repeat(2))
            + &record("1/3/26", "-100.00", "X", "Moved", "[Checking]")
    };
    let checking = |mark: &str| {
        let moved = |mark| record("1/3/26", "100.00", mark, "Moved", "[Savings]");
        let moved = [mark, mark, "X"].map(moved).concat();
        moved + &paycheck(mark, "1100.00", "S[Savings]\n$100.00\n")
    };
    let tree = Tree::with_journal(&aliases());
    let first = registers(&[("Savings", &savings(""))]);
    let second = registers(&[("Checking", &checking(""))]);
    import_all(&tree, &[&first, &second]).await;
    let all = [("Checking", &*checking("X")), ("Savings", &*savings("X"))];
    let said = import_and_fill(&tree, &registers(&all)).await;
    let (_, reconciled) = later::reconciled_in(&tree, CHECKING);
    assert_eq!(reconciled, 1400, "{said}\n{}", tree.journal_text());
    assert_eq!(said["reconciledNotes"], json!([]));
}

/// A split takes over two transfers that were there, one on the day of a statement and one
/// after it. It is dated before both, so putting the file in order moves it to the other
/// side of the statement's balance. The same import closes a period of the card's.
#[tokio::test]
async fn a_split_that_moves_past_a_statement_keeps_its_balance_right() {
    let savings = [
        record("1/6/26", "100.00", "X", "Pay", "Salary"),
        record("1/14/26", "150.00", "", "Shop", "[Card]"),
        record("1/7/26", "-50.00", "X", "Moved", "[Card]"),
    ]
    .concat();
    let card = "D1/5/26\nT20.00\nCX\nPRefund\nLFood\n^\n\
                D1/6/26\nT900.00\nPAcme Payroll\nS[Savings]\n$-150.00\nS[Savings]\n$50.00\n\
                SSalary\n$1000.00\n^\n";
    let tree = split_tree(
        &format!("{}alias Card = liabilities:card\n\n", aliases()),
        &[("ledgeline.toml", "[ui]\nautoSortJournal = true\n")],
    );
    let first = registers(&[("Savings", &savings)]);
    let both = registers(&[("Savings", &savings), ("Card", card)]);
    import_all(&tree, &[&first, &both]).await;
    let text = tree.journal_text();
    assert!(text.contains("statement:50.00"), "{text}");
    assert!(text.contains("= $50.00"), "{text}");
    assert_eq!(held_in(&tree, SAVINGS), "200", "{text}");
    assert_nothing_new(&tree, &[&first, &both], false).await;
}
