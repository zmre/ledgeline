//! Which App Store storefront a receipt came from, so a bare `$` or `¥` on it
//! reads as that storefront's currency (see [`crate::receipt::Symbols`]).
//!
//! Receipts name their storefront's country in their links: the Terms of Sale
//! link (`apple.com/legal/itunes/us/sales.html`) on both layouts, `cc=us` on
//! an itemized receipt's report-a-problem links, `storefront=USA` on most
//! renewal-style ones. The email adds an `X-Country` header. Two of Apple's
//! companies sell in one country only, so their names count too: Apple
//! Canada Inc. and iTunes K.K. (Japan). "Apple Inc." counts for nothing:
//! every storefront's copyright line names it.
//!
//! All of it must agree. A receipt that names two countries, or none, gets no
//! storefront, and its symbols read by the defaults rather than by a guess.

use scraper::Html;

use super::html::selector;
use crate::receipt::Country;

/// Apple companies that each sell in one storefront only, as receipts name
/// them, with that storefront.
const ONE_COUNTRY_COMPANIES: [(&str, &str); 2] =
    [("Apple Canada Inc", "CA"), ("iTunes K.K.", "JP")];

/// The storefront country `doc` and its email's `X-Country` `header` name,
/// when they name exactly one.
pub(super) fn country(doc: &Html, header: Option<Country>) -> Option<Country> {
    let links: Vec<Country> = selector("a[href]")
        .map(|links| {
            doc.select(&links)
                .filter_map(|link| link.value().attr("href"))
                .flat_map(in_link)
                .collect()
        })
        .unwrap_or_default();
    let text: String = doc.root_element().text().collect();
    let companies = ONE_COUNTRY_COMPANIES
        .iter()
        .filter(|(name, _)| text.contains(name))
        .filter_map(|(_, code)| Country::new(code));
    agreed(links.into_iter().chain(header).chain(companies))
}

/// The one country all of `evidence` names; `None` for none or several.
fn agreed(evidence: impl IntoIterator<Item = Country>) -> Option<Country> {
    let mut evidence = evidence.into_iter();
    let first = evidence.next()?;
    evidence.all(|country| country == first).then_some(first)
}

/// The countries one link names: the `<cc>` of a Terms of Sale path, and its
/// `cc` and `storefront` query values.
fn in_link(href: &str) -> Vec<Country> {
    let (path, query) = href.split_once('?').unwrap_or((href, ""));
    let legal = path
        .split_once("apple.com/legal/itunes/")
        .and_then(|(_, rest)| rest.split('/').next())
        .and_then(Country::new);
    let params = query
        .split(['&', ';'])
        .filter_map(|pair| pair.split_once('='))
        .filter_map(|(key, value)| match key {
            "cc" => Country::new(value),
            "storefront" => Country::from_alpha3(value),
            _ => None,
        });
    legal.into_iter().chain(params).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn country_of(html: &str, header: Option<&str>) -> Option<String> {
        country(&Html::parse_document(html), header.and_then(Country::new))
            .map(|country| country.as_str().to_string())
    }

    const US_LEGAL: &str =
        r#"<a href="https://www.apple.com/legal/itunes/us/sales.html">Terms of Sale</a>"#;

    #[test]
    fn the_terms_of_sale_link_names_the_storefront() {
        assert_eq!(country_of(US_LEGAL, None).as_deref(), Some("US"));
        let ca = r#"<a href="https://www.apple.com/legal/itunes/ca/sales.html">x</a>"#;
        assert_eq!(country_of(ca, None).as_deref(), Some("CA"));
    }

    #[test]
    fn query_codes_and_the_header_count_too() {
        let cc = r#"<a href="https://buy.itunes.apple.com/WebObjects/MZFinance.woa/wa/reportAProblem?a=1&amp;cc=au&amp;d=2">x</a>"#;
        assert_eq!(country_of(cc, None).as_deref(), Some("AU"));
        let storefront = r#"<a href="https://apps.apple.com/account/subscriptions?storefront=NZL&amp;locale=en-nz">x</a>"#;
        assert_eq!(country_of(storefront, None).as_deref(), Some("NZ"));
        assert_eq!(
            country_of("<p>no links</p>", Some("mx")).as_deref(),
            Some("MX")
        );
    }

    #[test]
    fn a_one_country_company_names_its_storefront() {
        let footer = "<p>Apple Canada Inc. 120 Bremner Blvd</p>";
        assert_eq!(country_of(footer, None).as_deref(), Some("CA"));
        assert_eq!(
            country_of("<p>iTunes K.K.</p>", None).as_deref(),
            Some("JP")
        );
    }

    #[test]
    fn apple_inc_alone_names_no_storefront() {
        let copyright = "<p>Copyright © 2026 Apple Inc. All rights reserved</p>";
        assert_eq!(country_of(copyright, None), None);
    }

    #[test]
    fn disagreeing_evidence_names_none() {
        assert_eq!(country_of(US_LEGAL, Some("CA")), None);
        let both = format!("{US_LEGAL}<p>Apple Canada Inc.</p>");
        assert_eq!(country_of(&both, None), None);
    }

    #[test]
    fn agreeing_evidence_names_one() {
        let ca = r#"<a href="https://www.apple.com/legal/itunes/ca/sales.html">x</a><p>Apple Canada Inc.</p>"#;
        assert_eq!(country_of(ca, Some("CA")).as_deref(), Some("CA"));
    }

    #[test]
    fn numeric_and_unknown_storefront_values_are_ignored() {
        let numeric = r#"<a href="https://apps.apple.com/x?storefront=143441-1,29">x</a>"#;
        assert_eq!(country_of(numeric, None), None);
        let other_path =
            r#"<a href="https://www.apple.com/legal/itunes/appstore/dev/stdeula/">x</a>"#;
        assert_eq!(country_of(other_path, None), None);
    }
}
