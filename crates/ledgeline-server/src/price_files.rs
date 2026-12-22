//! Where a fetched price is written: the pure half of `prices_api`'s routing.
//!
//! Two rules live here, both free of I/O so they are unit-tested directly:
//!
//! - **A commodity keeps the file it is already priced in** ([`homes`]). Of the
//!   writable files that hold `P` directives for it, the one whose newest such
//!   directive is the most recent wins; a tie goes to the file holding more of
//!   them, then to the earlier file in the target order the caller passes.
//! - **A commodity with no prices yet gets its own file**, `prices/<SYM>.prices`
//!   — the layout hledger 2's `get` command keeps — named by [`file_stem`].
//!
//! The I/O half (reading the files, deciding whether an `include` already
//! picks the new file up, the pinned multi-file write) is `prices_api`'s.

use ledgeline_core::PriceTable;
use std::collections::HashMap;
use std::path::Path;

/// The directory beside the main journal that holds one prices file per
/// commodity.
pub(crate) const PRICES_DIR: &str = "prices";

/// The extension of a per-commodity prices file.
pub(crate) const PRICES_EXT: &str = "prices";

/// The `include` line added to the main journal when Ledgeline creates the
/// `prices/` layout: every per-commodity file, in path order.
pub(crate) const PRICES_INCLUDE: &str = "include prices/*.prices";

/// The longest file stem [`file_stem`] produces, in bytes (all ASCII). Well
/// under every platform's 255-byte name limit once `-NN.prices` is added.
const MAX_STEM: usize = 100;

/// Windows device names, which no file may be called whatever its extension
/// (`CON.prices` opens the console). Compared case-insensitively.
const RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The file stem a commodity's prices file is named by: `AAPL` for `AAPL`,
/// `BRK_B` for `BRK'B`.
///
/// Conservative on purpose, because a commodity symbol can hold anything a
/// quoted hledger symbol can (spaces, `$`, `/`, `..`, any Unicode):
///
/// - ASCII letters, digits, `.`, `_` and `-` are kept; every other character
///   (one Unicode scalar at a time) becomes `_`.
/// - A leading `.` becomes `_`: a hidden file is never matched by a glob
///   `include`, so it would be written and never read.
/// - A Windows device name (`CON`, `NUL`, `COM1`, …) gets a trailing `_`.
/// - Empty becomes `_`; longer than [`MAX_STEM`] bytes is cut there.
///
/// The mapping is not one-to-one (`A B` and `A_B` both give `A_B`), so the
/// caller resolves a clash with [`numbered`].
pub(crate) fn file_stem(symbol: &str) -> String {
    let mapped: String = symbol
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_STEM)
        .collect();
    let stem = match mapped.strip_prefix('.') {
        Some(rest) => format!("_{rest}"),
        None if mapped.is_empty() => "_".to_string(),
        None => mapped,
    };
    let device = stem.split('.').next().unwrap_or_default();
    if RESERVED_STEMS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(device))
    {
        format!("{stem}_")
    } else {
        stem
    }
}

/// The `n`th candidate file name for `stem`: `AAPL.prices`, then
/// `AAPL-2.prices`, `AAPL-3.prices`, … for the second and later (`n` from 1).
pub(crate) fn numbered(stem: &str, n: usize) -> String {
    if n <= 1 {
        format!("{stem}.{PRICES_EXT}")
    } else {
        format!("{stem}-{n}.{PRICES_EXT}")
    }
}

/// One commodity's footprint in one file: its newest `P` date there and how
/// many `P` lines it has there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Footprint<'a> {
    newest: &'a str,
    count: usize,
}

/// Each commodity's home among `files` — the index into `files` of the file
/// its next price belongs in — for every commodity at least one of `files`
/// holds a `P` directive for.
///
/// `files` are the keys ([`PriceDirective::source_file`]) of the files a write
/// may target, in the caller's preferred order; a file not in it never wins,
/// however many prices it holds. Of the candidates, the newest `P` date wins,
/// then the most `P` lines, then the earliest in `files`.
pub(crate) fn homes(prices: &PriceTable, files: &[&Path]) -> HashMap<String, usize> {
    let position: HashMap<&Path, usize> = files
        .iter()
        .enumerate()
        .map(|(at, file)| (*file, at))
        .collect();
    let mut footprints: HashMap<(&str, usize), Footprint> = HashMap::new();
    for price in prices {
        let Some(&at) = position.get(price.source_file()) else {
            continue;
        };
        footprints
            .entry((price.commodity().0.as_str(), at))
            .and_modify(|seen| {
                seen.count += 1;
                if price.date() > seen.newest {
                    seen.newest = price.date();
                }
            })
            .or_insert(Footprint {
                newest: price.date(),
                count: 1,
            });
    }
    let mut best: HashMap<&str, (usize, Footprint)> = HashMap::new();
    for ((commodity, at), footprint) in footprints {
        let better = |(held_at, held): &(usize, Footprint)| {
            (footprint.newest, footprint.count, std::cmp::Reverse(at))
                > (held.newest, held.count, std::cmp::Reverse(*held_at))
        };
        match best.get(commodity) {
            Some(held) if !better(held) => {}
            _ => {
                best.insert(commodity, (at, footprint));
            }
        }
    }
    best.into_iter()
        .map(|(commodity, (at, _))| (commodity.to_string(), at))
        .collect()
}

/// What a new `prices/<SYM>.prices` file starts with, before its `P` lines.
pub(crate) fn header(symbol: &str) -> String {
    // `{:?}` keeps a symbol with a newline or a quote on one comment line.
    let named = if symbol.chars().any(char::is_control) {
        format!("{symbol:?}")
    } else {
        symbol.to_string()
    };
    format!(
        "; Market prices for {named}, one `P` line per date.\n\
         ; Ledgeline adds to this file from Holdings → Update prices; hledger reads it\n\
         ; for valuation.\n"
    )
}

/// What a new prices file for exchange rates starts with: `from`'s rates in
/// each of `to` (`$` in `€` and `£`), one or more.
pub(crate) fn rate_header(from: &str, to: &[&str]) -> String {
    let named = |symbol: &str| {
        if symbol.chars().any(char::is_control) {
            format!("{symbol:?}")
        } else if symbol.is_empty() {
            "amounts with no symbol".to_string()
        } else {
            symbol.to_string()
        }
    };
    let targets: Vec<String> = to.iter().map(|symbol| named(symbol)).collect();
    let targets = match targets.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => targets.concat(),
    };
    format!(
        "; Exchange rates for {} in {targets}, one `P` line per date.\n\
         ; Ledgeline adds to this file from Holdings → Update prices; hledger reads it\n\
         ; for valuation.\n",
        named(from)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::decimal::Dec;
    use ledgeline_core::model::PriceDirective;
    use ledgeline_core::model::{Amount, AmountStyle, Commodity, CommoditySide};
    use std::path::PathBuf;

    fn price(date: &str, commodity: &str, file: &str) -> PriceDirective {
        PriceDirective {
            date: date.to_string(),
            commodity: Commodity(commodity.to_string()),
            price: Amount {
                commodity_as_written: None,
                commodity: Commodity("$".to_string()),
                quantity: Dec::new(100, 2),
                style: AmountStyle {
                    side: CommoditySide::Left,
                    spaced: false,
                    decimal_mark: Some('.'),
                    digit_groups: None,
                    precision: 2,
                },
                cost: None,
                lot: None,
            },
            source_file: PathBuf::from(file),
        }
    }

    fn files<'a>(names: &'a [&'a str]) -> Vec<&'a Path> {
        names.iter().map(Path::new).collect()
    }

    #[test]
    fn the_file_with_the_newest_price_wins() {
        let prices = vec![
            price("2026-01-01", "AAPL", "/j/old.journal"),
            price("2026-02-01", "AAPL", "/j/old.journal"),
            price("2026-03-01", "AAPL", "/j/old.journal"),
            price("2026-06-01", "AAPL", "/j/prices/AAPL.prices"),
        ];
        let names = ["/j/old.journal", "/j/prices/AAPL.prices"];
        let homes = homes(&PriceTable::from(prices.as_slice()), &files(&names));
        assert_eq!(homes.get("AAPL"), Some(&1), "newest date beats more lines");
    }

    #[test]
    fn a_tied_date_goes_to_the_file_with_more_lines_then_the_earlier_file() {
        let prices = vec![
            price("2026-06-01", "VTI", "/j/a.journal"),
            price("2026-05-01", "VTI", "/j/b.journal"),
            price("2026-06-01", "VTI", "/j/b.journal"),
            price("2026-06-01", "BND", "/j/a.journal"),
            price("2026-06-01", "BND", "/j/b.journal"),
        ];
        let names = ["/j/a.journal", "/j/b.journal"];
        let homes = homes(&PriceTable::from(prices.as_slice()), &files(&names));
        assert_eq!(homes.get("VTI"), Some(&1), "same date, b has two lines");
        assert_eq!(homes.get("BND"), Some(&0), "a full tie keeps target order");
        let reversed = ["/j/b.journal", "/j/a.journal"];
        assert_eq!(
            super::homes(&PriceTable::from(prices.as_slice()), &files(&reversed)).get("BND"),
            Some(&0)
        );
    }

    #[test]
    fn a_file_that_cannot_be_written_never_wins() {
        let prices = vec![
            price("2026-06-01", "AAPL", "/j/locked.journal"),
            price("2026-01-01", "AAPL", "/j/prices.journal"),
            price("2026-06-01", "MSFT", "/j/locked.journal"),
        ];
        let names = ["/j/prices.journal"];
        let homes = homes(&PriceTable::from(prices.as_slice()), &files(&names));
        assert_eq!(homes.get("AAPL"), Some(&0));
        assert_eq!(homes.get("MSFT"), None, "no writable file prices it");
    }

    #[test]
    fn a_plain_symbol_is_its_own_file_name() {
        assert_eq!(file_stem("AAPL"), "AAPL");
        assert_eq!(file_stem("BTC-USD"), "BTC-USD");
        assert_eq!(file_stem("VWRL.L"), "VWRL.L");
        assert_eq!(file_stem("PEPE24478"), "PEPE24478");
        assert_eq!(numbered("AAPL", 1), "AAPL.prices");
        assert_eq!(numbered("AAPL", 2), "AAPL-2.prices");
    }

    #[test]
    fn an_unsafe_symbol_maps_to_a_safe_file_name() {
        assert_eq!(file_stem("BRK'B"), "BRK_B");
        assert_eq!(file_stem("$"), "_");
        assert_eq!(file_stem("€"), "_");
        assert_eq!(file_stem("Café Fund"), "Caf__Fund");
        assert_eq!(file_stem("a/b"), "a_b");
        assert_eq!(file_stem("a\\b"), "a_b");
        assert_eq!(file_stem("\"QUOTED\""), "_QUOTED_");
        assert_eq!(file_stem("x\ny"), "x_y");
        assert_eq!(file_stem(""), "_");
    }

    #[test]
    fn a_name_is_never_hidden_or_a_path_or_a_device() {
        assert_eq!(file_stem("."), "_");
        assert_eq!(file_stem(".."), "_.");
        assert_eq!(file_stem("../etc/passwd"), "_._etc_passwd");
        assert_eq!(file_stem(".hidden"), "_hidden");
        assert_eq!(file_stem("CON"), "CON_");
        assert_eq!(file_stem("nul"), "nul_");
        assert_eq!(file_stem("COM1.x"), "COM1.x_");
        assert_eq!(file_stem("CONX"), "CONX");
        for symbol in ["..", "../x", "a/../b", "/abs", "~/x", "C:\\x"] {
            let stem = file_stem(symbol);
            assert!(!stem.starts_with('.'), "{symbol} → {stem}");
            assert!(!stem.contains(['/', '\\', ':', '~']), "{symbol} → {stem}");
        }
    }

    #[test]
    fn a_long_symbol_is_cut() {
        let stem = file_stem(&"X".repeat(500));
        assert_eq!(stem.len(), MAX_STEM);
        assert_eq!(file_stem(&"é".repeat(500)).len(), MAX_STEM);
    }

    #[test]
    fn the_header_is_comments_only() {
        let text = header("x\ny");
        assert!(text.lines().all(|line| line.starts_with(';')), "{text}");
        assert!(text.contains("\"x\\ny\""), "{text}");
        assert!(header("AAPL").contains("Market prices for AAPL,"));
    }

    #[test]
    fn a_rate_header_names_every_currency_its_symbol_is_priced_in() {
        let first = |to: &[&str]| rate_header("$", to).lines().next().map(str::to_string);
        assert_eq!(
            first(&["€"]).as_deref(),
            Some("; Exchange rates for $ in €, one `P` line per date.")
        );
        assert_eq!(
            first(&["€", "£"]).as_deref(),
            Some("; Exchange rates for $ in € and £, one `P` line per date.")
        );
        assert_eq!(
            first(&["€", "£", "₹"]).as_deref(),
            Some("; Exchange rates for $ in €, £ and ₹, one `P` line per date.")
        );
        assert!(
            rate_header("", &["\n"])
                .lines()
                .all(|line| line.starts_with(';'))
        );
    }
}
