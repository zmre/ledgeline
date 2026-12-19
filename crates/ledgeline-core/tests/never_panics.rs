//! The journal parser and the `~` rule scanner never panic: whatever a file
//! holds, they parse it or refuse it. A panic in either fails every request
//! that reads the journal; a stack overflow aborts the app outright.
//!
//! Inputs are built from journal-shaped pieces with non-ASCII symbols mixed
//! in (`€`, `£`, `¥`, `₹`, combining marks), because a byte-offset slice that
//! splits a multi-byte character is the panic this suite has found before (a
//! `~` rule amount starting with `€`).

use ledgeline_core::parse_journal;
use ledgeline_core::periodic::PeriodicDoc;
use proptest::prelude::*;

/// Characters that stress byte-offset slicing and the amount reader.
const TRICKY: &[&str] = &[
    "€", "£", "¥", "₹", "₿", "é", "e\u{301}", "日本", "🙂", "\u{a0}", "\t", " ", "  ", "(", ")",
    "+", "-", "*", "/", "@", "@@", "=", "==", ";", ":", ",", ".", "\"", "'", "~", "{", "}", "[",
    "]", "0", "1", "12.50", "1e-3", "$", "USD", "TOK",
];

/// One journal-shaped line.
fn line() -> impl Strategy<Value = String> {
    let piece = prop::sample::select(TRICKY).prop_map(str::to_string);
    let pieces = prop::collection::vec(piece, 0..12).prop_map(|p| p.concat());
    (
        prop::sample::select(
            &[
                "2026-01-01 ",
                "~ monthly from 2026-01  ",
                "~ every 2 weeks  ",
                "    expenses:rent  ",
                "    (assets:cash)  ",
                "    [budget:food]  ",
                "commodity ",
                "    ; alias: ",
                "P 2026-01-01 ",
                "account ",
                "D ",
                "",
            ][..],
        ),
        pieces,
    )
        .prop_map(|(lead, rest)| format!("{lead}{rest}"))
}

fn journal() -> impl Strategy<Value = String> {
    prop::collection::vec(line(), 0..24).prop_map(|lines| lines.join("\n"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn journal_shaped_text_never_panics(text in journal()) {
        let _ = parse_journal(&text, "fuzz.journal");
        let doc = PeriodicDoc::parse(&text);
        let _ = doc.lines().len();
    }

    #[test]
    fn arbitrary_text_never_panics(text in "\\PC{0,400}") {
        let _ = parse_journal(&text, "fuzz.journal");
        let _ = PeriodicDoc::parse(&text);
    }
}

/// The case the fuzzing found: a `~` rule whose amount starts with a
/// multi-byte currency symbol.
#[test]
fn a_rule_amount_in_euros_scans() {
    for symbol in ["€", "£", "¥", "₹"] {
        let text =
            format!("~ monthly from 2026-01\n    expenses:rent  {symbol}500\n    assets:bank\n");
        let doc = PeriodicDoc::parse(&text);
        assert_eq!(doc.lines().len(), 2, "{symbol}");
        assert!(parse_journal(&text, "t.journal").is_ok(), "{symbol}");
    }
}

/// Deeply nested parentheses in an amount are refused, not a stack overflow:
/// parsed on a 1 MB thread (half a tokio blocking thread's stack; a debug
/// build's parser frames are large).
#[test]
fn deeply_nested_amount_parentheses_are_refused_not_a_crash() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            ["(", "-("].map(|open| {
                let depth = 10_000;
                let amount = format!("{}1{}", open.repeat(depth), ")".repeat(depth));
                let text = format!("2026-01-01 x\n    a  {amount}\n    b\n");
                parse_journal(&text, "deep.journal").is_err()
            })
        })
        .expect("thread");
    assert_eq!(handle.join().expect("no overflow"), [true, true]);
    // Shallow nesting still evaluates.
    let text = "2026-01-01 x\n    a  ((($1 + $2)) * 2)\n    b\n";
    assert!(parse_journal(text, "ok.journal").is_ok());
}
