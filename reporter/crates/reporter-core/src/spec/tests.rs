use super::*;

fn words(source: &str) -> Vec<String> {
    shlex::split(source).expect("balanced")
}

fn spec(source: &str) -> DataSpec {
    DataSpec::from_words(&words(source)).unwrap_or_else(|e| panic!("{source}: {e}"))
}

fn err(source: &str) -> SpecError {
    DataSpec::from_words(&words(source)).expect_err(source)
}

/// The canonical flag words, in order.
fn canon(source: &str) -> Vec<String> {
    spec(source)
        .flags()
        .iter()
        .map(FlagUse::canonical)
        .collect()
}

#[test]
fn commands_and_aliases() {
    for (source, command) in [
        ("balance", HledgerCommand::Balance),
        ("bal", HledgerCommand::Balance),
        ("reg", HledgerCommand::Register),
        ("areg checking", HledgerCommand::Aregister),
        ("print", HledgerCommand::Print),
        ("bs", HledgerCommand::BalanceSheet),
        ("bse", HledgerCommand::BalanceSheetEquity),
        ("is", HledgerCommand::IncomeStatement),
        ("cf", HledgerCommand::Cashflow),
        ("cashflow", HledgerCommand::Cashflow),
    ] {
        match spec(source) {
            DataSpec::Hledger(h) => assert_eq!(h.command, command, "{source}"),
            other => panic!("{source}: {other:?}"),
        }
    }
    // Copied from a terminal.
    assert!(matches!(spec("hledger bal -M"), DataSpec::Hledger(_)));
}

#[test]
fn refused_and_unknown_commands() {
    for word in [
        "add", "import", "get", "run", "repl", "ui", "web", "setup", "help", "check", "close",
        "rewrite",
    ] {
        assert!(
            matches!(err(word), SpecError::RefusedCommand { .. }),
            "{word}"
        );
    }
    assert!(matches!(err("stats"), SpecError::RefusedCommand { .. }));
    assert!(matches!(err("hledger-foo"), SpecError::AddOn(_)));
    let unknown = err("iadd");
    assert!(matches!(unknown, SpecError::UnknownCommand(_)));
    assert!(unknown.to_string().contains("hledger-iadd"), "{unknown}");
    // hledger's command names are case-sensitive.
    assert!(matches!(err("BAL"), SpecError::UnknownCommand(_)));
    assert_eq!(err(""), SpecError::Empty);
    assert!(matches!(err("-M bal"), SpecError::FlagFirst(_)));
}

#[test]
fn long_flags_with_and_without_equals() {
    assert_eq!(
        canon("bal --begin 2026-11 --end=2027"),
        ["--begin=2026-11", "--end=2027"]
    );
    assert_eq!(canon("bal --period 'this month'"), ["--period=this month"]);
    assert_eq!(
        canon("bal --alias a=b --alias=/x/=y"),
        ["--alias=a=b", "--alias=/x/=y"]
    );
    assert!(matches!(
        err("bal --monthly=yes"),
        SpecError::UnexpectedValue { .. }
    ));
    assert!(matches!(err("bal --begin"), SpecError::MissingValue { .. }));
    assert!(matches!(err("bal --pivot="), SpecError::BadValue { .. }));
}

#[test]
fn short_clusters_read_like_cmdargs() {
    // Verified on hledger 2.0: -MH, -MTA, -Tb2026-10, -bM, -p=monthly, -X=mi.
    assert_eq!(canon("bal -MH"), ["--monthly", "--historical"]);
    assert_eq!(canon("bal -MTA"), ["--monthly", "--row-total", "--average"]);
    assert_eq!(canon("bal -Tb2026-10"), ["--row-total", "--begin=2026-10"]);
    assert_eq!(canon("bal -bM"), ["--begin=M"]);
    assert_eq!(canon("bal -p=monthly"), ["--period=monthly"]);
    assert_eq!(canon("bal -p==x"), ["--period==x"]);
    assert_eq!(
        canon("bal -X=mi -Xkcal"),
        ["--exchange=mi", "--exchange=kcal"]
    );
    assert_eq!(canon("bal -p monthly"), ["--period=monthly"]);
    assert_eq!(canon("bal -%"), ["--percent"]);
    assert_eq!(canon("reg -r fitness"), ["--related"]);
}

#[test]
fn numeric_depth_only_as_its_own_word() {
    assert_eq!(canon("bal -2"), ["--depth=2"]);
    assert_eq!(
        canon("bal -12 --depth=fitness=1 --depth 3"),
        ["--depth=12", "--depth=fitness=1", "--depth=3"]
    );
    // hledger 2.0: "Unknown flag: -2".
    assert_eq!(err("bal -MH2"), SpecError::UnknownFlag("-2".into()));
    assert!(matches!(
        err("bal --depth=fit=x"),
        SpecError::BadValue { .. }
    ));
    assert!(matches!(err("bal --depth==1"), SpecError::BadValue { .. }));
    assert!(matches!(err("bal --drop x"), SpecError::BadValue { .. }));
}

#[test]
fn optional_values_need_equals() {
    // `--budget food`: the flag, then a query term (hledger 2.0 agrees).
    let s = spec("bal --budget food -M");
    assert_eq!(s.flags()[0].value, None);
    assert_eq!(s.query(), ["food"]);
    assert_eq!(canon("bal --budget=food"), ["--budget=food"]);
    assert_eq!(canon("bal --budget="), ["--budget="]);
    assert_eq!(canon("bal --forecast"), ["--forecast"]);
    assert_eq!(spec("bal --forecast 2027").query(), ["2027"]);
    assert_eq!(canon("bal --forecast=2027"), ["--forecast=2027"]);
}

#[test]
fn a_flag_like_value_word_is_refused() {
    for source in [
        "bal -p -M",
        "bal --period -M",
        "bal --depth -1",
        "bal -X -",
        "bal -b @dates.args",
    ] {
        assert!(
            matches!(err(source), SpecError::ValueLooksLikeFlag { .. }),
            "{source}"
        );
    }
    // Spelled out, a dash value is unambiguous.
    assert_eq!(canon("bal --period=-M"), ["--period=-M"]);
}

#[test]
fn abbreviations_are_refused_with_the_full_names() {
    let e = err("bal --forec");
    assert_eq!(
        e,
        SpecError::Abbreviated {
            given: "--forec".into(),
            candidates: "--forecast".into()
        }
    );
    let e = err("bal --de 1");
    assert!(
        e.to_string().contains("--depth") && e.to_string().contains("--declared"),
        "{e}"
    );
    // A prefix of a refused flag is refused too, not passed on.
    assert!(err("bal --fil x").to_string().contains("--file"));
    assert!(matches!(err("bal --Monthly"), SpecError::UnknownFlag(_)));
}

#[test]
fn every_refused_flag_is_refused_with_its_reason() {
    for refused in flags::REFUSED {
        if let Some(long) = refused.long {
            for source in [format!("bal --{long}"), format!("bal --{long}=x")] {
                match err(&source) {
                    SpecError::RefusedFlag { reason, .. } => {
                        assert_eq!(reason, refused.reason, "{source}")
                    }
                    other => panic!("{source}: {other:?}"),
                }
            }
        }
        if let Some(short) = refused.short {
            for source in [
                format!("bal -{short}"),
                format!("bal -M{short}x"),
                format!("bal -{short}x"),
            ] {
                assert!(
                    matches!(err(&source), SpecError::RefusedFlag { .. }),
                    "{source}"
                );
            }
        }
    }
    assert!(err("bal -f /etc/passwd").to_string().contains("journal:"));
}

#[test]
fn unknown_flags_are_refused() {
    for source in ["bal -I", "bal --layout=tidy", "bal -é"] {
        assert!(matches!(err(source), SpecError::UnknownFlag(_)), "{source}");
    }
}

#[test]
fn no_total_sum_and_lots_are_allowed_where_hledger_takes_them() {
    // Allowed by Patrick 2026-12-07; scopes measured on hledger 2.0.
    for source in [
        "bal --sum",
        "bal -N",
        "bal -MN",
        "is --no-total",
        "bs --sum",
        "bal --lots",
        "reg --lots",
        "print --lots",
    ] {
        assert!(DataSpec::from_words(&words(source)).is_ok(), "{source}");
    }
    for source in ["reg -N", "areg x --no-total", "print --sum", "reg --sum"] {
        assert!(DataSpec::from_words(&words(source)).is_err(), "{source}");
    }
}

#[test]
fn flags_a_command_does_not_take() {
    // Read off hledger 2.0's "Unknown flag" answers.
    for source in [
        "reg --budget",
        "reg -T",
        "areg x --count",
        "print -H",
        "print --related",
        "bs --budget",
        "is --invert",
        "cf --transpose",
        "reg --transpose",
    ] {
        assert!(
            matches!(err(source), SpecError::NotForCommand { .. }),
            "{source}"
        );
    }
    for source in [
        "reg -H -A --related --invert --drop 1",
        "print --invert -E",
        "is -T -A -S -% --count",
    ] {
        spec(source);
    }
}

#[test]
fn a_lone_currency_symbol_is_literal() {
    assert_eq!(spec("bal cur:$").query(), ["cur:\\$"]);
    assert_eq!(spec("bal not:cur:$").query(), ["not:cur:\\$"]);
    assert_eq!(spec(r#"bal "cur:\\$""#).query(), ["cur:\\$"]);
    assert_eq!(spec("bal cur:€").query(), ["cur:€"]);
    assert_eq!(spec("bal cur:USD").query(), ["cur:USD"]);
}

#[test]
fn query_terms() {
    let s = spec("bal expenses not:food amt:>0 'desc:a b' -- not:x");
    assert_eq!(
        s.query(),
        ["expenses", "not:food", "amt:>0", "desc:a b", "not:x"]
    );
    for (source, want) in [
        ("bal -- -x", QueryTermError::Flag),
        ("bal -", QueryTermError::Flag),
        ("bal @x", QueryTermError::ArgumentFile),
    ] {
        assert!(
            matches!(err(source), SpecError::BadQueryTerm { reason, .. } if reason == want),
            "{source}"
        );
    }
    let words = ["bal".to_string(), "a\u{7}".to_string()];
    assert!(matches!(
        DataSpec::from_words(&words),
        Err(SpecError::BadQueryTerm {
            reason: QueryTermError::ControlCharacter,
            ..
        })
    ));
    let long = format!("bal {}", "a".repeat(301));
    assert!(matches!(
        err(&long),
        SpecError::BadQueryTerm {
            reason: QueryTermError::TooLong,
            ..
        }
    ));
    let ok = format!("bal {}", "é".repeat(300));
    spec(&ok);
    assert_eq!(
        check_query_term("a\u{7}"),
        Err(QueryTermError::ControlCharacter)
    );
    assert_eq!(
        check_query_term("a\u{85}"),
        Err(QueryTermError::ControlCharacter)
    );
    assert_eq!(check_query_term("@x"), Err(QueryTermError::ArgumentFile));
    assert_eq!(check_query_term("x@y"), Ok(()));
}

#[test]
fn control_characters_in_values_are_refused() {
    let words = ["bal".to_string(), "--pivot=a\nb".to_string()];
    assert!(matches!(
        DataSpec::from_words(&words),
        Err(SpecError::BadValue { .. })
    ));
    let words = [
        "bal".to_string(),
        "--pivot".to_string(),
        "a\u{1b}[31m".to_string(),
    ];
    assert!(matches!(
        DataSpec::from_words(&words),
        Err(SpecError::BadValue { .. })
    ));
}

#[test]
fn argv_is_canonical_with_the_fixed_flags_last() {
    let s = spec("bal fitness:run -MH -b 'this month' --budget");
    let journals = [
        PathBuf::from("/books/all.journal"),
        PathBuf::from("-odd.journal"),
        PathBuf::from("@x.journal"),
    ];
    let argv: Vec<String> = s
        .hledger_argv(&journals)
        .expect("hledger")
        .into_iter()
        .map(|a| a.into_string().expect("utf-8"))
        .collect();
    assert_eq!(
        argv,
        [
            "balance",
            "--monthly",
            "--historical",
            "--begin=this month",
            "--budget",
            "fitness:run",
            "--no-conf",
            "--pager=n",
            "--color=n",
            "-O",
            "json",
            "-f",
            "/books/all.journal",
            "-f",
            "./-odd.journal",
            "-f",
            "./@x.journal",
        ]
    );
}

#[test]
fn source_strings_round_trip() {
    for source in [
        "bal fitness:run -M -b \"this month\"",
        "bal -MTA --depth=2 'desc:a \"b\"' not:x '#tag' --pivot=#x",
        "reg 'back\\slash' --alias '/a b/=c'",
        "bal --budget= --forecast",
        "aging payable --by customer --buckets 15,45 --detail -M acme",
        "balances receivable --by=customer",
        "statement cashflow -Y",
        "ledger assets:checking -b 2026",
        "unbilled time --pivot client",
        "trial-balance",
    ] {
        let first = spec(source);
        let printed = first.to_source_string();
        assert_eq!(spec(&printed), first, "{source} → {printed}");
    }
    assert_eq!(
        spec("bal -MH expenses").to_source_string(),
        "balance --monthly --historical expenses"
    );
    assert_eq!(
        spec("bal -b 'this month'").to_source_string(),
        "balance --begin=\"this month\""
    );
}

#[test]
fn native_commands() {
    let DataSpec::Native(aging) = spec("aging receivable -M --buckets 30,60,90,120 --detail acme")
    else {
        panic!("native");
    };
    assert_eq!(
        aging.command,
        NativeCommand::Aging {
            side: Side::Receivable,
            by: Party::Customer,
            buckets: vec![30, 60, 90, 120],
            detail: true
        }
    );
    assert_eq!(aging.flags.len(), 1);
    assert_eq!(aging.query, ["acme"]);
    let DataSpec::Native(payable) = spec("aging payable") else {
        panic!("native");
    };
    assert!(
        matches!(payable.command, NativeCommand::Aging { by: Party::Vendor, ref buckets, .. } if buckets[..] == DEFAULT_BUCKETS)
    );
    assert_eq!(payable.to_source_string(), "aging payable");
    assert!(spec("aging payable").hledger_argv(&[]).is_none());

    assert!(matches!(err("aging"), SpecError::MissingSubject { .. }));
    assert!(matches!(err("aging -M"), SpecError::MissingSubject { .. }));
    assert!(matches!(
        err("aging sideways"),
        SpecError::BadSubject { .. }
    ));
    assert!(matches!(
        err("statement balance"),
        SpecError::BadSubject { .. }
    ));
    assert!(matches!(
        err("aging receivable --by supplier"),
        SpecError::BadValue { .. }
    ));
    assert!(matches!(
        err("aging receivable --by vendor --by vendor"),
        SpecError::Repeated { .. }
    ));
    for bad in [
        "0,30",
        "60,30",
        "30,30",
        "x",
        "30,,60",
        "1,2,3,4,5,6,7,8,9,10,11,12,13",
    ] {
        assert!(
            matches!(
                err(&format!("aging receivable --buckets {bad}")),
                SpecError::BadValue { .. }
            ),
            "{bad}"
        );
    }
    // Only the shared flags, plus their own.
    assert!(matches!(
        err("insights -H"),
        SpecError::NotForCommand { .. }
    ));
    assert!(matches!(
        err("ledger --budget"),
        SpecError::NotForCommand { .. }
    ));
    assert!(matches!(
        err("ledger --detail"),
        SpecError::NotForCommand { .. }
    ));
    assert!(matches!(
        err("bal --by customer"),
        SpecError::NotForCommand { .. }
    ));
    assert!(matches!(
        err("balances payable --buckets 30"),
        SpecError::NotForCommand { .. }
    ));
    assert!(matches!(err("gains -f x"), SpecError::RefusedFlag { .. }));
    for source in [
        "insights",
        "saas -Y",
        "subscriptions",
        "holdings --pivot sector",
        "gains -b 2026",
        "trial-balance -C",
    ] {
        assert!(matches!(spec(source), DataSpec::Native(_)), "{source}");
    }
}

#[test]
fn word_limit() {
    let many: Vec<String> = std::iter::once("bal".to_string())
        .chain((0..MAX_WORDS).map(|i| format!("a{i}")))
        .collect();
    assert_eq!(DataSpec::from_words(&many), Err(SpecError::TooManyWords));
}

#[test]
fn messages_escape_and_shorten_words() {
    let words = ["bal".to_string(), format!("@{}\u{1b}", "x".repeat(200))];
    let message = DataSpec::from_words(&words)
        .expect_err("refused")
        .to_string();
    assert!(
        message.contains("\\u{1b}") || message.contains('…'),
        "{message}"
    );
    assert!(!message.contains('\u{1b}'));
    assert!(message.len() < 300, "{message}");
}

// A historical report's balances include everything before its start, so
// Show entries drops `-b` and says so; a period stays, with its own note.
#[test]
fn entries_of_a_historical_report_start_at_the_beginning() {
    let spec =
        |source: &str| DataSpec::from_words(&shlex::split(source).expect("words")).expect("valid");
    let listed = |source: &str| {
        spec(source)
            .entries()
            .expect("hledger")
            .expect("allowed")
            .to_source_string()
    };
    assert_eq!(
        listed("bal -H -M -b 2026-01 assets"),
        spec("print assets").to_source_string()
    );
    assert_eq!(
        listed("bs -b 2026-12 -e 2027-01"),
        spec("print --end=2027-01 type:ALE").to_source_string()
    );
    assert!(spec("bs -b 2026-12").entries_note().is_some());
    // --change makes a balance sheet a flow: its start date stands.
    assert_eq!(
        listed("bs --change -b 2026-12"),
        spec("print --begin=2026-12 type:ALE").to_source_string()
    );
    assert!(spec("bs --change -b 2026-12").entries_note().is_none());
    // The last of -H/--cumulative wins.
    assert!(
        spec("bal -H --cumulative -b 2026-01")
            .entries_note()
            .is_none()
    );
    // A period can't be cut to its end: it stays, and the note says so.
    let period = spec("bs -p 2026");
    assert!(period.entries_note().is_some_and(|n| n.contains("period")));
    assert!(listed("bs -p 2026").contains("2026"));
    // No start date, nothing to say.
    assert!(spec("bs").entries_note().is_none());
    assert!(spec("bal -b 2026-01").entries_note().is_none());
}

// Show entries runs `print` with the block's query and period.
#[test]
fn entries_keep_the_query_and_period_and_drop_the_layout() {
    let spec =
        |source: &str| DataSpec::from_words(&shlex::split(source).expect("words")).expect("valid");
    let entries = spec("bal expenses -M -b 2026-01 -e 2026-04 --depth=2 -R")
        .entries()
        .expect("hledger")
        .expect("allowed");
    assert_eq!(
        entries.to_source_string(),
        spec("print --begin=2026-01 --end=2026-04 --real expenses").to_source_string()
    );
    let is = spec("is -Q").entries().expect("hledger").expect("allowed");
    assert_eq!(is.query(), ["type:RX"]);
    assert!(spec("aging receivable").entries().is_none());
}
