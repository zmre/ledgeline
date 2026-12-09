//! Security and losslessness properties (plan 57 §3 "Caps and tests", §5).
//!
//! (a) Whatever words the validator accepts, the hledger argv holds no
//!     refused flag, no short flag of the spec's own, no word starting with
//!     `@`, and exactly the one `-O json` Reporter adds.
//! (b) parse → `to_source_string` → parse gives the same spec.
//! (c) `strip_snapshots` removes whole well-formed regions and nothing else.

use std::path::PathBuf;

use proptest::prelude::*;
use reporter_core::spec::FIXED_HLEDGER_ARGS;
use reporter_core::spec::flags::{Arity, Commands, FLAGS, FlagDef, REFUSED, ValueCheck};
use reporter_core::{BlockBody, DataSpec, NoArgsFiles, strip_snapshots};

// ---------------------------------------------------------------------------
// Word vocabularies
// ---------------------------------------------------------------------------

/// Values with every character shell quoting and flag parsing care about.
fn value() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("2026-10".to_string()),
        Just("this month".to_string()),
        Just("monthly".to_string()),
        Just("1".to_string()),
        Just("fitness=2".to_string()),
        Just("-M".to_string()),
        Just("@x.args".to_string()),
        Just("=x".to_string()),
        Just(String::new()),
        Just("customer".to_string()),
        Just("30,60".to_string()),
        "[a-z#$'\" \\\\=:,.@-]{0,8}",
        "\\PC{0,4}",
    ]
}

/// Commands: allowed, Reporter's own, refused, unknown.
fn command() -> impl Strategy<Value = Vec<String>> {
    let words = [
        "bal",
        "balance",
        "reg",
        "areg",
        "print",
        "bs",
        "bse",
        "is",
        "cf",
        "add",
        "import",
        "get",
        "repl",
        "run",
        "ui",
        "web",
        "hledger-ui",
        "iadd",
        "stats",
        "BAL",
        "-f",
        "@cmd.args",
        "hledger",
    ];
    prop_oneof![
        4 => proptest::sample::select(words.to_vec()).prop_map(|w| vec![w.to_string()]),
        1 => proptest::sample::select(vec![
            "aging receivable", "aging payable", "balances payable", "statement cashflow",
            "unbilled time", "ledger", "trial-balance", "insights", "gains", "aging", "statement x",
        ])
        .prop_map(|w| w.split(' ').map(str::to_string).collect()),
    ]
}

/// One flag-ish word (or two, for a separated value).
fn flag_words() -> impl Strategy<Value = Vec<String>> {
    let longs: Vec<&'static str> = FLAGS
        .iter()
        .map(|f| f.long)
        .chain(REFUSED.iter().filter_map(|r| r.long))
        .collect();
    let shorts: Vec<char> = FLAGS
        .iter()
        .filter_map(|f| f.short)
        .chain(REFUSED.iter().filter_map(|r| r.short))
        .chain(['N', 'I', '1', 'x'])
        .collect();
    let longs2 = longs.clone();
    let shorts2 = shorts.clone();
    prop_oneof![
        proptest::sample::select(longs.clone()).prop_map(|l| vec![format!("--{l}")]),
        (proptest::sample::select(longs2), value()).prop_map(|(l, v)| vec![format!("--{l}={v}")]),
        (proptest::sample::select(longs), value()).prop_map(|(l, v)| vec![format!("--{l}"), v]),
        proptest::collection::vec(proptest::sample::select(shorts), 1..4)
            .prop_map(|cs| vec![format!("-{}", cs.into_iter().collect::<String>())]),
        (
            proptest::collection::vec(proptest::sample::select(shorts2), 1..3),
            value()
        )
            .prop_map(|(cs, v)| vec![format!("-{}{v}", cs.into_iter().collect::<String>())]),
        "-[0-9]{1,3}".prop_map(|w| vec![w]),
        Just(vec!["--".to_string()]),
        "--[a-z]{1,6}(=[a-z]{0,3})?".prop_map(|w| vec![w]),
    ]
}

/// A query-term-ish word.
fn term() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("expenses".to_string()),
        Just("not:food".to_string()),
        Just("amt:>0".to_string()),
        Just("desc:a b".to_string()),
        Just("#tag".to_string()),
        Just("@spending.args".to_string()),
        Just("-x".to_string()),
        "[a-z:#$'\" \\\\@-]{0,8}",
        "\\PC{0,4}",
    ]
}

/// A plausible use of a flag `balance` takes, in any of the spellings the
/// validator reads, so the properties see plenty of accepted specs.
fn valid_flag() -> impl Strategy<Value = Vec<String>> {
    let defs: Vec<&'static FlagDef> = FLAGS
        .iter()
        .filter(|f| f.applies.contains(Commands::BALANCE))
        .collect();
    (proptest::sample::select(defs), 0u8..4, value()).prop_flat_map(|(def, form, chaotic)| {
        let sane = match def.check {
            ValueCheck::Depth => prop_oneof!["[0-9]{1,2}", "[a-z]{1,5}=[0-9]"].boxed(),
            ValueCheck::Count => "[0-9]{1,2}".boxed(),
            _ => prop_oneof![
                "[a-z0-9][a-z0-9 #$'\"\\\\=:,.-]{0,10}".boxed(),
                Just(chaotic).boxed(),
            ]
            .boxed(),
        };
        sane.prop_map(move |v| {
            let short = def.short.map(|c| format!("-{c}"));
            match (def.arity, form, short) {
                (Arity::None, 0, Some(s)) => vec![s],
                (Arity::None, _, _) => vec![format!("--{}", def.long)],
                (Arity::Optional, 0 | 1, _) => vec![format!("--{}", def.long)],
                (Arity::Optional, _, _) => vec![format!("--{}={v}", def.long)],
                (Arity::Required, 0, Some(s)) => vec![format!("{s}{v}")],
                (Arity::Required, 1, Some(s)) => vec![s, v],
                (Arity::Required, 2, _) => vec![format!("--{}", def.long), v],
                (Arity::Required, _, _) => vec![format!("--{}={v}", def.long)],
            }
        })
    })
}

fn source_words() -> impl Strategy<Value = Vec<String>> {
    let command = prop_oneof![
        3 => Just(vec!["bal".to_string()]),
        2 => command(),
    ];
    let word = prop_oneof![
        4 => valid_flag(),
        2 => flag_words(),
        2 => term().prop_map(|t| vec![t]),
    ];
    (command, proptest::collection::vec(word, 0..8)).prop_map(|(mut words, rest)| {
        words.extend(rest.into_iter().flatten());
        words
    })
}

// ---------------------------------------------------------------------------
// (a) and (b)
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn accepted_specs_yield_a_safe_argv(words in source_words()) {
        let Ok(spec) = DataSpec::from_words(&words) else { return Ok(()); };
        let journals = [PathBuf::from("/books/all.journal"), PathBuf::from("@odd.journal")];
        let Some(argv) = spec.hledger_argv(&journals) else { return Ok(()); };
        let argv: Vec<String> = argv.into_iter().map(|a| a.into_string().expect("utf-8")).collect();
        let tail = FIXED_HLEDGER_ARGS.len() + 2 * journals.len();
        let (own, ours) = argv.split_at(argv.len() - tail);
        prop_assert_eq!(&ours[..FIXED_HLEDGER_ARGS.len()], &FIXED_HLEDGER_ARGS[..]);
        for word in &argv {
            prop_assert!(!word.starts_with('@'), "{:?}", argv);
        }
        // The spec's words: the command, canonical long flags, query terms.
        for word in &own[1..] {
            if let Some(long) = word.strip_prefix("--") {
                let name = long.split_once('=').map_or(long, |(n, _)| n);
                prop_assert!(FLAGS.iter().any(|f| f.long == name), "{:?} in {:?}", word, argv);
                prop_assert!(!REFUSED.iter().any(|r| r.long == Some(name)), "{:?}", argv);
            } else {
                prop_assert!(!word.starts_with('-'), "{:?} in {:?}", word, argv);
                prop_assert!(!word.chars().any(char::is_control), "{:?}", argv);
            }
        }
        prop_assert_eq!(argv.iter().filter(|w| *w == "-O").count(), 1);
        let o = argv.iter().position(|w| w == "-O").expect("-O");
        prop_assert_eq!(argv[o + 1].as_str(), "json");
        prop_assert!(o >= own.len());
        prop_assert_eq!(argv.iter().filter(|w| *w == "-f").count(), journals.len());
        prop_assert!(!argv.iter().any(|w| w.starts_with("--output") || w.starts_with("--file") || w.starts_with("--rules")));
    }

    #[test]
    fn source_strings_round_trip(words in source_words()) {
        let Ok(spec) = DataSpec::from_words(&words) else { return Ok(()); };
        let printed = spec.to_source_string();
        let again = BlockBody::parse(&printed).data_spec(&NoArgsFiles);
        prop_assert_eq!(again.as_ref(), Ok(&spec), "{:?} → {}", words, printed);
        // And printing is stable.
        prop_assert_eq!(again.map(|s| s.to_source_string()).ok(), Some(printed));
    }
}

// ---------------------------------------------------------------------------
// (c) strip_snapshots
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Piece {
    /// Anything that isn't a well-formed pair, malformed markers included.
    Text(String),
    /// A well-formed region (its text, markers included).
    Region(String),
}

/// Lines that change markdown structure, plus malformed markers with ids no
/// region uses. An images begin can't pair with anything here (no text line
/// is an images end; two would be a real region, since images markers have
/// no id).
fn text_line() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => "[a-z ]{0,12}",
        1 => Just(String::new()),
        1 => Just("# Heading".to_string()),
        1 => Just("Setext".to_string()),
        1 => Just("---".to_string()),
        1 => Just("- item".to_string()),
        1 => Just("> quote".to_string()),
        1 => Just("```".to_string()),
        1 => Just("~~~ledgeline-report".to_string()),
        1 => Just("    indented".to_string()),
        1 => Just("<div>".to_string()),
        1 => Just("| a | b |".to_string()),
        1 => (0u8..50).prop_map(|n| format!("<!-- ledgeline-report:begin bad-{n} -->")),
        1 => (0u8..50).prop_map(|n| format!("<!-- ledgeline-report:end stray-{n} -->")),
        1 => Just("<!-- ledgeline-report:images -->".to_string()),
        1 => Just("text <!-- ledgeline-report:begin lr-inline --> inline".to_string()),
    ]
}

fn region_line() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("| Color | Amount |".to_string()),
        Just("| ----- | -----: |".to_string()),
        Just("| blue  | $120   |".to_string()),
        Just(String::new()),
        Just("> [!CAUTION]".to_string()),
        Just("> hledger failed".to_string()),
        Just("![chart][lr-x]".to_string()),
        "[a-z ]{0,10}",
    ]
}

fn pieces(plain: bool) -> impl Strategy<Value = Vec<Piece>> {
    let text = if plain {
        proptest::collection::vec(prop_oneof!["[a-z ]{0,12}", Just(String::new())], 1..4).boxed()
    } else {
        proptest::collection::vec(text_line(), 1..4).boxed()
    };
    let text = text.prop_map(|lines| Piece::Text(lines.iter().map(|l| format!("{l}\n")).collect()));
    let region = (
        proptest::collection::vec(region_line(), 0..4),
        any::<bool>(),
    )
        .prop_map(|(lines, images)| {
            // The id is filled in by `document`, so every region's is unique.
            let (begin, end) = if images {
                (
                    "<!-- ledgeline-report:images -->\n".to_string(),
                    "<!-- /ledgeline-report:images -->\n".to_string(),
                )
            } else {
                (
                    "<!-- ledgeline-report:begin lr-ID -->\n".to_string(),
                    "<!-- ledgeline-report:end lr-ID -->\n".to_string(),
                )
            };
            let inner: String = lines.iter().map(|l| format!("{l}\n")).collect();
            Piece::Region(format!("{begin}{inner}{end}"))
        });
    proptest::collection::vec(prop_oneof![2 => text, 1 => region], 0..8)
}

/// Number the regions' ids, and use CRLF throughout when asked.
fn document(pieces: Vec<Piece>, crlf: bool) -> Vec<Piece> {
    let eol = |s: String| if crlf { s.replace('\n', "\r\n") } else { s };
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, piece)| match piece {
            Piece::Text(t) => Piece::Text(eol(t)),
            Piece::Region(r) => Piece::Region(eol(r.replace("lr-ID", &format!("lr-{i}")))),
        })
        .collect()
}

fn text_of(pieces: &[Piece]) -> String {
    pieces
        .iter()
        .map(|p| match p {
            Piece::Text(t) | Piece::Region(t) => t.as_str(),
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    /// The output is the document with some whole regions left out: every
    /// text piece survives, byte for byte and in order.
    #[test]
    fn stripping_removes_only_whole_regions(pieces in pieces(false), crlf in any::<bool>()) {
        let pieces = document(pieces, crlf);
        let text = text_of(&pieces);
        let stripped = strip_snapshots(&text);
        let mut at = 0;
        for piece in &pieces {
            match piece {
                Piece::Text(t) => {
                    prop_assert!(stripped[at..].starts_with(t.as_str()), "lost {:?} from {:?}\n→ {:?}", t, text, stripped);
                    at += t.len();
                }
                Piece::Region(r) => {
                    if stripped[at..].starts_with(r.as_str()) {
                        at += r.len();
                    }
                }
            }
        }
        prop_assert_eq!(at, stripped.len(), "extra text in {:?}", stripped);
    }

    /// Between plain paragraphs every region goes.
    #[test]
    fn stripping_plain_documents_removes_every_region(pieces in pieces(true), crlf in any::<bool>()) {
        let pieces = document(pieces, crlf);
        let text = text_of(&pieces);
        let expected: String = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Text(t) => Some(t.as_str()),
                Piece::Region(_) => None,
            })
            .collect();
        prop_assert_eq!(strip_snapshots(&text).into_owned(), expected, "{:?}", text);
    }
}

/// (a) and (b) say nothing if the generator only makes refused sources:
/// a fair share must be accepted hledger specs, some with values.
#[test]
fn the_word_generator_reaches_accepted_specs() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let strategy = source_words();
    let (mut accepted, mut with_values) = (0, 0);
    let samples = 4000;
    for _ in 0..samples {
        let words = strategy.new_tree(&mut runner).expect("tree").current();
        if let Ok(spec @ DataSpec::Hledger(_)) = DataSpec::from_words(&words) {
            accepted += 1;
            if spec.flags().iter().any(|f| f.value.is_some()) {
                with_values += 1;
            }
        }
    }
    eprintln!("{accepted} of {samples} accepted, {with_values} with values");
    assert!(
        accepted * 4 >= samples,
        "only {accepted} of {samples} accepted"
    );
    assert!(
        with_values * 12 >= samples,
        "only {with_values} with values"
    );
}
