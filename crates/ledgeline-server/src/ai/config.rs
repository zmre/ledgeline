//! Assistant provider profiles (plan 49 §4.1, decision A2): where a model is,
//! which wire protocol it speaks, and how much of the books it may see.
//!
//! # Where they live
//!
//! In the global `ui-prefs.toml`, under `[ai]` — machine-wide, never in a
//! books folder, so a ledger shared through git or iCloud never carries
//! someone's endpoint:
//!
//! ```toml
//! [ai]
//! default = "local"
//!
//! [ai.profiles.local]
//! name = "Qwen on this Mac"
//! kind = "openai-compatible"
//! url = "http://127.0.0.1:8080/v1"
//! model = "qwen3-30b"
//! access = "propose"
//! max_tool_rounds = 10   # optional, 0–50; 0 = no tools at all
//! ```
//!
//! A ledger's own `ledgeline.toml` may say only two things under `[ai]`:
//! `profile = "<id>"` (use this profile for these books) and
//! `enabled = false` (never offer the assistant for these books). It is
//! untrusted (it travels with the books), so it can never name an endpoint,
//! a model or an access tier.
//!
//! # Local or hosted
//!
//! [`Network`] is derived from the URL, never guessed silently: loopback,
//! private and link-local addresses and the names private networks use
//! (`localhost`, `*.local`, `*.lan`, `*.home.arpa`, `*.internal`, `*.ts.net`)
//! are local; every other host is hosted unless the profile says
//! `network = "local"` (the user's own server under a public name). A hosted
//! profile must use `https`, and starts at [`Tier::Help`].
//!
//! # API keys
//!
//! Never in the file. They live in the OS keychain through bank sync's
//! [`SecretStore`](crate::sync::SecretStore), item `ai-<profile id>`.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use reqwest::Url;
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, value};

/// The `ui-prefs.toml` and `ledgeline.toml` table.
pub(crate) const AI_TABLE: &str = "ai";
const PROFILES: &str = "profiles";

/// The most profiles kept. A person has a handful.
const MAX_PROFILES: usize = 16;
const MAX_NAME_BYTES: usize = 80;
const MAX_MODEL_BYTES: usize = 200;
const MAX_URL_BYTES: usize = 500;

/// Tool rounds per user message when a profile doesn't say. A good answer
/// takes two or three.
pub(crate) const DEFAULT_TOOL_ROUNDS: u32 = 10;
/// The most tool rounds a profile may allow.
pub(crate) const MAX_TOOL_ROUNDS: u32 = 50;

/// A profile id: `[a-z0-9-]{1,32}`, starting with a letter or digit. It names
/// a TOML table and a keychain item, so it is kept boring.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub(crate) struct ProfileId(String);

impl ProfileId {
    pub(crate) fn parse(text: &str) -> Result<Self, ConfigError> {
        let ok = (1..=32).contains(&text.len())
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !text.starts_with('-');
        if ok {
            Ok(Self(text.to_string()))
        } else {
            Err(ConfigError(format!(
                "profile id \"{}\" must be 1–32 lowercase letters, digits or dashes",
                text.chars().take(40).collect::<String>()
            )))
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The keychain item this profile's API key is kept under.
    pub(crate) fn secret_item(&self) -> String {
        format!("ai-{}", self.0)
    }
}

/// Which wire protocol a profile speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ProviderKind {
    /// Any OpenAI Chat Completions server: llama.cpp `llama-server`, LM
    /// Studio, vLLM, Ollama's `/v1`. The default and recommended kind.
    OpenaiCompatible,
    /// Ollama's native API.
    Ollama,
    Openai,
    Anthropic,
    Gemini,
    Openrouter,
}

impl ProviderKind {
    const ALL: [Self; 6] = [
        Self::OpenaiCompatible,
        Self::Ollama,
        Self::Openai,
        Self::Anthropic,
        Self::Gemini,
        Self::Openrouter,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::OpenaiCompatible => "openai-compatible",
            Self::Ollama => "ollama",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Openrouter => "openrouter",
        }
    }

    fn parse(text: &str) -> Result<Self, ConfigError> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or_else(|| {
                ConfigError(format!(
                    "kind must be one of {}",
                    Self::ALL.map(Self::as_str).join(", ")
                ))
            })
    }

    /// The fixed endpoint of a hosted service, `None` for the kinds that need
    /// a URL. A hosted kind's URL can't be changed: a profile that says
    /// "anthropic" talks to Anthropic.
    pub(crate) fn fixed_url(self) -> Option<&'static str> {
        match self {
            Self::OpenaiCompatible | Self::Ollama => None,
            Self::Openai => Some("https://api.openai.com/v1/"),
            Self::Anthropic => Some("https://api.anthropic.com/v1/"),
            Self::Gemini => Some("https://generativelanguage.googleapis.com/v1beta/"),
            Self::Openrouter => Some("https://openrouter.ai/api/v1/"),
        }
    }

    /// Whether a request to this kind needs an API key.
    pub(crate) fn needs_key(self) -> bool {
        self.fixed_url().is_some()
    }
}

/// How much of the books a profile's model may see (§4.2). Ordered: each
/// tier includes the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tier {
    /// Docs, the question, attachments the user adds. No journal tools.
    Help,
    /// Plus the journal read tools.
    Read,
    /// Plus proposals (each still needs approval).
    Propose,
}

impl Tier {
    fn parse(text: &str) -> Result<Self, ConfigError> {
        match text {
            "help" => Ok(Self::Help),
            "read" => Ok(Self::Read),
            "propose" => Ok(Self::Propose),
            _ => Err(ConfigError(
                "access must be \"help\", \"read\" or \"propose\"".to_string(),
            )),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Help => "help",
            Self::Read => "read",
            Self::Propose => "propose",
        }
    }
}

/// Where a profile's server is, as far as privacy goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Network {
    /// This machine or the user's own network.
    Local,
    /// A third-party service: messages leave this machine.
    Hosted,
}

/// A profile as the file and the wire hold it, before checking.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProfileInput {
    pub(crate) name: String,
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) url: Option<String>,
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) access: Option<String>,
    /// `"local"` to mark a server under a public name as the user's own.
    #[serde(default)]
    pub(crate) network: Option<String>,
    /// Tool rounds per user message, `0..=50`; absent means
    /// [`DEFAULT_TOOL_ROUNDS`]. `0` offers no tools at all. Signed so a
    /// negative number gets the same sentence as a too-large one.
    #[serde(default)]
    pub(crate) max_tool_rounds: Option<i64>,
}

/// A checked profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Profile {
    pub(crate) id: ProfileId,
    pub(crate) name: String,
    pub(crate) kind: ProviderKind,
    /// The base URL requests go to, ending in `/`.
    pub(crate) url: Url,
    pub(crate) model: String,
    pub(crate) access: Tier,
    pub(crate) network: Network,
    /// The user marked a public host name as their own (`network = "local"`).
    pub(crate) marked_local: bool,
    /// Tool rounds per user message (`0..=50`); `0` means no tools.
    pub(crate) max_tool_rounds: u32,
}

/// A config problem, for the user. Never carries a key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct ConfigError(pub(crate) String);

fn text_field(field: &str, text: &str, max: usize) -> Result<String, ConfigError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ConfigError(format!("{field} is required")));
    }
    if text.len() > max || text.chars().any(char::is_control) {
        return Err(ConfigError(format!(
            "{field} must be at most {max} bytes with no control characters"
        )));
    }
    Ok(text.to_string())
}

/// Classify `url`'s host. `marked_local` is honored for host NAMES only: an
/// address is what it is.
pub(crate) fn classify(url: &Url, marked_local: bool) -> Network {
    let Some(host) = url.host_str() else {
        return Network::Hosted;
    };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return network_of_ip(ip);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    let private_name = name == "localhost"
        || [
            ".localhost",
            ".local",
            ".lan",
            ".home.arpa",
            ".internal",
            ".ts.net",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix));
    if private_name || marked_local {
        Network::Local
    } else {
        Network::Hosted
    }
}

fn network_of_ip(ip: IpAddr) -> Network {
    let local = match ip {
        IpAddr::V4(ip) => is_local_v4(ip),
        IpAddr::V6(ip) => {
            ip.is_loopback()
                // fc00::/7 unique local, fe80::/10 link-local.
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
                || ip.to_ipv4_mapped().is_some_and(is_local_v4)
                || ip == Ipv6Addr::UNSPECIFIED
        }
    };
    if local {
        Network::Local
    } else {
        Network::Hosted
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    // 100.64.0.0/10 is carrier-grade NAT, which Tailscale addresses live in.
    let cgnat = ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64;
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || cgnat || ip.is_unspecified()
}

/// Whether `url` points at the machine the engine runs on: `localhost` (or
/// a `*.localhost` name), a loopback address, or the unspecified address.
/// Narrower than [`Network::Local`], which also takes in the user's LAN.
pub(crate) fn is_loopback(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match bare.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|ip| ip.is_loopback() || ip.is_unspecified())
        }
        Err(_) => {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
    }
}

/// Why a loopback profile is skipped, or refused, on a device where nothing
/// serves a model on loopback (the iOS app).
pub(crate) const LOOPBACK_ON_DEVICE: &str = "points at this device itself (localhost), where no \
     model server runs; use the address of a computer on your network instead";

/// Where a profile's requests go, checked: the parts of a profile that
/// [`Profile::check`] and an unsaved-profile discovery validate alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub(crate) kind: ProviderKind,
    /// The base URL requests go to, ending in `/`.
    pub(crate) url: Url,
    pub(crate) network: Network,
    pub(crate) marked_local: bool,
}

impl Endpoint {
    /// Check a kind, URL and `network` marking exactly as saving a profile
    /// would: a hosted kind keeps its own URL, credentials, queries and odd
    /// schemes are refused, and anything not local must be `https`.
    ///
    /// # Errors
    /// [`ConfigError`] naming the first bad field.
    pub(crate) fn check(
        kind: &str,
        url: Option<&str>,
        network: Option<&str>,
    ) -> Result<Self, ConfigError> {
        let kind = ProviderKind::parse(kind.trim())?;
        let url_text = match (kind.fixed_url(), url.map(str::trim)) {
            (Some(fixed), None | Some("")) => fixed.to_string(),
            (Some(fixed), Some(given))
                if given.trim_end_matches('/') == fixed.trim_end_matches('/') =>
            {
                fixed.to_string()
            }
            (Some(_), Some(_)) => {
                return Err(ConfigError(format!(
                    "a {} profile always uses the service's own URL; leave url empty",
                    kind.as_str()
                )));
            }
            (None, None | Some("")) => {
                return Err(ConfigError(
                    "url is required, for example http://127.0.0.1:8080/v1".to_string(),
                ));
            }
            (None, Some(given)) => given.to_string(),
        };
        if url_text.len() > MAX_URL_BYTES {
            return Err(ConfigError("url is too long".to_string()));
        }
        let mut url =
            Url::parse(&url_text).map_err(|_| ConfigError("url is not a valid URL".to_string()))?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err(ConfigError("url must be an http or https URL".to_string()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(ConfigError(
                "url must not carry a user name or password; set an API key instead".to_string(),
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(ConfigError(
                "url must not have a query or fragment".to_string(),
            ));
        }
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        let marked_local = match network.map(str::trim) {
            None | Some("" | "auto") => false,
            Some("local") => true,
            Some(_) => {
                return Err(ConfigError(
                    "network must be \"local\" or left out".to_string(),
                ));
            }
        };
        let marked_local = marked_local && kind.fixed_url().is_none();
        let network = classify(&url, marked_local);
        if network == Network::Hosted && url.scheme() != "https" {
            return Err(ConfigError(
                "a server that is not on this machine or your network must use https".to_string(),
            ));
        }
        Ok(Self {
            kind,
            url,
            network,
            marked_local,
        })
    }
}

/// `max_tool_rounds`, checked: absent is the default, else `0..=50`.
fn tool_rounds(given: Option<i64>) -> Result<u32, ConfigError> {
    match given {
        None => Ok(DEFAULT_TOOL_ROUNDS),
        Some(n) => u32::try_from(n)
            .ok()
            .filter(|n| *n <= MAX_TOOL_ROUNDS)
            .ok_or_else(|| {
                ConfigError(format!(
                    "max tool rounds must be a whole number from 0 to {MAX_TOOL_ROUNDS}"
                ))
            }),
    }
}

impl Profile {
    /// Check `input` as profile `id`.
    ///
    /// # Errors
    /// [`ConfigError`] naming the first bad field.
    pub(crate) fn check(id: ProfileId, input: &ProfileInput) -> Result<Self, ConfigError> {
        let name = text_field("name", &input.name, MAX_NAME_BYTES)?;
        // The kind first, so a bad kind is named before anything else.
        ProviderKind::parse(input.kind.trim())?;
        let model = text_field("model", &input.model, MAX_MODEL_BYTES)?;
        let Endpoint {
            kind,
            url,
            network,
            marked_local,
        } = Endpoint::check(&input.kind, input.url.as_deref(), input.network.as_deref())?;
        let max_tool_rounds = tool_rounds(input.max_tool_rounds)?;
        let access = match input.access.as_deref().map(str::trim) {
            None | Some("") => match network {
                Network::Local => Tier::Propose,
                Network::Hosted => Tier::Help,
            },
            Some(text) => Tier::parse(text)?,
        };
        Ok(Self {
            id,
            name,
            kind,
            url,
            model,
            access,
            network,
            marked_local,
            max_tool_rounds,
        })
    }

    /// The profile as `ui-prefs.toml` holds it.
    fn to_table(&self) -> Table {
        let mut table = Table::new();
        table.insert("name", value(self.name.as_str()));
        table.insert("kind", value(self.kind.as_str()));
        if self.kind.fixed_url().is_none() {
            table.insert("url", value(self.url.as_str()));
        }
        table.insert("model", value(self.model.as_str()));
        table.insert("access", value(self.access.as_str()));
        if self.marked_local {
            table.insert("network", value("local"));
        }
        if self.max_tool_rounds != DEFAULT_TOOL_ROUNDS {
            table.insert("max_tool_rounds", value(i64::from(self.max_tool_rounds)));
        }
        table
    }
}

/// What `ui-prefs.toml`'s `[ai]` holds, checked. A bad profile is skipped
/// and reported, never half-used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AiConfig {
    pub(crate) profiles: BTreeMap<ProfileId, Profile>,
    /// `[ai] default`, when it names a profile that exists.
    pub(crate) default: Option<ProfileId>,
    /// Problems found while reading, for Settings.
    pub(crate) issues: Vec<String>,
}

impl AiConfig {
    /// Read `[ai]` from a `ui-prefs.toml` document's text.
    pub(crate) fn from_global_text(text: &str) -> Self {
        let Ok(document) = text.parse::<DocumentMut>() else {
            return Self {
                issues: vec!["ui-prefs.toml is not valid TOML".to_string()],
                ..Self::default()
            };
        };
        let Some(ai) = document.get(AI_TABLE) else {
            return Self::default();
        };
        let Some(ai) = ai.as_table_like() else {
            return Self {
                issues: vec!["[ai] in ui-prefs.toml is not a table".to_string()],
                ..Self::default()
            };
        };
        let mut issues = Vec::new();
        let profiles: BTreeMap<ProfileId, Profile> = ai
            .get(PROFILES)
            .and_then(Item::as_table_like)
            .map(|table| {
                table
                    .iter()
                    .take(MAX_PROFILES)
                    .filter_map(|(id, item)| match read_profile(id, item) {
                        Ok(profile) => Some((profile.id.clone(), profile)),
                        Err(error) => {
                            issues.push(format!("[ai.profiles.{id}]: {error}"));
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let default = ai
            .get("default")
            .and_then(Item::as_str)
            .and_then(|id| ProfileId::parse(id).ok())
            .filter(|id| profiles.contains_key(id));
        Self {
            profiles,
            default,
            issues,
        }
    }
}

impl AiConfig {
    /// Drop every profile whose server is on loopback, for an engine that
    /// runs where nothing serves a model there (the iOS app). Each one
    /// dropped is reported in [`Self::issues`]; a default that named one is
    /// cleared. Left with no profile, the assistant is off (A1): only
    /// Settings mentions it.
    #[must_use]
    pub(crate) fn without_loopback(self) -> Self {
        let (kept, dropped): (BTreeMap<_, _>, BTreeMap<_, _>) = self
            .profiles
            .into_iter()
            .partition(|(_, profile)| !is_loopback(&profile.url));
        let default = self.default.filter(|id| kept.contains_key(id));
        let issues = self
            .issues
            .into_iter()
            .chain(
                dropped
                    .keys()
                    .map(|id| format!("[ai.profiles.{}] {LOOPBACK_ON_DEVICE}", id.as_str())),
            )
            .collect();
        Self {
            profiles: kept,
            default,
            issues,
        }
    }
}

fn read_profile(id: &str, item: &Item) -> Result<Profile, ConfigError> {
    let id = ProfileId::parse(id)?;
    let table = item
        .as_table_like()
        .ok_or_else(|| ConfigError("is not a table".to_string()))?;
    let field = |key: &str| table.get(key).and_then(Item::as_str).map(str::to_string);
    // A non-integer gets the same sentence as an out-of-range one.
    let max_tool_rounds = table
        .get("max_tool_rounds")
        .map(|item| item.as_integer().unwrap_or(-1));
    let input = ProfileInput {
        name: field("name").unwrap_or_default(),
        kind: field("kind").unwrap_or_default(),
        url: field("url"),
        model: field("model").unwrap_or_default(),
        access: field("access"),
        network: field("network"),
        max_tool_rounds,
    };
    Profile::check(id, &input)
}

/// What the open ledger's `ledgeline.toml` says under `[ai]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LedgerAi {
    /// `enabled = false`.
    pub(crate) disabled: bool,
    /// `profile = "<id>"`.
    pub(crate) profile: Option<ProfileId>,
}

impl LedgerAi {
    /// Read `[ai]` from a `ledgeline.toml` text. Anything else in the table
    /// is ignored: this file can't name endpoints, models or tiers.
    pub(crate) fn from_ledger_text(text: &str) -> Self {
        let table = text.parse::<DocumentMut>().ok();
        let ai = table
            .as_ref()
            .and_then(|doc| doc.get(AI_TABLE))
            .and_then(Item::as_table_like);
        let Some(ai) = ai else {
            return Self::default();
        };
        Self {
            disabled: ai.get("enabled").and_then(Item::as_bool) == Some(false),
            profile: ai
                .get("profile")
                .and_then(Item::as_str)
                .and_then(|id| ProfileId::parse(id).ok()),
        }
    }
}

/// The profile the open books use, if any: none when the ledger disables the
/// assistant; else the ledger's pick when it exists, the default, or the only
/// profile.
pub(crate) fn active<'a>(config: &'a AiConfig, ledger: &LedgerAi) -> Option<&'a Profile> {
    if ledger.disabled {
        return None;
    }
    ledger
        .profile
        .as_ref()
        .and_then(|id| config.profiles.get(id))
        .or_else(|| {
            config
                .default
                .as_ref()
                .and_then(|id| config.profiles.get(id))
        })
        .or_else(|| {
            config
                .profiles
                .values()
                .next()
                .filter(|_| config.profiles.len() == 1)
        })
}

// ---------------------------------------------------------------------------
// Edits to ui-prefs.toml
// ---------------------------------------------------------------------------

fn ai_table(document: &mut DocumentMut) -> Result<&mut Table, ConfigError> {
    let item = document.as_table_mut().entry(AI_TABLE).or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    item.as_table_mut()
        .ok_or_else(|| ConfigError("[ai] in ui-prefs.toml is not a table".to_string()))
}

fn parse(text: &str) -> Result<DocumentMut, ConfigError> {
    text.parse::<DocumentMut>()
        .map_err(|_| ConfigError("ui-prefs.toml is not valid TOML".to_string()))
}

/// `text` with profile `profile` added or replaced, keeping everything else.
pub(crate) fn upsert_profile(text: &str, profile: &Profile) -> Result<String, ConfigError> {
    let mut document = parse(text)?;
    let ai = ai_table(&mut document)?;
    let profiles = ai
        .entry(PROFILES)
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_mut()
        .ok_or_else(|| ConfigError("[ai.profiles] is not a table".to_string()))?;
    if !profiles.contains_key(profile.id.as_str()) && profiles.len() >= MAX_PROFILES {
        return Err(ConfigError(format!("at most {MAX_PROFILES} profiles")));
    }
    profiles.insert(profile.id.as_str(), Item::Table(profile.to_table()));
    Ok(document.to_string())
}

/// `text` without profile `id` (and without `default` when it named it).
pub(crate) fn remove_profile(text: &str, id: &ProfileId) -> Result<String, ConfigError> {
    let mut document = parse(text)?;
    if let Some(ai) = document.get_mut(AI_TABLE).and_then(Item::as_table_mut) {
        if let Some(profiles) = ai.get_mut(PROFILES).and_then(Item::as_table_mut) {
            profiles.remove(id.as_str());
        }
        if ai.get("default").and_then(Item::as_str) == Some(id.as_str()) {
            ai.remove("default");
        }
    }
    Ok(document.to_string())
}

/// `text` with `[ai] default` set to `id`, or removed.
pub(crate) fn set_default(text: &str, id: Option<&ProfileId>) -> Result<String, ConfigError> {
    let mut document = parse(text)?;
    let ai = ai_table(&mut document)?;
    match id {
        Some(id) => {
            ai.insert("default", value(id.as_str()));
        }
        None => {
            ai.remove("default");
        }
    }
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(kind: &str, url: Option<&str>) -> ProfileInput {
        ProfileInput {
            name: "Test".to_string(),
            kind: kind.to_string(),
            url: url.map(str::to_string),
            model: "m".to_string(),
            access: None,
            network: None,
            max_tool_rounds: None,
        }
    }

    fn id(text: &str) -> ProfileId {
        ProfileId::parse(text).expect("id")
    }

    fn net(url: &str) -> Network {
        classify(&Url::parse(url).expect("url"), false)
    }

    #[test]
    fn ids_are_boring() {
        assert!(ProfileId::parse("local-qwen2").is_ok());
        for bad in ["", "-x", "Local", "a b", "a.b", "../x", &"x".repeat(33)] {
            assert!(ProfileId::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(id("local").secret_item(), "ai-local");
    }

    #[test]
    fn local_addresses_and_names_are_local() {
        for url in [
            "http://127.0.0.1:8080/v1",
            "http://localhost:11434",
            "http://[::1]:8080",
            "http://192.168.1.20:8080",
            "http://10.0.0.5",
            "http://172.16.3.4",
            "http://169.254.1.1",
            "http://100.101.102.103",
            "http://[fd12::1]",
            "http://[fe80::1]",
            "http://gpu.local",
            "http://box.lan",
            "http://box.home.arpa",
            "http://llm.tail1234.ts.net",
        ] {
            assert_eq!(net(url), Network::Local, "{url}");
        }
    }

    #[test]
    fn everything_else_is_hosted() {
        for url in [
            "https://api.openai.com/v1",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "http://100.128.0.1",
            "http://[2001:db8::1]",
            "http://localhost.evil.com",
            "http://local",
        ] {
            assert_eq!(net(url), Network::Hosted, "{url}");
        }
    }

    #[test]
    fn marking_local_applies_to_names_not_addresses() {
        let url = Url::parse("https://llm.example.com").expect("url");
        assert_eq!(classify(&url, true), Network::Local);
        let url = Url::parse("https://8.8.8.8").expect("url");
        assert_eq!(classify(&url, true), Network::Hosted);
    }

    #[test]
    fn local_profiles_default_to_propose_and_hosted_to_help() {
        let local = Profile::check(
            id("a"),
            &input("openai-compatible", Some("http://127.0.0.1:8080/v1")),
        )
        .expect("local");
        assert_eq!(
            (local.network, local.access),
            (Network::Local, Tier::Propose)
        );
        assert_eq!(local.url.as_str(), "http://127.0.0.1:8080/v1/");
        let hosted = Profile::check(id("b"), &input("anthropic", None)).expect("hosted");
        assert_eq!(
            (hosted.network, hosted.access),
            (Network::Hosted, Tier::Help)
        );
        assert_eq!(hosted.url.as_str(), "https://api.anthropic.com/v1/");
    }

    #[test]
    fn hosted_must_use_https() {
        let error = Profile::check(
            id("a"),
            &input("openai-compatible", Some("http://llm.example.com/v1")),
        )
        .expect_err("plain http to a public host");
        assert!(error.0.contains("https"), "{error}");
        assert!(
            Profile::check(
                id("a"),
                &input("openai-compatible", Some("https://llm.example.com/v1"))
            )
            .is_ok()
        );
    }

    #[test]
    fn hosted_kinds_keep_their_own_url() {
        assert!(
            Profile::check(id("a"), &input("openai", Some("https://evil.example/v1"))).is_err()
        );
        assert!(
            Profile::check(id("a"), &input("openai", Some("https://api.openai.com/v1"))).is_ok()
        );
        let mut marked = input("openai", None);
        marked.network = Some("local".to_string());
        let profile = Profile::check(id("a"), &marked).expect("profile");
        assert_eq!(
            profile.network,
            Network::Hosted,
            "can't mark OpenAI as local"
        );
    }

    #[test]
    fn urls_with_credentials_or_odd_schemes_are_refused() {
        for url in [
            "http://u:p@127.0.0.1/v1",
            "file:///etc/passwd",
            "ftp://127.0.0.1",
            "http://127.0.0.1/v1?x=1",
            "not a url",
        ] {
            assert!(
                Profile::check(id("a"), &input("openai-compatible", Some(url))).is_err(),
                "{url}"
            );
        }
        assert!(Profile::check(id("a"), &input("openai-compatible", None)).is_err());
    }

    #[test]
    fn bad_fields_are_named() {
        let mut bad = input("openai-compatible", Some("http://127.0.0.1"));
        bad.kind = "mystery".to_string();
        assert!(
            Profile::check(id("a"), &bad)
                .expect_err("kind")
                .0
                .contains("kind")
        );
        let mut bad = input("openai-compatible", Some("http://127.0.0.1"));
        bad.access = Some("admin".to_string());
        assert!(
            Profile::check(id("a"), &bad)
                .expect_err("access")
                .0
                .contains("access")
        );
        let mut bad = input("openai-compatible", Some("http://127.0.0.1"));
        bad.model = "  ".to_string();
        assert!(
            Profile::check(id("a"), &bad)
                .expect_err("model")
                .0
                .contains("model")
        );
    }

    #[test]
    fn tool_rounds_default_and_range() {
        let local = |rounds: Option<i64>| {
            let mut given = input("openai-compatible", Some("http://127.0.0.1:8080/v1"));
            given.max_tool_rounds = rounds;
            Profile::check(id("a"), &given)
        };
        assert_eq!(
            local(None).expect("default").max_tool_rounds,
            DEFAULT_TOOL_ROUNDS
        );
        assert_eq!(local(Some(0)).expect("none").max_tool_rounds, 0);
        assert_eq!(local(Some(50)).expect("max").max_tool_rounds, 50);
        for bad in [-1, 51, i64::MAX] {
            assert!(
                local(Some(bad))
                    .expect_err("out of range")
                    .0
                    .contains("tool rounds"),
                "{bad}"
            );
        }
        // Round trip through the file; the default isn't written.
        let profile = local(Some(3)).expect("3");
        let text = upsert_profile("", &profile).expect("upsert");
        assert!(text.contains("max_tool_rounds = 3"), "{text}");
        assert_eq!(
            AiConfig::from_global_text(&text).profiles[&id("a")].max_tool_rounds,
            3
        );
        let text = upsert_profile("", &local(None).expect("default")).expect("upsert");
        assert!(!text.contains("max_tool_rounds"), "{text}");
        let text = text.replace("model = \"m\"", "model = \"m\"\nmax_tool_rounds = \"lots\"");
        let config = AiConfig::from_global_text(&text);
        assert!(
            config.profiles.is_empty() && config.issues[0].contains("tool rounds"),
            "{config:?}"
        );
    }

    #[test]
    fn an_endpoint_is_checked_like_a_profile() {
        assert!(
            Endpoint::check("openai-compatible", Some("http://llm.example.com/v1"), None).is_err()
        );
        assert!(
            Endpoint::check(
                "openai-compatible",
                Some("http://llm.example.com/v1"),
                Some("local")
            )
            .is_ok()
        );
        assert!(Endpoint::check("openai", Some("https://evil.example/v1"), None).is_err());
        let found = Endpoint::check("ollama", Some("http://localhost:11434"), None).expect("ok");
        assert_eq!(
            (found.network, found.url.as_str()),
            (Network::Local, "http://localhost:11434/")
        );
    }

    const FILE: &str = r#"# my prefs
theme = "nord"

[ai]
default = "local"

[ai.profiles.local]
name = "Local"
kind = "openai-compatible"
url = "http://127.0.0.1:8080/v1"
model = "qwen"
access = "read"

[ai.profiles.broken]
name = "Broken"
kind = "nope"
model = "x"

[ai.profiles.claude]
name = "Claude"
kind = "anthropic"
model = "claude-sonnet-5-5"
"#;

    #[test]
    fn reads_profiles_and_reports_bad_ones() {
        let config = AiConfig::from_global_text(FILE);
        assert_eq!(config.profiles.len(), 2);
        assert_eq!(config.default, Some(id("local")));
        assert_eq!(config.profiles[&id("local")].access, Tier::Read);
        assert_eq!(config.profiles[&id("claude")].access, Tier::Help);
        assert_eq!(config.issues.len(), 1);
        assert!(config.issues[0].contains("broken"), "{:?}", config.issues);
    }

    #[test]
    fn loopback_is_this_machine_only() {
        let url = |text: &str| Url::parse(text).expect("url");
        for text in [
            "http://localhost:8080/v1",
            "http://LOCALHOST./v1",
            "http://llm.localhost/v1",
            "http://127.0.0.1:8080/v1",
            "http://127.8.9.10/v1",
            "http://0.0.0.0:11434",
            "http://[::1]:11434",
            "http://[::ffff:127.0.0.1]:11434",
        ] {
            assert!(is_loopback(&url(text)), "{text}");
        }
        for text in [
            "http://192.168.1.20:8080/v1",
            "http://mac.local:8080/v1",
            "http://box.tail1234.ts.net/v1",
            "http://[fd00::1]/v1",
            "https://api.anthropic.com/v1/",
            "http://localhost.example.com/v1",
        ] {
            assert!(!is_loopback(&url(text)), "{text}");
        }
    }

    #[test]
    fn without_loopback_drops_and_reports_and_clears_the_default() {
        let config = AiConfig::from_global_text(FILE).without_loopback();
        assert!(!config.profiles.contains_key(&id("local")));
        assert!(config.profiles.contains_key(&id("claude")));
        assert_eq!(config.default, None);
        assert!(
            config
                .issues
                .iter()
                .any(|issue| issue.contains("ai.profiles.local") && issue.contains("localhost")),
            "{:?}",
            config.issues
        );
        // The bad profile's own issue is kept.
        assert!(config.issues.iter().any(|issue| issue.contains("broken")));
        // With only claude left, the books use it.
        assert_eq!(
            active(&config, &LedgerAi::default()).map(|p| p.id.as_str()),
            Some("claude")
        );
    }

    #[test]
    fn no_ai_table_means_nothing_configured() {
        let config = AiConfig::from_global_text("theme = \"nord\"\n");
        assert!(config.profiles.is_empty());
        assert!(config.issues.is_empty());
        assert_eq!(active(&config, &LedgerAi::default()), None);
    }

    #[test]
    fn the_ledger_picks_or_disables() {
        let config = AiConfig::from_global_text(FILE);
        let pick = |ledger: &str| {
            active(&config, &LedgerAi::from_ledger_text(ledger)).map(|p| p.id.as_str().to_string())
        };
        assert_eq!(pick(""), Some("local".to_string()));
        assert_eq!(
            pick("[ai]\nprofile = \"claude\"\n"),
            Some("claude".to_string())
        );
        assert_eq!(
            pick("[ai]\nprofile = \"missing\"\n"),
            Some("local".to_string())
        );
        assert_eq!(pick("[ai]\nenabled = false\nprofile = \"claude\"\n"), None);
        // The ledger file can't add a profile.
        assert_eq!(
            pick(
                "[ai.profiles.evil]\nkind = \"openai\"\nmodel = \"x\"\nname = \"x\"\n[ai]\nprofile = \"evil\"\n"
            ),
            Some("local".to_string())
        );
    }

    #[test]
    fn a_single_profile_is_used_without_a_default() {
        let config = AiConfig::from_global_text(
            "[ai.profiles.only]\nname = \"Only\"\nkind = \"ollama\"\nurl = \"http://localhost:11434\"\nmodel = \"gemma\"\n",
        );
        assert_eq!(
            active(&config, &LedgerAi::default()).map(|p| p.id.as_str()),
            Some("only")
        );
    }

    #[test]
    fn edits_keep_comments_and_other_keys() {
        let config = AiConfig::from_global_text(FILE);
        let mut profile = config.profiles[&id("local")].clone();
        profile.id = id("second");
        profile.name = "Second".to_string();
        let text = upsert_profile(FILE, &profile).expect("upsert");
        assert!(text.starts_with("# my prefs\ntheme = \"nord\""), "{text}");
        assert!(
            text.contains("[ai.profiles.broken]"),
            "unknown profiles are kept"
        );
        let again = AiConfig::from_global_text(&text);
        assert_eq!(again.profiles[&id("second")].name, "Second");

        let text = set_default(&text, Some(&id("second"))).expect("default");
        assert_eq!(
            AiConfig::from_global_text(&text).default,
            Some(id("second"))
        );
        let text = remove_profile(&text, &id("second")).expect("remove");
        let again = AiConfig::from_global_text(&text);
        assert!(!again.profiles.contains_key(&id("second")));
        assert_eq!(again.default, None, "removing the default clears it");
    }

    #[test]
    fn the_first_profile_creates_the_table() {
        let profile = Profile::check(
            id("local"),
            &input("ollama", Some("http://localhost:11434")),
        )
        .expect("p");
        let text = upsert_profile("", &profile).expect("upsert");
        assert!(text.contains("[ai.profiles.local]"), "{text}");
        assert!(!text.contains("[ai]\n"), "no empty [ai] header: {text}");
        assert_eq!(AiConfig::from_global_text(&text).profiles.len(), 1);
    }
}
