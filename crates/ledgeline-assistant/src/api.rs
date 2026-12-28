//! `/api/ai/*`: the assistant's status and its provider profiles.
//! Token-gated like every other route.
//!
//! | Route                                   | Does                                         |
//! | --------------------------------------- | -------------------------------------------- |
//! | `GET /api/ai/status`                    | Is it on for these books, and with what?     |
//! | `GET /api/ai/config`                    | Every profile (never a key), for Settings.   |
//! | `PUT /api/ai/profiles/{id}`             | Add or replace a profile.                    |
//! | `DELETE /api/ai/profiles/{id}`          | Remove a profile and its key.                |
//! | `PUT`/`DELETE /api/ai/profiles/{id}/key`| Keep or remove its API key (keychain).       |
//! | `POST /api/ai/profiles/{id}/check`      | Ask the server what it serves.               |
//! | `POST /api/ai/discover`                 | The same for an unsaved profile; stores nothing. |
//! | `PUT /api/ai/default`                   | Which profile books use by default.          |
//! | `POST /api/ai/sessions`                 | Start a conversation: `{profile?}`, else the active profile. |
//! | `POST /api/ai/sessions/{id}/messages`   | Send a message; the turn runs in the background. |
//! | `GET /api/ai/sessions/{id}/events`      | Long-poll the session's events after `?after=N`. |
//! | `POST /api/ai/sessions/{id}/cancel`     | Stop the running turn.                       |
//! | `DELETE /api/ai/sessions/{id}`          | Close the conversation.                      |
//! | `GET`/`POST /api/ai/recipes`            | Saved reports; save a result view as one. |
//! | `PATCH`/`DELETE /api/ai/recipes/{id}`   | Rename or delete a saved report.             |
//! | `POST /api/ai/recipes/{id}/run`         | Run it on today's books, without the model.  |

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::response::Response;
use serde::{Deserialize, Serialize};

use super::config::{
    self, Endpoint, Network, Profile, ProfileId, ProfileInput, ProviderKind, Tier,
};
use super::discover::{self, Discovery};
use super::provider::Capabilities;
use super::session::{self, ChatSession, SessionId};
use super::session::{EventBody, Proposal, ProposalState};
use super::{agent, changeset, datasets, prompt, proposal, recipes, tools};
use crate::Host;
use crate::error::AppError;
use crate::error::compute;
use crate::error::json_body;
use ledgeline_shell::security::no_store_json;
use std::sync::Arc;

/// The `/api/ai/*` routes, for any app state `S` the host can be read from
/// (`Host: FromRef<S>`). Merge them into the app's router, behind its own
/// token guard.
pub fn routes<S>() -> axum::Router<S>
where
    S: Clone + Send + Sync + 'static,
    Host: axum::extract::FromRef<S>,
{
    use axum::routing::{get, post, put};
    axum::Router::new()
        .route("/api/ai/status", get(status_route))
        .route("/api/ai/config", get(config_route))
        .route("/api/ai/default", put(default_route))
        .route(
            "/api/ai/profiles/{id}",
            put(put_profile_route).delete(delete_profile_route),
        )
        .route(
            "/api/ai/profiles/{id}/key",
            put(put_key_route).delete(delete_key_route),
        )
        .route("/api/ai/profiles/{id}/check", post(check_route))
        .route("/api/ai/discover", post(discover_route))
        .route("/api/ai/sessions", post(open_session_route))
        .route(
            "/api/ai/sessions/{id}",
            axum::routing::delete(close_session_route),
        )
        .route("/api/ai/sessions/{id}/messages", post(message_route))
        .route(
            "/api/ai/sessions/{id}/attachments",
            post(attach_route).layer(axum::extract::DefaultBodyLimit::max(
                super::attach::MAX_BYTES + 1024,
            )),
        )
        .route("/api/ai/sessions/{id}/events", get(events_route))
        .route("/api/ai/sessions/{id}/cancel", post(cancel_route))
        .route(
            "/api/ai/sessions/{id}/datasets/{dataset}",
            get(dataset_route),
        )
        .route(
            "/api/ai/sessions/{id}/proposals/{proposal}",
            get(proposal_route),
        )
        .route(
            "/api/ai/sessions/{id}/proposals/{proposal}/approve",
            post(approve_route),
        )
        .route(
            "/api/ai/sessions/{id}/proposals/{proposal}/discard",
            post(discard_route),
        )
        .route(
            "/api/ai/sessions/{id}/proposals/{proposal}/send-back",
            post(send_back_route),
        )
        .route(
            "/api/ai/recipes",
            get(recipes_route).post(save_recipe_route),
        )
        .route(
            "/api/ai/recipes/{id}",
            axum::routing::patch(rename_recipe_route).delete(delete_recipe_route),
        )
        .route("/api/ai/recipes/{id}/run", post(run_recipe_route))
        .route("/api/ai/changesets", get(changesets_route))
        .route("/api/ai/changesets/{id}/undo", post(undo_route))
}

/// A profile on the wire. Never the key; `hasKey` says whether one is kept.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireProfile {
    id: ProfileId,
    name: String,
    kind: ProviderKind,
    url: String,
    model: String,
    access: Tier,
    network: Network,
    marked_local: bool,
    /// Tool rounds per message (`0..=50`; 0 = no tools).
    max_tool_rounds: u32,
    has_key: bool,
    needs_key: bool,
    /// What discovery last found, this session.
    capabilities: Option<Capabilities>,
}

fn wire_profile(state: &Host, profile: &Profile, has_key: bool) -> WireProfile {
    WireProfile {
        id: profile.id.clone(),
        name: profile.name.clone(),
        kind: profile.kind,
        url: profile.url.to_string(),
        model: profile.model.clone(),
        access: profile.access,
        network: profile.network,
        marked_local: profile.marked_local,
        max_tool_rounds: profile.max_tool_rounds,
        has_key,
        needs_key: profile.kind.needs_key(),
        capabilities: state
            .ai()
            .discovered(&profile.id)
            .map(|found| found.capabilities),
    }
}

/// `GET /api/ai/status` body.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireStatus {
    /// This build has the assistant at all.
    built: bool,
    /// A profile is configured and these books don't turn it off. The SPA
    /// shows the assistant only when this is true.
    enabled: bool,
    /// Any usable profile exists (Settings says "off" vs "off for these books").
    configured: bool,
    /// The books' `ledgeline.toml` says `[ai] enabled = false`.
    disabled_for_ledger: bool,
    /// The profile new chats start on: the books' pick, the default, or the only one.
    profile: Option<WireProfile>,
    /// Every profile a chat may be started on (`POST /api/ai/sessions
    /// {profile}`), when the assistant is on; empty when it is off. A profile
    /// that needs a key and has none can't answer, so it isn't offered.
    profiles: Vec<WireProfile>,
}

fn has_key(state: &Host, id: &ProfileId) -> bool {
    state
        .secrets()
        .get(&id.secret_item())
        .ok()
        .flatten()
        .is_some()
}

async fn status_route(State(state): State<Host>) -> Result<Response, AppError> {
    let Json(body) = compute(state.blocking_slots(), move || {
        let config = super::load_config(&state)?;
        let ledger = super::load_ledger(&state);
        let active = config::active(&config, &ledger);
        let profile =
            active.map(|profile| wire_profile(&state, profile, has_key(&state, &profile.id)));
        let profiles = match active {
            None => Vec::new(),
            Some(active) => config
                .profiles
                .values()
                .map(|profile| (profile, has_key(&state, &profile.id)))
                .filter(|(profile, key)| {
                    profile.id == active.id || *key || !profile.kind.needs_key()
                })
                .map(|(profile, key)| wire_profile(&state, profile, key))
                .collect(),
        };
        Ok(WireStatus {
            built: true,
            enabled: profile.is_some(),
            configured: !config.profiles.is_empty(),
            disabled_for_ledger: ledger.disabled,
            profile,
            profiles,
        })
    })
    .await?;
    Ok(no_store_json(body))
}

/// `GET /api/ai/config` body.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireConfig {
    profiles: Vec<WireProfile>,
    default: Option<ProfileId>,
    /// The profile the open books use, after the ledger's override.
    active: Option<ProfileId>,
    ledger_profile: Option<ProfileId>,
    disabled_for_ledger: bool,
    /// Problems reading `[ai]`, by profile.
    issues: Vec<String>,
    /// Whether API keys can be kept on this machine.
    keychain: bool,
}

fn config_body(state: &Host) -> Result<WireConfig, AppError> {
    let config = super::load_config(state)?;
    let ledger = super::load_ledger(state);
    let active = config::active(&config, &ledger).map(|profile| profile.id.clone());
    Ok(WireConfig {
        profiles: config
            .profiles
            .values()
            .map(|profile| wire_profile(state, profile, has_key(state, &profile.id)))
            .collect(),
        default: config.default.clone(),
        active,
        ledger_profile: ledger.profile,
        disabled_for_ledger: ledger.disabled,
        issues: config.issues,
        keychain: state.secrets().check().is_ok(),
    })
}

async fn config_route(State(state): State<Host>) -> Result<Response, AppError> {
    let Json(body) = compute(state.blocking_slots(), move || config_body(&state)).await?;
    Ok(no_store_json(body))
}

fn profile_id(id: &str) -> Result<ProfileId, AppError> {
    ProfileId::parse(id).map_err(|error| AppError::BadRequest(error.0))
}

fn bad(error: config::ConfigError) -> AppError {
    AppError::BadRequest(error.0)
}

/// `PUT /api/ai/profiles/{id}` body.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutProfile {
    profile: ProfileInput,
    /// Raising a hosted profile above `help` must repeat the tier here: the
    /// SPA sends it only after the user has read the disclaimer.
    #[serde(default)]
    acknowledge_access: Option<Tier>,
}

async fn put_profile_route(
    State(state): State<Host>,
    Path(id): Path<String>,
    payload: Result<Json<PutProfile>, JsonRejection>,
) -> Result<Response, AppError> {
    let id = profile_id(&id)?;
    let body = json_body(payload)?;
    let profile = Profile::check(id, &body.profile).map_err(bad)?;
    super::reachable_here(&state, &profile.url)?;
    if profile.network == Network::Hosted
        && profile.access > Tier::Help
        && body.acknowledge_access != Some(profile.access)
    {
        return Err(AppError::BadRequest(format!(
            "giving a third-party service \"{}\" access needs acknowledgeAccess",
            profile.access.as_str()
        )));
    }
    let Json(answer) = compute(state.blocking_slots(), move || {
        let current = super::load_config(&state)?;
        let first = current.profiles.is_empty();
        // Before the new address is saved: a kept key is for the server it
        // was saved with, and must not be sent to another one.
        let moved = current
            .profiles
            .get(&profile.id)
            .is_some_and(|saved| !same_server(saved, profile.kind, &profile.url));
        if moved {
            state
                .secrets()
                .delete(&profile.id.secret_item())
                .map_err(|error| AppError::Conflict(error.to_string()))?;
        }
        super::edit_global(&state, |text| {
            let text = config::upsert_profile(text, &profile).map_err(bad)?;
            // The first profile becomes the default, so it just works.
            if first {
                config::set_default(&text, Some(&profile.id)).map_err(bad)
            } else {
                Ok(text)
            }
        })?;
        state.ai().forget(&profile.id);
        // A session keeps the profile it was opened with; a changed one
        // (perhaps a lowered tier) must not live on in an open chat.
        state.ai().sessions().clear();
        config_body(&state)
    })
    .await?;
    Ok(no_store_json(answer))
}

async fn delete_profile_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let id = profile_id(&id)?;
    let Json(answer) = compute(state.blocking_slots(), move || {
        super::edit_global(&state, |text| {
            config::remove_profile(text, &id).map_err(bad)
        })?;
        state
            .secrets()
            .delete(&id.secret_item())
            .map_err(|error| AppError::Conflict(error.to_string()))?;
        state.ai().forget(&id);
        state.ai().sessions().clear();
        config_body(&state)
    })
    .await?;
    Ok(no_store_json(answer))
}

/// `PUT /api/ai/default` body: a profile id, or `null` for none.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PutDefault {
    id: Option<String>,
}

async fn default_route(
    State(state): State<Host>,
    payload: Result<Json<PutDefault>, JsonRejection>,
) -> Result<Response, AppError> {
    let id = json_body(payload)?
        .id
        .as_deref()
        .map(profile_id)
        .transpose()?;
    let Json(answer) = compute(state.blocking_slots(), move || {
        if let Some(id) = &id
            && !super::load_config(&state)?.profiles.contains_key(id)
        {
            return Err(AppError::NotFound(format!(
                "no profile \"{}\"",
                id.as_str()
            )));
        }
        super::edit_global(&state, |text| {
            config::set_default(text, id.as_ref()).map_err(bad)
        })?;
        config_body(&state)
    })
    .await?;
    Ok(no_store_json(answer))
}

/// The longest API key accepted. Real ones are under 200 bytes.
const MAX_KEY_BYTES: usize = 1024;

/// An API key as typed, trimmed and checked.
fn checked_key(key: &str) -> Result<String, AppError> {
    let key = key.trim();
    if key.is_empty()
        || key.len() > MAX_KEY_BYTES
        || key.chars().any(|c| c.is_control() || c == ' ')
    {
        return Err(AppError::BadRequest(
            "an API key is one line of printable characters".to_string(),
        ));
    }
    Ok(key.to_string())
}

/// `PUT /api/ai/profiles/{id}/key` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutKey {
    key: String,
}

impl std::fmt::Debug for PutKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PutKey { key: <redacted> }")
    }
}

async fn put_key_route(
    State(state): State<Host>,
    Path(id): Path<String>,
    payload: Result<Json<PutKey>, JsonRejection>,
) -> Result<Response, AppError> {
    let id = profile_id(&id)?;
    let key = checked_key(&json_body(payload)?.key)?;
    let Json(answer) = compute(state.blocking_slots(), move || {
        if !super::load_config(&state)?.profiles.contains_key(&id) {
            return Err(AppError::NotFound(format!(
                "no profile \"{}\"",
                id.as_str()
            )));
        }
        state
            .secrets()
            .set(&id.secret_item(), &key)
            .map_err(|error| AppError::Conflict(error.to_string()))?;
        config_body(&state)
    })
    .await?;
    Ok(no_store_json(answer))
}

async fn delete_key_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let id = profile_id(&id)?;
    let Json(answer) = compute(state.blocking_slots(), move || {
        state
            .secrets()
            .delete(&id.secret_item())
            .map_err(|error| AppError::Conflict(error.to_string()))?;
        config_body(&state)
    })
    .await?;
    Ok(no_store_json(answer))
}

/// `POST /api/ai/profiles/{id}/check`: ask the profile's server what it
/// serves. Only local and OpenAI-compatible/Ollama servers are asked; a
/// hosted service is not contacted.
async fn check_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let id = profile_id(&id)?;
    let reader = state.clone();
    let lookup = id.clone();
    let Json((profile, key)) = compute(state.blocking_slots(), move || {
        let config = super::load_config(&reader)?;
        let profile = config
            .profiles
            .get(&lookup)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no profile \"{}\"", lookup.as_str())))?;
        let key = reader.secrets().get(&lookup.secret_item()).ok().flatten();
        Ok((profile, key))
    })
    .await?;
    let found: Discovery =
        discover::discover(&state.ai().discovery_http, &profile, key.as_deref()).await;
    state.ai().remember(id, found.clone());
    Ok(no_store_json(found))
}

/// `POST /api/ai/discover` body: the endpoint fields of an unsaved profile,
/// named as in [`ProfileInput`]. `model` (optional) is looked for among the
/// server's models. `key` is used for this one request and never kept;
/// without it, `profile` names a saved profile whose kept key is used —
/// only when this endpoint is that profile's own server (same kind and
/// origin); otherwise the key is withheld and the answer's message says so.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DiscoverBody {
    kind: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    network: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    profile: Option<String>,
}

impl std::fmt::Debug for DiscoverBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscoverBody")
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("network", &self.network)
            .field("model", &self.model)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .field("profile", &self.profile)
            .finish()
    }
}

/// Whether a saved profile's key may go to `url`, spoken to as `kind`: the
/// same kind and the same origin (scheme, host, port). A kept key never travels to a
/// server it wasn't saved for.
fn same_server(saved: &Profile, kind: ProviderKind, url: &reqwest::Url) -> bool {
    saved.kind == kind && saved.url.origin() == url.origin()
}

/// `POST /api/ai/discover`: what an unsaved profile's server serves, checked
/// exactly as saving the profile would check it. Writes nothing, remembers
/// nothing; a hosted service is not contacted.
async fn discover_route(
    State(state): State<Host>,
    payload: Result<Json<DiscoverBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let body = json_body(payload)?;
    let endpoint =
        Endpoint::check(&body.kind, body.url.as_deref(), body.network.as_deref()).map_err(bad)?;
    super::reachable_here(&state, &endpoint.url)?;
    let model = body
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());
    if model.is_some_and(|model| model.len() > 200 || model.chars().any(char::is_control)) {
        return Err(AppError::BadRequest(
            "model must be at most 200 bytes with no control characters".to_string(),
        ));
    }
    // `Some(None)`: a kept key exists but belongs to another server, so it
    // is withheld (and the answer says so).
    let (key, withheld) = match (body.key.as_deref(), body.profile.as_deref()) {
        (Some(key), _) => (Some(checked_key(key)?), false),
        (None, Some(id)) => {
            let id = profile_id(id)?;
            let reader = state.clone();
            let target = endpoint.clone();
            let Json(found) = compute(state.blocking_slots(), move || {
                let config = super::load_config(&reader)?;
                let saved = config
                    .profiles
                    .get(&id)
                    .ok_or_else(|| AppError::NotFound(format!("no profile \"{}\"", id.as_str())))?;
                let key = reader.secrets().get(&id.secret_item()).ok().flatten();
                Ok(match key {
                    Some(key) if same_server(saved, target.kind, &target.url) => (Some(key), false),
                    Some(_) => (None, true),
                    None => (None, false),
                })
            })
            .await?;
            found
        }
        (None, None) => (None, false),
    };
    let mut found =
        discover::discover_endpoint(&state.ai().discovery_http, &endpoint, model, key.as_deref())
            .await;
    if withheld {
        let note = "The kept API key wasn't sent: it belongs to the profile's saved server. Enter it again to use it here.";
        found.message = Some(match found.message.take() {
            Some(message) => format!("{message} {note}"),
            None => note.to_string(),
        });
    }
    Ok(no_store_json(found))
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

/// `POST /api/ai/sessions` answer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSession {
    id: SessionId,
    profile: WireProfile,
    capabilities: Capabilities,
    prompt_version: u32,
}

/// `POST /api/ai/sessions` body, optional: the profile this chat is bound
/// to. Without one, the active profile.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenSession {
    #[serde(default)]
    profile: Option<String>,
}

/// The profile a chat uses and its key, or why it can't have it. Blocking.
///
/// The assistant must be on for these books (a profile is active and the
/// books don't say `enabled = false`); then `chosen` may name any profile in
/// the global list. The books' `profile = "…"` picks which one new chats
/// start on, like the default does; it doesn't fence the others off (a
/// `ledgeline.toml` is untrusted and only ever chooses among the user's own
/// profiles; `enabled = false` is how books keep the assistant away).
fn session_profile(
    state: &Host,
    chosen: Option<&ProfileId>,
) -> Result<(Profile, Option<String>), AppError> {
    let config = super::load_config(state)?;
    let ledger = super::load_ledger(state);
    let active = config::active(&config, &ledger).ok_or_else(|| {
        AppError::Conflict(if ledger.disabled {
            "the assistant is turned off for these books".to_string()
        } else {
            "no assistant profile is set up".to_string()
        })
    })?;
    let profile = match chosen {
        None => active,
        Some(id) => config
            .profiles
            .get(id)
            .ok_or_else(|| AppError::NotFound(format!("no profile \"{}\"", id.as_str())))?,
    }
    .clone();
    let key = state
        .secrets()
        .get(&profile.id.secret_item())
        .ok()
        .flatten();
    Ok((profile, key))
}

async fn open_session_route(
    State(state): State<Host>,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    // No body (or an empty one) is the active profile, as before `profile` existed.
    let chosen = if body.iter().all(u8::is_ascii_whitespace) {
        OpenSession::default()
    } else {
        serde_json::from_slice::<OpenSession>(&body)
            .map_err(|error| AppError::BadRequest(format!("invalid request body: {error}")))?
    }
    .profile
    .as_deref()
    .map(profile_id)
    .transpose()?;
    let reader = state.clone();
    let Json((profile, key)) = compute(state.blocking_slots(), move || {
        session_profile(&reader, chosen.as_ref())
    })
    .await?;
    let capabilities = match state.ai().discovered(&profile.id) {
        Some(found) if found.reachable || !found.checked => found.capabilities,
        _ => {
            let found =
                discover::discover(&state.ai().discovery_http, &profile, key.as_deref()).await;
            state.ai().remember(profile.id.clone(), found.clone());
            if found.checked && !found.reachable {
                return Err(AppError::Unavailable(
                    found
                        .message
                        .unwrap_or_else(|| "the model server isn't answering".to_string()),
                ));
            }
            found.capabilities
        }
    };
    let provider = state
        .ai()
        .factory()
        .build(&profile, key)
        .map_err(|error| AppError::Conflict(error.to_string()))?;
    let session = Arc::new(ChatSession::new(profile, capabilities, provider));
    state.ai().sessions().insert(session.clone());
    let has_key = has_key_blocking(&state, &session.profile.id).await;
    Ok(no_store_json(WireSession {
        id: session.id.clone(),
        profile: wire_profile(&state, &session.profile, has_key),
        capabilities,
        prompt_version: state.prompt().version,
    }))
}

async fn has_key_blocking(state: &Host, id: &ProfileId) -> bool {
    let (state, id) = (state.clone(), id.clone());
    tokio::task::spawn_blocking(move || has_key(&state, &id))
        .await
        .unwrap_or(false)
}

fn session_of(state: &Host, id: &str) -> Result<Arc<ChatSession>, AppError> {
    SessionId::parse(id)
        .and_then(|id| state.ai().sessions().get(&id))
        .ok_or_else(|| AppError::NotFound("no such conversation; start a new one".to_string()))
}

/// A conversation, or a saved report's run: whatever holds datasets.
fn dataset_holder(state: &Host, id: &str) -> Result<Arc<ChatSession>, AppError> {
    session_of(state, id).or_else(|error| {
        SessionId::parse(id)
            .and_then(|id| state.ai().reports().get(&id))
            .ok_or(error)
    })
}

async fn close_session_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let closed = SessionId::parse(&id).is_some_and(|id| state.ai().sessions().remove(&id));
    Ok(no_store_json(serde_json::json!({ "closed": closed })))
}

/// The longest message accepted. A pasted email fits; a pasted journal
/// belongs in an attachment.
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// `POST /api/ai/sessions/{id}/messages` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PostMessage {
    text: String,
    /// Attachment ids (`a1`…) from `POST …/attachments`, sent with this message.
    #[serde(default)]
    attachments: Vec<String>,
}

async fn message_route(
    State(state): State<Host>,
    Path(id): Path<String>,
    payload: Result<Json<PostMessage>, JsonRejection>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    let PostMessage { text, attachments } = json_body(payload)?;
    if text.trim().is_empty() || text.len() > MAX_MESSAGE_BYTES {
        return Err(AppError::BadRequest(format!(
            "a message is 1 to {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    // The settings may have changed since the chat opened (a lowered tier,
    // the books turned it off, its profile removed): the session's own
    // profile must still be there, unchanged, and the assistant still on.
    let reader = state.clone();
    let id = session.profile.id.clone();
    let current = match compute(state.blocking_slots(), move || {
        session_profile(&reader, Some(&id))
    })
    .await
    {
        Ok(Json((current, _key))) => Some(current),
        Err(AppError::NotFound(_)) => None,
        Err(error) => return Err(error),
    };
    if current.as_ref() != Some(&session.profile) {
        state.ai().sessions().remove(&session.id);
        return Err(AppError::Conflict(
            "the assistant's settings changed; start a new conversation".to_string(),
        ));
    }
    if session.event_count() >= session::MAX_EVENTS {
        return Err(AppError::Conflict(
            "this conversation is too long; start a new one".to_string(),
        ));
    }
    let held = session.attachments();
    let picked = attachments
        .iter()
        .map(|id| {
            held.iter().find(|a| &a.id == id).cloned().ok_or_else(|| {
                AppError::NotFound(format!("no attachment \"{id}\" in this conversation"))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if picked.iter().any(|a| a.image.is_some()) && !session.capabilities.vision {
        return Err(AppError::Conflict(
            "this model doesn't read images; attach a PDF or text instead, or use a model with vision".to_string(),
        ));
    }
    let images = picked.iter().filter_map(|a| a.image.clone()).collect();
    let text = std::iter::once(text)
        .chain(
            picked
                .iter()
                .map(super::attach::Attachment::as_message_text),
        )
        .collect::<Vec<_>>()
        .join("\n\n");
    let turn = start_turn_with(&state, &session, text, images)?;
    Ok(no_store_json(serde_json::json!({ "turn": turn })))
}

/// `GET /api/ai/sessions/{id}/events` query.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EventsQuery {
    #[serde(default)]
    after: u64,
    /// How long to wait for a new event, in milliseconds (at most 25 s).
    #[serde(default)]
    wait: u64,
}

/// The longest a poll waits: under common proxy and webview idle timeouts.
const MAX_WAIT_MS: u64 = 25_000;

async fn events_route(
    State(state): State<Host>,
    Path(id): Path<String>,
    query: Result<axum::extract::Query<EventsQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    let axum::extract::Query(query) =
        query.map_err(|rejection| AppError::BadRequest(rejection.to_string()))?;
    let wait = std::time::Duration::from_millis(query.wait.min(MAX_WAIT_MS));
    let events = session.events_after(query.after, wait).await;
    let next = events.last().map_or(query.after, |event| event.seq);
    Ok(no_store_json(serde_json::json!({
        "events": events,
        "next": next,
        "busy": session.is_busy(),
    })))
}

async fn cancel_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    Ok(no_store_json(
        serde_json::json!({ "cancelled": session.cancel() }),
    ))
}

/// `GET /api/ai/sessions/{id}/datasets/{dataset}?offset=&limit=` query.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DatasetQuery {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

/// One cell on the wire: text and dates as strings, whole numbers as
/// numbers, amounts as `{display, amounts: [{commodity, qty: {m, p}}]}`
/// (exact, the same `{m, p}` as the journal routes), empty as `null`.
fn wire_cell(styles: &datasets::Styles, cell: &datasets::Cell) -> serde_json::Value {
    use datasets::Cell;
    match cell {
        Cell::Empty => serde_json::Value::Null,
        Cell::Text(text) | Cell::Date(text) => serde_json::Value::String(text.clone()),
        Cell::Int(n) => serde_json::json!(n),
        Cell::Amount(mixed) => serde_json::json!({
            "display": styles.mixed(mixed),
            "amounts": mixed.0.iter().map(|(commodity, quantity)| serde_json::json!({
                "commodity": commodity,
                "qty": {"m": quantity.mantissa.to_string(), "p": quantity.places},
            })).collect::<Vec<_>>(),
        }),
    }
}

async fn dataset_route(
    State(state): State<Host>,
    Path((id, dataset)): Path<(String, String)>,
    query: Result<axum::extract::Query<DatasetQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, AppError> {
    let session = dataset_holder(&state, &id)?;
    let axum::extract::Query(query) =
        query.map_err(|rejection| AppError::BadRequest(rejection.to_string()))?;
    let dataset = session
        .datasets
        .get(&dataset)
        .ok_or_else(|| AppError::NotFound("no such dataset in this conversation".to_string()))?;
    let styles = datasets::Styles::of(&state.snapshot().raw);
    let limit = query.limit.unwrap_or(500).min(5_000);
    let rows: Vec<Vec<serde_json::Value>> = dataset
        .rows
        .iter()
        .skip(query.offset)
        .take(limit)
        .map(|row| row.iter().map(|cell| wire_cell(&styles, cell)).collect())
        .collect();
    Ok(no_store_json(serde_json::json!({
        "id": dataset.id,
        "title": dataset.title,
        "columns": dataset.columns,
        "total": dataset.rows.len(),
        "offset": query.offset,
        "rows": rows,
        "provenance": dataset.provenance,
        "command": dataset.command,
        "truncated": dataset.truncated,
    })))
}

/// Begin a turn answering `text` in the background; its number.
fn start_turn(state: &Host, session: &Arc<ChatSession>, text: String) -> Result<u32, AppError> {
    start_turn_with(state, session, text, Vec::new())
}

/// [`start_turn`] with images for a model that reads them.
fn start_turn_with(
    state: &Host,
    session: &Arc<ChatSession>,
    text: String,
    images: Vec<super::provider::Image>,
) -> Result<u32, AppError> {
    let (turn, cancel) = session
        .begin_turn()
        .ok_or_else(|| AppError::Conflict("the assistant is still answering".to_string()))?;
    let catalog = state.tools();
    let rounds = session.profile.max_tool_rounds;
    let offered = if rounds == 0 {
        Vec::new()
    } else {
        tools::for_tier(&catalog, session.tier())
    };
    // The books' facts only from the read tier up: a help profile (perhaps a
    // third party's model) learns nothing about the books.
    let facts = if session.tier() >= Tier::Read {
        let snapshot = state.snapshot();
        let main = snapshot
            .storage()
            .and_then(|location| location.main().file_name().map(str::to_string));
        let facts = prompt::facts(&snapshot.raw, main.as_deref());
        let extra = state.extra_facts();
        if extra.trim().is_empty() {
            facts
        } else {
            format!("{facts}\n{}", extra.trim_end())
        }
    } else {
        String::new()
    };
    let system = prompt::system(state.prompt(), session.tier(), &offered, &facts, rounds);
    let running = tokio::spawn(agent::run_turn(
        state.clone(),
        session.clone(),
        catalog,
        system,
        agent::Turn {
            number: turn,
            text,
            images,
            cancel,
        },
    ));
    // A panic inside the turn (a tool, a provider) would skip `end_turn` and
    // leave the conversation busy for good: end it here instead.
    let watched = session.clone();
    let app = state.prompt().app;
    tokio::spawn(async move {
        if running.await.is_err_and(|error| error.is_panic()) {
            watched.log(EventBody::Error {
                message: format!("Something went wrong inside {app} while answering. Try again."),
            });
            watched.end_turn(session::TurnEnd::Error);
        }
    });
    Ok(turn)
}

// ---------------------------------------------------------------------------
// Proposals and changesets
// ---------------------------------------------------------------------------

/// One line per edit, for the proposal card.
fn edit_summary(edit: &proposal::EditInput) -> String {
    use proposal::EditInput;
    match edit {
        EditInput::AddTransaction {
            date,
            description,
            postings,
            ..
        } => {
            format!("Add {date} {description} ({} postings)", postings.len())
        }
        EditInput::EditTransaction {
            index,
            date,
            description,
            ops,
        } => {
            format!("Edit #{index} {date} {description} ({} changes)", ops.len())
        }
        EditInput::DeleteTransaction {
            index,
            date,
            description,
        } => format!("Delete #{index} {date} {description}"),
        EditInput::DeclareAccount { account, .. } => format!("Declare account {account}"),
        EditInput::DeclareCommodity { format } => format!("Declare commodity {format}"),
        EditInput::AddPrices { commodity, prices } => {
            format!("Add {} {commodity} prices", prices.len())
        }
        EditInput::RemoveAccount { account } => format!("Remove the declaration of {account}"),
        EditInput::SetAccountTag {
            account,
            name,
            value: Some(value),
        } => format!("Set {name}: {value} on {account}"),
        EditInput::SetAccountTag {
            account,
            name,
            value: None,
        } => format!("Remove {name}: from {account}"),
        EditInput::EditLine {
            file, line, new, ..
        } => {
            if new.trim().is_empty() {
                format!("Delete line {line} of {file}")
            } else {
                format!("Rewrite line {line} of {file}")
            }
        }
        EditInput::Bulk { query, op } => {
            let what = match op {
                proposal::BulkOp::RenameAccount { from, to } => {
                    format!("move postings from {from} to {to}")
                }
                proposal::BulkOp::SetTag { name, .. } => format!("set tag {name}"),
                proposal::BulkOp::Delete => "delete".to_string(),
                proposal::BulkOp::MoveAmountIntoPrice { commodity, .. } => {
                    format!("turn into {commodity} prices")
                }
            };
            format!("Every transaction matching \"{query}\": {what}")
        }
    }
}

fn proposal_body(proposal: &Proposal) -> serde_json::Value {
    let edits: Vec<String> = match &proposal.files {
        Some(files) => files.lines.clone(),
        None => proposal.input.edits.iter().map(edit_summary).collect(),
    };
    let mut body = serde_json::json!({
        "id": proposal.id,
        "title": proposal.input.title,
        "rationale": proposal.input.rationale,
        "edits": edits,
        "selection": proposal.staged.selection,
        "state": proposal.state,
        "approvable": proposal.staged.approvable() && proposal.state == ProposalState::Pending,
        "files": proposal.staged.files,
        "checks": proposal.staged.checks,
        // Lines that change which files the books are read from: the card
        // warns about each before it lets the user approve.
        "includeChanges": super::proposal::include_changes(&proposal.staged.files),
    });
    // A host proposal that writes whole files says what it is
    // and which report it writes; a journal proposal's body is unchanged.
    if let (Some(files), Some(map)) = (&proposal.files, body.as_object_mut()) {
        map.insert("kind".to_string(), files.stager.kind().into());
        map.insert("report".to_string(), files.report.clone().into());
    }
    body
}

fn proposal_of(session: &ChatSession, id: &str) -> Result<Proposal, AppError> {
    session
        .proposal(id)
        .ok_or_else(|| AppError::NotFound("no such proposal in this conversation".to_string()))
}

async fn proposal_route(
    State(state): State<Host>,
    Path((id, proposal)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    Ok(no_store_json(proposal_body(&proposal_of(
        &session, &proposal,
    )?)))
}

/// `POST …/approve` body: which of the proposal's edits (0-based), or all.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveBody {
    #[serde(default)]
    edits: Option<Vec<usize>>,
}

async fn approve_route(
    State(state): State<Host>,
    Path((id, pid)): Path<(String, String)>,
    payload: Result<Json<ApproveBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    let picked = json_body(payload)?.edits;
    let found = proposal_of(&session, &pid)?;
    if found.state != ProposalState::Pending {
        return Err(AppError::Conflict(
            "this proposal is no longer open".to_string(),
        ));
    }
    if session.is_busy() {
        return Err(AppError::Conflict(
            "wait for the assistant to finish answering".to_string(),
        ));
    }
    let worker = state.clone();
    let Json(outcome) = compute(state.blocking_slots(), move || {
        // A different subset is staged and checked on its own (a failed
        // check blocks approval of exactly what is written).
        if let Some(files) = &found.files {
            let (staged, files) = match picked {
                Some(picked) if picked != found.staged.selection => {
                    let (_, staged, files) =
                        super::files::stage(&*worker, &files.stager, Some(&picked))
                            .map_err(AppError::Conflict)?;
                    (staged, Arc::new(files))
                }
                _ => (found.staged.clone(), Arc::clone(files)),
            };
            return Ok((
                changeset::approve_files(&worker, &found.input, &staged, &files)?,
                staged,
            ));
        }
        let staged = match picked {
            Some(picked) if picked != found.staged.selection => {
                proposal::stage(&worker, &found.input, Some(&picked))
                    .map_err(|error| AppError::Conflict(error.to_string()))?
            }
            _ => found.staged.clone(),
        };
        Ok((changeset::approve(&worker, &found.input, &staged)?, staged))
    })
    .await?;
    match outcome {
        (changeset::Approved::Applied(record, unkept), _) => {
            let state_now = ProposalState::Applied {
                changeset: record.id.clone(),
            };
            session.update_proposal(&pid, |p| p.state = state_now.clone());
            session.log(EventBody::ProposalState {
                id: pid.clone(),
                state: state_now,
            });
            if let Some(message) = &unkept {
                session.log(EventBody::Error {
                    message: message.clone(),
                });
            }
            let updated = proposal_of(&session, &pid)?;
            Ok(no_store_json(serde_json::json!({
                "applied": true,
                "changeset": record.id,
                "warning": unkept,
                "proposal": proposal_body(&updated),
            })))
        }
        (changeset::Approved::Restaged(staged, files), _) => {
            session.update_proposal(&pid, |p| {
                p.staged = staged;
                if files.is_some() {
                    p.files = files;
                }
            });
            let updated = proposal_of(&session, &pid)?;
            session.log(EventBody::Proposal {
                id: pid.clone(),
                title: updated.input.title.clone(),
                approvable: updated.staged.approvable(),
                files: updated.staged.files.len(),
                failed: updated
                    .staged
                    .checks
                    .iter()
                    .filter(|c| c.ok == Some(false))
                    .map(|c| c.name.clone())
                    .collect(),
            });
            Ok(no_store_json(serde_json::json!({
                "applied": false,
                "restaged": true,
                "message": "The books changed since this was checked. It has been checked again; review it before approving.",
                "proposal": proposal_body(&updated),
            })))
        }
    }
}

async fn discard_route(
    State(state): State<Host>,
    Path((id, pid)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    let found = proposal_of(&session, &pid)?;
    if !matches!(
        found.state,
        ProposalState::Pending | ProposalState::SentBack
    ) {
        return Err(AppError::Conflict(
            "this proposal is no longer open".to_string(),
        ));
    }
    session.update_proposal(&pid, |p| p.state = ProposalState::Discarded);
    session.log(EventBody::ProposalState {
        id: pid.clone(),
        state: ProposalState::Discarded,
    });
    Ok(no_store_json(proposal_body(&proposal_of(&session, &pid)?)))
}

/// `POST …/send-back` body: the user's comment, if any.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendBackBody {
    #[serde(default)]
    comment: Option<String>,
}

async fn send_back_route(
    State(state): State<Host>,
    Path((id, pid)): Path<(String, String)>,
    payload: Result<Json<SendBackBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    let comment = json_body(payload)?.comment.unwrap_or_default();
    if comment.len() > MAX_MESSAGE_BYTES {
        return Err(AppError::BadRequest("that comment is too long".to_string()));
    }
    let found = proposal_of(&session, &pid)?;
    if found.state != ProposalState::Pending {
        return Err(AppError::Conflict(
            "this proposal is no longer open".to_string(),
        ));
    }
    let failures: Vec<String> = found
        .staged
        .checks
        .iter()
        .filter(|check| check.ok == Some(false))
        .map(|check| format!("- {}: {}", check.name, check.detail))
        .collect();
    let mut text = format!("I sent proposal {pid} back for revision.");
    if !failures.is_empty() {
        text.push_str(&format!("\nThese checks failed:\n{}", failures.join("\n")));
    }
    if !comment.trim().is_empty() {
        text.push_str(&format!("\nMy comments: {}", comment.trim()));
    }
    text.push_str(&format!(
        "\nRevise it with revise_proposal (id {pid}), or explain why it can't be done."
    ));
    let turn = start_turn(&state, &session, text)?;
    session.update_proposal(&pid, |p| p.state = ProposalState::SentBack);
    session.log(EventBody::ProposalState {
        id: pid,
        state: ProposalState::SentBack,
    });
    Ok(no_store_json(serde_json::json!({ "turn": turn })))
}

// ---------------------------------------------------------------------------
// Saved reports: available while the assistant is; running one
// reaches no model.
// ---------------------------------------------------------------------------

fn recipes_body(state: &Host) -> Result<serde_json::Value, AppError> {
    recipes::require_assistant(state)?;
    Ok(serde_json::json!({
        "recipes": recipes::list(state)?,
        "max": recipes::MAX_RECIPES,
    }))
}

async fn recipes_route(State(state): State<Host>) -> Result<Response, AppError> {
    let Json(body) = compute(state.blocking_slots(), move || recipes_body(&state)).await?;
    Ok(no_store_json(body))
}

/// `POST /api/ai/recipes` body: which result, shown how, under what name.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveRecipe {
    session: String,
    dataset: String,
    name: String,
    #[serde(default)]
    title: Option<String>,
    view: recipes::View,
}

async fn save_recipe_route(
    State(state): State<Host>,
    payload: Result<Json<SaveRecipe>, JsonRejection>,
) -> Result<Response, AppError> {
    let SaveRecipe {
        session,
        dataset,
        name,
        title,
        view,
    } = json_body(payload)?;
    let dataset = dataset_holder(&state, &session)?
        .datasets
        .get(&dataset)
        .ok_or_else(|| AppError::NotFound("no such result in this conversation".to_string()))?;
    let Json(saved) = compute(state.blocking_slots(), move || {
        recipes::require_assistant(&state)?;
        recipes::save(&state, &dataset, &name, title.as_deref(), view)
    })
    .await?;
    Ok(no_store_json(saved))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameRecipe {
    name: String,
}

async fn rename_recipe_route(
    State(state): State<Host>,
    Path(id): Path<String>,
    payload: Result<Json<RenameRecipe>, JsonRejection>,
) -> Result<Response, AppError> {
    let RenameRecipe { name } = json_body(payload)?;
    let Json(body) = compute(state.blocking_slots(), move || {
        recipes::require_assistant(&state)?;
        recipes::rename(&state, &id, &name)?;
        recipes_body(&state)
    })
    .await?;
    Ok(no_store_json(body))
}

async fn delete_recipe_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let Json(body) = compute(state.blocking_slots(), move || {
        recipes::require_assistant(&state)?;
        recipes::delete(&state, &id)?;
        recipes_body(&state)
    })
    .await?;
    Ok(no_store_json(body))
}

async fn run_recipe_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let reader = state.clone();
    let Json(recipe) = compute(state.blocking_slots(), move || recipes::find(&reader, &id)).await?;
    let ran = recipes::run(&state, &recipe).await?;
    Ok(no_store_json(serde_json::json!({
        "id": recipe.id,
        "name": recipe.name,
        "session": ran.session,
        "datasets": ran.datasets,
        "view": ran.view,
    })))
}

async fn changesets_route(State(state): State<Host>) -> Result<Response, AppError> {
    let Json(history) = compute(state.blocking_slots(), move || changeset::history(&state)).await?;
    let list: Vec<serde_json::Value> = history
        .iter()
        .map(|record| {
            serde_json::json!({
                "id": record.id,
                "title": record.title,
                "appliedAt": record.applied_at,
                "files": record.files.iter().map(|f| &f.id).collect::<Vec<_>>(),
                "undone": record.undone,
            })
        })
        .collect();
    Ok(no_store_json(
        serde_json::json!({ "changesets": list, "keep": changeset::KEEP }),
    ))
}

async fn undo_route(
    State(state): State<Host>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let Json(record) =
        compute(state.blocking_slots(), move || changeset::undo(&state, &id)).await?;
    Ok(no_store_json(serde_json::json!({
        "id": record.id,
        "title": record.title,
        "undone": record.undone,
    })))
}

/// `POST /api/ai/sessions/{id}/attachments?name=invoice.pdf` with the file's
/// bytes as the body. Extracted here, locally; answers with what the model
/// would be sent, so the user can see it first.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachQuery {
    name: String,
}

async fn attach_route(
    State(state): State<Host>,
    Path(id): Path<String>,
    query: Result<axum::extract::Query<AttachQuery>, axum::extract::rejection::QueryRejection>,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    let session = session_of(&state, &id)?;
    let axum::extract::Query(AttachQuery { name }) =
        query.map_err(|rejection| AppError::BadRequest(rejection.to_string()))?;
    let worker = session.clone();
    let Json(made) = compute(state.blocking_slots(), move || {
        worker
            .add_attachment(|id| super::attach::extract(id, &name, &body))
            .map_err(AppError::BadRequest)
    })
    .await?;
    Ok(no_store_json(serde_json::json!({
        "id": made.id,
        "name": made.name,
        "kind": made.kind,
        "text": made.text,
        "notes": made.notes,
        "image": made.image.is_some(),
    })))
}
