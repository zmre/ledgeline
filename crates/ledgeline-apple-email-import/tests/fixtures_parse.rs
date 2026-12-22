//! Every synthetic fixture, parsed: both layouts and the edge cases the real
//! receipts showed. The fixtures copy Apple's markup with invented people,
//! cards, ids and apps.

mod common;

use chrono::NaiveDate;
use ledgeline_apple_email_import::error::ReceiptError;
use ledgeline_apple_email_import::parse::{parse_email, parse_email_in};
use ledgeline_apple_email_import::receipt::{
    Cents, Currency, Layout, LineItem, Period, Receipt, Symbols,
};
use ledgeline_apple_email_import::source::RawMessage;
use ledgeline_apple_email_import::source::dir::read_inputs;
use ledgeline_apple_email_import::{csv, process, process_in};

use common::fixture;

fn receipt(rel: &str) -> Receipt {
    let bytes = std::fs::read(fixture(rel)).expect("fixture");
    let receipt = parse_email(&bytes).expect("parses").expect("is a receipt");
    receipt.check().expect("passes its checks");
    receipt
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).expect("date")
}

fn summary(item: &LineItem) -> (Option<&str>, &str, &str, Option<&str>, i64) {
    (
        item.store.as_deref(),
        item.app.as_str(),
        item.item.as_str(),
        item.kind.as_deref(),
        item.price.0,
    )
}

#[test]
fn itemized_mixed_store_sections_are_read_once_not_twice() {
    let r = receipt("good/itemized-mixed.eml");
    assert_eq!(r.layout, Layout::Itemized);
    assert_eq!(r.date, date(2026, 10, 16));
    assert_eq!(r.order_id.as_str(), "MZZ0000001");
    assert_eq!(r.document_no.as_str(), "900000000001");
    assert_eq!(r.apple_account.as_deref(), Some("pat@example.com"));
    assert_eq!(r.payment.method, "Visa 4242");
    assert!(r.payment.apple_pay);
    assert_eq!(r.currency.as_str(), "USD");
    assert_eq!(
        (r.subtotal, r.tax, r.total),
        (Cents(2846), Cents(149), Cents(2995))
    );
    // Four items, though the email holds a desktop and a mobile copy.
    let items: Vec<_> = r.items.iter().map(summary).collect();
    assert_eq!(
        items,
        [
            (
                Some("App Store"),
                "Chatty",
                "Chatty Pro (Monthly)",
                None,
                1499
            ),
            (
                Some("App Store"),
                "Castle Quest",
                "Gem Pack 2",
                Some("In-App Purchase"),
                299
            ),
            (
                Some("Apple TV"),
                "Apple TV",
                "The Example Heist",
                Some("Movie Rental"),
                699
            ),
            (
                Some("Apple TV"),
                "Apple TV",
                "Another Example Film",
                Some("Movie Rental"),
                349
            ),
        ]
    );
    let chatty = &r.items[0];
    assert_eq!(chatty.renews, Some(date(2026, 11, 16)));
    assert_eq!(chatty.period(r.date), Some(Period::Monthly));
    assert_eq!(chatty.device, None, "a blank device span is no device");
    assert_eq!(
        chatty.content_id.as_ref().map(|c| c.as_str()),
        Some("1000000001")
    );
    assert_eq!(chatty.category(), "Subscription");
    let heist = &r.items[2];
    assert_eq!(heist.genre.as_deref(), Some("Mystery"));
    assert_eq!(heist.device.as_deref(), Some("Den"));
    assert_eq!(r.items[1].device.as_deref(), Some("Pat's iPhone"));
}

#[test]
fn itemized_video_kinds_and_yearly_subscriptions() {
    let r = receipt("good/itemized-video.eml");
    let bookshelf = &r.items[0];
    assert_eq!(bookshelf.item, "Bookshelf Plus (Yearly)");
    assert_eq!(bookshelf.period(r.date), Some(Period::Annual));
    // A TV season's artist slot is the show, not a genre.
    let season = &r.items[1];
    assert_eq!(
        summary(season),
        (
            Some("Apple TV"),
            "Example Show",
            "Example Show, Season 1",
            Some("TV Season"),
            1799
        )
    );
    assert_eq!(season.genre, None);
    let movie = &r.items[2];
    assert_eq!(movie.kind.as_deref(), Some("Movie"));
    assert_eq!(movie.genre.as_deref(), Some("Kids & Family"));
    assert_eq!(movie.device.as_deref(), Some("Pat's iPad"));
}

#[test]
fn renewal_annual_reads_the_billing_block() {
    let r = receipt("good/renewal-annual.eml");
    assert_eq!(r.layout, Layout::Renewal);
    assert_eq!(r.date, date(2026, 10, 12));
    assert_eq!(r.order_id.as_str(), "MZZ0000011");
    assert_eq!(r.document_no.as_str(), "900000000011");
    assert_eq!(
        (r.subtotal, r.tax, r.total),
        (Cents(5999), Cents(231), Cents(6230))
    );
    assert_eq!(r.payment.method, "Visa 4242");
    assert!(r.payment.apple_pay);
    let item = &r.items[0];
    assert_eq!(
        summary(item),
        (None, "Pocket Pet", "Pocket Pet Plus (Annual)", None, 5999)
    );
    assert_eq!(item.renews, Some(date(2027, 10, 12)));
    assert_eq!(item.period(r.date), Some(Period::Annual));
    assert_eq!(item.item_short(), "Pocket Pet Plus");
}

#[test]
fn renewal_unnamed_monthly_keeps_what_apple_printed() {
    let r = receipt("good/renewal-unnamed-monthly.eml");
    let item = &r.items[0];
    assert_eq!(
        (item.app.as_str(), item.item.as_str()),
        ("Monthly", "Monthly")
    );
    assert_eq!(item.period(r.date), Some(Period::Monthly));
    assert_eq!(item.category(), "Subscription");
}

#[test]
fn renewal_three_lines_keep_the_extra_product_line() {
    let r = receipt("good/renewal-three-line.eml");
    let item = &r.items[0];
    assert_eq!(item.app, "Chatty");
    assert_eq!(item.item, "Chatty Pro (Monthly)");
    assert_eq!(item.extra, ["Chatty Plan"]);
    assert_eq!(item.renews, Some(date(2026, 12, 15)));
}

#[test]
fn renewal_family_account_on_another_card_without_tax() {
    let r = receipt("good/renewal-family-icloud.eml");
    assert_eq!(r.apple_account.as_deref(), Some("sam@example.com"));
    assert_eq!(r.payment.method, "Mastercard 5454");
    assert!(!r.payment.apple_pay);
    assert_eq!(
        (r.subtotal, r.tax, r.total),
        (Cents(299), Cents(0), Cents(299))
    );
    assert_eq!(r.items[0].category(), "Apple Service");
}

#[test]
fn renewal_duplicate_items_stay_two_lines() {
    let r = receipt("good/renewal-duplicate-items.eml");
    assert_eq!(r.items.len(), 2);
    assert_eq!(r.items[0], r.items[1]);
    let rows = csv::receipt_rows(&r, false);
    let ids: Vec<_> = rows
        .iter()
        .map(|row| row.get("id").unwrap_or_default())
        .collect();
    assert_eq!(ids, ["MZZ0000015-1", "MZZ0000015-2"]);
    let taxes: Vec<_> = rows
        .iter()
        .map(|row| row.get("tax").unwrap_or_default())
        .collect();
    assert_eq!(taxes, ["0.04", "0.04"]);
}

#[test]
fn renewal_bare_annual_and_single_iap() {
    let annual = receipt("good/renewal-bare-annual.eml");
    let item = &annual.items[0];
    assert_eq!(
        (item.app.as_str(), item.item.as_str()),
        ("Apple Arcade", "Annual")
    );
    assert_eq!(item.period(annual.date), Some(Period::Annual));
    assert_eq!(item.category(), "Apple Service");
    assert_eq!(annual.tax, Cents(0));

    let iap = receipt("good/renewal-single-iap.eml");
    let item = &iap.items[0];
    assert_eq!(item.kind.as_deref(), Some("In-App Purchase"));
    assert_eq!(item.item, "Weekend Deal (14d)");
    assert_eq!(item.period(iap.date), None, "(14d) is not a period");
    assert_eq!(item.renews, None);
}

#[test]
fn free_items_are_dropped_unless_kept_but_keep_their_line_numbers() {
    let r = receipt("good/itemized-free-item.eml");
    assert_eq!(r.items.len(), 2);
    let dropped = csv::receipt_rows(&r, false);
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].get("line"), Some("2"));
    assert_eq!(dropped[0].get("lines"), Some("2"));
    assert_eq!(dropped[0].get("tax"), Some("0.35"));
    let kept = csv::receipt_rows(&r, true);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].get("amount"), Some("0.00"));
}

fn rejection(rel: &str) -> ReceiptError {
    let bytes = std::fs::read(fixture(rel)).expect("fixture");
    match parse_email(&bytes) {
        Ok(Some(receipt)) => receipt.check().expect_err("fails its checks"),
        Ok(None) => panic!("{rel} was not taken for a receipt"),
        Err(error) => error,
    }
}

#[test]
fn bad_arithmetic_and_store_credit_are_rejected() {
    assert_eq!(
        rejection("bad/itemized-total-mismatch.eml"),
        ReceiptError::TotalMismatch {
            subtotal: Cents(299),
            tax: Cents(12),
            total: Cents(350)
        }
    );
    assert_eq!(
        rejection("bad/renewal-items-not-subtotal.eml"),
        ReceiptError::ItemsNotSubtotal {
            items: Cents(499),
            subtotal: Cents(599)
        }
    );
    assert!(matches!(
        rejection("bad/itemized-store-credit.eml"),
        ReceiptError::Unsupported(msg) if msg.contains("Store Credit")
    ));
}

#[test]
fn other_apple_mail_is_ignored_not_rejected() {
    for rel in [
        "other/subscription-renewal-notice.eml",
        "other/marketing.eml",
        "other/forwarded-receipt.eml",
    ] {
        let bytes = std::fs::read(fixture(rel)).expect("fixture");
        assert_eq!(parse_email(&bytes), Ok(None), "{rel}");
    }
}

#[test]
fn an_mbox_beside_its_eml_copies_counts_each_order_once() {
    let messages =
        read_inputs(&[fixture("mbox"), fixture("good"), fixture("other")]).expect("read");
    let outcome = process(messages);
    assert_eq!(outcome.accepted.len(), 10);
    assert_eq!(outcome.duplicates, 2);
    assert_eq!(outcome.ignored, 4);
    assert!(outcome.rejected.is_empty());
    assert!(
        outcome.accepted[0]
            .message
            .origin
            .ends_with("Receipts.mbox#1")
    );
}

#[test]
fn rows_are_sorted_by_date_order_and_line() {
    let outcome = process(read_inputs(&[fixture("good")]).expect("read"));
    let rows = csv::rows(outcome.accepted.iter().map(|a| &a.receipt), false);
    let keys: Vec<(String, String, u32)> = rows
        .iter()
        .map(|row| {
            (
                row.get("date").unwrap_or_default().to_string(),
                row.get("order_id").unwrap_or_default().to_string(),
                row.get("line").and_then(|l| l.parse().ok()).unwrap_or(0),
            )
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    // Every receipt's amounts add back up to its total.
    outcome.accepted.iter().for_each(|a| {
        let sum: i64 = csv::receipt_rows(&a.receipt, true)
            .iter()
            .map(|row| {
                let amount = row.get("amount").unwrap_or_default().replace('.', "");
                amount.parse::<i64>().unwrap_or(i64::MIN)
            })
            .sum();
        assert_eq!(Cents(sum), a.receipt.total, "{}", a.receipt.order_id);
    });
}

/// `good/<rel>` with `header` added above its other headers and `html`
/// just before `</body>`: the same receipt from another storefront.
fn variant(rel: &str, header: Option<&str>, html: &str) -> Vec<u8> {
    let text = std::fs::read_to_string(fixture(rel)).expect("fixture");
    let text = text.replacen("</body>", &format!("{html}</body>"), 1);
    match header {
        Some(header) => format!("{header}\r\n{text}"),
        None => text,
    }
    .into_bytes()
}

fn in_storefront(bytes: &[u8], symbols: &Symbols) -> (String, Option<String>) {
    let receipt = parse_email_in(bytes, symbols)
        .expect("parses")
        .expect("is a receipt");
    (
        receipt.currency.as_str().to_string(),
        receipt.storefront.map(|c| c.as_str().to_string()),
    )
}

const CA_TERMS: &str =
    r#"<a href="https://www.apple.com/legal/itunes/ca/sales.html">Terms of Sale</a>"#;

#[test]
fn a_canadian_storefront_reads_dollars_as_cad_on_both_layouts() {
    let canadian = ("CAD".to_string(), Some("CA".to_string()));
    // Renewal: the Terms of Sale link.
    let renewal = variant("good/renewal-single-iap.eml", None, CA_TERMS);
    assert_eq!(in_storefront(&renewal, &Symbols::default()), canadian);
    // Itemized: its report-a-problem links' `cc=` (quoted-printable here).
    let itemized = std::fs::read_to_string(fixture("good/itemized-mixed.eml"))
        .expect("fixture")
        .replace("cc=3Dus", "cc=3Dca");
    assert_eq!(
        in_storefront(itemized.as_bytes(), &Symbols::default()),
        canadian
    );
    // As it is, the fixture names the US.
    assert_eq!(
        receipt("good/itemized-mixed.eml")
            .storefront
            .map(|c| c.to_string()),
        Some("US".to_string())
    );
}

#[test]
fn the_x_country_header_names_the_storefront_too() {
    let bytes = variant("good/renewal-single-iap.eml", Some("X-Country: AU"), "");
    assert_eq!(
        in_storefront(&bytes, &Symbols::default()),
        ("AUD".to_string(), Some("AU".to_string()))
    );
}

#[test]
fn storefronts_that_disagree_read_by_the_default_and_say_so() {
    let bytes = variant(
        "good/renewal-single-iap.eml",
        Some("X-Country: US"),
        CA_TERMS,
    );
    assert_eq!(
        in_storefront(&bytes, &Symbols::default()),
        ("USD".to_string(), None)
    );
    let outcome = process_in(
        vec![RawMessage {
            origin: "x.eml".to_string(),
            bytes,
        }],
        &Symbols::default(),
    );
    assert_eq!(outcome.assumed_currency, 1);
}

#[test]
fn a_set_storefront_currency_wins_over_what_the_receipt_names() {
    let bytes = variant("good/renewal-single-iap.eml", None, CA_TERMS);
    let aud = Symbols::storefront(Some(Currency::from_code("AUD").expect("code")));
    assert_eq!(in_storefront(&bytes, &aud).0, "AUD");
    let outcome = process_in(
        vec![RawMessage {
            origin: "x.eml".to_string(),
            bytes: variant("good/renewal-single-iap.eml", None, ""),
        }],
        &aud,
    );
    assert_eq!(outcome.assumed_currency, 0, "the user said what $ is");
}
