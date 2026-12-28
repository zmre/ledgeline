//! The HTTP client: one request at a time, paced to the recipe's `--rate`,
//! retried with backoff when the server says "later", with credentials added
//! at the last moment and only for the host they're bound to.
//!
//! Time is behind [`Clock`] so tests can run retries and rate limits without
//! real waiting.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use futures::future::BoxFuture;
pub use reqwest::Method;
pub use reqwest::header::HeaderMap;
use reqwest::header::{CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::Value;
use url::Url;

use crate::auth::{Login, Profile, Secret};
use crate::config::Rate;
use crate::error::{Error, Result};
use crate::progress::{MIN_REPORTED_WAIT, Progress, ProgressSink, WaitReason};

/// Sent with every request. Deliberately nothing about the user or machine.
pub const USER_AGENT: &str = concat!("ledgeline-fetcher/", env!("CARGO_PKG_VERSION"));

/// How much of an error body ends up in an error message.
const ERROR_BODY_CHARS: usize = 300;

/// Header names whose values never appear in `Debug` output, even when a
/// recipe set them by hand.
const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "api-key",
];

/// One request, fully rendered: placeholders filled, URL absolute.
#[derive(Clone, PartialEq, Eq)]
pub struct PreparedRequest {
    pub method: Method,
    /// May already carry a query (a `Link` header's next URL does).
    pub url: Url,
    /// Added to `url`'s own query when sent.
    pub query: Vec<(String, String)>,
    /// Plain headers from the recipe.
    pub headers: Vec<(String, String)>,
    /// A JSON body. `Content-Type: application/json` is added unless a header
    /// says otherwise.
    pub body: Option<Vec<u8>>,
    /// Credential headers, set only by [`crate::auth::apply`] and the token
    /// request. Kept apart so they can be redacted and so nothing else
    /// (paging, caching) copies them by accident into something printable.
    secret_headers: Vec<(String, String)>,
    /// The body holds a secret (a token request's form): `Debug` hides it,
    /// and errors leave out the response body, which might echo it.
    sensitive: bool,
}

impl PreparedRequest {
    #[must_use]
    pub fn new(method: Method, url: Url) -> Self {
        Self {
            method,
            url,
            query: Vec::new(),
            headers: Vec::new(),
            body: None,
            secret_headers: Vec::new(),
            sensitive: false,
        }
    }

    /// Mark the body as secret.
    #[must_use]
    pub(crate) fn sensitive(self) -> Self {
        Self {
            sensitive: true,
            ..self
        }
    }

    #[must_use]
    pub fn get(url: Url) -> Self {
        Self::new(Method::GET, url)
    }

    #[must_use]
    pub fn with_query(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let query = self
            .query
            .into_iter()
            .chain(std::iter::once((name.into(), value.into())))
            .collect();
        Self { query, ..self }
    }

    #[must_use]
    pub fn with_header(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let headers = self
            .headers
            .into_iter()
            .chain(std::iter::once((name.into(), value.into())))
            .collect();
        Self { headers, ..self }
    }

    #[must_use]
    pub fn with_json_body(self, body: &Value) -> Self {
        Self {
            body: Some(body.to_string().into_bytes()),
            ..self
        }
    }

    /// The same request with another body.
    #[must_use]
    pub fn with_body(self, body: Option<Vec<u8>>) -> Self {
        Self { body, ..self }
    }

    /// The same request at another URL, whose own query replaces `query`
    /// (a next-page link carries the whole query).
    #[must_use]
    pub fn at_url(self, url: Url) -> Self {
        Self {
            url,
            query: Vec::new(),
            ..self
        }
    }

    /// The URL as sent: `url` with `query` appended.
    #[must_use]
    pub fn full_url(&self) -> Url {
        if self.query.is_empty() {
            return self.url.clone();
        }
        let mut url = self.url.clone();
        url.query_pairs_mut().extend_pairs(self.query.iter());
        url
    }

    /// The same request with query parameter `name` set to `value` alone:
    /// any earlier value, in `url` or in `query`, is dropped.
    #[must_use]
    pub fn replacing_query(&self, name: &str, value: &str) -> Self {
        let kept: Vec<(String, String)> = self
            .url
            .query_pairs()
            .filter(|(k, _)| k != name)
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut url = self.url.clone();
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept.iter());
        }
        let query = self
            .query
            .iter()
            .filter(|(k, _)| k != name)
            .cloned()
            .chain(std::iter::once((name.to_string(), value.to_string())))
            .collect();
        Self {
            url,
            query,
            ..self.clone()
        }
    }

    /// The host (and port, when not the scheme's default) the request goes
    /// to.
    #[must_use]
    pub fn host(&self) -> Option<String> {
        host_of(&self.url)
    }

    /// Whether credentials have been attached.
    #[must_use]
    pub fn has_credentials(&self) -> bool {
        !self.secret_headers.is_empty()
    }

    /// Attach a credential header. Only [`crate::auth`] and the token
    /// request call this, after checking the host.
    pub(crate) fn set_secret_header(&mut self, name: &str, value: String) {
        self.secret_headers
            .retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.secret_headers.push((name.to_string(), value));
    }

    /// The credential values this request carries, and for `Scheme value`
    /// headers the value alone, so an error message can blank them out if a
    /// server echoes them back.
    fn secret_values(&self) -> Vec<String> {
        self.secret_headers
            .iter()
            .flat_map(|(_, v)| {
                let bare = v.split_once(' ').map(|(_, rest)| rest.trim().to_string());
                std::iter::once(v.clone()).chain(bare)
            })
            .filter(|v| v.len() >= 4)
            .collect()
    }

    /// The request without any credentials (for caching keys, recording,
    /// following a link elsewhere).
    #[must_use]
    pub fn without_credentials(&self) -> Self {
        Self {
            secret_headers: Vec::new(),
            ..self.clone()
        }
    }

    /// `METHOD url` for messages. Credentials never live in the URL.
    fn describe(&self) -> String {
        format!("{} {}", self.method, self.full_url())
    }
}

impl fmt::Debug for PreparedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(n, v)| {
                let sensitive = SENSITIVE_HEADERS.iter().any(|s| n.eq_ignore_ascii_case(s));
                (
                    n.as_str(),
                    if sensitive { "[redacted]" } else { v.as_str() },
                )
            })
            .chain(
                self.secret_headers
                    .iter()
                    .map(|(n, _)| (n.as_str(), "[redacted]")),
            )
            .collect();
        f.debug_struct("PreparedRequest")
            .field("method", &self.method)
            .field("url", &self.full_url().as_str())
            .field("headers", &headers)
            .field(
                "body",
                &self.body.as_ref().map(|b| {
                    if self.sensitive {
                        "[redacted]".to_string()
                    } else {
                        String::from_utf8_lossy(b).into_owned()
                    }
                }),
            )
            .finish()
    }
}

/// A response, read whole.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    /// The body as JSON.
    ///
    /// # Errors
    /// [`Error::Json`] when it isn't.
    pub fn json(&self) -> Result<Value> {
        Ok(serde_json::from_slice(&self.body)?)
    }

    /// A header's value, if present and text.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        header_str(&self.headers, name)
    }

    /// Every value of a header that may repeat (`Link`).
    #[must_use]
    pub fn header_all(&self, name: &str) -> Vec<&str> {
        self.headers
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect()
    }

    #[must_use]
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// A `304` answer to `If-None-Match`: the cached copy is still good.
    #[must_use]
    pub fn is_not_modified(&self) -> bool {
        self.status == 304
    }
}

/// The host (and port, when not the scheme's default) of a URL.
#[must_use]
pub fn host_of(url: &Url) -> Option<String> {
    url.host_str().map(|h| match url.port() {
        Some(port) => format!("{h}:{port}"),
        None => h.to_string(),
    })
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
}

/// The time source and sleeper. Real code uses [`SystemClock`]; tests pass a
/// clock whose `sleep` only moves its own time forward.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// When to give up on a server that keeps saying "later".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Tries per request, the first one included.
    pub max_attempts: u32,
    /// The most a single request may spend waiting across its retries. A
    /// server asking for longer (GitHub's hourly reset) fails the request
    /// straight away instead of hanging the import.
    pub max_total_wait: Duration,
    /// First backoff when the server gives no hint; doubles each retry.
    pub base_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            max_total_wait: Duration::from_secs(10 * 60),
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    fn backoff(&self, attempt: u32) -> Duration {
        let factor = 1u32
            .checked_shl(attempt.saturating_sub(1))
            .unwrap_or(u32::MAX);
        self.base_backoff
            .checked_mul(factor)
            .map_or(self.max_backoff, |d| d.min(self.max_backoff))
    }
}

/// Spaces requests evenly to stay under `--rate`, and holds everything back
/// when a server said its quota is spent until a reset time.
#[derive(Default)]
struct Pacer {
    interval: Option<Duration>,
    next_slot: Mutex<Option<DateTime<Utc>>>,
}

impl Pacer {
    fn new(rate: Option<Rate>) -> Self {
        Self {
            interval: rate
                .filter(|r| r.requests > 0)
                .map(|r| Duration::from_secs(u64::from(r.per_seconds)) / r.requests),
            next_slot: Mutex::new(None),
        }
    }

    /// Claim the next slot; returns how long to wait for it. Claiming under
    /// the lock keeps concurrent callers from sharing a slot.
    fn claim(&self, now: DateTime<Utc>) -> Duration {
        let mut next = self
            .next_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let slot = next.map_or(now, |n| n.max(now));
        *next = self
            .interval
            .and_then(|i| TimeDelta::from_std(i).ok())
            .map(|i| slot + i)
            .or(*next);
        (slot - now).to_std().unwrap_or(Duration::ZERO)
    }

    fn hold_until(&self, until: DateTime<Utc>) {
        let mut next = self
            .next_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *next = Some(next.map_or(until, |n| n.max(until)));
    }
}

/// The client every call goes through.
pub struct Client {
    inner: reqwest::Client,
    pacer: Pacer,
    retry: RetryPolicy,
    clock: Arc<dyn Clock>,
    login: Option<Arc<Login>>,
    progress: Option<ProgressSink>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("interval", &self.pacer.interval)
            .field("retry", &self.retry)
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

/// The client every [`Client`] wraps, before its trust roots are chosen.
fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(120))
        // Same-host redirects only: a custom-header credential would
        // otherwise follow the request to wherever a server points it.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let same_origin = attempt.previous().first().is_some_and(|first| {
                first.host_str() == attempt.url().host_str()
                    && first.port_or_known_default() == attempt.url().port_or_known_default()
                    && first.scheme() == attempt.url().scheme()
            });
            if same_origin && attempt.previous().len() < 10 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
}

/// Build the client `builder` describes, trusting the OS certificate store,
/// else Mozilla's bundled roots. reqwest 0.13 fails to build where no OS
/// store loads (a minimal Linux install, the nix build sandbox), as
/// ledgeline-shell's `http_client` notes. `builder` is called again for the
/// fallback, since `build` spends a `ClientBuilder`.
pub(crate) fn build_client(
    builder: impl Fn() -> reqwest::ClientBuilder,
) -> std::result::Result<reqwest::Client, reqwest::Error> {
    builder()
        .build()
        .or_else(|_| builder().tls_certs_only(bundled_roots()).build())
}

/// Mozilla's root set, as compiled into `webpki-root-certs`.
fn bundled_roots() -> Vec<reqwest::Certificate> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der).ok())
        .collect()
}

impl Client {
    /// A client paced to `rate` (`None`: unpaced).
    ///
    /// # Errors
    /// [`Error::Http`] when the TLS stack can't be set up.
    pub fn new(rate: Option<Rate>) -> Result<Self> {
        let inner = build_client(builder)
            .map_err(|e| Error::Http(format!("could not start the HTTP client: {e}")))?;
        Ok(Self {
            inner,
            pacer: Pacer::new(rate),
            retry: RetryPolicy::default(),
            clock: Arc::new(SystemClock),
            login: None,
            progress: None,
        })
    }

    /// Report waits (rate limits of a second or more, and every retry) to
    /// `sink`.
    #[must_use]
    pub fn with_progress(self, sink: ProgressSink) -> Self {
        Self {
            progress: Some(sink),
            ..self
        }
    }

    /// Sleep `duration`, telling the progress sink when it's worth telling.
    async fn wait(&self, duration: Duration, reason: WaitReason) {
        if let Some(sink) = &self.progress
            && (reason == WaitReason::Retry || duration >= MIN_REPORTED_WAIT)
        {
            sink.emit(Progress::Waiting { duration, reason });
        }
        self.clock.sleep(duration).await;
    }

    #[must_use]
    pub fn with_retry(self, retry: RetryPolicy) -> Self {
        Self { retry, ..self }
    }

    #[must_use]
    pub fn with_clock(self, clock: Arc<dyn Clock>) -> Self {
        Self { clock, ..self }
    }

    /// Credentials for every request this client sends. Requests to any
    /// other host fail rather than go out without them or with them.
    #[must_use]
    pub fn with_profile(self, profile: Profile) -> Self {
        self.with_login(Arc::new(Login::new(profile)))
    }

    /// As [`Client::with_profile`], sharing a login (and the access token
    /// it holds) with other clients.
    #[must_use]
    pub fn with_login(self, login: Arc<Login>) -> Self {
        Self {
            login: Some(login),
            ..self
        }
    }

    /// The client's clock's time.
    pub(crate) fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// Send, retrying as needed, and fail unless the final status is 2xx or
    /// 304.
    ///
    /// # Errors
    /// [`Error::Auth`] when the profile can't be applied to this host;
    /// [`Error::LoginRefused`] for a 401 or a 403; [`Error::Http`] for
    /// transport failures, exhausted retries (a rate limit's 403 included)
    /// and other statuses (with the status and the start of the body).
    pub async fn send(&self, req: PreparedRequest) -> Result<Response> {
        let described = req.describe();
        let (response, secrets) = self.send_logged_in(req).await?;
        if response.is_success() || response.is_not_modified() {
            Ok(response)
        } else {
            Err(final_error(&described, &response, &secrets))
        }
    }

    /// Like [`Client::send`] but any final status is returned, so a caller
    /// can treat, say, a 404 detail as "no detail". Retryable statuses that
    /// never cleared are still an error. A 401 to a request that carried a
    /// replaceable token (an OAuth access token, or a token command's
    /// output) is retried once with a new token; a second 401 is final.
    ///
    /// # Errors
    /// As [`Client::send`], minus the status check.
    pub async fn send_raw(&self, req: PreparedRequest) -> Result<Response> {
        self.send_logged_in(req).await.map(|(response, _)| response)
    }

    /// [`Client::send_raw`], plus the credential values the final request
    /// carried, for [`status_error`] to blank out.
    async fn send_logged_in(&self, req: PreparedRequest) -> Result<(Response, Vec<String>)> {
        let Some(login) = &self.login else {
            return self.exchange(req).await.map(|r| (r, Vec::new()));
        };
        let (authed, used) = self.authorize(login, req.clone()).await?;
        let secrets = authed.secret_values();
        let response = self.exchange(authed).await?;
        match used {
            Some(token) if response.status == 401 => {
                login.forget(&token).await;
                let (authed, retried) = self.authorize(login, req).await?;
                let secrets = [secrets, authed.secret_values()].concat();
                let response = self.exchange(authed).await?;
                // Refused too: not retried, but not kept for later either.
                if let Some(token) = retried.filter(|_| response.status == 401) {
                    login.forget(&token).await;
                }
                Ok((response, secrets))
            }
            _ => Ok((response, secrets)),
        }
    }

    async fn authorize(
        &self,
        login: &Login,
        mut req: PreparedRequest,
    ) -> Result<(PreparedRequest, Option<Secret>)> {
        let used = login.apply(self, &mut req).await?;
        Ok((req, used))
    }

    /// Send `req` as it is, with pacing and retries but no login.
    pub(crate) async fn exchange(&self, req: PreparedRequest) -> Result<Response> {
        let described = req.describe();
        let headers = req
            .headers
            .iter()
            .map(|(n, v)| header_pair(n, v, false))
            .chain(
                req.secret_headers
                    .iter()
                    .map(|(n, v)| header_pair(n, v, true)),
            )
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|name| Error::Http(format!("{described}: invalid header {name:?}")))?;
        let mut waited = Duration::ZERO;
        let mut attempt = 1;
        loop {
            let pace = self.pacer.claim(self.clock.now());
            if !pace.is_zero() {
                self.wait(pace, WaitReason::RateLimit).await;
            }
            let outcome = self.once(&req, &headers).await;
            let now = self.clock.now();
            if let Ok(response) = &outcome {
                self.note_quota(response, now);
            }
            let wait = match &outcome {
                Ok(response) => retry_wait(response, now, attempt, &self.retry),
                Err(e) if is_transient(e) => Some(self.retry.backoff(attempt)),
                Err(_) => None,
            };
            let Some(wait) = wait else {
                return outcome
                    .map_err(|e| Error::Http(format!("{described}: {}", transport_message(&e))));
            };
            let give_up = if attempt >= self.retry.max_attempts {
                Some(format!(" (gave up after {attempt} attempts)"))
            } else if waited + wait > self.retry.max_total_wait {
                Some(format!(
                    " (the server asks to wait {}s, more than the {}s allowed)",
                    wait.as_secs(),
                    self.retry.max_total_wait.saturating_sub(waited).as_secs()
                ))
            } else {
                None
            };
            if let Some(note) = give_up {
                return Err(match outcome {
                    Ok(response) if req.sensitive => {
                        Error::Http(format!("{described} returned {}{note}", response.status))
                    }
                    Ok(response) => {
                        status_error(&described, &response, &note, &req.secret_values())
                    }
                    Err(e) => Error::Http(format!("{described}: {}{note}", transport_message(&e))),
                });
            }
            self.wait(wait, WaitReason::Retry).await;
            waited += wait;
            attempt += 1;
        }
    }

    async fn once(
        &self,
        req: &PreparedRequest,
        headers: &[(HeaderName, HeaderValue)],
    ) -> std::result::Result<Response, reqwest::Error> {
        let builder = headers.iter().fold(
            self.inner.request(req.method.clone(), req.full_url()),
            |b, (name, value)| b.header(name, value),
        );
        let has_type = req
            .headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("content-type"));
        let builder = match &req.body {
            Some(body) if has_type => builder.body(body.clone()),
            Some(body) => builder
                .header(CONTENT_TYPE, "application/json")
                .body(body.clone()),
            None => builder,
        };
        let response = builder.send().await?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response.bytes().await?.to_vec();
        Ok(Response {
            status,
            headers,
            body,
        })
    }

    /// GitHub says `x-ratelimit-remaining: 0` on the last allowed call; wait
    /// for the reset before the next one rather than spend a failed request
    /// finding out. Resets further away than the retry budget are left to
    /// fail normally.
    fn note_quota(&self, response: &Response, now: DateTime<Utc>) {
        if response.is_success()
            && let Some(wait) = quota_reset(&response.headers, now)
            && wait <= self.retry.max_total_wait
            && let Ok(delta) = TimeDelta::from_std(wait)
        {
            self.pacer.hold_until(now + delta);
        }
    }
}

/// A header pair, or the offending name when it can't be sent.
fn header_pair(
    name: &str,
    value: &str,
    secret: bool,
) -> std::result::Result<(HeaderName, HeaderValue), String> {
    let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| name.to_string())?;
    let mut header_value = HeaderValue::from_str(value).map_err(|_| name.to_string())?;
    header_value.set_sensitive(secret);
    Ok((header_name, header_value))
}

fn is_transient(e: &reqwest::Error) -> bool {
    e.is_connect() || e.is_timeout()
}

/// A short cause plus the underlying error; the URL is already in the
/// caller's message.
fn transport_message(e: &reqwest::Error) -> String {
    let base = if e.is_connect() {
        "could not connect"
    } else if e.is_timeout() {
        "timed out"
    } else if e.is_body() || e.is_decode() {
        "the response broke off"
    } else {
        "request failed"
    };
    std::error::Error::source(e).map_or_else(|| base.to_string(), |s| format!("{base}: {s}"))
}

/// How long to wait before retrying `response`, or `None` if it shouldn't be
/// retried.
fn retry_wait(
    response: &Response,
    now: DateTime<Utc>,
    attempt: u32,
    policy: &RetryPolicy,
) -> Option<Duration> {
    let hinted =
        || retry_after(&response.headers, now).or_else(|| quota_reset(&response.headers, now));
    match response.status {
        429 | 502 | 503 | 504 => Some(hinted().unwrap_or_else(|| policy.backoff(attempt))),
        // GitHub's secondary rate limit and spent primary quota are 403s;
        // any other 403 is a real refusal.
        403 => hinted(),
        _ => None,
    }
}

/// `Retry-After`: delay in seconds, or an HTTP date.
fn retry_after(headers: &HeaderMap, now: DateTime<Utc>) -> Option<Duration> {
    let value = header_str(headers, "retry-after")?;
    value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            DateTime::parse_from_rfc2822(value).ok().map(|at| {
                (at.with_timezone(&Utc) - now)
                    .to_std()
                    .unwrap_or(Duration::ZERO)
            })
        })
}

/// GitHub: `x-ratelimit-remaining: 0` with `x-ratelimit-reset` in epoch
/// seconds. One extra second covers clock skew.
fn quota_reset(headers: &HeaderMap, now: DateTime<Utc>) -> Option<Duration> {
    (header_str(headers, "x-ratelimit-remaining")? == "0")
        .then(|| {
            header_str(headers, "x-ratelimit-reset")?
                .parse::<i64>()
                .ok()
        })
        .flatten()
        .and_then(|reset| DateTime::from_timestamp(reset, 0))
        .map(|at| (at - now).to_std().unwrap_or(Duration::ZERO) + Duration::from_secs(1))
}

/// [`status_error`] for a status that isn't retried: a 401 or 403 here is
/// the server refusing the login (a rate limit's 403 is retried, so it ends
/// as an exhausted retry instead).
fn final_error(described: &str, response: &Response, secrets: &[String]) -> Error {
    match status_error(described, response, "", secrets) {
        Error::Http(text) if matches!(response.status, 401 | 403) => Error::LoginRefused(text),
        error => error,
    }
}

/// The status and the start of the body, with any of `secrets` the server
/// echoed back blanked out.
fn status_error(described: &str, response: &Response, note: &str, secrets: &[String]) -> Error {
    let text = secrets.iter().fold(
        String::from_utf8_lossy(&response.body).into_owned(),
        |text, secret| text.replace(secret.as_str(), "[redacted]"),
    );
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let body: String = flat.chars().take(ERROR_BODY_CHARS).collect();
    let ellipsis = if flat.chars().count() > ERROR_BODY_CHARS {
        "…"
    } else {
        ""
    };
    Error::Http(format!(
        "{described} returned {}{note}: {body}{ellipsis}",
        response.status
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fallback is all there is where the OS store won't load (the nix
    /// sandbox CI tests in), so it has to build without that store.
    #[test]
    fn the_bundled_roots_build_a_client_on_their_own() {
        let roots = bundled_roots();
        assert!(roots.len() > 100, "Mozilla's set, not a stub");
        builder()
            .tls_certs_only(roots)
            .build()
            .expect("a client from the bundled roots alone");
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(n, v)| (HeaderName::from_static(n), HeaderValue::from_static(v)))
            .collect()
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .expect("time")
            .with_timezone(&Utc)
    }

    #[test]
    fn retry_after_seconds_and_dates() {
        let now = at("2015-10-21T07:27:00Z");
        assert_eq!(
            retry_after(&headers(&[("retry-after", "7")]), now),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            retry_after(
                &headers(&[("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]),
                now
            ),
            Some(Duration::from_secs(60))
        );
        assert_eq!(retry_after(&headers(&[("retry-after", "soon")]), now), None);
    }

    #[test]
    fn quota_reset_needs_zero_remaining() {
        let now = at("2026-01-01T00:00:00Z");
        let reset = (now.timestamp() + 30).to_string();
        let leaked: &'static str = Box::leak(reset.into_boxed_str());
        assert_eq!(
            quota_reset(
                &headers(&[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", leaked)
                ]),
                now
            ),
            Some(Duration::from_secs(31))
        );
        assert_eq!(
            quota_reset(
                &headers(&[
                    ("x-ratelimit-remaining", "3"),
                    ("x-ratelimit-reset", leaked)
                ]),
                now
            ),
            None
        );
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let p = RetryPolicy::default();
        assert_eq!(p.backoff(1), Duration::from_secs(1));
        assert_eq!(p.backoff(3), Duration::from_secs(4));
        assert_eq!(p.backoff(40), Duration::from_secs(60));
    }

    #[test]
    fn plain_403_is_final() {
        let r = Response {
            status: 403,
            headers: HeaderMap::new(),
            body: Vec::new(),
        };
        assert_eq!(retry_wait(&r, Utc::now(), 1, &RetryPolicy::default()), None);
    }

    #[test]
    fn pacer_spaces_requests() {
        let pacer = Pacer::new(Some(Rate {
            requests: 30,
            per_seconds: 60,
        }));
        let now = at("2026-01-01T00:00:00Z");
        assert_eq!(pacer.claim(now), Duration::ZERO);
        assert_eq!(pacer.claim(now), Duration::from_secs(2));
        assert_eq!(pacer.claim(now), Duration::from_secs(4));
        let unpaced = Pacer::new(None);
        assert_eq!(unpaced.claim(now), Duration::ZERO);
        unpaced.hold_until(now + TimeDelta::seconds(5));
        assert_eq!(unpaced.claim(now), Duration::from_secs(5));
        assert_eq!(unpaced.claim(now), Duration::from_secs(5));
    }

    #[test]
    fn query_replacement_and_redaction() {
        let url = Url::parse("https://api.example.test/x?a=1&page=2").expect("url");
        let req = PreparedRequest::get(url)
            .with_query("page", "3")
            .with_header("X-Api-Key", "hunter2");
        let next = req.replacing_query("page", "4");
        assert_eq!(
            next.full_url().as_str(),
            "https://api.example.test/x?a=1&page=4"
        );
        let mut authed = next;
        authed.set_secret_header("Authorization", "Bearer s3cret".to_string());
        let shown = format!("{authed:?}");
        assert!(
            !shown.contains("s3cret") && !shown.contains("hunter2"),
            "{shown}"
        );
    }
}
