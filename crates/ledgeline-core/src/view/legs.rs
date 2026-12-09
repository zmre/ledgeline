//! How tall each journal row is in posting lines, and whether it stays one
//! line (plan 52 D8, D9). The SPA windows the filtered list before its rows
//! load, so the engine answers both for every position up front
//! (`GET /api/journal/layout`) and again on each served row (`compact`).
//!
//! - [`compact`] is D8's auto rule: a transaction stays one line when its
//!   WRITTEN postings form a simple flow (the SPA's
//!   `rowModel.ts::accountFlow` gives `flow`), none of them is virtual and
//!   none carries more than one amount. Postings an `=` rule generated do not
//!   count, so a sale under a tax rule keeps its one line and `+N auto` badge.
//! - [`leg_lines`] is D9's height: the sum over the postings a row shows of
//!   `max(1, amounts)`. Generated postings count — they are on the row when
//!   `--auto` is in force and absent otherwise. A collapsed transfer row shows
//!   its two real legs; a recognition group row shows none.

use crate::model::{PostingType, Transaction};
use serde::Serialize;

/// What a journal row is, as far as its height goes.
#[derive(Debug, Clone, Copy)]
pub enum LegRow<'a> {
    /// An ordinary transaction row.
    Txn(&'a Transaction),
    /// A collapsed linked transfer pair (plan 35 D11).
    Transfer,
    /// A month of posted recognition entries (plan 45 D8).
    RecognitionGroup,
}

/// One row's layout: its posting lines and whether it stays one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// Posting lines under the header line ([`leg_lines`]).
    pub lines: u16,
    /// The D8 auto rule ([`row_compact`]).
    pub compact: bool,
}

impl Shape {
    /// The shape of `row`.
    #[must_use]
    pub fn of(row: LegRow<'_>) -> Self {
        Self {
            lines: leg_lines(row),
            compact: row_compact(row),
        }
    }
}

/// The sign of a quantity: -1, 0 or 1.
fn sign(mantissa: i128) -> i8 {
    match mantissa.cmp(&0) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// A posting's net sign across its commodities (`postingNetSign`): `Some(0)`
/// when every commodity nets to zero (or it has no amounts), `None` when the
/// commodities disagree in sign — or a sum overflows, which no real journal
/// does and which is then read as "not a simple flow".
fn net_sign(posting: &crate::model::Posting) -> Option<i8> {
    let mut net: Vec<(&str, crate::decimal::Dec)> = Vec::with_capacity(posting.amounts.len());
    for amount in &posting.amounts {
        let commodity = amount.commodity.as_str();
        match net.iter_mut().find(|(c, _)| *c == commodity) {
            Some((_, sum)) => *sum = sum.add(amount.quantity).ok()?,
            None => net.push((commodity, amount.quantity)),
        }
    }
    net.iter()
        .map(|(_, qty)| sign(qty.mantissa))
        .filter(|s| *s != 0)
        .try_fold(0i8, |acc, s| match acc {
            0 => Some(s),
            _ if acc == s => Some(acc),
            _ => None,
        })
}

/// Whether the written postings of `txn` are exactly one source account and
/// one different destination account (`accountFlow(txn).kind === "flow"`).
/// Zero-net postings take no side; repeated accounts count once.
#[must_use]
pub fn is_flow(txn: &Transaction) -> bool {
    let mut sources: Vec<&str> = Vec::new();
    let mut dests: Vec<&str> = Vec::new();
    for posting in written(txn) {
        let side = match net_sign(posting) {
            None => return false,
            Some(-1) => &mut sources,
            Some(1) => &mut dests,
            Some(_) => continue,
        };
        let account = posting.account.as_str();
        if !side.contains(&account) {
            side.push(account);
        }
    }
    matches!((sources.as_slice(), dests.as_slice()), ([source], [dest]) if source != dest)
}

/// The postings the file writes: everything an `=` rule did not generate.
fn written(txn: &Transaction) -> impl Iterator<Item = &crate::model::Posting> {
    txn.postings
        .iter()
        .filter(|posting| posting.generated.is_none())
}

/// D8: whether `txn` stays one line in auto mode — a simple flow over its
/// written postings, none of them virtual and none with more than one amount.
/// Assertions, comments and costs do not force expansion.
#[must_use]
pub fn compact(txn: &Transaction) -> bool {
    written(txn).all(|posting| posting.ptype == PostingType::Regular && posting.amounts.len() <= 1)
        && is_flow(txn)
}

/// D8 for a row: a transaction by [`compact`]; a collapsed transfer is drawn
/// as its `from → to` flow and a recognition group as one line in every mode,
/// so both are compact.
#[must_use]
pub fn row_compact(row: LegRow<'_>) -> bool {
    match row {
        LegRow::Txn(txn) => compact(txn),
        LegRow::Transfer | LegRow::RecognitionGroup => true,
    }
}

/// D9: the posting lines `row` takes when expanded — per shown posting
/// `max(1, amounts)`, generated postings included. Saturates at `u16::MAX`.
#[must_use]
pub fn leg_lines(row: LegRow<'_>) -> u16 {
    match row {
        LegRow::Txn(txn) => txn.postings.iter().fold(0u16, |lines, posting| {
            let own = u16::try_from(posting.amounts.len().max(1)).unwrap_or(u16::MAX);
            lines.saturating_add(own)
        }),
        LegRow::Transfer => 2,
        LegRow::RecognitionGroup => 0,
    }
}

/// `count` consecutive rows sharing one [`Shape`]; serializes as the wire's
/// `[lines, compact, count]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Run(pub u16, pub bool, pub u32);

/// Run-length encode `shapes` (display order): one [`Run`] per maximal
/// stretch of equal shapes.
#[must_use]
pub fn runs(shapes: impl IntoIterator<Item = Shape>) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for shape in shapes {
        match out.last_mut() {
            Some(Run(lines, compact, count))
                if *lines == shape.lines && *compact == shape.compact && *count < u32::MAX =>
            {
                *count += 1;
            }
            _ => out.push(Run(shape.lines, shape.compact, 1)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auto::apply_journal;
    use crate::model::Journal;
    use crate::parse::parse_journal;

    fn journal(text: &str) -> Journal {
        parse_journal(text, "inline.journal").expect("parses")
    }

    fn only(text: &str) -> Transaction {
        let mut parsed = journal(text);
        assert_eq!(parsed.transactions.len(), 1, "one transaction in {text}");
        parsed.transactions.remove(0)
    }

    fn lines(txn: &Transaction) -> u16 {
        leg_lines(LegRow::Txn(txn))
    }

    // -- D8: every branch of the auto rule ---------------------------------

    #[test]
    fn a_simple_flow_is_compact() {
        let txn = only(
            "2026-07-03 Safeway\n    expenses:food:groceries  $56.24\n    liabilities:cc:visa\n",
        );
        assert!(is_flow(&txn));
        assert!(compact(&txn));
        assert_eq!(lines(&txn), 2);
    }

    #[test]
    fn a_three_way_split_is_a_list() {
        let txn = only(
            "2026-06-30 Paycheck\n    assets:bank:checking  $3200\n    assets:retirement:401k  $400\n    income:salary  $-3600\n",
        );
        assert!(!is_flow(&txn));
        assert!(!compact(&txn));
        assert_eq!(lines(&txn), 3);
    }

    #[test]
    fn a_virtual_written_posting_expands_the_row() {
        let unbalanced = only(
            "2026-07-01 Budget\n    expenses:food  $10\n    assets:cash  $-10\n    (expenses:food)  $5\n",
        );
        assert!(is_flow(&unbalanced), "(a) sits on the side it already has");
        assert!(!compact(&unbalanced));

        let balanced =
            only("2026-07-01 Envelope\n    [assets:envelope:food]  $10\n    [assets:cash]  $-10\n");
        assert!(is_flow(&balanced));
        assert!(
            !compact(&balanced),
            "a [balanced] virtual posting expands too"
        );
    }

    #[test]
    fn a_multi_amount_posting_expands_the_row_and_takes_a_line_per_amount() {
        // A sign-agreeing two-commodity posting is still a flow, but two
        // amounts on one leg cannot sit on one line.
        let txn = only(
            "2026-07-05 Exchange\n    assets:wallet  $10\n    assets:wallet  EUR 9\n    assets:cash  $-10\n    assets:cash  EUR -9\n",
        );
        assert!(compact(&txn), "one amount per written posting");

        let mut merged = txn.clone();
        let extra = merged.postings.remove(1).amounts.remove(0);
        merged.postings[0].amounts.push(extra);
        assert!(is_flow(&merged));
        assert!(!compact(&merged));
        assert_eq!(lines(&merged), 4, "2 + 1 + 1");
    }

    #[test]
    fn the_same_account_on_both_sides_is_a_list() {
        let txn = only("2026-07-06 Reclass\n    assets:cash  $5\n    assets:cash  $-5\n");
        assert!(!is_flow(&txn));
        assert!(!compact(&txn));
    }

    #[test]
    fn assertions_comments_and_costs_do_not_force_expansion() {
        let txn = only(
            "2026-04-14 Buy  ; note\n    assets:broker:vti  2 VTI @ $250  ; lot: one\n    assets:bank:checking  $-500 = $1000\n",
        );
        assert!(compact(&txn));
    }

    #[test]
    fn generated_postings_do_not_count_against_compact_but_add_lines_under_auto() {
        let raw = journal(
            "= revenue:sales\n    liabilities:tax:sales  *0.08\n    expenses:tax:sales  *-0.08\n\n2026-07-10 Sale\n    assets:bank:checking  $100\n    revenue:sales\n",
        );
        let plain = &raw.transactions[0];
        assert!(compact(plain));
        assert_eq!(lines(plain), 2, "without --auto the rule adds nothing");

        let auto = apply_journal(&raw);
        let sale = &auto.transactions[0];
        assert_eq!(sale.postings.len(), 4, "the rule generated two postings");
        assert!(
            sale.postings
                .iter()
                .filter(|p| p.generated.is_some())
                .count()
                == 2
        );
        assert!(compact(sale), "generated postings are left out of D8");
        assert_eq!(lines(sale), 4, "but they are drawn under --auto");
    }

    #[test]
    fn an_elided_leg_counts_its_inferred_amount() {
        let txn = only("2026-02-01 Rent\n    expenses:rent  $1500\n    assets:bank\n");
        assert!(txn.postings[1].elided);
        assert!(compact(&txn));
        assert_eq!(lines(&txn), 2);
    }

    #[test]
    fn an_amountless_virtual_leg_still_takes_one_line() {
        let txn = only(
            "2026-02-01 Memo\n    expenses:rent  $1500\n    assets:bank  $-1500\n    (memo:note)\n",
        );
        assert_eq!(lines(&txn), 3);
        assert!(!compact(&txn));
    }

    // -- D9: transfer and recognition rows -----------------------------------

    #[test]
    fn a_transfer_row_is_two_compact_lines_and_a_group_row_none() {
        assert_eq!(
            Shape::of(LegRow::Transfer),
            Shape {
                lines: 2,
                compact: true
            }
        );
        assert_eq!(
            Shape::of(LegRow::RecognitionGroup),
            Shape {
                lines: 0,
                compact: true
            }
        );
    }

    #[test]
    fn runs_merge_equal_neighbours_only() {
        let shape = |lines, compact| Shape { lines, compact };
        assert_eq!(runs([]), Vec::<Run>::new());
        assert_eq!(
            runs([
                shape(2, true),
                shape(2, true),
                shape(3, false),
                shape(2, true),
                shape(2, false),
                shape(2, false),
            ]),
            vec![
                Run(2, true, 2),
                Run(3, false, 1),
                Run(2, true, 1),
                Run(2, false, 2)
            ]
        );
        assert_eq!(
            serde_json::to_string(&Run(7, false, 3)).expect("serializes"),
            "[7,false,3]"
        );
    }

    // -- The plan 52 long entries (fixtures/journal-view/long-entries.journal)

    #[test]
    fn the_long_business_entries_expand_to_one_line_per_posting() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/journal-view/long-entries.journal"
        );
        let text = std::fs::read_to_string(path).expect("fixture readable");
        let parsed = parse_journal(&text, path).expect("parses");
        let shapes: Vec<(String, Shape)> = parsed
            .transactions
            .iter()
            .map(|txn| (txn.description.clone(), Shape::of(LegRow::Txn(txn))))
            .collect();
        let expanded = |lines| Shape {
            lines,
            compact: false,
        };
        assert_eq!(
            shapes,
            vec![
                ("Month-end: revenue recognition".into(), expanded(10)),
                ("Payroll run".into(), expanded(7)),
                ("Prepaid amortization".into(), expanded(6)),
            ]
        );
    }

    // -- Parity with web/src/lib/journal/rowModel.test.ts `accountFlow` --------

    /// The `accountFlow` cases of `rowModel.test.ts`, hand-ported: each
    /// transaction and whether the TS gives `flow`. Amounts are written the
    /// way the TS builds them (`usd(cents)`, `eur(cents)`), one posting per
    /// `PostingSpec`, so the parser's elision and balancing never step in.
    #[test]
    fn the_flow_test_agrees_with_row_model_ts() {
        fn posting(account: &str, amounts: &[(&str, i128)]) -> crate::model::Posting {
            let mut posting = only(&format!(
                "2026-07-01 x\n    {account}  $1\n    equity:x  $-1\n"
            ))
            .postings
            .remove(0);
            let template = posting.amounts.remove(0);
            posting.amounts = amounts
                .iter()
                .map(|(commodity, cents)| crate::model::Amount {
                    commodity: crate::model::Commodity::from((*commodity).to_string()),
                    quantity: crate::decimal::Dec::new(*cents, 2),
                    ..template.clone()
                })
                .collect();
            posting
        }
        fn txn(postings: Vec<crate::model::Posting>) -> Transaction {
            let mut txn = only("2026-07-01 x\n    a  $1\n    b  $-1\n");
            txn.postings = postings;
            txn
        }
        let cases: Vec<(&str, Transaction, bool, bool)> = vec![
            (
                "renders source → dest for a simple 2-posting txn",
                txn(vec![
                    posting("expenses:food:groceries", &[("$", 5624)]),
                    posting("liabilities:cc:visa", &[("$", -5624)]),
                ]),
                true,
                true,
            ),
            (
                "degrades to a plain account list for N-way splits",
                txn(vec![
                    posting("assets:bank:checking", &[("$", 320_000)]),
                    posting("assets:retirement:401k", &[("$", 40_000)]),
                    posting("income:salary", &[("$", -360_000)]),
                ]),
                false,
                false,
            ),
            (
                "still arrows a multi-commodity exchange",
                txn(vec![
                    posting("assets:cash:usd", &[("$", -10_000)]),
                    posting("assets:cash:eur", &[("EUR", 9_000)]),
                ]),
                true,
                true,
            ),
            (
                "degrades when a posting's commodities disagree in sign",
                txn(vec![
                    posting("assets:broker", &[("$", -10_000), ("EUR", 9_000)]),
                    posting("expenses:fees", &[("$", 10_000), ("EUR", -9_000)]),
                ]),
                false,
                false,
            ),
            (
                "ignores zero-net postings and dedupes repeated accounts",
                txn(vec![
                    posting("expenses:food", &[("$", 500)]),
                    posting("expenses:food", &[("$", 700)]),
                    posting("assets:cash", &[("$", -1_200)]),
                    posting("equity:rounding", &[]),
                ]),
                true,
                true,
            ),
        ];
        for (name, txn, flow, expected_compact) in cases {
            assert_eq!(is_flow(&txn), flow, "flow: {name}");
            assert_eq!(compact(&txn), expected_compact, "compact: {name}");
        }
    }
}
