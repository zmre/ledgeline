//! OAuth 2.0 client credentials (RFC 6749 §4.4), for APIs such as Ramp and
//! BILL that hand a program a client id and secret instead of a token.
//!
//! - The client id and secret live in the profile, in the keychain, like
//!   every other credential. The access token they buy is kept in the same
//!   store, as its own item (see [`crate::auth::Login`]), and never in a
//!   file.
//! - The token URL is part of the profile, never the recipe. It must be on
//!   the profile's host, or on a `token_host` named when the profile was
//!   added, and over https (plain http only to loopback).
//! - The client authenticates with HTTP Basic by default, as RFC 6749
//!   §2.3.1 asks servers to support, or with `client_id` and
//!   `client_secret` in the form body.
//! - The token request is a form POST by default. Some servers (TriNet)
//!   want a GET instead, with `grant_type` and `scope` in the query and the
//!   client in a Basic header; the secret never goes in a URL.
//! - A token is used until 60 s before its `expires_in` runs out (half its
//!   life when that is shorter), then fetched again. A 401 from the API
//!   drops it and retries the request once with a fresh one.
//! - A refused token request reports only the server's `error` and
//!   `error_description`; neither the request body nor the rest of the
//!   response is ever shown.

use std::fmt;

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use url::form_urlencoded;

use crate::auth::{Secret, base64, is_loopback};
use crate::error::{Error, Result};
use crate::http::{Client, Method, PreparedRequest, Response, host_of};

/// The most of a server's `error_description` an error message shows.
const DESCRIPTION_CHARS: usize = 200;

/// Stop using a token this long before the server says it expires.
const EXPIRY_MARGIN_SECS: i64 = 60;

/// How the client proves who it is to the token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientAuth {
    /// `Authorization: Basic` with the form-encoded id and secret (RFC 6749
    /// §2.3.1).
    #[default]
    Basic,
    /// `client_id` and `client_secret` in the form body.
    Body,
}

/// How the token request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenMethod {
    /// A form POST (RFC 6749 §4.4.2).
    #[default]
    Post,
    /// A GET with `grant_type` and `scope` as query parameters, as TriNet
    /// documents. The client must authenticate with [`ClientAuth::Basic`].
    Get,
}

impl TokenMethod {
    fn is_post(&self) -> bool {
        *self == Self::Post
    }
}

/// A client-credentials login, as stored in a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCredentials {
    pub client_id: String,
    pub client_secret: Secret,
    /// Where tokens come from (`https://api.ramp.com/developer/v1/token`).
    pub token_url: String,
    /// Sent as `scope` when set. Some APIs (Ramp) require it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default)]
    pub client_auth: ClientAuth,
    /// POST (the default) or GET. Left out of the stored JSON when POST, so
    /// profiles saved before it existed keep their stored tokens.
    #[serde(default, skip_serializing_if = "TokenMethod::is_post")]
    pub token_method: TokenMethod,
    /// The token URL's host when it isn't the profile's own, named when the
    /// profile was added. Nothing else may be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_host: Option<String>,
}

impl ClientCredentials {
    /// The token URL, checked: https (or loopback http), and on the
    /// profile's host or the named `token_host`.
    ///
    /// # Errors
    /// [`Error::Auth`] saying what is wrong.
    pub fn checked_token_url(&self, profile_host: &str) -> Result<Url> {
        if self.client_id.trim().is_empty() {
            return Err(Error::Auth("the client id is empty".to_string()));
        }
        let url = Url::parse(&self.token_url)
            .map_err(|e| Error::Auth(format!("the token URL {:?}: {e}", self.token_url)))?;
        let host = host_of(&url)
            .map(|h| h.to_ascii_lowercase())
            .ok_or_else(|| Error::Auth("the token URL has no host".to_string()))?;
        let profile_host = profile_host.to_ascii_lowercase();
        let token_host = self.token_host.as_deref().map(str::to_ascii_lowercase);
        if token_host.as_ref().is_some_and(|t| *t != host) {
            return Err(Error::Auth(format!(
                "the token host {} doesn't match the token URL's host {host}",
                token_host.unwrap_or_default()
            )));
        }
        if host != profile_host && token_host.is_none() {
            return Err(Error::Auth(format!(
                "refusing to send the client secret for {profile_host} to {host}: the token \
                 URL must be on the profile's host, or named with --token-host {host} when the \
                 profile is added"
            )));
        }
        if url.scheme() != "https" && !(url.scheme() == "http" && is_loopback(&url)) {
            return Err(Error::Auth(format!(
                "refusing to send the client secret over {}; the token URL must use https",
                url.scheme()
            )));
        }
        if self.token_method == TokenMethod::Get && self.client_auth == ClientAuth::Body {
            return Err(Error::Auth(
                "a GET token request sends the client in a Basic header; --token-auth body \
                 would put the secret in the URL"
                    .to_string(),
            ));
        }
        Ok(url)
    }

    /// The token request: a form POST, with the client's credentials in a
    /// Basic header or in the form; or a GET with the grant in the query and
    /// the client in a Basic header.
    fn token_request(&self, mut url: Url) -> PreparedRequest {
        let grant = [
            Some(("grant_type", "client_credentials")),
            self.scope.as_deref().map(|s| ("scope", s)),
        ];
        let mut req = match self.token_method {
            TokenMethod::Get => {
                url.query_pairs_mut()
                    .extend_pairs(grant.into_iter().flatten());
                PreparedRequest::new(Method::GET, url)
                    .with_header("Accept", "application/json")
                    .sensitive()
            }
            TokenMethod::Post => self.form_request(url),
        };
        if self.client_auth == ClientAuth::Basic {
            let encode =
                |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
            let pair = format!(
                "{}:{}",
                encode(&self.client_id),
                encode(self.client_secret.expose())
            );
            req.set_secret_header(
                "Authorization",
                format!("Basic {}", base64(pair.as_bytes())),
            );
        }
        req
    }

    /// The form POST, without the Basic header.
    fn form_request(&self, url: Url) -> PreparedRequest {
        let form = [
            Some(("grant_type", "client_credentials")),
            self.scope.as_deref().map(|s| ("scope", s)),
        ]
        .into_iter()
        .flatten()
        .chain(match self.client_auth {
            ClientAuth::Basic => Vec::new(),
            ClientAuth::Body => vec![
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.expose()),
            ],
        })
        .fold(
            form_urlencoded::Serializer::new(String::new()),
            |mut s, (k, v)| {
                s.append_pair(k, v);
                s
            },
        )
        .finish();
        PreparedRequest::new(Method::POST, url)
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("Accept", "application/json")
            .with_body(Some(form.into_bytes()))
            .sensitive()
    }

    /// Ask the token endpoint for an access token, through `client` (its
    /// pacing and retries, without its login).
    ///
    /// # Errors
    /// [`Error::LoginRefused`] for a refused login; [`Error::Auth`] for an
    /// unusable answer; [`Error::Http`] for transport failures.
    pub(crate) async fn fetch(&self, client: &Client, profile_host: &str) -> Result<AccessToken> {
        let url = self.checked_token_url(profile_host)?;
        let host = host_of(&url).unwrap_or_default();
        let response = client.exchange(self.token_request(url)).await?;
        if !response.is_success() {
            return Err(self.refused(&host, &response));
        }
        let unusable = |why: &str| Error::Auth(format!("the token response from {host} {why}"));
        let body: Value =
            serde_json::from_slice(&response.body).map_err(|_| unusable("isn't JSON"))?;
        let token = body
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| unusable("has no access_token"))?;
        // Missing, `Bearer` in any case, or Apigee's `BearerToken`.
        match body.get("token_type").and_then(Value::as_str) {
            Some(kind)
                if !kind.eq_ignore_ascii_case("bearer")
                    && !kind.eq_ignore_ascii_case("bearertoken") =>
            {
                return Err(unusable(&format!(
                    "has token_type {:?}; only bearer tokens are supported",
                    kind.chars().take(20).collect::<String>()
                )));
            }
            _ => {}
        }
        let expires_in = body.get("expires_in").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        });
        Ok(AccessToken {
            token: Secret::new(token.trim()),
            stale_at: expires_in.map(|secs| client.now() + usable_for(secs)),
        })
    }

    /// The server's `error` and `error_description`, and nothing else: the
    /// rest of the body could echo the request.
    fn refused(&self, host: &str, response: &Response) -> Error {
        let body: Option<Value> = serde_json::from_slice(&response.body).ok();
        let field = |name: &str| {
            body.as_ref()
                .and_then(|b| b.get(name))
                .and_then(Value::as_str)
                .map(|s| self.scrub(s))
                .filter(|s| !s.is_empty())
        };
        let detail = match (field("error"), field("error_description")) {
            (Some(e), Some(d)) => format!(": {e}: {d}"),
            (Some(e), None) => format!(": {e}"),
            (None, Some(d)) => format!(": {d}"),
            (None, None) => String::new(),
        };
        let text = format!(
            "the token request to {host} was refused ({}){detail}",
            response.status
        );
        // A server fault isn't an answer about the login.
        if matches!(response.status, 400 | 401 | 403) {
            Error::LoginRefused(text)
        } else {
            Error::Auth(text)
        }
    }

    /// One line, short, and without the secret even if the server put it
    /// there.
    fn scrub(&self, text: &str) -> String {
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let secret = self.client_secret.expose();
        let clean = if secret.is_empty() {
            flat
        } else {
            flat.replace(secret, "[redacted]")
        };
        clean.chars().take(DESCRIPTION_CHARS).collect()
    }
}

/// How long a token that lasts `secs` may be used: 60 s less, or half its
/// life when that is shorter.
fn usable_for(secs: i64) -> TimeDelta {
    let secs = secs.max(0);
    TimeDelta::seconds(secs - EXPIRY_MARGIN_SECS.min(secs / 2))
}

/// An access token and when to stop using it (`None`: until a 401).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AccessToken {
    pub(crate) token: Secret,
    pub(crate) stale_at: Option<DateTime<Utc>>,
}

impl AccessToken {
    pub(crate) fn is_fresh(&self, now: DateTime<Utc>) -> bool {
        self.stale_at.is_none_or(|at| now < at)
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessToken")
            .field("token", &self.token)
            .field("stale_at", &self.stale_at)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds(token_url: &str, token_host: Option<&str>) -> ClientCredentials {
        ClientCredentials {
            client_id: "id".into(),
            client_secret: Secret::new("s3cret"),
            token_url: token_url.into(),
            scope: None,
            client_auth: ClientAuth::Basic,
            token_method: TokenMethod::Post,
            token_host: token_host.map(str::to_string),
        }
    }

    #[test]
    fn token_urls_are_checked() {
        let ok = creds("https://API.example.test/oauth/token", None);
        assert!(ok.checked_token_url("api.example.test").is_ok());
        let local = creds("http://127.0.0.1:9000/token", None);
        assert!(local.checked_token_url("127.0.0.1:9000").is_ok());
        let plain = creds("http://api.example.test/token", None);
        assert!(plain.checked_token_url("api.example.test").is_err());
        let elsewhere = creds("https://auth.example.test/token", None);
        let err = elsewhere
            .checked_token_url("api.example.test")
            .expect_err("other host");
        assert!(
            err.to_string().contains("--token-host auth.example.test"),
            "{err}"
        );
        let named = creds("https://auth.example.test/token", Some("auth.example.test"));
        assert!(named.checked_token_url("api.example.test").is_ok());
        let mismatched = creds("https://evil.test/token", Some("auth.example.test"));
        assert!(mismatched.checked_token_url("api.example.test").is_err());
        let port = creds("https://api.example.test:8443/token", None);
        assert!(port.checked_token_url("api.example.test").is_err());
        assert!(creds("not a url", None).checked_token_url("x").is_err());
    }

    #[test]
    fn expiry_keeps_a_margin() {
        assert_eq!(usable_for(864_000), TimeDelta::seconds(863_940));
        assert_eq!(usable_for(3600), TimeDelta::seconds(3540));
        assert_eq!(usable_for(60), TimeDelta::seconds(30));
        assert_eq!(usable_for(0), TimeDelta::zero());
        assert_eq!(usable_for(-5), TimeDelta::zero());
    }

    #[test]
    fn requests_and_debug_hide_the_secret() {
        let c = ClientCredentials {
            client_auth: ClientAuth::Body,
            scope: Some("transactions:read".into()),
            ..creds("https://api.example.test/token", None)
        };
        let req = c.token_request(Url::parse(&c.token_url).expect("url"));
        let body = String::from_utf8(req.body.clone().expect("body")).expect("utf8");
        assert_eq!(
            body,
            "grant_type=client_credentials&scope=transactions%3Aread&client_id=id&client_secret=s3cret"
        );
        assert!(!format!("{req:?}").contains("s3cret"));
        assert!(!format!("{c:?}").contains("s3cret"));
        let basic = creds("https://api.example.test/token", None);
        let req = basic.token_request(Url::parse(&basic.token_url).expect("url"));
        assert!(req.has_credentials());
        assert!(!format!("{req:?}").contains(&base64(b"id:s3cret")));
        let token = AccessToken {
            token: Secret::new("tok-123"),
            stale_at: None,
        };
        assert!(!format!("{token:?}").contains("tok-123"));
    }

    #[test]
    fn get_puts_the_grant_in_the_query_and_never_the_secret() {
        let c = ClientCredentials {
            token_method: TokenMethod::Get,
            scope: Some("payroll read".into()),
            ..creds("https://api.example.test/oauth/accesstoken?x=1", None)
        };
        let url = c.checked_token_url("api.example.test").expect("url");
        let req = c.token_request(url);
        assert_eq!(req.method, Method::GET);
        assert_eq!(
            req.url.as_str(),
            "https://api.example.test/oauth/accesstoken?x=1&grant_type=client_credentials&scope=payroll+read"
        );
        assert!(req.body.is_none());
        assert!(req.has_credentials());
        let body = ClientCredentials {
            client_auth: ClientAuth::Body,
            ..c
        };
        assert!(body.checked_token_url("api.example.test").is_err());
    }

    #[test]
    fn post_is_left_out_of_the_stored_json() {
        let post = creds("https://api.example.test/token", None);
        let json = serde_json::to_string(&post).expect("json");
        assert!(!json.contains("token_method"), "{json}");
        let back: ClientCredentials = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.token_method, TokenMethod::Post);
        let get = ClientCredentials {
            token_method: TokenMethod::Get,
            ..post
        };
        let json = serde_json::to_string(&get).expect("json");
        assert!(json.contains(r#""token_method":"get""#), "{json}");
    }
}
