//! Whether each account comes to what it does in the app its file is from.

use super::*;

const EQUITY: &str = "alias Equity:Opening Balances = equity:opening\n\
    alias Equity:Balance Adjustments = equity:adjustments\n\n";

fn aliases() -> String {
    format!("{RECONCILE_ALIASES}{EQUITY}")
}

/// What is said of each account's balance before `file` is imported, after it, and
/// when it is read again.
async fn balances(tree: &Tree, file: &str) -> [Vec<Value>; 3] {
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
                 twice, because its two halves don't match."
            )
        );
        assert_eq!(checking["isKnown"], false);
        assert_eq!(whys(checking), ["twice"]);
        assert_eq!(checking["records"][0]["date"], "2/7/26");
        assert_eq!(savings["records"][0]["date"], "1/5/26");
    }
    assert_eq!(off(&again).len(), 2, "{again:?}");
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
         income:salary\n\n2026-01-06 deposit\n    {SAVINGS}  $100.00\n    income:salary\n\n\
         2025-12-31 Before the file\n    {SAVINGS}  $7.00\n    income:salary\n",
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
