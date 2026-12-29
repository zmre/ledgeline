use super::*;
use crate::parse_journal;

#[test]
fn commodity_filter_reads_only_cur_terms() {
    let dollars = Query::parse(r"cur:\$");
    assert!(dollars.only_commodities());
    assert!(dollars.admits_commodity("$"));
    assert!(!dollars.admits_commodity("EUR"));
    let not_eur = Query::parse("not:cur:EUR");
    assert!(not_eur.admits_commodity("$"));
    assert!(!not_eur.admits_commodity("EUR"));
    let mixed = Query::parse("expenses cur:EUR");
    assert!(!mixed.only_commodities());
    assert!(Query::parse("").admits_commodity("anything"));
    assert!(Query::parse("").only_commodities());
}

/// The two transactions every case below runs against, as the hledger
/// check that established each expectation used them.
const JOURNAL: &str = "\
2026-01-01 * (42) acme | team lunch  ; trip: paris
    expenses:food   $60
    assets:checking

2026-01-02 dinner
    expenses:rent   $40  ; trip: rome
    expenses:food   10 EUR
    (budget:food)   $-5
    assets:checking   $-40
    assets:checking   -10 EUR
";

/// `date account` for every posting `query` matches, in journal order.
fn matched(query: &str) -> Vec<String> {
    matched_in(JOURNAL, query)
}

/// [`matched`], over `text` instead of [`JOURNAL`].
fn matched_in(text: &str, query: &str) -> Vec<String> {
    let journal = parse_journal(text, "q.journal").expect("parses");
    let query = Query::parse(query);
    assert_eq!(query.unsupported(), None, "{query:?}");
    journal
        .transactions
        .iter()
        .flat_map(|txn| {
            let query = &query;
            txn.postings
                .iter()
                .filter(move |posting| query.matches(txn, posting, &|_| Vec::new()))
                .map(move |posting| format!("{} {}", &txn.date[8..], posting.account.0))
        })
        .collect()
}

#[test]
fn matching_postings_sees_account_tags_and_skips_generated_ones() {
    let journal = parse_journal(
        "account expenses:food  ; taxable:yes\n\
             = expenses:food\n    (budget:food)  *1\n\n\
             2026-01-02 lunch\n    expenses:food:lunch  $10\n    assets:cash\n\n\
             2026-01-03 fuel\n    expenses:car  $40\n    assets:cash\n",
        "q.journal",
    )
    .expect("parses");
    let applied = crate::auto::apply_journal(&journal);
    let accounts = |query: &str| -> Vec<String> {
        Query::parse(query)
            .matching_postings(&applied)
            .into_iter()
            .map(|(txn, posting)| format!("{} {}", &txn.date[8..], posting.account.0))
            .collect()
    };
    assert_eq!(accounts("tag:taxable"), ["02 expenses:food:lunch"]);
    assert_eq!(accounts("budget"), Vec::<String>::new());
    assert_eq!(accounts("cash"), ["02 assets:cash", "03 assets:cash"]);
}

/// Every expectation is `hledger print --auto`'s, one query at a time
/// (2026-10-28).
#[test]
fn each_query_matches_the_postings_hledger_matches() {
    let cases: &[(&str, &[&str])] = &[
        (
            "expenses not:rent",
            &["01 expenses:food", "02 expenses:food"],
        ),
        (
            "acct:food acct:rent",
            &[
                "01 expenses:food",
                "02 expenses:rent",
                "02 expenses:food",
                "02 budget:food",
            ],
        ),
        ("desc:lunch acct:food", &["01 expenses:food"]),
        (
            "Food",
            &["01 expenses:food", "02 expenses:food", "02 budget:food"],
        ),
        ("^exp.*d$", &["01 expenses:food", "02 expenses:food"]),
        ("amt:>50", &["01 expenses:food", "01 assets:checking"]),
        ("amt:50", &[]),
        ("amt:<-39", &["01 assets:checking", "02 assets:checking"]),
        ("amt:<=-40", &["01 assets:checking", "02 assets:checking"]),
        (
            r"cur:\$",
            &[
                "01 expenses:food",
                "01 assets:checking",
                "02 expenses:rent",
                "02 budget:food",
                "02 assets:checking",
            ],
        ),
        ("cur:EU", &[]),
        (
            "tag:trip",
            &["01 expenses:food", "01 assets:checking", "02 expenses:rent"],
        ),
        ("tag:trip=par", &["01 expenses:food", "01 assets:checking"]),
        ("not:tag:trip expenses", &["02 expenses:food"]),
        ("payee:acme", &["01 expenses:food", "01 assets:checking"]),
        ("note:lunch", &["01 expenses:food", "01 assets:checking"]),
        ("real:0", &["02 budget:food"]),
        (
            "real:",
            &[
                "01 expenses:food",
                "01 assets:checking",
                "02 expenses:rent",
                "02 expenses:food",
                "02 assets:checking",
                "02 assets:checking",
            ],
        ),
        ("not:real:1", &["02 budget:food"]),
        ("status:*", &["01 expenses:food", "01 assets:checking"]),
        ("code:42", &["01 expenses:food", "01 assets:checking"]),
        (
            "'desc:team lunch'",
            &["01 expenses:food", "01 assets:checking"],
        ),
        (
            "\"desc:team lunch\"",
            &["01 expenses:food", "01 assets:checking"],
        ),
        (
            "not:acct:assets not:acct:budget",
            &["01 expenses:food", "02 expenses:rent", "02 expenses:food"],
        ),
        ("not:desc:dinner expenses", &["01 expenses:food"]),
        ("acct:food not:food", &[]),
        (
            "date:2026-01-02",
            &[
                "02 expenses:rent",
                "02 expenses:food",
                "02 budget:food",
                "02 assets:checking",
                "02 assets:checking",
            ],
        ),
    ];
    for (query, want) in cases {
        assert_eq!(matched(query), *want, "`{query}`");
    }
}

/// `real:` reads its value as hledger's parseBool does: only `1` or
/// nothing is true, so `real:yes` selects VIRTUAL postings (hledger 1.52
/// `print --auto`, each spelling and its `not:` form, 2026-10-28).
#[test]
fn real_yes_and_other_spellings_select_virtual_postings_as_hledger_does() {
    let real = matched("real:1");
    let virtual_only: &[&str] = &["02 budget:food"];
    assert_eq!(matched("real:"), real);
    for value in [
        "0", "yes", "true", "y", "Y", "True", "no", "false", "01", "t", "2",
    ] {
        assert_eq!(
            matched(&format!("real:{value}")),
            virtual_only,
            "`real:{value}`"
        );
        assert_eq!(
            matched(&format!("not:real:{value}")),
            real,
            "`not:real:{value}`"
        );
    }
}

/// A leg whose amount is inferred in two commodities (`$-10, -5 EUR`) and
/// a lone amountless leg: the cases [`JOURNAL`] has none of.
const MULTI_COMMODITY_JOURNAL: &str = "\
2026-01-01 multi
    expenses:a   $10
    expenses:b   5 EUR
    assets:checking

2026-01-02 empty
    (virtual:x)
";

/// `amt:` on a multi-commodity leg matches when SOME commodity's amount
/// does, and an amountless leg compares as zero; it does not "always
/// match" as hledger's manual says. Every expectation is `hledger print
/// --auto`'s over [`MULTI_COMMODITY_JOURNAL`] (hledger 1.52, 2026-10-28).
#[test]
fn amt_on_a_multi_commodity_or_amountless_leg_matches_as_hledger_does() {
    let cases: &[(&str, &[&str])] = &[
        ("amt:>60", &[]),
        ("amt:<-20", &[]),
        (
            "amt:>-3",
            &["01 expenses:a", "01 expenses:b", "02 virtual:x"],
        ),
        ("amt:7", &[]),
        (
            "not:amt:>60",
            &[
                "01 expenses:a",
                "01 expenses:b",
                "01 assets:checking",
                "02 virtual:x",
            ],
        ),
        ("amt:0", &["02 virtual:x"]),
        ("amt:<1", &["02 virtual:x"]),
        ("amt:<=0", &["01 assets:checking", "02 virtual:x"]),
        ("amt:10", &["01 expenses:a", "01 assets:checking"]),
        ("amt:5", &["01 expenses:b", "01 assets:checking"]),
        ("amt:-5", &["01 assets:checking"]),
        ("amt:<-6", &["01 assets:checking"]),
        (
            "not:amt:<-6",
            &["01 expenses:a", "01 expenses:b", "02 virtual:x"],
        ),
    ];
    for (query, want) in cases {
        assert_eq!(
            matched_in(MULTI_COMMODITY_JOURNAL, query),
            *want,
            "`{query}`"
        );
    }
}

const COMMODITY_JOURNAL: &str = "\
2026-01-01 multi
    expenses:a   $10
    expenses:b   5 EUR
    assets:checking

2026-01-02 empty
    (virtual:x)

2026-01-03 cost
    expenses:c   100 EUR @ $1.10
    assets:checking

2026-01-04 neg
    expenses:d   $-30
    assets:checking   $30

2026-01-05 spaced
    expenses:e   \"A B\" 7
    expenses:f   EUR 60
    assets:checking
";

/// `amt:` with a commodity compares only that commodity's amounts, and an
/// amountless leg has none. Every expectation is `hledger reg -E`'s over
/// [`COMMODITY_JOURNAL`] (hledger 2.0.99, 2026-12-15).
#[test]
fn amt_with_a_commodity_compares_only_that_commoditys_amounts() {
    let dollars_over_5: &[&str] = &[
        "01 expenses:a",
        "01 assets:checking",
        "03 assets:checking",
        "04 expenses:d",
        "04 assets:checking",
    ];
    let eur_over_5: &[&str] = &["03 expenses:c", "05 expenses:f", "05 assets:checking"];
    let ten: &[&str] = &["01 expenses:a", "01 assets:checking"];
    let cases: &[(&str, &[&str])] = &[
        ("amt:>$5", dollars_over_5),
        ("'amt:> $5'", dollars_over_5),
        ("amt:>$5.5", dollars_over_5),
        ("'amt:>5 EUR'", eur_over_5),
        ("amt:>5EUR", eur_over_5),
        ("amt:>EUR5", eur_over_5),
        ("'amt:>EUR 5'", eur_over_5),
        ("'amt:>50 eur'", &[]),
        ("'amt:>5 USD'", &[]),
        ("amt:$10", ten),
        ("amt:=$10", ten),
        ("amt:<$20", ten),
        ("amt:$-10", &["01 assets:checking"]),
        ("amt:-$10", &["01 assets:checking"]),
        (
            "amt:>-$40",
            &[
                "01 expenses:a",
                "01 assets:checking",
                "04 expenses:d",
                "04 assets:checking",
            ],
        ),
        ("amt:<$-20", &["03 assets:checking", "04 expenses:d"]),
        ("amt:<-$20", &["03 assets:checking", "04 expenses:d"]),
        ("amt:>$+5", &["01 expenses:a", "04 assets:checking"]),
        ("amt:>+$5", &["01 expenses:a", "04 assets:checking"]),
        ("amt:>$100", &["03 assets:checking"]),
        ("'amt:\"A B\"7'", &["05 expenses:e", "05 assets:checking"]),
        (
            "'amt:>=\"A B\" 7'",
            &["05 expenses:e", "05 assets:checking"],
        ),
        ("amt:$0", &[]),
        ("amt:<$1", &[]),
        (
            "not:amt:>$5",
            &[
                "01 expenses:b",
                "02 virtual:x",
                "03 expenses:c",
                "05 expenses:e",
                "05 expenses:f",
                "05 assets:checking",
            ],
        ),
    ];
    for (query, want) in cases {
        assert_eq!(matched_in(COMMODITY_JOURNAL, query), *want, "`{query}`");
    }
    // hledger refuses these too.
    for query in [
        "amt:>$1,000",
        "amt:$",
        "amt:>4,5EUR",
        "amt:-$-5",
        "'amt:$5 EUR'",
    ] {
        assert!(Query::parse(query).unsupported().is_some(), "`{query}`");
    }
}

/// A report shows only the commodity a positive `amt:` names (`bal
/// amt:<$5` shows `$-3`, not `$-3, -10 EUR`); two such terms naming
/// different commodities show nothing; a negated one narrows nothing.
#[test]
fn amt_with_a_commodity_narrows_the_amounts_a_report_shows() {
    let dollars = Query::parse("amt:<$5");
    assert!(dollars.admits_commodity("$"));
    assert!(!dollars.admits_commodity("EUR"));
    assert!(!dollars.only_commodities());
    let both = Query::parse("amt:$3 'amt:>9 EUR'");
    assert!(!both.admits_commodity("$") && !both.admits_commodity("EUR"));
    let negated = Query::parse("not:amt:>$5");
    assert!(negated.admits_commodity("$") && negated.admits_commodity("EUR"));
    assert!(Query::parse("amt:>5").admits_commodity("EUR"));
}

/// The two forms this commit does not evaluate are refused by name rather
/// than guessed at, and an unreadable regex is refused too. None of them
/// ever matches.
#[test]
fn a_query_this_engine_cannot_evaluate_says_why_and_matches_nothing() {
    for query in [
        "expr:'cash or change:>100'",
        "any:change:>100",
        "expr:'date:2026 and food'",
        "any:depth:1",
        "expr:'not and food'",
        "expr:'food or date:2026'",
        "expr:'(food'",
        "find:(",
        "::jan",
        "::lastmonth",
        "inacct:assets",
        "inacctonly:assets",
        "type:Z",
        "date2:last month",
        "(unclosed",
    ] {
        let parsed = Query::parse(query);
        assert!(parsed.unsupported().is_some(), "`{query}` is refused");
        let journal = parse_journal(JOURNAL, "q.journal").expect("parses");
        let txn = &journal.transactions[0];
        assert!(!parsed.matches(txn, &txn.postings[0], &|_| Vec::new()));
    }
}

/// `type:` reads the declared `type:` tag (the account's or its nearest
/// ancestor's, as inherited tags carry it), else the name's type, with
/// `A`, `E`, `R` taking their subtypes. Every expectation is `hledger bal
/// -N type:…`'s over this journal (hledger 2.0.99, 2026-12-15).
#[test]
fn type_matches_declared_then_inferred_account_types_as_hledger_does() {
    let journal = parse_journal(
        "account money       ; type: C\n\
             account stuff:owed  ; type: L\n\
             2026-01-01 x\n\
             \x20   money:wallet       10 USD\n\
             \x20   asset:thing         1 USD\n\
             \x20   assets:thing        1 USD\n\
             \x20   revenue:x          -2 USD\n\
             \x20   income:y           -2 USD\n\
             \x20   stuff:owed:card    -3 USD\n\
             \x20   liability:z        -1 USD\n\
             \x20   expense:food        1 USD\n\
             \x20   equity:conversion  -1 USD\n\
             \x20   expenses:misc      -4 USD\n",
        "t.journal",
    )
    .expect("parses");
    let accounts = |query: &str| -> Vec<String> {
        let mut found: Vec<String> = Query::parse(query)
            .matching_postings(&journal)
            .into_iter()
            .map(|(_, posting)| posting.account.0.clone())
            .collect();
        found.sort();
        found
    };
    assert_eq!(
        accounts("type:A"),
        ["asset:thing", "assets:thing", "money:wallet"]
    );
    assert_eq!(accounts("type:C"), ["money:wallet"]);
    assert_eq!(accounts("type:L"), ["liability:z", "stuff:owed:card"]);
    assert_eq!(accounts("type:R"), ["income:y", "revenue:x"]);
    assert_eq!(accounts("type:X"), ["expense:food", "expenses:misc"]);
    assert_eq!(accounts("type:E"), ["equity:conversion"]);
    assert_eq!(
        accounts("type:rx"),
        ["expense:food", "expenses:misc", "income:y", "revenue:x"]
    );
    assert_eq!(accounts("not:type:ALERX"), Vec::<String>::new());
}

/// `date2:` matches the secondary date, else the primary one (`hledger
/// reg date2:2026-02` lists both, hledger 2.0.99, 2026-12-15).
#[test]
fn date2_matches_secondary_dates_falling_back_to_primary() {
    let text = "2026-01-15=2026-02-03 lunch\n    expenses:food  20 USD\n    liabilities:card\n\n\
                    2026-02-01 salary\n    assets:bank  3000 USD\n    income:salary\n\n\
                    2026-02-20=2026-03-01 late\n    expenses:food  5 USD\n    liabilities:card\n";
    let q = Query::from_terms(&["date2:2026-02", "expenses"]);
    assert_eq!(q.unsupported(), None);
    let journal = parse_journal(text, "d.journal").expect("parses");
    let hits: Vec<&str> = q
        .matching_postings(&journal)
        .into_iter()
        .map(|(txn, _)| txn.description.as_str())
        .collect();
    assert_eq!(hits, ["lunch"]);
    assert_eq!(
        matched_in(text, "date2:2026-02"),
        [
            "15 expenses:food",
            "15 liabilities:card",
            "01 assets:bank",
            "01 income:salary"
        ]
    );
}

/// Terms already split keep their spaces and quotes as written.
#[test]
fn from_terms_takes_each_term_whole() {
    let q = Query::from_terms(&["desc:team lunch"]);
    assert_eq!(q.unsupported(), None);
    assert_eq!(q.raw(), "'desc:team lunch'");
    assert_eq!(Query::from_terms::<&str>(&[]).raw(), "");
}

/// A pattern split by its own spaces is refused as hledger refuses it,
/// and the reason shows the quoted spelling that reads; the quoted
/// spelling then matches. Numbered account names (QuickBooks charts)
/// are ordinary names.
#[test]
fn a_pattern_split_by_spaces_suggests_quoting_it() {
    let journal = "2026-01-01 Stripe\n    1000 Checking   $100\n    4000 Sales\n";
    let split = Query::parse("acct:^(1200 Accounts Receivable|4000 Sales) amt:<0");
    assert_eq!(
        split.unsupported(),
        Some(
            "`^(1200` is not a regular expression this engine reads (a pattern with spaces \
                 in it needs quotes: `acct:\"^(1200 Accounts Receivable|4000 Sales)\"`)"
        )
    );
    assert_eq!(
        Query::parse("not:desc:(team lunch)").unsupported(),
        Some(
            "`(team` is not a regular expression this engine reads (a pattern with spaces \
                 in it needs quotes: `not:desc:\"(team lunch)\"`)"
        )
    );
    assert_eq!(
        Query::parse("(unclosed").unsupported(),
        Some("`(unclosed` is not a regular expression this engine reads")
    );
    assert_eq!(
        matched_in(
            journal,
            "acct:\"^(1200 Accounts Receivable|4000 Sales)\" amt:<0"
        ),
        ["01 4000 Sales"]
    );
    assert_eq!(
        matched_in(journal, "acct:^(1000|4000)"),
        ["01 1000 Checking", "01 4000 Sales"]
    );
}

/// The forecast-only idiom: hidden tags are tags.
#[test]
fn a_hidden_tag_matches_like_any_other() {
    let journal = parse_journal(
            "2027-01-01 forecast  ; _generated-transaction: ~ monthly\n    revenue:sales  $-100\n    assets:checking\n",
            "g.journal",
        )
        .expect("parses");
    let txn = &journal.transactions[0];
    let query = Query::parse("revenue:sales tag:_generated-transaction");
    assert!(query.matches(txn, &txn.postings[0], &|_| Vec::new()));
    assert!(!query.matches(txn, &txn.postings[1], &|_| Vec::new()));
}

/// A rule on a parent account fires for its CHILD accounts too: account
/// queries are infix (2026-10-28, the user's payroll-tax rule on
/// per-person wage accounts). Infix also reaches a sibling that merely
/// starts with the same name, as in hledger; an anchored query keeps to
/// the subtree.
#[test]
fn an_account_query_matches_the_account_and_its_children() {
    let journal = parse_journal(
        "2027-01-01 payroll\n\
             \x20   expenses:people-costs:wages-salaries:george   $6000\n\
             \x20   expenses:people-costs:wages-salaries:john     $5000\n\
             \x20   expenses:people-costs:wages-salaries          $1000\n\
             \x20   expenses:people-costs:wages-salaries2          $100\n\
             \x20   expenses:people-costs:payroll-tax              $10\n\
             \x20   assets:mercury:checking\n",
        "w.journal",
    )
    .expect("parses");
    let txn = &journal.transactions[0];
    let hits = |query: &str| -> Vec<&str> {
        let query = Query::parse(query);
        txn.postings
            .iter()
            .filter(|posting| query.matches(txn, posting, &|_| Vec::new()))
            .map(|posting| posting.account.0.as_str())
            .collect()
    };
    assert_eq!(
        hits("expenses:people-costs:wages-salaries"),
        [
            "expenses:people-costs:wages-salaries:george",
            "expenses:people-costs:wages-salaries:john",
            "expenses:people-costs:wages-salaries",
            "expenses:people-costs:wages-salaries2",
        ]
    );
    assert_eq!(
        hits("^expenses:people-costs:wages-salaries(:|$)"),
        [
            "expenses:people-costs:wages-salaries:george",
            "expenses:people-costs:wages-salaries:john",
            "expenses:people-costs:wages-salaries",
        ]
    );
}

/// `expr:`, `any:` and `all:`: every expectation is `hledger reg`'s over
/// [`JOURNAL`], one query at a time (hledger 2.0.99, 2026-12-22). Words
/// that aren't a term where one may be (`and foo`) leave the rest unread,
/// matching everything, as hledger's parser does.
#[test]
fn boolean_queries_match_the_postings_hledger_matches() {
    let everything: &[&str] = &[
        "01 expenses:food",
        "01 assets:checking",
        "02 expenses:rent",
        "02 expenses:food",
        "02 budget:food",
        "02 assets:checking",
        "02 assets:checking",
    ];
    let second = &everything[2..];
    let cases: &[(&str, &[&str])] = &[
        (
            "expr:'food and not lunch'",
            &["01 expenses:food", "02 expenses:food", "02 budget:food"],
        ),
        (
            "expr:'food AND NOT lunch'",
            &["01 expenses:food", "02 expenses:food", "02 budget:food"],
        ),
        (
            "expr:'food or rent'",
            &[
                "01 expenses:food",
                "02 expenses:rent",
                "02 expenses:food",
                "02 budget:food",
            ],
        ),
        (
            "expr:'food rent'",
            &[
                "01 expenses:food",
                "02 expenses:rent",
                "02 expenses:food",
                "02 budget:food",
            ],
        ),
        (
            "expr:'not food'",
            &[
                "01 assets:checking",
                "02 expenses:rent",
                "02 assets:checking",
                "02 assets:checking",
            ],
        ),
        ("expr:'(food or rent) and cur:EUR'", &["02 expenses:food"]),
        (
            "expr:'desc:dinner and not (acct:rent or acct:food)'",
            &["02 assets:checking", "02 assets:checking"],
        ),
        (
            "expr:'tag:trip=rome or desc:acme'",
            &["01 expenses:food", "01 assets:checking", "02 expenses:rent"],
        ),
        (
            "expr:\"'desc:team lunch' or rent\"",
            &["01 expenses:food", "01 assets:checking", "02 expenses:rent"],
        ),
        (
            "expr:'not:food and amt:<0'",
            &[
                "01 assets:checking",
                "02 assets:checking",
                "02 assets:checking",
            ],
        ),
        ("expr:'and foo'", everything),
        ("expr:'food or and bar'", everything),
        (
            "expr:'food '",
            &["01 expenses:food", "02 expenses:food", "02 budget:food"],
        ),
        ("any:rent", second),
        ("any:cur:EUR", second),
        ("any:'(rent and tag:trip)'", second),
        ("not:any:rent", &["01 expenses:food", "01 assets:checking"]),
        ("any:amt:>50", &["01 expenses:food", "01 assets:checking"]),
        (r"all:cur:\$", &["01 expenses:food", "01 assets:checking"]),
        (
            "all:'assets or expenses'",
            &["01 expenses:food", "01 assets:checking"],
        ),
        (
            "all:'amt:<100 and not real:0'",
            &["01 expenses:food", "01 assets:checking"],
        ),
        ("all:expenses", &[]),
        (
            "expr:'any:rent and checking'",
            &["02 assets:checking", "02 assets:checking"],
        ),
    ];
    for (query, expected) in cases {
        assert_eq!(matched(query), *expected, "{query}");
    }
}

/// `change:` and `balance:` leave the posting query (they match every
/// posting) for the report to test its rows by: negated or not, joined to
/// the rest only by AND, as hledger 2.0.99's `querySplitRowTerms` takes
/// them.
#[test]
fn change_and_balance_terms_are_set_apart_for_the_rows() {
    use crate::decimal::Dec;
    use crate::model::Commodity;
    use crate::reports::mixed_amount::MixedAmount;
    let amount = |pairs: &[(&str, i128)]| {
        let mut sum = MixedAmount::new();
        for (commodity, units) in pairs {
            sum.accumulate(&Commodity((*commodity).to_string()), Dec::new(*units, 0))
                .expect("adds");
        }
        sum
    };
    let query = Query::parse("food change:>100");
    assert_eq!(query.unsupported(), None);
    assert!(!query.rows().is_empty() && !query.rows().has_balance());
    assert_eq!(
        matched("food change:>100"),
        ["01 expenses:food", "02 expenses:food", "02 budget:food"],
        "the posting query is the rest"
    );
    let rows = query.rows();
    assert!(rows.matches(&amount(&[("$", -150)]), &MixedAmount::new()));
    assert!(!rows.matches(&amount(&[("$", 50)]), &MixedAmount::new()));
    assert!(rows.matches(&amount(&[("$", 50), ("EUR", 200)]), &MixedAmount::new()));
    assert!(!rows.matches(&MixedAmount::new(), &MixedAmount::new()));

    let negated = Query::parse("expr:'not change:>100' balance:<0");
    assert!(negated.rows().has_balance());
    assert!(
        negated
            .rows()
            .matches(&amount(&[("$", 50)]), &amount(&[("$", -1)]))
    );
    assert!(
        !negated
            .rows()
            .matches(&amount(&[("$", 500)]), &amount(&[("$", -1)]))
    );
    assert!(
        !negated
            .rows()
            .matches(&amount(&[("$", 50)]), &amount(&[("$", 1)]))
    );

    let euros = Query::parse("'change:<200 EUR'");
    assert!(
        euros
            .rows()
            .matches(&amount(&[("EUR", 50), ("$", 900)]), &MixedAmount::new())
    );
    assert!(
        !euros
            .rows()
            .matches(&amount(&[("$", 50)]), &MixedAmount::new())
    );
    assert!(
        Query::parse("change:0")
            .rows()
            .matches(&MixedAmount::new(), &MixedAmount::new())
    );

    for misplaced in [
        "expr:'food or change:>1'",
        "any:change:>1",
        "not:expr:'food change:>1'",
    ] {
        assert!(
            Query::parse(misplaced)
                .unsupported()
                .is_some_and(|why| why.contains("only be combined")),
            "{misplaced}"
        );
    }
}

/// Where quotes count, as hledger splits a query's words: around a whole
/// term, or right after its prefix. Anywhere else a quote is a character like
/// any other, a quote that is never closed too, and whatever follows a
/// closing quote with no space between is dropped, with the rest of the
/// query. Each expectation is the days an `= QUERY` rule fires on over these
/// entries (hledger 2.0.99 `print --auto`, 2026-12-27).
#[test]
fn quotes_group_words_only_where_hledger_reads_them() {
    let books = "\
2026-01-01 O'Brien pub
    expenses:o'food    $10
    assets:cash

2026-01-02 lunch 'team
    expenses:x y       $20
    assets:cash

2026-01-03 dogs' home
    expenses:dogs      $30
    assets:cash
";
    let days = |query: &str| -> Vec<String> {
        let mut days: Vec<String> = matched_in(books, query)
            .iter()
            .map(|posting| posting[..2].to_string())
            .collect();
        days.dedup();
        days
    };
    let cases: &[(&str, &[&str])] = &[
        // Inside a word, at its end, and (unclosed) at its start.
        ("desc:O'Brien", &["01"]),
        ("o'food", &["01"]),
        ("O'Brien", &[]),
        ("desc:dogs'", &["03"]),
        ("desc:'team", &["02"]),
        ("'team", &[]),
        ("'desc:lunch", &[]),
        ("desc:Brien\"", &[]),
        // Quoted: the whole term, or its value.
        ("\"desc:O'Brien pub\"", &["01"]),
        ("desc:\"O'Brien\"", &["01"]),
        ("'x y'", &["02"]),
        ("acct:'x y'", &["02"]),
        ("not:'x y'", &["01", "02", "03"]),
        ("acct:'x y' desc:lunch", &["02"]),
        ("'dogs' desc:home", &["03"]),
        // Quotes inside a word join nothing.
        ("a'b c'd", &[]),
        ("desc:lun'ch' x", &[]),
        ("desc:O'Brien pub'", &[]),
        // What follows a closing quote directly ends the query.
        ("desc:'O'Brien", &["01", "03"]),
        ("desc:'O'Brien pub'", &["01", "03"]),
        ("'desc:lunch 'team'", &["02"]),
        ("'desc:lunch'x desc:nothing", &["02"]),
        ("desc:'O' 'Brien'", &[]),
    ];
    for (query, expected) in cases {
        assert_eq!(days(query), *expected, "= {query}");
    }
}

/// Patterns are hledger's regular expressions, not the `regex` crate's: an
/// escaped letter is that letter, a `{` that no digit follows is a plain
/// character, and `cur:` anchors its pattern without grouping it. Each
/// expectation is what hledger 2.0.99 `print` shows (2026-12-28).
#[test]
fn patterns_are_read_as_hledger_reads_them() {
    let books = "\
2026-01-01 {gift} card
    assets:401k      $10
    assets:cash

2026-01-02 lunch
    expenses:food    10 EUR
    assets:cash
";
    let cases: &[(&str, &[&str])] = &[
        (r"acct:\d", &["02 expenses:food"]),
        (r"acct:\w", &[]),
        ("acct:[[:digit:]]", &["01 assets:401k"]),
        (r"acct:\<food\>", &["02 expenses:food"]),
        (r"desc:\d not:acct:cash", &["01 assets:401k"]),
        ("desc:{gift not:acct:cash", &["01 assets:401k"]),
        ("desc:un{1,2} not:acct:cash", &["02 expenses:food"]),
        (
            r"cur:EU|\$",
            &[
                "01 assets:401k",
                "01 assets:cash",
                "02 expenses:food",
                "02 assets:cash",
            ],
        ),
        ("cur:EU", &[]),
    ];
    for (query, expected) in cases {
        assert_eq!(matched_in(books, query), *expected, "{query}");
    }
    for refused in ["desc:(?:gift)", "desc:gift{2", "desc:gif*?", "desc:gift|"] {
        assert!(Query::parse(refused).unsupported().is_some(), "{refused}");
    }
}
