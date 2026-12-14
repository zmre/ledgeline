//! Paging: from one page's request and response, the next request.
//!
//! Two ways to drive it:
//!
//! - [`Pager`], a loop API: take [`Pager::first`], send it, then hand the
//!   response and the number of records found on it to [`Pager::next`],
//!   which returns the next request or `None` when done.
//! - [`pages`], the same loop as a `futures::Stream` of `(request,
//!   response)` pairs, given a client and a record-counting closure.
//!
//! Records are extracted by the engine (it knows `--records`), so the pager
//! only needs their count. Any request repeating an earlier one (same URL
//! and body: a cursor or next link that didn't move) is an error rather than
//! an endless loop.

use std::collections::HashSet;

use futures::Stream;
use serde_json::Value;
use url::Url;

use crate::config::Paging;
use crate::error::{Error, Result};
use crate::http::{Client, Method, PreparedRequest, Response};
use crate::jsonpath;

/// Walks the pages of one listing.
#[derive(Debug)]
pub struct Pager {
    paging: Paging,
    current: PreparedRequest,
    seen: HashSet<String>,
    /// Page number or offset of `current`, for the counting strategies.
    position: u64,
}

impl Pager {
    /// Start at `first`. For page numbers, the start page is set on it
    /// unless it already names one; offsets start at whatever it names, or 0.
    #[must_use]
    pub fn new(paging: Paging, first: PreparedRequest) -> Self {
        let (current, position) = match &paging {
            Paging::PageNumber { param, start } => match existing_param(&first, param) {
                Some(n) => (first, n),
                None => (set_param(&first, param, &Value::from(*start)), *start),
            },
            Paging::Offset { param } => {
                let at = existing_param(&first, param).unwrap_or(0);
                (first, at)
            }
            _ => (first, 0),
        };
        let seen = std::iter::once(identity(&current)).collect();
        Self {
            paging,
            current,
            seen,
            position,
        }
    }

    /// The first request to send.
    #[must_use]
    pub fn first(&self) -> &PreparedRequest {
        &self.current
    }

    /// The request after the page just received, or `None` when that was the
    /// last one. `records` is how many records the engine found on it.
    ///
    /// # Errors
    /// [`Error::Http`] when the next page would repeat an earlier one, or a
    /// next link isn't a valid URL.
    pub fn next(&mut self, response: &Response, records: usize) -> Result<Option<PreparedRequest>> {
        let next = match &self.paging {
            Paging::None => None,
            Paging::LinkHeader => next_link(response)
                .map(|link| follow(&self.current, &link))
                .transpose()?,
            Paging::NextUrl(path) => body_value(response, path)
                .and_then(|v| v.as_str().map(str::trim).map(str::to_string))
                .filter(|s| !s.is_empty())
                .map(|link| follow(&self.current, &link))
                .transpose()?,
            Paging::Cursor { path, param, more } => {
                let more = more.as_ref().is_none_or(|m| {
                    body_value(response, m)
                        .is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"))
                });
                body_value(response, path)
                    .filter(|v| more && !is_blank(v))
                    .map(|cursor| set_param(&self.current, param, &cursor))
            }
            Paging::PageNumber { param, .. } => (records > 0).then(|| {
                self.position += 1;
                set_param(&self.current, param, &Value::from(self.position))
            }),
            Paging::Offset { param } => (records > 0).then(|| {
                self.position += records as u64;
                set_param(&self.current, param, &Value::from(self.position))
            }),
        };
        match next {
            Some(req) => {
                if !self.seen.insert(identity(&req)) {
                    return Err(Error::Http(format!(
                        "paging stopped: the server sent the same next page twice ({})",
                        req.full_url()
                    )));
                }
                self.current = req.clone();
                Ok(Some(req))
            }
            None => Ok(None),
        }
    }
}

/// Every page as a stream: sends each request through `client`, counts its
/// records with `count`, and stops after the last page or the first error.
pub fn pages<'a, F>(
    client: &'a Client,
    paging: Paging,
    first: PreparedRequest,
    count: F,
) -> impl Stream<Item = Result<(PreparedRequest, Response)>> + 'a
where
    F: Fn(&Response) -> Result<usize> + 'a,
{
    let pager = Pager::new(paging, first);
    let request = Some(pager.first().clone());
    futures::stream::try_unfold(
        (pager, request, count),
        move |(mut pager, request, count)| async move {
            let Some(request) = request else {
                return Ok(None);
            };
            let response = client.send(request.clone()).await?;
            let records = count(&response)?;
            let next = pager.next(&response, records)?;
            Ok(Some(((request, response), (pager, next, count))))
        },
    )
}

/// What makes two requests the same page.
fn identity(req: &PreparedRequest) -> String {
    format!(
        "{} {}\n{}",
        req.method,
        req.full_url(),
        String::from_utf8_lossy(req.body.as_deref().unwrap_or_default())
    )
}

fn body_value(response: &Response, path: &crate::config::JsonPath) -> Option<Value> {
    response
        .json()
        .ok()
        .and_then(|body| jsonpath::get(&body, path).cloned())
}

fn is_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

/// The text form of a parameter value: strings bare, anything else as JSON.
fn param_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Set a paging parameter: a top-level field of a JSON object body for
/// requests that have one (POST searches), else a query parameter.
fn set_param(req: &PreparedRequest, name: &str, value: &Value) -> PreparedRequest {
    let object_body = req
        .body
        .as_deref()
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        });
    match object_body {
        Some(mut map) if req.method != Method::GET => {
            map.insert(name.to_string(), value.clone());
            req.clone()
                .with_body(Some(Value::Object(map).to_string().into_bytes()))
        }
        _ => req.replacing_query(name, &param_text(value)),
    }
}

/// A numeric paging parameter the request already carries.
fn existing_param(req: &PreparedRequest, name: &str) -> Option<u64> {
    let in_body = req
        .body
        .as_deref()
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| v.get(name).and_then(Value::as_u64));
    in_body.or_else(|| {
        req.full_url()
            .query_pairs()
            .filter(|(k, _)| k == name)
            .last()
            .and_then(|(_, v)| v.parse().ok())
    })
}

/// The next request at `link` (absolute, or relative to the current URL).
/// The link carries the whole query, so the old query pairs are dropped.
fn follow(current: &PreparedRequest, link: &str) -> Result<PreparedRequest> {
    let url = current
        .url
        .join(link)
        .map_err(|e| Error::Http(format!("paging: bad next link {link:?}: {e}")))?;
    Ok(current.clone().at_url(url))
}

/// The `rel="next"` target among all `Link` headers.
fn next_link(response: &Response) -> Option<String> {
    response
        .header_all("link")
        .into_iter()
        .flat_map(parse_link_header)
        .find(|link| link.rels.iter().any(|r| r.eq_ignore_ascii_case("next")))
        .map(|link| link.target)
}

/// One RFC 8288 link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: String,
    /// `rel` may hold several space-separated relation types.
    pub rels: Vec<String>,
}

/// Parse a `Link` header value: `<uri>; rel="next"; title="a, b", <uri2>; rel=last`.
/// Commas inside `<…>` or quotes don't split links; malformed pieces are
/// skipped.
#[must_use]
pub fn parse_link_header(value: &str) -> Vec<Link> {
    split_outside(value, ',')
        .into_iter()
        .filter_map(|part| {
            let part = part.trim();
            let rest = part.strip_prefix('<')?;
            let (target, params) = rest.split_once('>')?;
            let rels = split_outside(params, ';')
                .into_iter()
                .filter_map(|p| {
                    let (k, v) = p.split_once('=')?;
                    k.trim()
                        .eq_ignore_ascii_case("rel")
                        .then(|| unquote(v.trim()))
                })
                .next()
                .map(|rel| rel.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default();
            Some(Link {
                target: target.trim().to_string(),
                rels,
            })
        })
        .collect()
}

/// Split on `sep` where it isn't inside `<…>` or a quoted string.
fn split_outside(s: &str, sep: char) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq)]
    enum In {
        Plain,
        Angle,
        Quote,
        Escape,
    }
    let (mut parts, last, _) = s.chars().fold(
        (Vec::new(), String::new(), In::Plain),
        |(mut parts, mut cur, state), c| {
            let state = match (state, c) {
                (In::Plain, c) if c == sep => {
                    parts.push(std::mem::take(&mut cur));
                    return (parts, cur, In::Plain);
                }
                (In::Plain, '<') => In::Angle,
                (In::Plain, '"') => In::Quote,
                (In::Angle, '>') => In::Plain,
                (In::Quote, '\\') => In::Escape,
                (In::Escape, _) => In::Quote,
                (In::Quote, '"') => In::Plain,
                (s, _) => s,
            };
            cur.push(c);
            (parts, cur, state)
        },
    );
    parts.push(last);
    parts
}

fn unquote(s: &str) -> String {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map_or_else(
            || s.to_string(),
            |inner| {
                let (out, _) = inner
                    .chars()
                    .fold((String::new(), false), |(mut out, esc), c| {
                        if !esc && c == '\\' {
                            (out, true)
                        } else {
                            out.push(c);
                            (out, false)
                        }
                    });
                out
            },
        )
}

/// Parse a URL for a first request (convenience for callers and tests).
///
/// # Errors
/// [`Error::Http`] when `s` isn't an absolute URL.
pub fn parse_url(s: &str) -> Result<Url> {
    Url::parse(s).map_err(|e| Error::Http(format!("bad URL {s:?}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue};
    use serde_json::json;

    use crate::config::JsonPath;

    fn response(body: &Value, links: &[&'static str]) -> Response {
        let headers = links.iter().fold(HeaderMap::new(), |mut h, l| {
            h.append("link", HeaderValue::from_static(l));
            h
        });
        Response {
            status: 200,
            headers,
            body: body.to_string().into_bytes(),
        }
    }

    fn get(url: &str) -> PreparedRequest {
        PreparedRequest::get(parse_url(url).expect("url"))
    }

    #[test]
    fn link_header_parsing() {
        let links = parse_link_header(
            r#"<https://a.test/x?page=2&q=a,b>; rel="next"; title="one, two", <https://a.test/x?page=9>; rel=last, <https://a.test/p>; rel="prev first""#,
        );
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].target, "https://a.test/x?page=2&q=a,b");
        assert_eq!(links[0].rels, vec!["next"]);
        assert_eq!(links[1].rels, vec!["last"]);
        assert_eq!(links[2].rels, vec!["prev", "first"]);
        assert!(parse_link_header("garbage; rel=next").is_empty());
    }

    #[test]
    fn link_header_paging_across_header_lines() {
        let mut pager = Pager::new(
            Paging::LinkHeader,
            get("https://a.test/x").with_query("q", "z"),
        );
        let r = response(
            &json!([]),
            &[
                r#"<https://a.test/x?page=1>; rel="prev""#,
                r#"</x?q=z&page=3>; rel="next""#,
            ],
        );
        let next = pager.next(&r, 1).expect("ok").expect("next");
        assert_eq!(next.full_url().as_str(), "https://a.test/x?q=z&page=3");
        assert_eq!(pager.next(&response(&json!([]), &[]), 1).expect("ok"), None);
    }

    #[test]
    fn next_url_stops_on_null_or_empty() {
        let path = JsonPath("page.next".into());
        let mut pager = Pager::new(Paging::NextUrl(path), get("https://a.test/t"));
        let n = pager
            .next(
                &response(&json!({"page": {"next": "https://a.test/t?start=b"}}), &[]),
                2,
            )
            .expect("ok");
        assert_eq!(
            n.map(|r| r.full_url().to_string()),
            Some("https://a.test/t?start=b".into())
        );
        assert_eq!(
            pager
                .next(&response(&json!({"page": {"next": null}}), &[]), 2)
                .expect("ok"),
            None
        );
        assert_eq!(
            pager
                .next(&response(&json!({"page": {"next": ""}}), &[]), 2)
                .expect("ok"),
            None
        );
        assert_eq!(pager.next(&response(&json!({}), &[]), 2).expect("ok"), None);
    }

    #[test]
    fn cursor_in_query_and_in_post_body() {
        let paging = Paging::Cursor {
            path: JsonPath("paging.next.after".into()),
            param: "after".into(),
            more: None,
        };
        let mut pager = Pager::new(paging.clone(), get("https://a.test/l?after=old&n=5"));
        let next = pager
            .next(
                &response(&json!({"paging": {"next": {"after": "c2"}}}), &[]),
                5,
            )
            .expect("ok")
            .expect("next");
        assert_eq!(next.full_url().as_str(), "https://a.test/l?n=5&after=c2");

        let post = PreparedRequest::new(Method::POST, parse_url("https://a.test/s").expect("url"))
            .with_json_body(&json!({"limit": 100}));
        let mut pager = Pager::new(paging, post);
        let next = pager
            .next(
                &response(&json!({"paging": {"next": {"after": 200}}}), &[]),
                5,
            )
            .expect("ok")
            .expect("next");
        let body: Value =
            serde_json::from_slice(next.body.as_deref().expect("body")).expect("json");
        assert_eq!(body, json!({"limit": 100, "after": 200}));
        assert_eq!(next.full_url().as_str(), "https://a.test/s");
    }

    #[test]
    fn last_item_cursor_stops_when_there_is_no_more() {
        let paging = Paging::Cursor {
            path: JsonPath("data[-1].id".into()),
            param: "starting_after".into(),
            more: Some(JsonPath("has_more".into())),
        };
        let mut pager = Pager::new(paging, get("https://a.test/l?limit=2"));
        let page = |more: Value| {
            response(
                &json!({"data": [{"id": "txn_1"}, {"id": "txn_2"}], "has_more": more}),
                &[],
            )
        };
        let next = pager
            .next(&page(json!(true)), 2)
            .expect("ok")
            .expect("next");
        assert_eq!(
            next.full_url().as_str(),
            "https://a.test/l?limit=2&starting_after=txn_2"
        );
        assert!(pager.next(&page(json!(false)), 2).expect("ok").is_none());
        assert!(pager.next(&page(Value::Null), 2).expect("ok").is_none());
        // Without `more`, an empty page has no last item: done.
        let mut plain = Pager::new(
            Paging::Cursor {
                path: JsonPath("data[-1].id".into()),
                param: "starting_after".into(),
                more: None,
            },
            get("https://a.test/l"),
        );
        assert!(plain.next(&page(json!(false)), 2).expect("ok").is_some());
        let empty = response(&json!({"data": [], "has_more": false}), &[]);
        assert!(plain.next(&empty, 0).expect("ok").is_none());
    }

    #[test]
    fn repeated_cursor_is_an_error() {
        let paging = Paging::Cursor {
            path: JsonPath("next".into()),
            param: "c".into(),
            more: None,
        };
        let mut pager = Pager::new(paging, get("https://a.test/l"));
        let r = response(&json!({"next": "same"}), &[]);
        assert!(pager.next(&r, 1).expect("ok").is_some());
        assert!(pager.next(&r, 1).is_err());
    }

    #[test]
    fn page_numbers_and_offsets() {
        let paging = Paging::PageNumber {
            param: "page".into(),
            start: 1,
        };
        let mut pager = Pager::new(paging, get("https://a.test/l"));
        assert_eq!(pager.first().full_url().as_str(), "https://a.test/l?page=1");
        let r = response(&json!([1]), &[]);
        let n = pager.next(&r, 1).expect("ok").expect("next");
        assert_eq!(n.full_url().as_str(), "https://a.test/l?page=2");
        assert_eq!(pager.next(&r, 0).expect("ok"), None);

        let mut pager = Pager::new(
            Paging::Offset {
                param: "offset".into(),
            },
            get("https://a.test/l?offset=10"),
        );
        let n = pager.next(&r, 25).expect("ok").expect("next");
        assert_eq!(n.full_url().as_str(), "https://a.test/l?offset=35");
        assert_eq!(pager.next(&r, 0).expect("ok"), None);
    }
}
