//! MBR's router at the server's root, behind a gate, with the report-page
//! CSP.
//!
//! **The gate** is the invoicer's: a page is served to a request carrying
//! the bearer token or the session cookie the SPA gets from `POST
//! /api/session` (`HttpOnly`, `SameSite=Strict`, named after the port). The
//! widget's render calls (`/api/blocks/*`) take the same cookie, because a
//! page never sees the token. A PDF export's hidden webview loads a
//! one-time **export link** (`/.ledgeline-reporter/export/<ticket>`) that
//! sets the cookie and redirects to its page.
//!
//! **The CSP.** Report pages run scripts: MBR's components and Reporter's
//! widget. A per-note page template could load the repository's own `.js`,
//! so scripts are limited to two path prefixes on this origin,
//! `/.mbr/` and `/.ledgeline-reporter/`, never inline, never a handler
//! attribute ([`page_csp`]). The origin is the one the request came to
//! (its `Host`, which the shell's Host guard has already checked), plus any
//! `--allow-origin` (the SPA's vite server in development, which frames the
//! pages too). Files served as they are (`.html`, `.svg`, PDFs in the
//! folder) get a sandbox with no scripts ([`SANDBOXED_CSP`]).
//!
//! **Scripts under `/.mbr/`.** The CSP lets a page run anything under
//! `/.mbr/`, and MBR serves that prefix from the folder's own `.mbr/` before
//! its built-ins, so a repository could ship `.mbr/mbr-bootstrap.js` and run
//! it on every report page (with the app's credential one frame up). So
//! every script-capable asset under `/.mbr/` ([`SCRIPT_EXTENSIONS`]) is
//! answered here, never by MBR: from Reporter's own template folder, else
//! MBR's compiled-in copy, else `404` — never from the folder
//! ([`script_asset`]). Stylesheets, images and fonts (`user.css`) still come
//! from the folder's `.mbr/`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use ledgeline_shell::security::{self, AccessToken, SecurityError};
use mbr_core::csp::{ContentClass, ContentSecurityPolicy};
use tower::ServiceExt as _;

use super::{AppState, HOST_PREFIX};

/// Files served as they are, and anything else not a page: a sandbox, no
/// scripts.
pub(crate) const SANDBOXED_CSP: &str = "sandbox allow-same-origin; default-src 'self'; \
script-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; media-src 'self'; \
font-src 'self' data:; connect-src 'self'; frame-src 'self'; object-src 'none'; \
base-uri 'self'; form-action 'self'; frame-ancestors 'self'";

/// Where export links live (a hidden folder MBR never serves).
pub(crate) const EXPORT_LINK_PREFIX: &str = "/.ledgeline-reporter/export/";

/// How long an export link stays good.
pub(crate) const TICKET_TTL: Duration = Duration::from_secs(60);

/// At most this many unredeemed links are held.
const MAX_TICKETS: usize = 64;

/// MBR's own policies, before [`fallback`] replaces them per response: the
/// sandbox everywhere, so nothing MBR serves past us runs a script.
pub(crate) fn fallback_policies() -> ContentSecurityPolicy {
    ContentSecurityPolicy {
        pages: Some(SANDBOXED_CSP.to_string()),
        user_files: Some(SANDBOXED_CSP.to_string()),
        mbr_assets: Some(SANDBOXED_CSP.to_string()),
    }
}

/// The policy for report pages and MBR's own UI, for a page at `origin`
/// (`http://127.0.0.1:5180`), with `extra` origins that may also load the
/// scripts and frame the pages (development).
pub(crate) fn page_csp(origin: &str, extra: &[String]) -> String {
    let origins: Vec<&str> = std::iter::once(origin)
        .chain(extra.iter().map(String::as_str))
        .collect();
    let scripts: Vec<String> = origins
        .iter()
        .flat_map(|o| [format!("{o}/.mbr/"), format!("{o}{HOST_PREFIX}")])
        .collect();
    let ws = origin
        .strip_prefix("http://")
        .map(|host| format!(" ws://{host}"))
        .unwrap_or_default();
    let ancestors: Vec<&str> = origins[1..].to_vec();
    format!(
        "default-src 'self'; script-src {scripts}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; font-src 'self' data:; connect-src 'self'{ws}; media-src 'self'; \
         frame-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; \
         frame-ancestors 'self'{ancestors}",
        scripts = scripts.join(" "),
        ancestors = ancestors
            .iter()
            .map(|a| format!(" {a}"))
            .collect::<String>(),
    )
}

/// The origin a request came to, from its `Host` (already checked by the
/// shell's Host guard): `http://` and the host, when it is made only of
/// the characters a host and port have.
pub(crate) fn request_origin(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let plain = !host.is_empty()
        && host.len() <= 255
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '[' | ']'));
    plain.then(|| format!("http://{host}"))
}

/// Who may see MBR's pages and the widget's API: the bearer token, or the
/// session cookie.
pub(crate) struct MbrGate {
    /// `None`: nobody (the session secret couldn't be made).
    keys: Option<(AccessToken, AccessToken)>,
    cookie_name: String,
    /// Unredeemed export links: ticket → (page, minted).
    tickets: Mutex<HashMap<String, (String, Instant)>>,
    /// The origin every page is on, when the host chose it (a custom scheme:
    /// its requests' `Host` says nothing about the scheme).
    origin: Option<String>,
    /// `--allow-origin`s, for the page CSP.
    pub(crate) extra_origins: Vec<String>,
}

impl MbrGate {
    /// A gate for the server on `port`, with a fresh session secret.
    ///
    /// # Errors
    /// [`SecurityError::Random`] when the OS has no entropy.
    pub(crate) fn new(
        token: AccessToken,
        port: u16,
        extra_origins: Vec<String>,
    ) -> Result<Self, SecurityError> {
        Ok(Self {
            keys: Some((token, AccessToken::generate()?)),
            cookie_name: cookie_name(port),
            tickets: Mutex::new(HashMap::new()),
            origin: None,
            extra_origins,
        })
    }

    /// A gate that lets nothing through.
    #[cfg(any(feature = "server", test))]
    pub(crate) fn closed() -> Self {
        Self {
            keys: None,
            cookie_name: cookie_name(0),
            tickets: Mutex::new(HashMap::new()),
            origin: None,
            extra_origins: Vec::new(),
        }
    }

    /// This gate for pages on `origin` (`ledgeline-reporter://localhost`),
    /// whatever their requests' `Host`.
    #[cfg_attr(not(feature = "mobile"), allow(dead_code))]
    #[must_use]
    pub(crate) fn at_origin(mut self, origin: &str) -> Self {
        self.origin = Some(origin.to_string());
        self
    }

    /// The origin a request with `headers` came to.
    pub(crate) fn origin(&self, headers: &HeaderMap) -> Option<String> {
        self.origin.clone().or_else(|| request_origin(headers))
    }

    /// Whether `headers` carry the token or the session cookie.
    pub(crate) fn allows(&self, headers: &HeaderMap) -> bool {
        let Some((token, secret)) = &self.keys else {
            return false;
        };
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(security::bearer_token)
            .is_some_and(|t| token.matches(t));
        bearer
            || headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .filter_map(|pair| pair.trim().split_once('='))
                .any(|(name, value)| name == self.cookie_name && secret.matches(value))
    }

    /// A one-time export link's path for `page` (a path on this server).
    /// `None` with a closed gate, or no entropy.
    pub(crate) fn export_link(&self, page: &str) -> Option<String> {
        self.keys.as_ref()?;
        let ticket = AccessToken::generate().ok()?.as_str().to_string();
        let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        tickets.retain(|_, (_, minted)| now.duration_since(*minted) < TICKET_TTL);
        while tickets.len() >= MAX_TICKETS {
            let Some(oldest) = tickets
                .iter()
                .min_by_key(|(_, (_, minted))| *minted)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            tickets.remove(&oldest);
        }
        tickets.insert(ticket.clone(), (page.to_string(), now));
        Some(format!("{EXPORT_LINK_PREFIX}{ticket}"))
    }

    /// The page an export link was minted for, once, if still good.
    fn redeem(&self, ticket: &str) -> Option<String> {
        let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
        let (page, minted) = tickets.remove(ticket)?;
        (minted.elapsed() < TICKET_TTL).then_some(page)
    }

    /// The session cookie's `Set-Cookie` value.
    fn cookie(&self) -> Option<HeaderValue> {
        let (_, secret) = self.keys.as_ref()?;
        HeaderValue::from_str(&format!(
            "{}={}; Path=/; HttpOnly; SameSite=Strict",
            self.cookie_name,
            secret.as_str()
        ))
        .ok()
    }

    /// `POST /api/session`'s answer: the cookie, or `503` with a closed gate.
    pub(crate) fn session_response(&self) -> Response {
        if self.keys.is_none() {
            return (StatusCode::SERVICE_UNAVAILABLE, "report pages are off\n").into_response();
        }
        match self.cookie() {
            Some(value) => (
                StatusCode::NO_CONTENT,
                [
                    (header::SET_COOKIE, value),
                    (header::CACHE_CONTROL, security::no_store()),
                ],
            )
                .into_response(),
            None => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal error: couldn't sign the report pages' session cookie.\n",
            )
                .into_response(),
        }
    }
}

/// The session cookie's name for the server on `port`.
fn cookie_name(port: u16) -> String {
    format!("ledgeline_reporter_{port}")
}

/// `GET /.ledgeline-reporter/export/{ticket}`: good once, the session cookie
/// and a redirect to its page; otherwise `401`.
pub(crate) async fn export_link(
    Extension(gate): Extension<Arc<MbrGate>>,
    Path(ticket): Path<String>,
) -> Response {
    let (Some(page), Some(cookie)) = (gate.redeem(&ticket), gate.cookie()) else {
        return refused();
    };
    let Ok(location) = HeaderValue::from_str(&page) else {
        return refused();
    };
    (
        StatusCode::SEE_OTHER,
        [
            (header::SET_COOKIE, cookie),
            (header::LOCATION, location),
            (header::CACHE_CONTROL, security::no_store()),
        ],
    )
        .into_response()
}

/// The `/.mbr/` asset types that can run code in a page, or carry a page
/// that could: answered by [`script_asset`] only, never from the folder.
pub(crate) const SCRIPT_EXTENSIONS: &[&str] = &[
    "js", "mjs", "cjs", "jsx", "ts", "map", "wasm", "html", "htm", "xhtml", "xht", "xml", "xsl",
    "xslt",
];

/// `path` with its `%XX` escapes decoded (as the router's path extractor
/// sees it), or `None` when they don't decode to UTF-8.
fn percent_decoded(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        match (bytes[at], bytes.get(at + 1), bytes.get(at + 2)) {
            (b'%', Some(&high), Some(&low)) if hex(high).is_some() && hex(low).is_some() => {
                let value = hex(high).unwrap_or_default() * 16 + hex(low).unwrap_or_default();
                out.push(u8::try_from(value).unwrap_or_default());
                at += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// For a request MBR would answer from `/.mbr/{*path}` with a script-capable
/// file, the asset path (`/components/x.js`, decoded); `None` for anything
/// else. A `/.mbr/` path that doesn't decode is treated as one, so it never
/// reaches MBR.
pub(crate) fn script_asset(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/.mbr/")?;
    let Some(decoded) = percent_decoded(rest) else {
        return Some(String::new());
    };
    let extension = std::path::Path::new(decoded.trim_end_matches(['/', '\\']))
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)?;
    SCRIPT_EXTENSIONS
        .contains(&extension.as_str())
        .then(|| format!("/{}", decoded.trim_start_matches('/')))
}

/// A script-capable `/.mbr/` asset ([`script_asset`]): from Reporter's own
/// template folder (`templates`, mapped as MBR maps it:
/// `components/*` → `components-js/*`), else MBR's compiled-in copy
/// (KaTeX's too), else `404`. Never from the open folder.
pub(crate) fn serve_script_asset(asset: &str, templates: Option<&std::path::Path>) -> Response {
    let relative = asset.strip_prefix("/components/").map_or_else(
        || asset.trim_start_matches('/').to_string(),
        |name| format!("components-js/{name}"),
    );
    let plain = std::path::Path::new(&relative)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(name) if !name.to_string_lossy().starts_with('.')));
    if plain
        && let Some(file) = templates.map(|dir| dir.join(&relative))
        && file.is_file()
        && let Ok(bytes) = std::fs::read(&file)
    {
        let mime = mime_for(asset);
        return asset_response(bytes, mime);
    }
    let built_in = mbr_core::assets::default_file(asset).or_else(|| {
        mbr_core::embedded_katex::KATEX_FILES
            .iter()
            .find(|(name, _, _)| *name == asset)
            .map(|(_, bytes, mime)| (*bytes, *mime))
    });
    match built_in {
        Some((bytes, mime)) => asset_response(bytes.to_vec(), mime),
        None => (
            StatusCode::NOT_FOUND,
            [(header::CACHE_CONTROL, security::no_store())],
        )
            .into_response(),
    }
}

fn mime_for(asset: &str) -> &'static str {
    match asset
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("js" | "mjs" | "cjs" | "jsx" | "ts") => "text/javascript; charset=utf-8",
        Some("map") => "application/json",
        Some("wasm") => "application/wasm",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("xhtml" | "xht") => "application/xhtml+xml",
        Some("xml" | "xsl" | "xslt") => "application/xml",
        _ => "application/octet-stream",
    }
}

fn asset_response(bytes: Vec<u8>, mime: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// The router's fallback: everything not `/api`, `/app` or ours goes to the
/// open folder's MBR router, through the gate, with Reporter's CSP.
pub(crate) async fn fallback(
    State(state): State<AppState>,
    Extension(gate): Extension<Arc<MbrGate>>,
    mut request: Request,
) -> Response {
    if !gate.allows(request.headers()) {
        return refused();
    }
    let Some(folder) = state.folder() else {
        return no_folder();
    };
    let origin = gate.origin(request.headers());
    // MBR has no use for the credential.
    request.headers_mut().remove(header::AUTHORIZATION);
    let path_class = ContentClass::for_path(request.uri().path());
    let script = matches!(*request.method(), Method::GET | Method::HEAD)
        .then(|| script_asset(request.uri().path()))
        .flatten();
    let mut response = if let Some(asset) = script {
        serve_script_asset(&asset, state.page_templates())
    } else {
        match folder.mbr().clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        }
    };
    let class = response
        .extensions()
        .get::<ContentClass>()
        .copied()
        .unwrap_or(path_class);
    let policy = match (class, origin) {
        (ContentClass::Pages | ContentClass::MbrAssets, Some(origin)) => {
            HeaderValue::from_str(&page_csp(&origin, &gate.extra_origins))
                .unwrap_or_else(|_| HeaderValue::from_static(SANDBOXED_CSP))
        }
        _ => HeaderValue::from_static(SANDBOXED_CSP),
    };
    response
        .headers_mut()
        .insert(header::CONTENT_SECURITY_POLICY, policy);
    response
}

/// A page asked for without the token or the session cookie.
pub(crate) fn refused() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [
            (header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer")),
            (header::CACHE_CONTROL, security::no_store()),
        ],
        Html(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>Ledgeline Reporter</title>\
             </head><body><p>This page belongs to Ledgeline Reporter. Open it from the app.</p>\
             </body></html>",
        ),
    )
        .into_response()
}

/// A page asked for while no folder is open.
pub(crate) fn no_folder() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CACHE_CONTROL, security::no_store())],
        Html(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>Ledgeline Reporter</title>\
             </head><body><p>No folder is open. Choose File → Open Folder….</p></body></html>",
        ),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_come_from_two_prefixes_on_the_origin_only() {
        let csp = page_csp("http://127.0.0.1:5180", &[]);
        assert!(
            csp.contains(
                "script-src http://127.0.0.1:5180/.mbr/ http://127.0.0.1:5180/.ledgeline-reporter/;"
            ),
            "{csp}"
        );
        assert!(!csp.contains("script-src 'unsafe-inline'"));
        assert!(!csp.contains("script-src 'self'"));
        assert!(!csp.contains("unsafe-eval"));
        assert!(
            csp.contains("connect-src 'self' ws://127.0.0.1:5180;"),
            "{csp}"
        );
        assert!(csp.contains("img-src 'self' data:"));
        assert!(csp.ends_with("frame-ancestors 'self'"), "{csp}");
    }

    #[test]
    fn a_development_origin_may_load_the_scripts_and_frame_the_page() {
        let csp = page_csp(
            "http://127.0.0.1:5180",
            &["http://127.0.0.1:4373".to_string()],
        );
        assert!(
            csp.contains("http://127.0.0.1:4373/.ledgeline-reporter/"),
            "{csp}"
        );
        assert!(
            csp.ends_with("frame-ancestors 'self' http://127.0.0.1:4373"),
            "{csp}"
        );
    }

    #[test]
    fn the_origin_is_the_host_header_when_plain() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:5180"));
        assert_eq!(
            request_origin(&headers).as_deref(),
            Some("http://127.0.0.1:5180")
        );
        headers.insert(header::HOST, HeaderValue::from_static("evil; script-src *"));
        assert_eq!(request_origin(&headers), None);
        assert_eq!(request_origin(&HeaderMap::new()), None);
    }

    #[test]
    fn export_links_work_once() {
        let token = AccessToken::parse("token-for-unit-tests").expect("token");
        let gate = MbrGate::new(token, 5180, Vec::new()).expect("gate");
        let link = gate.export_link("/reports/a/").expect("link");
        let ticket = link.strip_prefix(EXPORT_LINK_PREFIX).expect("prefix");
        assert_eq!(gate.redeem(ticket).as_deref(), Some("/reports/a/"));
        assert_eq!(gate.redeem(ticket), None);
        assert!(MbrGate::closed().export_link("/x/").is_none());
    }

    #[test]
    fn the_gate_takes_the_token_or_the_cookie() {
        let token = AccessToken::parse("token-for-unit-tests").expect("token");
        let gate = MbrGate::new(token, 5180, Vec::new()).expect("gate");
        let mut headers = HeaderMap::new();
        assert!(!gate.allows(&headers));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer token-for-unit-tests"),
        );
        assert!(gate.allows(&headers));
        let cookie = gate.cookie().expect("cookie");
        let pair = cookie
            .to_str()
            .expect("text")
            .split(';')
            .next()
            .expect("pair")
            .to_string();
        let mut with_cookie = HeaderMap::new();
        with_cookie.insert(header::COOKIE, HeaderValue::from_str(&pair).expect("value"));
        assert!(gate.allows(&with_cookie));
        assert!(!MbrGate::closed().allows(&with_cookie));
    }
}
