//! Receipts → one CSV row per line item, sorted by date, order id, line.

use std::io::Write;

use crate::error::Error;
use crate::receipt::{Cents, Receipt};
use crate::tax::apportion;

/// The header row; `examples/apple-receipts.csv.rules` names the same
/// columns in the same order.
pub const COLUMNS: [&str; 25] = [
    "date",
    "order_id",
    "document_no",
    "line",
    "lines",
    "id",
    "store",
    "app",
    "item",
    "description",
    "category",
    "genre",
    "subscription",
    "renews",
    "price",
    "tax",
    "amount",
    "currency",
    "receipt_total",
    "apple_account",
    "payment",
    "apple_pay",
    "device",
    "content_id",
    "comment",
];

/// One line item, every value already formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row(pub [String; 25]);

impl Row {
    /// The value in `column` (one of [`COLUMNS`]).
    #[must_use]
    pub fn get(&self, column: &str) -> Option<&str> {
        COLUMNS
            .iter()
            .position(|c| *c == column)
            .map(|i| self.0[i].as_str())
    }
}

/// `payee | note` for hledger: `|` inside the app would split it wrongly.
fn description(app: &str, note: &str) -> String {
    format!("{} | {note}", app.replace('|', "/"))
}

/// A receipt's rows. Tax is split over every item (free ones get none), then
/// free items are dropped unless `keep_free`. Line numbers are the item's
/// place on the receipt either way.
#[must_use]
pub fn receipt_rows(receipt: &Receipt, keep_free: bool) -> Vec<Row> {
    let prices: Vec<Cents> = receipt.items.iter().map(|item| item.price).collect();
    let shares = apportion(receipt.tax, &prices);
    let lines = receipt.items.len();
    receipt
        .items
        .iter()
        .zip(shares)
        .enumerate()
        .filter(|(_, (item, _))| keep_free || !item.price.is_zero())
        .map(|(index, (item, tax))| {
            let line = index + 1;
            let comment = item
                .device
                .iter()
                .map(|device| format!("device: {device}"))
                .chain(item.extra.iter().map(|extra| format!("product: {extra}")))
                .collect::<Vec<_>>()
                .join(", ");
            Row([
                receipt.date.format("%Y-%m-%d").to_string(),
                receipt.order_id.to_string(),
                receipt.document_no.as_str().to_string(),
                line.to_string(),
                lines.to_string(),
                format!("{}-{line}", receipt.order_id),
                item.store.clone().unwrap_or_default(),
                item.app.clone(),
                item.item.clone(),
                description(&item.app, item.item_short()),
                item.category(),
                item.genre.clone().unwrap_or_default(),
                item.period(receipt.date)
                    .map(|p| p.as_str().to_string())
                    .unwrap_or_default(),
                item.renews
                    .map(|d| d.format("%Y-%m-%d").to_string())
                    .unwrap_or_default(),
                item.price.to_string(),
                tax.to_string(),
                (item.price + tax).to_string(),
                receipt.currency.as_str().to_string(),
                receipt.total.to_string(),
                receipt.apple_account.clone().unwrap_or_default(),
                receipt.payment.method.clone(),
                if receipt.payment.apple_pay {
                    "yes"
                } else {
                    "no"
                }
                .to_string(),
                item.device.clone().unwrap_or_default(),
                item.content_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
                    .unwrap_or_default(),
                comment,
            ])
        })
        .collect()
}

/// Every receipt's rows, sorted by date, then order id, then line.
#[must_use]
pub fn rows<'a>(receipts: impl IntoIterator<Item = &'a Receipt>, keep_free: bool) -> Vec<Row> {
    let mut sorted: Vec<&Receipt> = receipts.into_iter().collect();
    sorted.sort_by(|a, b| (a.date, &a.order_id).cmp(&(b.date, &b.order_id)));
    sorted
        .into_iter()
        .flat_map(|receipt| receipt_rows(receipt, keep_free))
        .collect()
}

/// The header and `rows` as CSV.
///
/// # Errors
/// The writer failed.
pub fn write<W: Write>(rows: &[Row], out: W) -> Result<(), Error> {
    let mut writer = ::csv::Writer::from_writer(out);
    let csv_error = |e: ::csv::Error| Error::Csv(e.to_string());
    writer.write_record(COLUMNS).map_err(csv_error)?;
    rows.iter()
        .try_for_each(|row| writer.write_record(&row.0))
        .map_err(csv_error)?;
    writer.flush().map_err(|e| Error::Csv(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_with_commas_quotes_and_newlines_are_quoted() {
        let mut row = Row(std::array::from_fn(|_| String::new()));
        row.0[7] = "Pat's \"Best\", Inc.".to_string();
        row.0[8] = "two\nlines".to_string();
        let mut out = Vec::new();
        write(&[row], &mut out).expect("write");
        let text = String::from_utf8(out).expect("utf-8");
        let body = text.lines().skip(1).collect::<Vec<_>>().join("\n");
        assert!(body.contains("\"Pat's \"\"Best\"\", Inc.\""), "{body}");
        assert!(body.contains("\"two\nlines\""), "{body}");
        assert!(text.starts_with("date,order_id,document_no,line,lines,id,"));
    }

    #[test]
    fn a_pipe_in_the_app_does_not_split_the_payee() {
        assert_eq!(description("A|B", "Pro"), "A/B | Pro");
    }
}
