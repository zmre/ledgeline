//! Layout B, the renewal-style receipt: `div.billing-information` (date, then
//! `Order ID:` / `Document:` / `Apple Account:` pairs), one
//! `table.subscription-lockup__container` per line, and
//! `div.payment-information` with the subtotal group, the card and the total.
//!
//! A line's `td.subscription-lockup__content` is a stack of `<p>`: the app,
//! any product lines, the item, then `Renews <date>` or a kind such as
//! `In-App Purchase`. There is no store, genre, device or content id.

use scraper::{ElementRef, Html};

use super::html::{
    children, lines, one_currency, parse_date, parse_money, parse_payment, parse_renews, selector,
    text,
};
use crate::error::ReceiptError;
use crate::receipt::{DocumentNo, Layout, LineItem, Money, OrderId, Receipt, Symbols};

/// Kinds Apple prints as the last line of an item instead of `Renews …`.
const KINDS: &[&str] = &[
    "In-App Purchase",
    "Movie",
    "Movie Rental",
    "TV Season",
    "TV Episode",
    "Book",
    "Audiobook",
    "Song",
    "Album",
];

pub(super) fn parse(doc: &Html, symbols: &Symbols) -> Result<Receipt, ReceiptError> {
    let billing = doc
        .select(&selector("div.billing-information")?)
        .next()
        .ok_or(ReceiptError::UnknownLayout)?;
    let date_text = children(billing)
        .find(|el| el.value().name() == "p")
        .map(text)
        .ok_or(ReceiptError::Missing("date"))?;
    let date = parse_date("date", &date_text)?;
    let pairs: Vec<(String, String)> = children(billing)
        .filter(|el| el.value().name() == "div")
        .filter_map(|div| match lines(div).as_slice() {
            [label, value, ..] => Some((label.trim_end_matches(':').to_string(), value.clone())),
            _ => None,
        })
        .collect();
    let field = |label: &str| {
        pairs
            .iter()
            .find_map(|(l, v)| (l == label).then_some(v.as_str()))
    };
    let order_id = field("Order ID")
        .ok_or(ReceiptError::Missing("order id"))
        .and_then(|v| OrderId::new(v).ok_or_else(|| ReceiptError::bad("order id", v)))?;
    let document_no = field("Document")
        .ok_or(ReceiptError::Missing("document number"))
        .and_then(|v| DocumentNo::new(v).ok_or_else(|| ReceiptError::bad("document number", v)))?;
    let apple_account = field("Apple Account").map(str::to_string);

    let rows = doc
        .select(&selector("td.subscription-lockup__content")?)
        .map(|content| item(content, symbols))
        .collect::<Result<Vec<_>, _>>()?;
    let (items, prices): (Vec<LineItem>, Vec<Money>) = rows.into_iter().unzip();

    let payment = payment(doc, symbols)?;
    let currency = one_currency(
        prices
            .iter()
            .chain([&payment.subtotal, &payment.total])
            .chain(payment.tax.as_ref()),
    )?;
    Ok(Receipt {
        layout: Layout::Renewal,
        date,
        order_id,
        document_no,
        apple_account,
        payment: payment.method,
        currency,
        storefront: None,
        items,
        subtotal: payment.subtotal.cents,
        tax: payment.tax.map_or_else(Default::default, |m| m.cents),
        total: payment.total.cents,
    })
}

fn item(content: ElementRef<'_>, symbols: &Symbols) -> Result<(LineItem, Money), ReceiptError> {
    let p = selector("p")?;
    let all: Vec<String> = content
        .select(&p)
        .map(text)
        .filter(|line| !line.is_empty())
        .collect();
    let (app, rest) = all.split_first().ok_or(ReceiptError::Missing("app name"))?;
    let (renews, kind, middle) = match rest.split_last() {
        Some((last, middle)) => match parse_renews(last) {
            Some(renews) => (Some(renews?), None, middle),
            None if KINDS.contains(&last.as_str()) => (None, Some(last.clone()), middle),
            None => (None, None, rest),
        },
        None => (None, None, rest),
    };
    let (item, extra) = match middle.split_last() {
        Some((item, extra)) => (item.clone(), extra.to_vec()),
        None => (app.clone(), vec![]),
    };
    let row = content
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|el| el.value().name() == "tr")
        .ok_or(ReceiptError::Missing("price"))?;
    let price_text = row
        .select(&selector("td.subscription-lockup__bottom-text__col")?)
        .next()
        .map(text)
        .ok_or(ReceiptError::Missing("price"))?;
    let price = parse_money("price", &price_text, symbols)?;
    Ok((
        LineItem {
            store: None,
            app: app.clone(),
            item,
            extra,
            kind,
            genre: None,
            renews,
            device: None,
            content_id: None,
            price: price.cents,
        },
        price,
    ))
}

struct PaymentBlock {
    method: crate::receipt::Payment,
    subtotal: Money,
    tax: Option<Money>,
    total: Money,
}

/// The right-hand column of `div.payment-information`: the subtotal group
/// (`<p>label</p><div>amount</div>` pairs), then one `<p>` naming the card
/// and one `<div>` with the total. Anything more (a second payment line,
/// store credit) is refused until there is a sample.
fn payment(doc: &Html, symbols: &Symbols) -> Result<PaymentBlock, ReceiptError> {
    let group = doc
        .select(&selector("div.payment-information__subtotal-group")?)
        .next()
        .ok_or(ReceiptError::Missing("subtotal"))?;
    let entries: Vec<ElementRef<'_>> = children(group).collect();
    let pairs = entries
        .chunks(2)
        .map(|pair| match pair {
            [label, value] => Ok((
                text(*label),
                parse_money("subtotal", &text(*value), symbols)?,
            )),
            _ => Err(ReceiptError::bad("subtotal", text(group))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some((label, _)) = pairs
        .iter()
        .find(|(label, _)| label != "Subtotal" && label != "Tax")
    {
        return Err(ReceiptError::Unsupported(format!(
            "a {label:?} line in the totals"
        )));
    }
    let find = |name: &str| {
        pairs
            .iter()
            .find(|(label, _)| label == name)
            .map(|(_, money)| money.clone())
    };

    let column = group
        .parent()
        .and_then(ElementRef::wrap)
        .ok_or(ReceiptError::Missing("total"))?;
    let methods: Vec<ElementRef<'_>> = children(column)
        .filter(|el| el.value().name() == "p")
        .collect();
    let totals: Vec<ElementRef<'_>> = children(column)
        .filter(|el| el.value().name() == "div" && *el != group)
        .collect();
    match (methods.as_slice(), totals.as_slice()) {
        ([method], [total]) => Ok(PaymentBlock {
            method: parse_payment(&text(*method)),
            subtotal: find("Subtotal").ok_or(ReceiptError::Missing("subtotal"))?,
            tax: find("Tax"),
            total: parse_money("total", &text(*total), symbols)?,
        }),
        ([], _) | (_, []) => Err(ReceiptError::Missing("total")),
        _ => Err(ReceiptError::Unsupported(
            "more than one payment line (store credit or a gift card?)".to_string(),
        )),
    }
}
