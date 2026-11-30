//! Custom-scheme requests in, streamed responses out.
//!
//! The app's `WKURLSchemeHandler` hands each request to
//! [`crate::mobile::LedgelineApp::handle`] (or the invoicer's
//! `InvoicerApp::handle`), which runs it through the app's own axum router
//! in-process (`Router::oneshot`): no socket, no port. The adapter
//! (modelled on mbr's `mobile/transport.rs`) smooths over what a socket would
//! have supplied and what WebKit does differently for a custom scheme:
//!
//! | Concern | What the adapter does |
//! |---------|-----------------------|
//! | Routing | the URL is reduced to origin-form (`/path?query`), as a server receives it |
//! | `Host` | derived from the URL's authority when the request has none (nothing checks it in-process — see [`ledgeline::Security::in_process`] — but handlers see what an HTTP client would send) |
//! | `Authorization` | forwarded verbatim: the bearer token is still required in-process |
//! | `Content-Encoding` | `Accept-Encoding` is dropped: WebKit hands a scheme handler's body to the page undecoded, so the compression layer must not apply one |
//! | Large bodies | streamed: [`LedgelineResponse::next_chunk`] pulls the body a frame at a time through a small bounded buffer |
//!
//! **Redirects.** WebKit does not follow a 3xx a scheme handler answers.
//! Ledgeline answers no route with one, so its [`dispatch`] passes responses
//! through untouched. The invoicer does (MBR's trailing-slash 301, the PDF
//! export link's 303), so it also runs a page load's answer through
//! [`redirect_as_document`], mbr's replay.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{self, HeaderName, HeaderValue, Method, Request, Response, Uri, header};
use futures::StreamExt;
use tower::ServiceExt;

use super::MobileError;

/// Frames buffered ahead of the app's reads of one body. A body frame is at
/// most a few hundred KiB, so a response holds well under a few megabytes
/// however large the payload.
const BUFFERED_FRAMES: usize = 4;

/// One HTTP header. A list rather than a map so repeated headers survive.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl Header {
    #[must_use]
    pub fn new(name: &str, value: &str) -> Self {
        Self {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }
}

/// A response whose body is read in chunks.
///
/// `status` and `headers` are final when [`super::LedgelineApp::handle`]
/// returns; the body follows through [`Self::next_chunk`] until it returns
/// `None`. Dropping the response early cancels the rest of the body.
#[cfg_attr(target_vendor = "apple", derive(uniffi::Object))]
pub struct LedgelineResponse {
    status: u16,
    headers: Vec<Header>,
    body: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<Result<Bytes, String>>>,
}

#[cfg_attr(target_vendor = "apple", uniffi::export)]
impl LedgelineResponse {
    #[must_use]
    pub fn status(&self) -> u16 {
        self.status
    }

    #[must_use]
    pub fn headers(&self) -> Vec<Header> {
        self.headers.clone()
    }

    /// The next piece of the body, or `None` once it is complete. An error
    /// means the body broke off: the app should fail the load rather than
    /// show a truncated resource.
    pub async fn next_chunk(&self) -> Result<Option<Vec<u8>>, MobileError> {
        match self.body.lock().await.recv().await {
            None => Ok(None),
            Some(Ok(bytes)) => Ok(Some(bytes.to_vec())),
            Some(Err(message)) => Err(MobileError::Internal { message }),
        }
    }

    /// The rest of the body at once — for small responses (JSON) where
    /// streaming buys nothing.
    pub async fn read_all(&self) -> Result<Vec<u8>, MobileError> {
        let mut body = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

impl LedgelineResponse {
    /// Take a router response apart and start pumping its body on `runtime`,
    /// a few frames ahead of the reader.
    #[must_use]
    pub fn from_response(response: Response<Body>, runtime: &tokio::runtime::Handle) -> Self {
        let (parts, body) = response.into_parts();
        let headers = parts
            .headers
            .iter()
            .map(|(name, value)| Header {
                name: name.as_str().to_owned(),
                value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
            })
            .collect();
        let (tx, rx) = tokio::sync::mpsc::channel(BUFFERED_FRAMES);
        runtime.spawn(async move {
            let mut stream = body.into_data_stream();
            while let Some(frame) = stream.next().await {
                let item = frame.map_err(|e| e.to_string());
                let failed = item.is_err();
                // The reader went away: stop reading (and drop the body).
                if tx.send(item).await.is_err() || failed {
                    break;
                }
            }
        });
        Self {
            status: parts.status.as_u16(),
            headers,
            body: tokio::sync::Mutex::new(rx),
        }
    }
}

/// Turn the scheme handler's view of a request into an axum request.
///
/// # Errors
/// [`MobileError::InvalidRequest`] for a method, URL or header that HTTP
/// cannot carry.
pub fn build_request(
    method: &str,
    url: &str,
    headers: &[Header],
    body: Vec<u8>,
) -> Result<Request<Body>, MobileError> {
    let invalid = |message: String| MobileError::InvalidRequest { message };

    let method = Method::from_bytes(method.as_bytes())
        .map_err(|e| invalid(format!("method {method:?}: {e}")))?;
    let uri: Uri = url
        .parse()
        .map_err(|e| invalid(format!("url {url:?}: {e}")))?;
    // Route on origin-form (`/path?query`), as a server would receive it.
    let path_and_query = uri
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str);
    let origin_form: Uri = path_and_query
        .parse()
        .map_err(|e| invalid(format!("path {path_and_query:?}: {e}")))?;

    let mut request = Request::builder()
        .method(method)
        .uri(origin_form)
        .body(Body::from(body))
        .map_err(|e| invalid(e.to_string()))?;

    let request_headers = request.headers_mut();
    for Header { name, value } in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|e| invalid(format!("header name {name:?}: {e}")))?;
        let value = HeaderValue::from_str(value)
            .map_err(|e| invalid(format!("header value for {name}: {e}")))?;
        request_headers.append(name, value);
    }
    // WebKit hands a custom scheme's response body to the page as-is; it does
    // not undo a `Content-Encoding`.
    request_headers.remove(header::ACCEPT_ENCODING);
    if !request_headers.contains_key(header::HOST)
        && let Some(authority) = uri.authority()
    {
        let host = HeaderValue::from_str(authority.as_str())
            .map_err(|e| invalid(format!("host {authority}: {e}")))?;
        request_headers.insert(header::HOST, host);
    }
    Ok(request)
}

/// Run one request through the router.
pub async fn dispatch(router: Router, request: Request<Body>) -> Response<Body> {
    match router.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

/// A top-level page load, as opposed to a `fetch` or subresource: a `GET`
/// that accepts HTML. Decide before [`dispatch`], which consumes the request.
#[must_use]
pub fn is_document_navigation(request: &Request<Body>) -> bool {
    request.method() == Method::GET
        && request
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| accept.contains("text/html"))
}

/// Turn a 3xx answer to a page load into a document that navigates itself.
///
/// WebKit does not follow a redirect a scheme handler returns: it shows the
/// (empty) 3xx body at the *old* URL (mbr verified this on the iOS
/// simulator). Following it here instead would serve the target under the old
/// URL, and the page's relative links (a trailing slash, an invoice's logo)
/// would resolve against the wrong base. So the redirect is replayed in the
/// page, as mbr's iOS transport does: `location.replace` keeps the old URL out
/// of the back/forward history, like a real redirect, and a `<meta refresh>`
/// does the same in a frame that may not run scripts. Anything that is not a
/// redirect with a `Location` passes through untouched.
#[must_use]
pub fn redirect_as_document(response: Response<Body>) -> Response<Body> {
    if !response.status().is_redirection() {
        return response;
    }
    let Some(location) = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    else {
        return response;
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\">\
         <meta http-equiv=\"refresh\" content=\"0;url={attribute}\">\
         <script>location.replace({script})</script>",
        attribute = html_attribute(&location),
        script = script_string(&location),
    );
    let mut replay = Response::new(Body::from(body));
    // The redirect's own headers (a `Set-Cookie`, say) still apply; only its
    // status and body change. A policy the router set for the empty 3xx
    // body would refuse the replay's inline script, so none is kept.
    *replay.headers_mut() = response.headers().clone();
    let headers = replay.headers_mut();
    headers.remove(header::LOCATION);
    headers.remove(header::CONTENT_SECURITY_POLICY);
    headers.remove(header::CONTENT_LENGTH);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    replay
}

/// `value` as a JavaScript string literal that cannot close its `<script>`.
fn script_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            // `<` and `>` as escapes, so neither `</script>` nor `<!--` can
            // appear in the source.
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `value` escaped for a double-quoted HTML attribute.
fn html_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_request_reduces_to_origin_form_and_derives_host() {
        let request = build_request(
            "GET",
            "ledgeline://localhost/api/journal?x=1",
            &[
                Header::new("Accept-Encoding", "gzip"),
                Header::new("Authorization", "Bearer abc"),
            ],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(request.uri(), "/api/journal?x=1");
        assert_eq!(request.headers()[header::HOST], "localhost");
        assert_eq!(request.headers()[header::AUTHORIZATION], "Bearer abc");
        assert!(!request.headers().contains_key(header::ACCEPT_ENCODING));
        // A Host the request names itself is kept.
        let explicit = build_request(
            "GET",
            "ledgeline://localhost/",
            &[Header::new("Host", "elsewhere")],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(explicit.headers()[header::HOST], "elsewhere");
    }

    #[test]
    fn build_request_rejects_garbage() {
        assert!(build_request("GET", "not a url", &[], Vec::new()).is_err());
        assert!(build_request("G E T", "ledgeline://localhost/", &[], Vec::new()).is_err());
        assert!(
            build_request(
                "GET",
                "ledgeline://localhost/",
                &[Header::new("bad header", "x")],
                Vec::new()
            )
            .is_err()
        );
    }

    async fn body_text(response: Response<Body>) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn redirect_to(location: &str) -> Response<Body> {
        Response::builder()
            .status(http::StatusCode::SEE_OTHER)
            .header(header::LOCATION, location)
            .header(header::SET_COOKIE, "session=1")
            .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'")
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn a_redirect_becomes_a_self_navigating_document() {
        let response = redirect_as_document(redirect_to("/note/?a=1&b=2"));
        assert_eq!(response.status(), 200);
        let headers = response.headers().clone();
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers[header::SET_COOKIE], "session=1", "kept");
        assert!(!headers.contains_key(header::LOCATION));
        assert!(!headers.contains_key(header::CONTENT_SECURITY_POLICY));
        let body = body_text(response).await;
        assert!(
            body.contains(r#"location.replace("/note/?a=1&b=2")"#),
            "{body}"
        );
        assert!(
            body.contains(r#"content="0;url=/note/?a=1&amp;b=2""#),
            "{body}"
        );
    }

    #[tokio::test]
    async fn the_replay_cannot_close_its_script_or_attribute() {
        let body = body_text(redirect_as_document(redirect_to("/x\"</script><b>"))).await;
        assert!(!body.contains("</script><b>"), "{body}");
        assert!(
            body.contains(r#""/x\"\u003c/script\u003e\u003cb\u003e""#),
            "{body}"
        );
        assert!(
            body.contains("url=/x&quot;&lt;/script&gt;&lt;b&gt;"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn anything_but_a_redirect_passes_through() {
        let ok = Response::new(Body::from("page"));
        assert_eq!(body_text(redirect_as_document(ok)).await, "page");
        let bare = Response::builder()
            .status(http::StatusCode::FOUND)
            .body(Body::empty())
            .unwrap();
        assert_eq!(redirect_as_document(bare).status(), 302, "no Location");
    }

    #[test]
    fn only_a_get_that_accepts_html_is_a_page_load() {
        let page = build_request(
            "GET",
            "ledgeline://localhost/x",
            &[Header::new("Accept", "text/html,application/xhtml+xml")],
            Vec::new(),
        )
        .unwrap();
        assert!(is_document_navigation(&page));
        let fetch = build_request(
            "GET",
            "ledgeline://localhost/api/x",
            &[Header::new("Accept", "application/json")],
            Vec::new(),
        )
        .unwrap();
        assert!(!is_document_navigation(&fetch));
        let post = build_request(
            "POST",
            "ledgeline://localhost/x",
            &[Header::new("Accept", "text/html")],
            Vec::new(),
        )
        .unwrap();
        assert!(!is_document_navigation(&post));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bodies_stream_in_frames_and_report_a_broken_body() {
        let frames = futures::stream::iter(
            (0..10u8).map(|i| Ok::<_, std::io::Error>(Bytes::from(vec![i; 1000]))),
        );
        let response = Response::new(Body::from_stream(frames));
        let streamed =
            LedgelineResponse::from_response(response, &tokio::runtime::Handle::current());
        assert_eq!(streamed.status(), 200);
        let first = streamed.next_chunk().await.unwrap().unwrap();
        assert_eq!(first, vec![0; 1000]);
        let rest = streamed.read_all().await.unwrap();
        assert_eq!(rest.len(), 9000);
        assert_eq!(streamed.next_chunk().await.unwrap(), None);

        let broken = futures::stream::iter(vec![
            Ok(Bytes::from_static(b"ok")),
            Err(std::io::Error::other("vanished")),
        ]);
        let response = LedgelineResponse::from_response(
            Response::new(Body::from_stream(broken)),
            &tokio::runtime::Handle::current(),
        );
        assert_eq!(response.next_chunk().await.unwrap().unwrap(), b"ok");
        assert!(response.next_chunk().await.is_err());
    }
}
