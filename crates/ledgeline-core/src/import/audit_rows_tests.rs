use super::*;
use crate::parse::parse_journal;

fn entries(text: &str) -> Vec<Transaction> {
    parse_journal(text, "test.journal")
        .expect("parses")
        .transactions
}

fn missing(check: &Check) -> Vec<String> {
    check.missing.iter().map(ToString::to_string).collect()
}

const OFX: &str = "OFXHEADER:100

<OFX><BANKMSGSRSV1><STMTTRNRS><STMTRS><BANKTRANLIST>
<STMTTRN>
<TRNTYPE>CHECK
<DTPOSTED>20270104120000
<TRNAMT>-85.00
<FITID>20270104 000101
<CHECKNUM>000101
<NAME>Check
<MEMO>Piano &amp; tuning
</STMTTRN>
<STMTTRN>
<TRNTYPE>DEBIT
<DTPOSTED>20270105
<TRNAMT>-4.5
<FITID>20270105 7
<NAME>Corner Bakery
</STMTTRN>
</BANKTRANLIST></STMTRS></STMTTRNRS>
<STMTTRNRS><STMTRS><BANKTRANLIST><STMTTRN><DTPOSTED>20270106<TRNAMT>9.00<MEMO>Interest</STMTTRN></BANKTRANLIST></STMTRS></STMTTRNRS>
</BANKMSGSRSV1></OFX>
";

fn ofx(statement: usize) -> RawRows {
    count_rows(SourceFormat::Qfx, OFX.as_bytes(), statement).expect("counted")
}

#[test]
fn an_ofx_file_is_counted_a_statement_at_a_time() {
    let first = ofx(0);
    assert_eq!(first.rows.len(), 2);
    assert_eq!(first.rows[0].number, Some((9, "000101".to_string())));
    assert_eq!(first.rows[0].memo, Some((11, "Piano & tuning".to_string())));
    assert_eq!(
        first.rows[1].amounts,
        [Dec {
            mantissa: 45,
            places: 1
        }]
    );
    assert_eq!(ofx(1).rows[0].memo, Some((21, "Interest".to_string())));
    assert_eq!(count_rows(SourceFormat::Ofx, OFX.as_bytes(), 2), None);
}

#[test]
fn a_rules_file_that_uses_everything_leaves_nothing() {
    let used = entries(
        "2027-01-04 (101) Check  ; Piano & tuning, id:20270104 000101\n  a  -85.00\n  b\n\n\
         2027-01-05 Corner Bakery\n  a  -4.50\n  b\n",
    );
    let check = check(&ofx(0), &used);
    assert!(check.is_complete(), "{check:?}");
    assert_eq!(check.check_numbers.in_books, 1);
    assert_eq!(
        report(&check, true),
        [
            "1 check number: 1 in the journal",
            "1 note: 1 in the journal"
        ]
    );
}

#[test]
fn an_unused_check_number_and_memo_are_named_with_their_lines() {
    // The bank's id holds the check number, and that is no use to anyone.
    let used = entries("2027-01-04 Check  ; id:20270104 000101\n  a  -85.00\n  b\n");
    let check = check(&ofx(0), &used);
    assert_eq!(
        missing(&check),
        [
            "line 9 (20270104, Check): check number 000101",
            "line 11 (20270104, Check): note \"Piano & tuning\"",
        ]
    );
    // Nothing is left for the bakery, so its row was skipped.
    assert_eq!(check.transactions.skipped, 1);
}

#[test]
fn a_skipped_row_hides_no_loss_in_one_with_the_same_amount() {
    let csv = "Date,Description,Check Number,Amount,Balance\n\
               2027-01-04,Check,201,-20.00,100.00\n\
               2027-01-05,Check,202,-20.00,80.00\n\
               2027-01-06,Check,203,-20.00,60.00\n";
    let raw = count_rows(SourceFormat::Csv, csv.as_bytes(), 0).expect("counted");
    let used =
        entries("2027-01-04 (201) Check\n  a  -20.00\n  b\n\n2027-01-06 Check\n  a  -20.00\n  b\n");
    let check = check(&raw, &used);
    assert_eq!(
        missing(&check),
        ["line 4 (2027-01-06, Check): check number 203"]
    );
    assert_eq!(check.check_numbers.skipped, 1);
}

#[test]
fn a_csv_is_read_under_its_preamble_with_its_quotes() {
    let csv = "\u{feff}Account:;Everyday\r\n\r\nPosted;Payee;Check or Slip #;Memo;Debit;Credit\r\n\
               05/01/2027;\"Lamp; shop\";0;\"two\r\nlines \"\"here\"\"\";1.234,50;\r\n\
               06/01/2027;Ferry;;;;12,00\r\n";
    let raw = count_rows(SourceFormat::Csv, csv.as_bytes(), 0).expect("counted");
    assert_eq!(raw.rows.len(), 2);
    let lamp = &raw.rows[0];
    assert_eq!((lamp.line, lamp.payee.as_str()), (4, "Lamp; shop"));
    assert_eq!(lamp.number, None, "0 is no check number");
    assert_eq!(
        lamp.memo.as_ref().map(|m| m.1.as_str()),
        Some("two\r\nlines \"here\"")
    );
    assert_eq!(
        lamp.amounts,
        [Dec {
            mantissa: 12345,
            places: 1
        }]
    );
    let used = entries("2027-01-05 Lamp shop  ; two lines \"here\"\n  a  1234.50\n  b\n");
    assert!(check(&raw, &used).is_complete());
}

#[test]
fn a_file_with_no_such_column_has_nothing_to_check() {
    let csv = "Date,Description,Amount\n2027-01-04,Ferry,-3.00\n";
    assert_eq!(count_rows(SourceFormat::Csv, csv.as_bytes(), 0), None);
    assert_eq!(count_rows(SourceFormat::Xlsx, b"PK", 0), None);
    let odd = "Date,Checking,Notebook\n2027-01-04,1,2\n";
    assert_eq!(count_rows(SourceFormat::Csv, odd.as_bytes(), 0), None);
}
