//! Layout A, the itemized receipt: store sections (`App Store`, `Apple TV`),
//! one `td.item-cell` per line with `span.title` / `span.artist` /
//! `span.duration` / `span.renewal` / `span.type` / `span.device`, a
//! Report-a-Problem link carrying the content id, and a `td.price-cell`.
//!
//! The email holds the receipt twice: `div.aapl-desktop-div` and a
//! `div.aapl-mobile-div` copy that CSS swaps in on narrow screens. Only the
//! desktop copy is read, or every item would be counted twice.

use scraper::{ElementRef, Html};

use super::html::{
    children, clean, first_text, has_class, lines, one_currency, parse_date, parse_money,
    parse_payment, parse_renews, query_param, selector, text,
};
use crate::error::ReceiptError;
use crate::receipt::{ContentId, DocumentNo, Layout, LineItem, Money, OrderId, Receipt, Symbols};

/// What one `<tr>` of the desktop copy is.
enum Row<'a> {
    Section(String),
    Item {
        cell: ElementRef<'a>,
        price: ElementRef<'a>,
    },
}

pub(super) fn parse(doc: &Html, symbols: &Symbols) -> Result<Receipt, ReceiptError> {
    let desktop = doc
        .select(&selector("div.aapl-desktop-div")?)
        .next()
        .ok_or(ReceiptError::UnknownLayout)?;
    let header = header_fields(desktop)?;
    let field = |label: &str| {
        header
            .iter()
            .find_map(|(l, v)| (l == label).then_some(v.as_str()))
    };

    let date = parse_date("date", field("DATE").ok_or(ReceiptError::Missing("date"))?)?;
    let order_id = field("ORDER ID")
        .ok_or(ReceiptError::Missing("order id"))
        .and_then(|v| OrderId::new(v).ok_or_else(|| ReceiptError::bad("order id", v)))?;
    let document_no = field("DOCUMENT NO.")
        .ok_or(ReceiptError::Missing("document number"))
        .and_then(|v| DocumentNo::new(v).ok_or_else(|| ReceiptError::bad("document number", v)))?;
    let payment = parse_payment(field("BILLED TO").ok_or(ReceiptError::Missing("payment method"))?);
    let apple_account = field("APPLE ACCOUNT").map(str::to_string);

    let tr = selector("tr")?;
    let rows = desktop
        .select(&tr)
        .filter_map(classify)
        .scan(None::<String>, |store, row| {
            Some(match row {
                Row::Section(name) => {
                    *store = Some(name);
                    None
                }
                Row::Item { cell, price } => Some((store.clone(), cell, price)),
            })
        })
        .flatten()
        .map(|(store, cell, price)| item(store, cell, price, symbols))
        .collect::<Result<Vec<_>, _>>()?;
    let (items, prices): (Vec<LineItem>, Vec<Money>) = rows.into_iter().unzip();

    let totals = totals(desktop, symbols)?;
    let currency = one_currency(prices.iter().chain(totals.all()))?;
    Ok(Receipt {
        layout: Layout::Itemized,
        date,
        order_id,
        document_no,
        apple_account,
        payment,
        currency,
        storefront: None,
        items,
        subtotal: totals.subtotal.cents,
        tax: totals
            .tax
            .as_ref()
            .map_or_else(Default::default, |m| m.cents),
        total: totals.total.cents,
    })
}

/// The header cells: `<span>LABEL</span><br>value`, as (LABEL, value).
/// Only leaf cells (no nested table), so a wrapper isn't mistaken for one.
fn header_fields(desktop: ElementRef<'_>) -> Result<Vec<(String, String)>, ReceiptError> {
    const LABELS: [&str; 5] = [
        "APPLE ACCOUNT",
        "BILLED TO",
        "DATE",
        "ORDER ID",
        "DOCUMENT NO.",
    ];
    let table = selector("table")?;
    Ok(desktop
        .select(&selector("td")?)
        .filter(|td| td.select(&table).next().is_none())
        .filter_map(|td| match lines(td).as_slice() {
            [label, value, ..] if LABELS.contains(&label.to_uppercase().as_str()) => {
                Some((label.to_uppercase(), value.clone()))
            }
            _ => None,
        })
        .collect())
}

fn classify(tr: ElementRef<'_>) -> Option<Row<'_>> {
    if has_class(tr, "section-header") {
        return Some(Row::Section(text(tr)));
    }
    let cells: Vec<ElementRef<'_>> = children(tr).collect();
    let cell = cells.iter().find(|td| has_class(**td, "item-cell"))?;
    let price = cells.iter().find(|td| has_class(**td, "price-cell"))?;
    Some(Row::Item {
        cell: *cell,
        price: *price,
    })
}

/// Apple's kinds for video. A film's `artist` span is its genre; a season's
/// is the show.
fn is_video(kind: &str) -> bool {
    kind.starts_with("Movie") || kind.starts_with("TV ")
}

fn item(
    store: Option<String>,
    cell: ElementRef<'_>,
    price: ElementRef<'_>,
    symbols: &Symbols,
) -> Result<(LineItem, Money), ReceiptError> {
    let span = |class: &str| first_text(cell, &format!("span.{class}"));
    let title = span("title")?.ok_or(ReceiptError::Missing("item title"))?;
    let artist = span("artist")?;
    let duration = span("duration")?;
    let kind = span("type")?;
    let device = span("device")?;
    let renews = span("renewal")?
        .map(|line| parse_renews(&line).unwrap_or_else(|| Err(ReceiptError::bad("renewal", line))))
        .transpose()?;
    let service = || store.clone().unwrap_or_else(|| "Apple TV".to_string());
    let (app, item, genre) = match kind.as_deref() {
        Some(k) if k.starts_with("TV ") => (artist.unwrap_or_else(service), title, None),
        Some(k) if is_video(k) => (service(), title, artist),
        _ => {
            let item = duration.or(artist).unwrap_or_else(|| title.clone());
            (title, item, None)
        }
    };
    let content_id = cell
        .select(&selector("a[href]")?)
        .filter_map(|a| a.value().attr("href"))
        .filter(|href| href.contains("reportAProblem"))
        .find_map(|href| query_param(href, "a"))
        .and_then(ContentId::new);
    let price = parse_money("price", &text(price), symbols)?;
    Ok((
        LineItem {
            store,
            app,
            item,
            extra: vec![],
            kind,
            genre,
            renews,
            device,
            content_id,
            price: price.cents,
        },
        price,
    ))
}

struct Totals {
    subtotal: Money,
    tax: Option<Money>,
    total: Money,
}

impl Totals {
    fn all(&self) -> impl Iterator<Item = &Money> {
        [Some(&self.subtotal), self.tax.as_ref(), Some(&self.total)]
            .into_iter()
            .flatten()
    }
}

/// The `Subtotal` / `Tax` / `TOTAL` rows: a label cell, a money cell. Any
/// other labelled money row (store credit, a gift card) is refused.
fn totals(desktop: ElementRef<'_>, symbols: &Symbols) -> Result<Totals, ReceiptError> {
    let table = selector("table")?;
    let labelled: Vec<(String, String)> = desktop
        .select(&selector("tr")?)
        .filter_map(|tr| {
            let cells: Vec<ElementRef<'_>> = children(tr).collect();
            match cells.as_slice() {
                [first, .., last] if first.select(&table).next().is_none() => {
                    let label = text(*first);
                    let value = text(*last);
                    (!label.is_empty() && Money::parse_in(&value, symbols).is_some())
                        .then_some((label, value))
                }
                _ => None,
            }
        })
        .collect();
    let find = |name: &str| {
        labelled
            .iter()
            .find(|(label, _)| label.eq_ignore_ascii_case(name))
            .map(|(_, value)| parse_money("total", value, symbols))
            .transpose()
    };
    if let Some((label, _)) = labelled
        .iter()
        .find(|(label, _)| !["subtotal", "tax", "total"].contains(&label.to_lowercase().as_str()))
    {
        return Err(ReceiptError::Unsupported(format!(
            "a {:?} line in the totals",
            clean(label)
        )));
    }
    Ok(Totals {
        subtotal: find("Subtotal")?.ok_or(ReceiptError::Missing("subtotal"))?,
        tax: find("Tax")?,
        total: find("TOTAL")?.ok_or(ReceiptError::Missing("total"))?,
    })
}
