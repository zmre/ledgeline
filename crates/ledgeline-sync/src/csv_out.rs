//! The CSV writer: RFC 4180 quoting, `\n` line endings, rows ordered by
//! date then id. hledger's date-based dedup (`.latest`) is only right when
//! rows are in date order with ties in a stable order, hence the sort.

use std::cmp::Ordering;
use std::io;

use crate::error::{Error, Result};
use crate::shape::{NROWS, Row};

/// Which columns order the rows. With `nrows`, rows come in groups of that
/// many (as `--group` writes them) and whole groups are ordered by their
/// first row, so hledger's `merge` still finds them together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SortKeys {
    pub date: Option<usize>,
    pub id: Option<usize>,
    pub nrows: Option<usize>,
}

impl SortKeys {
    /// The `date`, `id` and `nrows` columns of a header, where present.
    pub fn from_header(header: &[String]) -> SortKeys {
        let find = |name: &str| header.iter().position(|h| h == name);
        SortKeys {
            date: find("date"),
            id: find("id"),
            nrows: find(NROWS),
        }
    }
}

/// Stable sort by date, then id; groups move as a unit.
pub fn sort_rows(rows: Vec<Row>, keys: &SortKeys) -> Result<Vec<Row>> {
    let mut groups = chunk(rows, keys.nrows)?;
    groups.sort_by(|a, b| compare(&a[0], &b[0], keys));
    Ok(groups.into_iter().flatten().collect())
}

fn compare(a: &Row, b: &Row, keys: &SortKeys) -> Ordering {
    let by = |i: Option<usize>| {
        i.map_or(Ordering::Equal, |i| {
            a.get(i)
                .map(String::as_str)
                .cmp(&b.get(i).map(String::as_str))
        })
    };
    by(keys.date).then_with(|| by(keys.id))
}

/// Rows split into groups: one row each, or `nrows` rows each.
fn chunk(rows: Vec<Row>, nrows: Option<usize>) -> Result<Vec<Vec<Row>>> {
    let Some(col) = nrows else {
        return Ok(rows.into_iter().map(|r| vec![r]).collect());
    };
    let total = rows.len();
    let mut out: Vec<Vec<Row>> = Vec::new();
    let mut rest = rows.into_iter().peekable();
    while let Some(first) = rest.peek() {
        let n: usize = first
            .get(col)
            .and_then(|v| v.parse().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                Error::Shape(format!(
                    "row {} has no usable `{NROWS}` value",
                    total - rest.len() + 1
                ))
            })?;
        let group: Vec<Row> = rest.by_ref().take(n).collect();
        if group.len() < n {
            return Err(Error::Shape(format!(
                "a group says it has {n} rows but only {} follow",
                group.len()
            )));
        }
        out.push(group);
    }
    Ok(out)
}

/// Write a header and rows as they are.
pub fn write<W: io::Write>(out: W, header: &[String], rows: &[Row]) -> Result<()> {
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .quote_style(csv::QuoteStyle::Necessary)
        .from_writer(out);
    writer.write_record(header)?;
    rows.iter().enumerate().try_for_each(|(i, row)| {
        if row.len() == header.len() {
            writer.write_record(row).map_err(Error::from)
        } else {
            Err(Error::Shape(format!(
                "row {} has {} cells for {} columns",
                i + 1,
                row.len(),
                header.len()
            )))
        }
    })?;
    writer.flush()?;
    Ok(())
}

/// Sort by the header's `date`/`id`/`nrows` columns, then write.
pub fn write_sorted<W: io::Write>(out: W, header: &[String], rows: Vec<Row>) -> Result<()> {
    let sorted = sort_rows(rows, &SortKeys::from_header(header))?;
    write(out, header, &sorted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(xs: &[&str]) -> Row {
        xs.iter().map(|s| s.to_string()).collect()
    }

    fn csv_text(header: &[&str], rows: Vec<Row>) -> String {
        let mut buf = Vec::new();
        write_sorted(&mut buf, &r(header), rows).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn quotes_only_when_needed() {
        let got = csv_text(
            &["date", "desc"],
            vec![
                r(&["2026-01-02", "plain"]),
                r(&["2026-01-01", "a, \"b\"\nc"]),
            ],
        );
        assert_eq!(
            got,
            "date,desc\n2026-01-01,\"a, \"\"b\"\"\nc\"\n2026-01-02,plain\n"
        );
    }

    #[test]
    fn sorts_by_date_then_id_stably() {
        let got = csv_text(
            &["id", "date", "n"],
            vec![
                r(&["b", "2026-01-02", "1"]),
                r(&["a", "2026-01-02", "2"]),
                r(&["z", "2026-01-01", "3"]),
                r(&["a", "2026-01-02", "4"]),
            ],
        );
        assert_eq!(
            got,
            "id,date,n\nz,2026-01-01,3\na,2026-01-02,2\na,2026-01-02,4\nb,2026-01-02,1\n"
        );
    }

    #[test]
    fn groups_move_together() {
        let got = csv_text(
            &["nrows", "group", "date", "ext"],
            vec![
                r(&["2", "g2", "2026-02-01", "rs"]),
                r(&["2", "g2", "2026-02-01", "md"]),
                r(&["1", "g1", "2026-01-01", "nix"]),
                r(&["3", "g0", "2026-01-15", "zz"]),
                r(&["3", "g0", "2026-01-15", "aa"]),
                r(&["3", "g0", "2026-01-15", "mm"]),
            ],
        );
        assert_eq!(
            got,
            "nrows,group,date,ext\n1,g1,2026-01-01,nix\n3,g0,2026-01-15,zz\n3,g0,2026-01-15,aa\n\
             3,g0,2026-01-15,mm\n2,g2,2026-02-01,rs\n2,g2,2026-02-01,md\n"
        );
    }

    #[test]
    fn bad_groups_and_widths_are_errors() {
        let keys = SortKeys::from_header(&r(&["nrows", "date"]));
        assert!(sort_rows(vec![r(&["3", "d"]), r(&["3", "d"])], &keys).is_err());
        assert!(sort_rows(vec![r(&["x", "d"])], &keys).is_err());
        assert!(sort_rows(vec![r(&["0", "d"])], &keys).is_err());
        let mut buf = Vec::new();
        assert!(write(&mut buf, &r(&["a", "b"]), &[r(&["1"])]).is_err());
    }

    #[test]
    fn no_sort_columns_keeps_order() {
        let got = csv_text(&["x"], vec![r(&["2"]), r(&["1"])]);
        assert_eq!(got, "x\n2\n1\n");
    }
}
