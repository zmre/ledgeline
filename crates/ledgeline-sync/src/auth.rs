//! Credentials, as named profiles.
//!
//! A recipe only names a profile (`--auth=github`). The profile itself (its
//! kind, its secret and **the host it may be sent to**) lives in the OS
//! keychain under service `ledgeline.fetcher`, account = profile name, value
//! = JSON. Binding the host in the keychain rather than the recipe is the
//! point: a hostile args file can name your profile but can't send its
//! secret anywhere else.
//!
//! The keychain can't list items, so an index item (account
//! [`INDEX_ACCOUNT`]) keeps the profile names.
//!
//! A client-credentials profile's access token is kept in the same store,
//! as its own item beside the profile's (account [`token_account`]), so
//! later runs reuse it until shortly before it expires. It is bound to the
//! profile it was bought with: replacing or removing the profile deletes
//! it, and a token stored for different credentials is ignored.
//!
//! For CI and tests, `LEDGELINE_FETCHER_TOKEN_<NAME>` supplies a bearer
//! token for profile `<NAME>` (upper-cased, anything not alphanumeric as
//! `_`). It is only used with `LEDGELINE_FETCHER_HOST_<NAME>` set too, for
//! the same reason.
//!
//! Stores, as in the server's sync secrets: [`KeyringStore`] (the
//! `keychain` feature), [`MemoryStore`] for tests, [`UnavailableStore`]
//! otherwise. There is no plaintext fallback.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

use crate::config::ProfileName;
use crate::error::{Error, Result};
use crate::http::{Client, PreparedRequest};
use crate::oauth::{AccessToken, ClientCredentials};

/// The keychain service every profile is stored under.
pub const SERVICE: &str = "ledgeline.fetcher";

/// The account holding the list of profile names. Profile names can't start
/// with `.`, so it can't collide with one.
pub const INDEX_ACCOUNT: &str = ".profiles";

const ENV_TOKEN: &str = "LEDGELINE_FETCHER_TOKEN_";
const ENV_HOST: &str = "LEDGELINE_FETCHER_HOST_";

const NO_SECURE_STORAGE: &str = "no secure storage available on this computer, so \
     ledgeline-fetcher can't keep credentials. On Linux, start a Secret Service such as \
     GNOME Keyring or KWallet; in CI, use LEDGELINE_FETCHER_TOKEN_<PROFILE> with \
     LEDGELINE_FETCHER_HOST_<PROFILE>.";

/// A secret string: `Debug` and `Display` never show it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value, for the one place that sends it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// How a profile authenticates. A browser sign-in will be a further
/// variant; `non_exhaustive` keeps matches on it ready for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Credential {
    /// `Authorization: Bearer <token>`.
    Bearer { token: Secret },
    /// A custom header (`X-Api-Key: …`).
    Header { name: String, value: Secret },
    /// `Authorization: Basic base64(user:password)`.
    Basic { username: String, password: Secret },
    /// Run this program (no shell) and use its trimmed stdout as a bearer
    /// token, once per process: `["gh", "auth", "token"]`. A 401 runs it
    /// again and retries the request once. Only ever set from profile
    /// storage, never from a recipe, since it runs a command.
    Command { argv: Vec<String> },
    /// OAuth 2.0 client credentials: the id and secret buy an access token,
    /// sent as `Authorization: Bearer`. See [`crate::oauth`].
    ClientCredentials(ClientCredentials),
}

/// A credential's kind, as `auth add --kind` and `auth list` name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CredentialKind {
    Bearer,
    Header,
    Basic,
    Command,
    ClientCredentials,
}

impl CredentialKind {
    /// `bearer`, `header`, `basic`, `command` or `client-credentials`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialKind::Bearer => "bearer",
            CredentialKind::Header => "header",
            CredentialKind::Basic => "basic",
            CredentialKind::Command => "command",
            CredentialKind::ClientCredentials => "client-credentials",
        }
    }
}

impl fmt::Display for CredentialKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Credential {
    #[must_use]
    pub fn kind(&self) -> CredentialKind {
        match self {
            Credential::Bearer { .. } => CredentialKind::Bearer,
            Credential::Header { .. } => CredentialKind::Header,
            Credential::Basic { .. } => CredentialKind::Basic,
            Credential::Command { .. } => CredentialKind::Command,
            Credential::ClientCredentials(_) => CredentialKind::ClientCredentials,
        }
    }

    /// A command profile from one line (`gh auth token`), split on
    /// whitespace; it is run without a shell.
    #[must_use]
    pub fn command(line: &str) -> Self {
        Credential::Command {
            argv: line.split_whitespace().map(str::to_string).collect(),
        }
    }
}

/// A stored credential and the host it is bound to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// `api.github.com`, or `host:port` for a non-default port. Credentials
    /// are sent to exactly this host, and only over https (plain http is
    /// allowed for loopback addresses, which never leave the machine).
    pub host: String,
    #[serde(flatten)]
    pub credential: Credential,
}

impl Profile {
    #[must_use]
    pub fn new(host: impl Into<String>, credential: Credential) -> Self {
        Self {
            host: host.into().to_ascii_lowercase(),
            credential,
        }
    }

    /// Whether the profile can be used at all: a plain host (`host` or
    /// `host:port`), no empty secret or name, a valid header name, a
    /// command to run, and for client credentials a token URL on an allowed
    /// host, over https. [`Profiles::add`] checks this; a host app can call
    /// it first to point at the field that's wrong.
    ///
    /// # Errors
    /// [`Error::Auth`] saying what is wrong, never with the secret.
    pub fn validate(&self) -> Result<()> {
        let bad = |what: &str| Err(Error::Auth(what.to_string()));
        let host = &self.host;
        if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "/?#@".contains(c)) {
            return Err(Error::Auth(format!(
                "the host {host:?} isn't a plain host name (like api.example.com or \
                 localhost:8080)"
            )));
        }
        let blank = |s: &Secret| s.expose().trim().is_empty();
        match &self.credential {
            Credential::Bearer { token } if blank(token) => bad("the token is empty"),
            Credential::Header { name, .. }
                if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() =>
            {
                bad("the header name isn't a valid HTTP header name")
            }
            Credential::Header { value, .. } if blank(value) => bad("the header value is empty"),
            Credential::Basic { username, .. } if username.trim().is_empty() => {
                bad("the user name is empty")
            }
            Credential::Basic { password, .. } if blank(password) => bad("the password is empty"),
            Credential::Command { argv } if argv.first().is_none_or(|p| p.trim().is_empty()) => {
                bad("the token command is empty")
            }
            Credential::ClientCredentials(c) if blank(&c.client_secret) => {
                bad("the client secret is empty")
            }
            Credential::ClientCredentials(c) => c.checked_token_url(host).map(|_| ()),
            _ => Ok(()),
        }
    }

    /// Whether this profile may be sent with `req`.
    ///
    /// # Errors
    /// [`Error::Auth`] naming both hosts when it may not.
    pub fn check_host(&self, req: &PreparedRequest) -> Result<()> {
        let url = req.full_url();
        let target = req.host().unwrap_or_default().to_ascii_lowercase();
        let bound = self.host.to_ascii_lowercase();
        if target != bound {
            return Err(Error::Auth(format!(
                "refusing to send credentials for host {bound} to {}",
                if target.is_empty() {
                    "a URL without a host"
                } else {
                    &target
                }
            )));
        }
        if url.scheme() != "https" && !is_loopback(&url) {
            return Err(Error::Auth(format!(
                "refusing to send credentials for {bound} over {}; use https",
                url.scheme()
            )));
        }
        Ok(())
    }
}

/// Whether a URL's host never leaves the machine.
pub(crate) fn is_loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Add `profile`'s credential to `req`, after checking the host. A command
/// profile runs its command the first time it's needed in this process.
/// Client credentials need a token from the network, so they go through a
/// [`Login`] instead.
///
/// # Errors
/// [`Error::Auth`] on a host mismatch, a failing command, or a
/// client-credentials profile.
pub async fn apply(profile: &Profile, req: &mut PreparedRequest) -> Result<()> {
    profile.check_host(req)?;
    let (name, value) = match &profile.credential {
        Credential::Bearer { token } => (
            "Authorization".to_string(),
            format!("Bearer {}", token.expose()),
        ),
        Credential::Header { name, value } => (name.clone(), value.expose().to_string()),
        Credential::Basic { username, password } => (
            "Authorization".to_string(),
            format!(
                "Basic {}",
                base64(format!("{username}:{}", password.expose()).as_bytes())
            ),
        ),
        Credential::Command { argv } => (
            "Authorization".to_string(),
            format!("Bearer {}", command_token(argv).await?.expose()),
        ),
        Credential::ClientCredentials(_) => {
            return Err(Error::Auth(
                "a client-credentials profile needs a token first; send through an \
                 http::Client with this profile"
                    .to_string(),
            ));
        }
    };
    req.set_secret_header(&name, value);
    Ok(())
}

/// A profile in use: the profile, and for client credentials the access
/// token it bought, shared by every client of one run (and, through the
/// secret store, by later runs).
pub struct Login {
    profile: Profile,
    token: tokio::sync::Mutex<TokenSlot>,
    /// Where the access token is kept between runs, if anywhere.
    stored: Option<StoredSlot>,
    /// Token-store trouble that didn't stop the run.
    warnings: Mutex<Vec<String>>,
}

/// What [`Login::check`] could confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoginCheck {
    /// Client credentials: the token endpoint gave an access token (or a
    /// stored one is still fresh).
    TokenReady,
    /// The token command ran and printed a token.
    CommandRan,
    /// A stored secret, which only a real request can check.
    Stored,
}

/// The access token in memory, and whether the store was read yet.
#[derive(Default)]
struct TokenSlot {
    current: Option<AccessToken>,
    store_read: bool,
}

/// A profile's access-token item in a secret store.
struct StoredSlot {
    store: Arc<dyn SecretStore>,
    account: String,
    /// [`fingerprint`] of the profile the token is bought with.
    profile: String,
}

/// An access token as kept in the secret store.
#[derive(Serialize, Deserialize)]
struct StoredToken {
    access_token: Secret,
    /// Unix seconds after which it isn't used (the margin already taken);
    /// absent: until a 401.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    use_until: Option<i64>,
    /// [`fingerprint`] of the profile it was bought with.
    profile: String,
}

/// A digest of the whole profile, secret included, so a token bought with
/// other credentials (or for another host) never matches. Only ever stored
/// in the secret store, next to the profile itself.
fn fingerprint(profile: &Profile) -> String {
    let json = serde_json::to_string(profile).unwrap_or_default();
    crate::cache::hex(&Sha256::digest(json.as_bytes()))
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("profile", &self.profile)
            .field("stored", &self.stored.as_ref().map(|s| &s.account))
            .finish_non_exhaustive()
    }
}

impl Login {
    /// A login whose access token (if any) is kept in memory only.
    #[must_use]
    pub fn new(profile: Profile) -> Self {
        Self {
            profile,
            token: tokio::sync::Mutex::new(TokenSlot::default()),
            stored: None,
            warnings: Mutex::new(Vec::new()),
        }
    }

    /// A login that keeps a client-credentials access token in `store`
    /// under [`token_account`] for `name`, and reuses one kept there.
    #[must_use]
    pub fn with_token_store(
        profile: Profile,
        name: &ProfileName,
        store: Arc<dyn SecretStore>,
    ) -> Self {
        let stored =
            matches!(profile.credential, Credential::ClientCredentials(_)).then(|| StoredSlot {
                store,
                account: token_account(name),
                profile: fingerprint(&profile),
            });
        Self {
            stored,
            ..Self::new(profile)
        }
    }

    #[must_use]
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Token-store trouble so far (the run went on without it).
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn warn(&self, what: &str, e: &Error) {
        self.warnings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{what} the access token in the keychain: {e}"));
    }

    /// The stored token, if it was bought with this profile. Not checked
    /// for freshness here.
    async fn load_stored(&self) -> Option<AccessToken> {
        let slot = self.stored.as_ref()?;
        let account = slot.account.clone();
        let raw = match blocking(&slot.store, move |s| s.get(&account)).await {
            Ok(raw) => raw?,
            Err(e) => {
                self.warn("could not read", &e);
                return None;
            }
        };
        // A damaged item is just a miss; the next token replaces it.
        let stored: StoredToken = serde_json::from_str(&raw).ok()?;
        (stored.profile == slot.profile).then(|| AccessToken {
            token: stored.access_token,
            stale_at: stored
                .use_until
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0)),
        })
    }

    async fn save(&self, token: &AccessToken) {
        let Some(slot) = &self.stored else { return };
        let item = StoredToken {
            access_token: token.token.clone(),
            use_until: token.stale_at.map(|t| t.timestamp()),
            profile: slot.profile.clone(),
        };
        let Ok(json) = serde_json::to_string(&item) else {
            return;
        };
        let account = slot.account.clone();
        if let Err(e) = blocking(&slot.store, move |s| s.set(&account, &json)).await {
            self.warn("could not keep", &e);
        }
    }

    /// Delete the stored token if it is `used`.
    async fn drop_stored(&self, used: &Secret) {
        let Some(slot) = &self.stored else { return };
        let is_used = self.load_stored().await.is_some_and(|t| t.token == *used);
        if is_used {
            let account = slot.account.clone();
            if let Err(e) = blocking(&slot.store, move |s| s.delete(&account)).await {
                self.warn("could not delete", &e);
            }
        }
    }

    /// Add the credential to `req`, fetching an access token through
    /// `client` when there's no fresh one. Returns the token used when it
    /// can be replaced (an OAuth access token, or a command's output), so a
    /// 401 can [`Login::forget`] it and retry once.
    ///
    /// # Errors
    /// As [`apply`], plus a failed token request.
    pub(crate) async fn apply(
        &self,
        client: &Client,
        req: &mut PreparedRequest,
    ) -> Result<Option<Secret>> {
        let token = match &self.profile.credential {
            Credential::ClientCredentials(creds) => {
                self.profile.check_host(req)?;
                self.access_token(client, creds).await?
            }
            Credential::Command { argv } => {
                self.profile.check_host(req)?;
                command_token(argv).await?
            }
            _ => return apply(&self.profile, req).await.map(|()| None),
        };
        req.set_secret_header("Authorization", format!("Bearer {}", token.expose()));
        Ok(Some(token))
    }

    /// Whether the login can get what it sends, without calling the API:
    /// client credentials fetch (or reuse) an access token, a command runs.
    /// A static secret has nothing to check short of a real request.
    ///
    /// # Errors
    /// The failed token request or command, as a run would report it.
    pub async fn check(&self, client: &Client) -> Result<LoginCheck> {
        match &self.profile.credential {
            Credential::ClientCredentials(creds) => self
                .access_token(client, creds)
                .await
                .map(|_| LoginCheck::TokenReady),
            Credential::Command { argv } => {
                command_token(argv).await.map(|_| LoginCheck::CommandRan)
            }
            _ => Ok(LoginCheck::Stored),
        }
    }

    /// A fresh access token: the one in memory, else the stored one, else a
    /// new one from the token endpoint (which is then stored).
    async fn access_token(&self, client: &Client, creds: &ClientCredentials) -> Result<Secret> {
        // Held across the fetch, so concurrent requests wait for one token
        // rather than each asking for their own.
        let mut slot = self.token.lock().await;
        if !slot.store_read {
            slot.store_read = true;
            if slot.current.is_none() {
                slot.current = self.load_stored().await;
            }
        }
        let token = match slot.current.as_ref() {
            Some(t) if t.is_fresh(client.now()) => t.token.clone(),
            _ => {
                let fresh = creds.fetch(client, &self.profile.host).await?;
                self.save(&fresh).await;
                let token = fresh.token.clone();
                slot.current = Some(fresh);
                token
            }
        };
        Ok(token)
    }

    /// Drop `used` if it is still the current token, so the next request
    /// fetches another (or runs the command again).
    pub(crate) async fn forget(&self, used: &Secret) {
        if let Credential::Command { argv } = &self.profile.credential {
            forget_command_token(argv, used);
            return;
        }
        let mut slot = self.token.lock().await;
        if slot.current.as_ref().is_some_and(|t| t.token == *used) {
            slot.current = None;
            self.drop_stored(used).await;
        }
    }
}

type TokenCell = Arc<OnceCell<Secret>>;

/// Tokens from commands, kept for the life of the process so a long fetch
/// runs `gh auth token` once, not once per request. A 401 drops one
/// ([`forget_command_token`]) so the command runs again.
static COMMAND_TOKENS: LazyLock<Mutex<HashMap<Vec<String>, TokenCell>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn command_token(argv: &[String]) -> Result<Secret> {
    let cell = Arc::clone(
        COMMAND_TOKENS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(argv.to_vec())
            .or_default(),
    );
    cell.get_or_try_init(|| run_token_command(argv, TOKEN_COMMAND_TIMEOUT))
        .await
        .cloned()
}

/// Drop the command's token if it is still `used`. Requests already holding
/// the old cell keep it; their own 401 finds a newer one here.
fn forget_command_token(argv: &[String], used: &Secret) {
    let mut tokens = COMMAND_TOKENS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if tokens
        .get(argv)
        .is_some_and(|cell| cell.get() == Some(used))
    {
        tokens.remove(argv);
    }
}

/// How long a profile's token command may take: enough to unlock a password
/// manager by hand, but not forever, since a sync waits for it.
const TOKEN_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

async fn run_token_command(argv: &[String], limit: std::time::Duration) -> Result<Secret> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| Error::Auth("the profile's token command is empty".to_string()))?;
    // Other profiles' environment tokens stay out of the child's
    // environment.
    let others: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k.starts_with(ENV_TOKEN))
        .collect();
    let mut command = others
        .iter()
        .fold(tokio::process::Command::new(program), |mut c, k| {
            c.env_remove(k);
            c
        });
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let run = async {
        let child = command.spawn()?;
        let _ours = child.id().map(ledgeline_core::own_programs::Running::new);
        child.wait_with_output().await
    };
    let output = tokio::time::timeout(limit, run)
        .await
        .map_err(|_| {
            Error::Auth(format!(
                "{program} didn't answer within {} seconds; it may be waiting to be unlocked",
                limit.as_secs()
            ))
        })?
        .map_err(|e| Error::Auth(format!("could not run {program}: {e}")))?;
    if !output.status.success() {
        // stderr is the tool's own complaint ("not logged in"); it doesn't
        // carry the token, which only goes to stdout.
        let stderr: String = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(300)
            .collect();
        return Err(Error::Auth(format!(
            "{program} failed ({}): {stderr}",
            output.status
        )));
    }
    let token = String::from_utf8(output.stdout)
        .map_err(|_| Error::Auth(format!("{program} printed something that isn't text")))?
        .trim()
        .to_string();
    if token.is_empty() {
        Err(Error::Auth(format!("{program} printed no token")))
    } else {
        Ok(Secret(token))
    }
}

/// Standard base64 with padding, for Basic auth (one call; not worth a
/// dependency).
pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes
        .chunks(3)
        .flat_map(|chunk| {
            let b = [
                chunk[0],
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            (0..4).map(move |i| {
                if i > chunk.len() {
                    '='
                } else {
                    char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize])
                }
            })
        })
        .collect()
}

/// Profile names: `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`. They become keychain
/// accounts, environment variable suffixes and cache folder names.
///
/// # Errors
/// [`Error::Auth`] when the name doesn't fit.
pub fn validate_name(name: &ProfileName) -> Result<()> {
    let n = &name.0;
    let ok = (1..=64).contains(&n.len())
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if ok {
        Ok(())
    } else {
        Err(Error::Auth(format!(
            "invalid profile name {n:?}: use letters, digits, '.', '_' and '-', starting with a \
             letter or digit"
        )))
    }
}

/// The secret-store account holding a profile's OAuth access token:
/// `.token.NAME`. It starts with `.`, so no profile can be named that.
#[must_use]
pub fn token_account(name: &ProfileName) -> String {
    format!(".token.{}", name.0)
}

/// The environment variable suffix for a profile: `my-gh` → `MY_GH`.
#[must_use]
pub fn env_suffix(name: &ProfileName) -> String {
    name.0
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Stores

/// Why the store could not answer. Never carries a secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// No secure store on this machine.
    #[error("{0}")]
    Unavailable(String),
    /// The store is there but refused or failed.
    #[error("{0}")]
    Failed(String),
}

impl From<SecretError> for Error {
    fn from(e: SecretError) -> Self {
        Error::Auth(e.to_string())
    }
}

/// One secret per account under [`SERVICE`].
///
/// Blocking: keychain calls may wait on an unlock prompt. [`Profiles`] runs
/// them on the blocking pool.
pub trait SecretStore: Send + Sync {
    /// # Errors
    /// [`SecretError::Unavailable`] when there's no store at all.
    fn check(&self) -> std::result::Result<(), SecretError>;
    /// # Errors
    /// [`SecretError`] when the store could not be read.
    fn get(&self, account: &str) -> std::result::Result<Option<String>, SecretError>;
    /// # Errors
    /// [`SecretError`] when the store refused.
    fn set(&self, account: &str, secret: &str) -> std::result::Result<(), SecretError>;
    /// Removing something absent is fine.
    ///
    /// # Errors
    /// [`SecretError`] when the store refused.
    fn delete(&self, account: &str) -> std::result::Result<(), SecretError>;
}

/// Secrets in memory, for tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}

impl MemoryStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The raw stored value (tests check the JSON shape).
    #[must_use]
    pub fn raw(&self, account: &str) -> Option<String> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .cloned()
    }
}

impl SecretStore for MemoryStore {
    fn check(&self) -> std::result::Result<(), SecretError> {
        Ok(())
    }

    fn get(&self, account: &str) -> std::result::Result<Option<String>, SecretError> {
        Ok(self.raw(account))
    }

    fn set(&self, account: &str, secret: &str) -> std::result::Result<(), SecretError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.to_string(), secret.to_string());
        Ok(())
    }

    fn delete(&self, account: &str) -> std::result::Result<(), SecretError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(account);
        Ok(())
    }
}

/// A build without a keychain: nothing can be stored.
#[derive(Default)]
pub struct UnavailableStore;

impl SecretStore for UnavailableStore {
    fn check(&self) -> std::result::Result<(), SecretError> {
        Err(SecretError::Unavailable(NO_SECURE_STORAGE.to_string()))
    }

    fn get(&self, _account: &str) -> std::result::Result<Option<String>, SecretError> {
        Ok(None)
    }

    fn set(&self, _account: &str, _secret: &str) -> std::result::Result<(), SecretError> {
        self.check()
    }

    fn delete(&self, _account: &str) -> std::result::Result<(), SecretError> {
        Ok(())
    }
}

/// The OS keychain via `keyring-core` (macOS: a generic password in the
/// login keychain, which doesn't sync through iCloud).
#[cfg(feature = "keychain")]
#[derive(Default)]
pub struct KeyringStore {
    /// Opened on first use; dropped after a platform failure so a Secret
    /// Service started later is picked up.
    store: Mutex<Option<Arc<keyring_core::CredentialStore>>>,
}

#[cfg(feature = "keychain")]
impl KeyringStore {
    /// A keychain over a given store (tests hand in `keyring_core::mock`).
    #[must_use]
    pub fn with_store(store: Arc<keyring_core::CredentialStore>) -> Self {
        Self {
            store: Mutex::new(Some(store)),
        }
    }

    fn store(&self) -> std::result::Result<Arc<keyring_core::CredentialStore>, SecretError> {
        let mut slot = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = slot.as_ref() {
            return Ok(Arc::clone(store));
        }
        let store = open_native_store().map_err(keyring_error)?;
        *slot = Some(Arc::clone(&store));
        Ok(store)
    }

    fn run<T>(
        &self,
        account: &str,
        op: impl FnOnce(&keyring_core::Entry) -> keyring_core::Result<T>,
    ) -> std::result::Result<keyring_core::Result<T>, SecretError> {
        let entry = keyring_core::Entry::new_in_store(&self.store()?, SERVICE, account)
            .map_err(keyring_error)?;
        let result = op(&entry);
        if let Err(error) = &result
            && is_unavailable(error)
        {
            *self.store.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        Ok(result)
    }
}

#[cfg(feature = "keychain")]
fn open_native_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    #[cfg(target_os = "macos")]
    {
        Ok(apple_native_keyring_store::keychain::Store::new()?)
    }
    #[cfg(target_os = "linux")]
    {
        Ok(zbus_secret_service_keyring_store::Store::new()?)
    }
    #[cfg(windows)]
    {
        Ok(windows_native_keyring_store::Store::new()?)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        Err(keyring_core::Error::NoDefaultStore)
    }
}

#[cfg(feature = "keychain")]
fn is_unavailable(error: &keyring_core::Error) -> bool {
    matches!(
        error,
        keyring_core::Error::NoStorageAccess(_)
            | keyring_core::Error::PlatformFailure(_)
            | keyring_core::Error::NoDefaultStore
    )
}

#[cfg(feature = "keychain")]
fn keyring_error(error: keyring_core::Error) -> SecretError {
    if is_unavailable(&error) {
        SecretError::Unavailable(NO_SECURE_STORAGE.to_string())
    } else {
        SecretError::Failed(format!("the keychain refused: {error}"))
    }
}

#[cfg(feature = "keychain")]
impl SecretStore for KeyringStore {
    fn check(&self) -> std::result::Result<(), SecretError> {
        match self.run(INDEX_ACCOUNT, keyring_core::Entry::get_password)? {
            Ok(_) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn get(&self, account: &str) -> std::result::Result<Option<String>, SecretError> {
        match self.run(account, keyring_core::Entry::get_password)? {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> std::result::Result<(), SecretError> {
        self.run(account, |entry| entry.set_password(secret))?
            .map_err(keyring_error)
    }

    fn delete(&self, account: &str) -> std::result::Result<(), SecretError> {
        match self.run(account, keyring_core::Entry::delete_credential)? {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_error(error)),
        }
    }
}

/// The store this build uses by default.
#[must_use]
pub fn default_store() -> Arc<dyn SecretStore> {
    #[cfg(feature = "keychain")]
    {
        Arc::new(KeyringStore::default())
    }
    #[cfg(not(feature = "keychain"))]
    {
        Arc::new(UnavailableStore)
    }
}

// ---------------------------------------------------------------------------
// Profile management

type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// A profile as `auth list` shows it: no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSummary {
    pub name: ProfileName,
    pub status: ProfileStatus,
}

/// What the store holds for a listed profile name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProfileStatus {
    /// A usable profile: its kind and the host it is bound to.
    Stored { kind: CredentialKind, host: String },
    /// The index lists the name, but its item is gone.
    Missing,
    /// The item is there but can't be read as a profile. Using it fails;
    /// removing it and adding it again fixes it. Nothing of the item's
    /// contents is kept, since it may hold the secret.
    Damaged,
}

/// Profiles over a store, plus the environment override.
#[derive(Clone)]
pub struct Profiles {
    store: Arc<dyn SecretStore>,
    env: EnvLookup,
}

impl fmt::Debug for Profiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profiles").finish_non_exhaustive()
    }
}

impl Profiles {
    /// Profiles in `store`, with the process environment as the override.
    #[must_use]
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            env: Arc::new(|key| std::env::var(key).ok()),
        }
    }

    /// Replace the environment lookup (tests, or a host app that passes its
    /// own settings).
    #[must_use]
    pub fn with_env(self, env: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self {
            env: Arc::new(env),
            ..self
        }
    }

    /// Store (or replace) a profile.
    ///
    /// # Errors
    /// [`Error::Auth`] for a bad name, an unusable profile ([`Profile::validate`])
    /// or a store failure.
    pub async fn add(&self, name: &ProfileName, profile: &Profile) -> Result<()> {
        validate_name(name)?;
        profile.validate()?;
        let json = serde_json::to_string(profile)?;
        let account = name.0.clone();
        self.blocking(move |store| store.set(&account, &json))
            .await?;
        // A token bought with the old credentials is no use now.
        let token = token_account(name);
        self.blocking(move |store| store.delete(&token)).await?;
        let names = self.list().await?;
        if !names.contains(name) {
            let updated: Vec<ProfileName> = names
                .into_iter()
                .chain(std::iter::once(name.clone()))
                .collect();
            self.write_index(updated).await?;
        }
        Ok(())
    }

    /// Profile names in the store, sorted (environment profiles aren't
    /// listed).
    ///
    /// # Errors
    /// [`Error::Auth`] when the store fails; [`Error::Json`] for a damaged
    /// index.
    pub async fn list(&self) -> Result<Vec<ProfileName>> {
        let raw = self.blocking(|store| store.get(INDEX_ACCOUNT)).await?;
        let names: Vec<String> = match raw {
            Some(json) => serde_json::from_str(&json)?,
            None => Vec::new(),
        };
        let mut sorted: Vec<ProfileName> = names.into_iter().map(ProfileName).collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        sorted.dedup();
        Ok(sorted)
    }

    /// Every stored profile's name and [`ProfileStatus`] (kind and host),
    /// never a secret, sorted by name. A missing or damaged item is listed
    /// as such rather than failing the list.
    ///
    /// # Errors
    /// As [`Profiles::list`], or when the store fails to read an item.
    pub async fn summaries(&self) -> Result<Vec<ProfileSummary>> {
        let names = self.list().await?;
        let found = futures::future::try_join_all(names.iter().map(|n| self.get_raw(n))).await?;
        Ok(names
            .into_iter()
            .zip(found)
            .map(|(name, raw)| {
                let status = match raw.as_deref().map(parse_profile) {
                    None => ProfileStatus::Missing,
                    Some(None) => ProfileStatus::Damaged,
                    Some(Some(p)) => ProfileStatus::Stored {
                        kind: p.credential.kind(),
                        host: p.host,
                    },
                };
                ProfileSummary { name, status }
            })
            .collect())
    }

    /// Remove a profile and its stored access token; removing an absent
    /// one is fine.
    ///
    /// # Errors
    /// [`Error::Auth`] when the store fails.
    pub async fn remove(&self, name: &ProfileName) -> Result<()> {
        validate_name(name)?;
        let account = name.0.clone();
        self.blocking(move |store| store.delete(&account)).await?;
        let token = token_account(name);
        self.blocking(move |store| store.delete(&token)).await?;
        let names = self.list().await?;
        if names.contains(name) {
            self.write_index(names.into_iter().filter(|n| n != name).collect())
                .await?;
        }
        Ok(())
    }

    /// The stored profile, ignoring the environment.
    ///
    /// # Errors
    /// [`Error::Auth`] when the store fails or the item is damaged.
    pub async fn get(&self, name: &ProfileName) -> Result<Option<Profile>> {
        self.get_raw(name)
            .await?
            .map(|json| {
                parse_profile(&json).ok_or_else(|| {
                    Error::Auth(format!(
                        "the keychain item for profile {:?} is damaged; remove the profile and \
                         add it again",
                        name.0
                    ))
                })
            })
            .transpose()
    }

    /// The stored item, unparsed.
    async fn get_raw(&self, name: &ProfileName) -> Result<Option<String>> {
        validate_name(name)?;
        let account = name.0.clone();
        self.blocking(move |store| store.get(&account)).await
    }

    /// The profile a recipe's `--auth=NAME` means: the environment override
    /// when set, else the stored profile.
    ///
    /// # Errors
    /// [`Error::Auth`] when there's no such profile, or an environment token
    /// without its host.
    pub async fn resolve(&self, name: &ProfileName) -> Result<Profile> {
        validate_name(name)?;
        if let Some(profile) = self.env_profile(name)? {
            return Ok(profile);
        }
        self.get(name).await?.ok_or_else(|| {
            Error::Auth(format!(
                "no profile named {:?}; add it with `ledgeline-fetcher auth add {}`",
                name.0, name.0
            ))
        })
    }

    /// The login a recipe's `--auth=NAME` uses: [`Profiles::resolve`],
    /// keeping a client-credentials access token in this store between runs.
    ///
    /// # Errors
    /// As [`Profiles::resolve`].
    pub async fn login(&self, name: &ProfileName) -> Result<Login> {
        let profile = self.resolve(name).await?;
        Ok(Login::with_token_store(
            profile,
            name,
            Arc::clone(&self.store),
        ))
    }

    fn env_profile(&self, name: &ProfileName) -> Result<Option<Profile>> {
        let suffix = env_suffix(name);
        let token_var = format!("{ENV_TOKEN}{suffix}");
        let host_var = format!("{ENV_HOST}{suffix}");
        let Some(token) = (self.env)(&token_var).filter(|t| !t.trim().is_empty()) else {
            return Ok(None);
        };
        let host = (self.env)(&host_var)
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .ok_or_else(|| {
                Error::Auth(format!(
                    "{token_var} is set but {host_var} isn't; set it to the host the token \
                     belongs to (e.g. api.github.com) so it is never sent anywhere else"
                ))
            })?;
        Ok(Some(Profile::new(
            host,
            Credential::Bearer {
                token: Secret(token.trim().to_string()),
            },
        )))
    }

    async fn write_index(&self, names: Vec<ProfileName>) -> Result<()> {
        let json = serde_json::to_string(&names.into_iter().map(|n| n.0).collect::<Vec<_>>())?;
        self.blocking(move |store| store.set(INDEX_ACCOUNT, &json))
            .await
    }

    /// Run a store call on the blocking pool.
    async fn blocking<T: Send + 'static>(
        &self,
        op: impl FnOnce(&dyn SecretStore) -> std::result::Result<T, SecretError> + Send + 'static,
    ) -> Result<T> {
        blocking(&self.store, op).await
    }
}

/// A stored item as a profile, or `None` when it is damaged. serde's
/// message can quote part of the item, which holds the secret, so it is
/// dropped here and never reaches an error.
fn parse_profile(json: &str) -> Option<Profile> {
    serde_json::from_str(json).ok()
}

/// Run a store call on the blocking pool: keychain calls may wait on an
/// unlock prompt.
async fn blocking<T: Send + 'static>(
    store: &Arc<dyn SecretStore>,
    op: impl FnOnce(&dyn SecretStore) -> std::result::Result<T, SecretError> + Send + 'static,
) -> Result<T> {
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || op(store.as_ref()))
        .await
        .map_err(|e| Error::Auth(format!("keychain task failed: {e}")))?
        .map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_token_command_that_never_answers_is_given_up_on() {
        let argv = ["sleep".to_string(), "30".to_string()];
        let started = std::time::Instant::now();
        let error = run_token_command(&argv, std::time::Duration::from_millis(50))
            .await
            .expect_err("no token");
        assert!(error.to_string().contains("sleep didn't answer"), "{error}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(b"user:pa55"), "dXNlcjpwYTU1");
    }

    #[test]
    fn names_and_env_suffixes() {
        assert!(validate_name(&ProfileName("github".into())).is_ok());
        assert!(validate_name(&ProfileName("my-gh.work_2".into())).is_ok());
        assert!(validate_name(&ProfileName(".profiles".into())).is_err());
        assert!(validate_name(&ProfileName("..".into())).is_err());
        assert!(validate_name(&ProfileName("a/b".into())).is_err());
        assert!(validate_name(&ProfileName(String::new())).is_err());
        assert_eq!(env_suffix(&ProfileName("my-gh.work".into())), "MY_GH_WORK");
    }

    #[test]
    fn secrets_are_redacted_in_debug() {
        let p = Profile::new(
            "api.example.test",
            Credential::Basic {
                username: "u".into(),
                password: Secret::new("pa55word"),
            },
        );
        assert!(!format!("{p:?}").contains("pa55word"));
    }

    #[cfg(feature = "keychain")]
    #[test]
    fn keyring_store_uses_the_fetcher_service() {
        let raw: Arc<keyring_core::CredentialStore> =
            keyring_core::mock::Store::new().expect("mock store");
        let store = KeyringStore::with_store(Arc::clone(&raw));
        store.set("github", "{}").expect("set");
        let entry =
            keyring_core::Entry::new_in_store(&raw, "ledgeline.fetcher", "github").expect("entry");
        assert_eq!(entry.get_password().expect("get"), "{}");
        store.delete("github").expect("delete");
        assert_eq!(store.get("github"), Ok(None));
    }
}
