//! What somebody typed, or a bank sync wrote, when a file has the same.
//!
//! An import never changes such an entry unless the person says so, and it says
//! what each answer does.

use super::*;

/// Import `file` as the page does when the person answers nothing: what is left out
/// by default is the same.
async fn import_unanswered(tree: &Tree, file: &str) -> Value {
    let left_out = listed_in(tree, file).await.into_iter();
    let same: Vec<Value> = left_out
        .filter(|pair| pair["leftOut"] == true)
        .map(|pair| json!({"id": pair["id"], "index": pair["existing"]["index"]}))
        .collect();
    let stage_id = stage_text(tree, file).await;
    let (status, result) = commit_with(tree, &stage_id, &[("same", json!(same))]).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    result
}

fn paycheck_and_savings() -> [String; 3] {
    let checking = split_paycheck("");
    let savings = into_savings("");
    [
        registers(&[("Checking", &checking)]),
        registers(&[("Savings", &savings)]),
        registers(&[("Checking", &checking), ("Savings", &savings)]),
    ]
}

/// The lines of `text` that aren't comments of ids an import gave.
pub(crate) fn without_new_ids(text: &str) -> String {
    let lines = text.lines().map(|line| {
        let line = line.split(", id:qif-").next().unwrap_or(line);
        line.split("  ; id:qif-").next().unwrap_or(line).trim_end()
    });
    lines.collect::<Vec<&str>>().join("\n")
}

/// A paycheck that somebody typed as the two deposits it was. Nothing of theirs is
/// changed, whatever they called the other side and whichever file is first, and
/// the accounts have what they had.
#[tokio::test]
async fn a_paycheck_typed_as_two_deposits_is_never_counted_twice() {
    let [checking, savings, both] = paycheck_and_savings();
    let orders: [&[&String]; 5] = [
        &[&checking],
        &[&both],
        &[&checking, &savings],
        &[&savings, &checking],
        &[&both, &savings, &checking],
    ];
    for other in ["income:salary", "unknown", "equity:transfers"] {
        for (bank_ids, day) in [
            (["", ""], "05"),
            (["  ; id:FIT-881", "  ; id:FIT-882"], "07"),
        ] {
            let books = format!(
                "{RECONCILE_ALIASES}2026-01-05 Acme Payroll{}\n    {CHECKING}  $900.00\n    \
                 {other}\n\n2026-01-{day} (deposit){}\n    {SAVINGS}  $100.00\n    {other}\n",
                bank_ids[0], bank_ids[1]
            );
            let books = books.replace(" (deposit)", " deposit");
            for files in orders {
                // By itself, a deposit of another day with another payee is another.
                if day != "05" && *files[0] == savings {
                    continue;
                }
                let tree = Tree::with_journal(&books);
                for file in files {
                    let result = import_unanswered(&tree, file).await;
                    let missing = &result["arrival"]["transactions"]["missing"];
                    assert_eq!(missing, 0, "{result}");
                }
                let text = tree.journal_text();
                let said = format!("{other}, {} files, {bank_ids:?}\n{text}", files.len());
                assert_eq!(held_in(&tree, CHECKING), "900", "{said}");
                assert_eq!(held_in(&tree, SAVINGS), "100", "{said}");
                assert_eq!(without_new_ids(&text), without_new_ids(&books), "{said}");
                // Nor does bringing the paycheck up to date.
                let stage_id = stage_text(&tree, &checking).await;
                commit_with(&tree, &stage_id, &[("updateChanged", json!(true))]).await;
                assert_eq!(tree.journal_text(), text, "{said}");
                // Saying that all of it is the same doubles nothing either.
                let tree = Tree::with_journal(&books);
                for file in files {
                    import_as_listed(&tree, file).await;
                }
                let text = tree.journal_text();
                assert_eq!(held_in(&tree, SAVINGS), "100", "{said}\n{text}");
                assert_eq!(held_in(&tree, CHECKING), "900", "{said}\n{text}");
            }
        }
    }
}

/// One deposit is one: of two paychecks that each pay into savings, only one is all
/// there.
#[tokio::test]
async fn a_deposit_that_was_typed_is_the_transfer_of_one_paycheck() {
    let [checking, ..] = paycheck_and_savings();
    let typed = format!("2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    income:salary\n\n");
    let deposit = format!("2026-01-05 deposit\n    {SAVINGS}  $100.00\n    income:salary\n\n");
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}{typed}{deposit}"));
    let paychecks = split_paycheck("").repeat(2);
    let list = listed_in(&tree, &registers(&[("Checking", &paychecks)])).await;
    let left_out: Vec<&Value> = list.iter().map(|pair| &pair["leftOut"]).collect();
    assert_eq!(left_out, [true, false], "{list:?}");

    // One that the file has as something else isn't the transfer.
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}{deposit}"));
    let interest = record("1/5/26", "100.00", "", "deposit", "Salary");
    let file = format!("{checking}{}", registers(&[("Savings", &interest)]));
    let list = listed_in(&tree, &file).await;
    let paycheck = list
        .iter()
        .find(|pair| pair["description"] == "Acme Payroll");
    assert_eq!(paycheck.expect("listed")["leftOut"], false, "{list:?}");
}

/// What a line is written to is said first, and only written when the person says
/// that the two are the same.
#[tokio::test]
async fn a_line_is_written_to_a_typed_entry_only_when_the_person_says_so() {
    let [checking, ..] = paycheck_and_savings();
    let books = format!(
        "{RECONCILE_ALIASES}2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    income:salary\n"
    );
    let tree = Tree::with_journal(&books);
    let list = listed_in(&tree, &checking).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["leftOut"], false, "{list:?}");
    assert_eq!(
        list[0]["ifSame"],
        format!(
            "Yours gets a line, {SAVINGS} $100.00, and income:salary goes from $-900.00 to \
             $-1000.00."
        ),
        "{list:?}"
    );
    let result = import_unanswered(&tree, &checking).await;
    assert_eq!([&result["imported"], &result["same"]], [1, 0], "{result}");
    assert!(
        tree.journal_text().starts_with(&books),
        "{}",
        tree.journal_text()
    );
}

/// The bank's id is what a later sync or download knows the entry by.
#[tokio::test]
async fn an_entry_of_the_bank_keeps_its_id_and_is_known_by_it() {
    let [checking, savings, both] = paycheck_and_savings();
    let net = format!(
        "2026-01-05 Acme Payroll  ; id:FIT-881, by wire\n    {CHECKING}  $900.00\n    \
         income:salary\n"
    );
    let whole = format!(
        "2026-01-05 Acme Payroll  ; id:FIT-881, by wire\n    {CHECKING}  $900.00\n    \
         {SAVINGS}  $100.00\n    income:salary\n"
    );
    for (typed, files) in [
        (&net, [&checking, &savings]),
        (&whole, [&savings, &checking]),
        (&whole, [&checking, &savings]),
        (&whole, [&both, &both]),
    ] {
        let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}"));
        for file in files {
            import_as_listed(&tree, file).await;
        }
        let text = tree.journal_text();
        assert!(text.contains("; id:FIT-881, by wire, id"), "{text}");
        assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
        assert_eq!(held_in(&tree, CHECKING), "900", "{text}");
        assert_eq!(known_to_the_bank(&tree, "FIT-881").await, 1, "{text}");
    }
}

/// How many rows of a download of the bank's, whose one row has `id`, the journal
/// has already.
async fn known_to_the_bank(tree: &Tree, id: &str) -> u64 {
    let ofx = format!(
        "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\nENCODING:UTF-8\n\n\
         <OFX><BANKMSGSRSV1><STMTTRNRS><STMTRS><CURDEF>USD\n\
         <BANKACCTFROM><ACCTID>1234<ACCTTYPE>CHECKING</BANKACCTFROM>\n\
         <BANKTRANLIST>\n<STMTTRN><TRNTYPE>CREDIT<DTPOSTED>20260105<TRNAMT>900.00<FITID>{id}\
         <NAME>ACME</STMTTRN>\n</BANKTRANLIST></STMTRS></STMTTRNRS></BANKMSGSRSV1></OFX>\n"
    );
    let folder = tree.dir.path().join("import");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(
        folder.join("bank.csv.rules"),
        format!(
            "skip 1\nfields date,amount,description,memo,trntype,fitid\ndate-format %Y-%m-%d\n\
                 account1 {CHECKING}\ncomment id:%fitid\n"
        ),
    )
    .expect("rules");
    let (status, staged) = upload(tree, "bank.ofx", ofx.into()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let request = json!({
        "stageId": staged["stageId"], "rulesId": "import/bank.csv.rules",
        "csvPath": "import/bank.csv", "journalId": "main.journal",
    });
    let (status, shown) = with_json(tree, "POST", "/api/import/dry-run", request).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["idMatches"]["new"], 0, "{shown}");
    let number = |name: &str| {
        shown["idMatches"][name].as_array().map_or_else(
            || shown["idMatches"][name].as_u64().unwrap_or(0),
            |rows| rows.len() as u64,
        )
    };
    number("unchanged") + number("conflicting") + number("statusOnly")
}

/// A line for another account of the person's is what they say it is. Nothing takes
/// its place, and nothing is written that the person has under another name.
#[tokio::test]
async fn a_line_of_the_persons_is_never_replaced() {
    let [checking, ..] = paycheck_and_savings();
    for (line, is_left_out, why) in [
        // That is a part of savings.
        ("assets:bank:savings:car", true, None),
        (
            "liabilities:loan",
            false,
            Some("yours has liabilities:loan $100.00"),
        ),
        (
            "expenses:misc",
            false,
            Some("nothing says which line of yours it is a part of"),
        ),
    ] {
        let books = format!(
            "{RECONCILE_ALIASES}2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    \
             {line}  $100.00\n    income:salary  $-1000.00\n"
        );
        let tree = Tree::with_journal(&books);
        let list = listed_in(&tree, &checking).await;
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0]["leftOut"], is_left_out, "{line}: {list:?}");
        let why = why.map(|why| format!(" {SAVINGS} $100.00 isn't written: {why}."));
        assert_eq!(
            list[0]["ifSame"],
            format!(
                "Nothing is added, and yours gets the file's id.{}",
                why.unwrap_or_default()
            )
        );
        import_as_listed(&tree, &checking).await;
        let text = tree.journal_text();
        assert_eq!(without_new_ids(&text), without_new_ids(&books));
    }
}

/// The amount is in savings already, in an entry that moved it from elsewhere. A
/// line for it would count it twice.
#[tokio::test]
async fn a_line_that_would_count_money_twice_is_never_written() {
    let [checking, ..] = paycheck_and_savings();
    let books = format!(
        "{RECONCILE_ALIASES}2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    \
         income:salary\n\n2026-01-06 Moved\n    {SAVINGS}  $100.00\n    assets:cash\n"
    );
    let tree = Tree::with_journal(&books);
    let list = listed_in(&tree, &checking).await;
    let paycheck = list.iter().find(|pair| pair["existing"]["index"] == 1);
    let paycheck = paycheck.expect("the paycheck is listed");
    assert_eq!(paycheck["leftOut"], false, "{list:?}");
    assert_eq!(
        paycheck["ifSame"],
        format!(
            "Nothing is added, and yours gets the file's id. {SAVINGS} $100.00 isn't written: \
             \"Moved\" from Jan 6, 2026 has that amount, so it would be there twice."
        )
    );
    import_as_listed(&tree, &checking).await;
    assert_eq!(held_in(&tree, SAVINGS), "100", "{}", tree.journal_text());
}

/// A transfer typed as money from somewhere else is all there only when the
/// journal has its other side too. Bank sync writes the two as two entries.
#[tokio::test]
async fn a_transfer_with_one_side_in_the_journal_is_not_left_out() {
    let side = |account: &str, amount: &str| {
        format!("2026-01-05 Online transfer\n    {account}  $-{amount}\n    equity:transfers\n\n")
            .replace("$--", "$")
    };
    let (to, from) = (side(SAVINGS, "-100.00"), side(CHECKING, "100.00"));
    let moved = record("1/5/26", "-100.00", "", "Online transfer", "[Savings]");
    let checking = registers(&[("Checking", &moved)]);
    let savings = registers(&[("Savings", &into_savings(""))]);
    for file in [&checking, &savings, &format!("{checking}{savings}")] {
        let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{to}{from}"));
        let books = tree.journal_text();
        let result = import_unanswered(&tree, file).await;
        assert_eq!([&result["imported"], &result["same"]], [0, 1], "{result}");
        let text = tree.journal_text();
        assert_eq!(without_new_ids(&text), without_new_ids(&books));
    }
    // A file of one register says nothing of the other.
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{from}"));
    let list = listed_in(&tree, &checking).await;
    assert_eq!(list[0]["leftOut"], true, "{list:?}");
    let list = listed_in(&tree, &format!("{checking}{savings}")).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["leftOut"], false, "{list:?}");
    assert_eq!(
        list[0]["ifSame"],
        format!(
            "Nothing is added, and yours gets the file's id. {SAVINGS} $100.00 isn't written: \
             yours has equity:transfers $100.00."
        )
    );
}

/// What the bank wrote is replaced by a split only when the person says so.
#[tokio::test]
async fn a_transfer_of_the_bank_is_replaced_only_when_the_person_says_so() {
    let [checking, savings, _] = paycheck_and_savings();
    let books = format!(
        "{RECONCILE_ALIASES}2026-01-05 Online transfer  ; id:FIT-7\n    {SAVINGS}  $100.00\n    \
         {CHECKING}  $-100.00\n"
    );
    let tree = Tree::with_journal(&books);
    import_as_listed(&tree, &savings).await;
    let named = tree.journal_text();
    assert_eq!(without_new_ids(&named), without_new_ids(&books));
    let list = listed_in(&tree, &checking).await;
    assert_eq!(list.len(), 1, "{list:?}\n{named}");
    assert_eq!(list[0]["leftOut"], false, "{list:?}");
    let result = import_unanswered(&tree, &checking).await;
    assert_eq!(result["imported"], 1, "{result}");
    assert!(
        tree.journal_text().starts_with(&named),
        "{}",
        tree.journal_text()
    );

    let tree = Tree::with_journal(&named);
    import_as_listed(&tree, &checking).await;
    let text = tree.journal_text();
    assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
    assert_eq!(held_in(&tree, CHECKING), "900", "{text}");
    assert!(text.contains("FIT-7"), "{text}");
}

/// A paycheck typed whole, with savings in parts of the account or under another
/// name than the file's. Each file finds it, whichever is first.
#[tokio::test]
async fn a_paycheck_typed_whole_is_known_to_each_file() {
    let [checking, savings, both] = paycheck_and_savings();
    let orders: [&[&String]; 4] = [
        &[&both],
        &[&checking, &savings],
        &[&savings, &checking],
        &[&checking, &both],
    ];
    let whole = |payee: &str, parts: &str| {
        format!(
            "{RECONCILE_ALIASES}2026-01-05 {payee}\n    {CHECKING}  $900.00\n{parts}    \
             income:salary  $-1000.00\n"
        )
    };
    let car = format!("    {SAVINGS}:car  $60.00\n    {SAVINGS}:roof  $40.00\n");
    for books in [
        whole("Acme Payroll", &format!("    {SAVINGS}  $100.00\n")),
        whole("Payday at last", &format!("    {SAVINGS}  $100.00\n")),
        whole("Acme Payroll", &format!("    {SAVINGS}:car  $100.00\n")),
        whole("Acme Payroll", &car),
    ] {
        for files in orders {
            // By itself, the savings deposit isn't in that account. The balance check
            // says that its amount is.
            if books.contains(&format!("{SAVINGS}:")) && files[0] == &savings {
                let tree = Tree::with_journal(&books);
                let shown = preview(&tree, &stage_text(&tree, &savings).await).await;
                let sum = &shown["arrival"]["balances"][0];
                assert_eq!(sum["difference"], "$100.00", "{shown}");
                // Written all the same, it is there twice, and both files say so.
                import_unanswered(&tree, &savings).await;
                let result = import_unanswered(&tree, &checking).await;
                let sum = &result["arrival"]["balances"][0];
                assert_ne!(sum["difference"], Value::Null, "{sum}");
                assert_eq!(sum["isKnown"], false, "{sum}\n{}", tree.journal_text());
                continue;
            }
            let tree = Tree::with_journal(&books);
            for (at, file) in files.iter().enumerate() {
                // A deposit by itself isn't shown to be a part of what was typed.
                let result = if at == 0 && *file == &savings {
                    let stage_id = stage_text(&tree, file).await;
                    let same = same_as(&tree, &stage_id).await;
                    let (status, result) =
                        commit_with(&tree, &stage_id, &[("same", json!(same))]).await;
                    assert_eq!(status, StatusCode::OK, "{result}");
                    result
                } else {
                    import_unanswered(&tree, file).await
                };
                let sums = result["arrival"]["balances"].as_array().expect("sums");
                let text = tree.journal_text();
                assert_eq!(result["imported"], 0, "{result}\n{text}");
                assert!(
                    sums.iter().all(|sum| sum["difference"] == Value::Null),
                    "{sums:?}\n{text}"
                );
                assert_eq!(without_new_ids(&text), without_new_ids(&books));
            }
        }
    }
}

/// A transfer in a typed paycheck has one id, whichever file it is known from first. A
/// second like it on that day is another.
#[tokio::test]
async fn a_typed_paycheck_stands_for_one_of_two_equal_transfers() {
    let [checking, savings, _] = paycheck_and_savings();
    let typed = format!(
        "{RECONCILE_ALIASES}2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    {SAVINGS}  \
         $100.00\n    income:salary\n"
    );
    for files in [[&checking, &savings], [&savings, &checking]] {
        let tree = Tree::with_journal(&typed);
        for file in files {
            let stage_id = stage_text(&tree, file).await;
            let same = same_as(&tree, &stage_id).await;
            let (status, said) = commit_with(&tree, &stage_id, &[("same", same)]).await;
            assert_eq!(status, StatusCode::OK, "{said}");
        }
        let text = tree.journal_text();
        let twice = registers(&[("Savings", &into_savings("").repeat(2))]);
        assert_eq!(new_in(&tree, &twice).await, 1, "{text}");
    }
}

/// A line gets its own register's day, unless a balance check between the two days
/// would be wrong then: one of its account, or one of all that is under a parent.
#[tokio::test]
async fn a_check_of_a_parent_account_keeps_the_day_of_its_part() {
    let out = record("1/5/26", "-100.00", "", "To savings", "[Savings]");
    let end = record("1/20/26", "1.00", "", "Interest", "Salary");
    let checking = registers(&[("Checking", &format!("{out}{end}"))]);
    let back = record("1/8/26", "100.00", "", "From checking", "[Checking]");
    let savings = registers(&[("Savings", &back)]);
    let one = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&one, &[&checking]).await;
    for check in [
        &format!("{SAVINGS}  $0 = $100.00"),
        &format!("{SAVINGS}  $0 =* $100.00"),
        "assets:bank  $0 =* $0.00",
    ] {
        let mine = format!("2026-01-06 My check\n    {check}\n    expenses:x\n\n2026-01-20");
        let tree = Tree::with_journal(&one.journal_text().replace("2026-01-20", &mine));
        let (status, said) = commit_with(&tree, &stage_text(&tree, &savings).await, &[]).await;
        assert_eq!(status, StatusCode::OK, "{check}: {said}");
        sound(&tree);
        assert_eq!(held_in(&tree, SAVINGS), "100", "{}", tree.journal_text());
    }
}

/// An entry that is brought up to date keeps the transfers in it known.
#[tokio::test]
async fn an_entry_that_is_written_again_has_the_ids_of_both_halves() {
    let out = record("1/5/26", "-100.00", "", "To savings", "[Savings]");
    let back = record("1/8/26", "100.00", "", "From checking", "[Checking]");
    let end = record("1/20/26", "1.00", "", "Interest", "Salary");
    let checking = registers(&[("Checking", &format!("{out}{end}"))]);
    let savings = registers(&[("Savings", &back)]);
    let both = format!("{checking}{savings}");
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&checking]).await;
    let text = tree
        .journal_text()
        .replace("$-100.00", "$-90.00")
        .replace("$100.00", "$90.00");
    let tree = Tree::with_journal(&text);
    let stage_id = stage_text(&tree, &both).await;
    let (status, said) = commit_with(&tree, &stage_id, &[("updateChanged", json!(true))]).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    let text = tree.journal_text();
    assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
    assert_eq!(new_in(&tree, &savings).await, 0, "{text}");
    assert_eq!(new_in(&tree, &both).await, 0, "{text}");
}

/// One deposit is what one paycheck put in savings, whatever each of them is like.
#[tokio::test]
async fn a_deposit_is_never_in_two_paychecks() {
    let file = registers(&[(
        "Checking",
        "D1/5/26\nT900.00\nPAcme Payroll\nS[Savings]\n$-100.00\nSSalary\n$1000.00\n^\n\
         D1/5/26\nT700.00\nPOther Payroll\nS[Visa]\n$-200.00\nS[Savings]\n$-100.00\n\
         SSalary\n$1000.00\n^\n",
    )]);
    let typed = format!(
        "alias Visa = liabilities:visa\n{RECONCILE_ALIASES}2026-01-05 Acme Payroll\n    \
         {CHECKING}  $900.00\n    income:salary\n\n2026-01-05 deposit\n    {SAVINGS}  \
         $100.00\n    income:salary\n\n2026-01-05 card\n    liabilities:visa  $200.00\n    \
         income:salary\n"
    );
    let tree = Tree::with_journal(&typed);
    let listed = listed_in(&tree, &file).await;
    let has_it = |pair: &&Value| {
        let words = pair["ifSame"].as_str().expect("words");
        pair["existing"]["description"] == "deposit" || words.contains("\"deposit\"")
    };
    assert_eq!(listed.iter().filter(has_it).count(), 1, "{listed:#?}");
}

/// What is left of a line can't be the other way round.
#[tokio::test]
async fn a_line_of_the_persons_is_never_turned_round() {
    let typed = format!(
        "{RECONCILE_ALIASES}2026-01-05 Shop\n    {CHECKING}  $-100.00\n    expenses:food\n"
    );
    let split = "D1/5/26\nT-100.00\nPShop\nS[Savings]\n$-150.00\nSSalary\n$50.00\n^\n";
    let file = registers(&[("Checking", split)]);
    let tree = Tree::with_journal(&typed);
    let list = listed_in(&tree, &file).await;
    assert_eq!(list[0]["leftOut"], false, "{list:?}");
    let words = list[0]["ifSame"].as_str().expect("words");
    assert!(words.contains("isn't written"), "{words}");
    import_as_listed(&tree, &file).await;
    let text = tree.journal_text();
    assert_eq!(without_new_ids(&text), without_new_ids(&typed), "{text}");
}

/// Two entries of the file can't both be one of the person's.
#[tokio::test]
async fn an_entry_is_the_same_as_one_of_the_files_only() {
    let typed =
        format!("2026-01-05 To savings\n    {CHECKING}  $-100.00\n    {SAVINGS}  $100.00\n");
    let big = "D1/5/26\nT-150.00\nPBig one\nS[Savings]\n$-100.00\nSFood\n$-50.00\n^\n";
    let shop = record("1/5/26", "-100.00", "", "Shop", "Food");
    for records in [format!("{big}{shop}"), format!("{shop}{big}")] {
        let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}"));
        let before = tree.journal_text();
        let file = registers(&[("Checking", &records)]);
        let stage_id = stage_text(&tree, &file).await;
        let same = same_as(&tree, &stage_id).await;
        assert_eq!(same.as_array().map(Vec::len), Some(2), "{same}");
        let (status, said) = commit_with(&tree, &stage_id, &[("same", same)]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        let why = said.as_str().expect("why");
        assert!(why.contains("can't both be the same"), "{why}");
        assert_eq!(tree.journal_text(), before);
    }
}

/// What a person checks a balance against stays, whatever goes into their entry.
#[tokio::test]
async fn a_balance_check_of_the_persons_stays() {
    let [checking, savings, _] = paycheck_and_savings();
    let one = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&one, &[&savings]).await;
    for (check, status) in [
        (" = $100.00", StatusCode::OK),
        // It counts what the import takes out, so it can't be right any more.
        (" = $200.00", StatusCode::BAD_REQUEST),
    ] {
        let typed = format!(
            "2026-01-05 Acme Payroll\n    {CHECKING}  $900.00\n    {SAVINGS}  $100.00{check}\n    \
             income:salary  $-1000.00\n"
        );
        let tree = Tree::with_journal(&format!("{}\n{typed}", one.journal_text()));
        let before = tree.journal_text();
        let stage_id = stage_text(&tree, &checking).await;
        let same = same_as(&tree, &stage_id).await;
        let (is, said) = commit_with(&tree, &stage_id, &[("same", same)]).await;
        assert_eq!(is, status, "{said}");
        let text = tree.journal_text();
        if status != StatusCode::OK {
            assert_eq!(text, before);
            continue;
        }
        assert!(text.contains(check), "{text}");
        assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
        // One transfer is known by one id, so a second like it is new.
        let twice = registers(&[("Savings", &into_savings("").repeat(2))]);
        assert_eq!(new_in(&tree, &twice).await, 1, "{text}");
    }
}

/// A transfer that was typed as an expense is one entry, and the savings account
/// doesn't have it.
#[tokio::test]
async fn a_transfer_typed_as_an_expense_is_said() {
    let out = record("1/5/26", "-100.00", "", "To savings", "[Savings]");
    let checking = registers(&[("Checking", &out)]);
    let savings = registers(&[("Savings", &into_savings(""))]);
    let typed = format!("2026-01-05 To savings\n    {CHECKING}  $-100.00\n    expenses:savings\n");
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}"));
    import_unanswered(&tree, &checking).await;
    let result = import_unanswered(&tree, &savings).await;
    let sums = result["arrival"]["balances"].as_array().expect("sums");
    assert_eq!(sums[0]["difference"], "$-100.00", "{result}");
    assert_eq!(held_in(&tree, CHECKING), "-100");
}

/// Two of the export's accounts are one in the journal, and both have a transfer
/// that one entry can be.
#[tokio::test]
async fn an_entry_is_one_transfer_of_accounts_that_became_one() {
    // Split in one part, it has an id that says nothing of the other account.
    let earlier = "D1/5/26\nT100.00\nPFrom checking\nS[Checking]\n$100.00\n^\n";
    let earlier = registers(&[("Savings", earlier)]);
    let journal = format!("{RECONCILE_ALIASES}alias Old Checking = {CHECKING}\n");
    let one = Tree::with_journal(&journal);
    import_all(&one, &[&earlier]).await;
    let books = one.journal_text();
    let out = |payee: &str| record("1/5/26", "-100.00", "", payee, "[Savings]");
    let both = [("Checking", out("One")), ("Old Checking", out("Two"))];
    let file = registers(&both.each_ref().map(|(name, text)| (*name, text.as_str())));
    for chosen in [vec![0, 1], vec![0], vec![1]] {
        let tree = Tree::with_journal(&books);
        let stage_id = stage_text(&tree, &file).await;
        let listed = same_as(&tree, &stage_id).await;
        assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed}");
        let same: Value = chosen
            .iter()
            .map(|&at: &usize| listed[at].clone())
            .collect();
        let (status, said) = commit_with(&tree, &stage_id, &[("same", same)]).await;
        if chosen.len() == 2 {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
            assert_eq!(tree.journal_text(), books);
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(held_in(&tree, CHECKING), "-200", "{}", tree.journal_text());
        assert_eq!(held_in(&tree, SAVINGS), "200", "{}", tree.journal_text());
    }
}
