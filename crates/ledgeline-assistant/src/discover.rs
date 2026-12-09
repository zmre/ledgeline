//! What a configured server says about itself (plan 49 §2.4 item 6): which
//! models it serves and what the chosen one can do, so Settings never has to
//! ask the user whether their model "supports vision".
//!
//! - OpenAI-compatible: `GET {url}models`. `llama-server` adds a
//!   `capabilities` list per model (`"multimodal"` means it was started with
//!   a vision projector) and its context size at `GET /props`.
//! - Ollama: `GET {url}api/tags`, then `POST {url}api/show` for the model's
//!   `capabilities` (`tools`, `vision`) and `<arch>.context_length`.
//! - Hosted kinds: nothing is asked (it would be a request to a third party
//!   the user didn't make); their models are assumed to have tools and vision.
//!
//! Every request is bounded by a short timeout, follows no redirect, and its
//! body is capped before parsing.

use std::time::Duration;

use serde::Serialize;
use serde_json::{Value as Json, json};

use super::config::{Endpoint, Profile, ProviderKind};
use super::provider::{Capabilities, Http, NO_TLS};
use reqwest::Url;

/// The largest discovery answer read. A model list is a few KiB.
const MAX_BODY: usize = 1 << 20;

/// What a check of a profile found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Discovery {
    /// The server answered.
    pub(crate) reachable: bool,
    /// Whether the server was asked at all (hosted kinds are not).
    pub(crate) checked: bool,
    /// The models it serves, as it names them (at most 200).
    pub(crate) models: Vec<String>,
    /// Whether the profile's model is among them; `None` when unknown.
    pub(crate) model_found: Option<bool>,
    pub(crate) capabilities: Capabilities,
    /// A sentence for the user when something is off.
    pub(crate) message: Option<String>,
}

/// The discovery client: [`super::provider::http_client`]'s rules (and its
/// certificate fallback) plus a short total timeout.
pub(crate) fn client() -> Http {
    ledgeline_shell::http_client::build(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
    })
    .map_err(|_| NO_TLS)
}

async fn fetch_json(request: reqwest::RequestBuilder) -> Result<Json, String> {
    let response = request.send().await.map_err(|error| {
        if error.is_connect() {
            "nothing answered at that address".to_string()
        } else if error.is_timeout() {
            "the server took too long to answer".to_string()
        } else {
            "the request failed".to_string()
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("the server answered HTTP {}", status.as_u16()));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| "the answer was cut off".to_string())?;
    if bytes.len() > MAX_BODY {
        return Err("the answer was too large".to_string());
    }
    serde_json::from_slice(&bytes).map_err(|_| "the answer was not JSON".to_string())
}

fn with_key(request: reqwest::RequestBuilder, key: Option<&str>) -> reqwest::RequestBuilder {
    match key {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

/// The longest a whole discovery may take (it can be two or three
/// requests), so Settings never hangs on a server that accepts and stalls.
const DISCOVERY_DEADLINE: Duration = Duration::from_secs(12);

/// Check `profile`'s server. Never fails: a problem is reported in
/// [`Discovery::message`].
pub(crate) async fn discover(http: &Http, profile: &Profile, key: Option<&str>) -> Discovery {
    discover_at(http, profile.kind, &profile.url, Some(&profile.model), key).await
}

/// Check an endpoint that may not be saved yet (`POST /api/ai/discover`).
/// `model`, when given, is looked for among the server's models.
pub(crate) async fn discover_endpoint(
    http: &Http,
    endpoint: &Endpoint,
    model: Option<&str>,
    key: Option<&str>,
) -> Discovery {
    discover_at(http, endpoint.kind, &endpoint.url, model, key).await
}

async fn discover_at(
    http: &Http,
    kind: ProviderKind,
    url: &Url,
    model: Option<&str>,
    key: Option<&str>,
) -> Discovery {
    let ask = async {
        match (kind, http) {
            (ProviderKind::OpenaiCompatible, Ok(http)) => {
                openai_compatible(http, url, model, key).await
            }
            (ProviderKind::Ollama, Ok(http)) => ollama(http, url, model).await,
            (ProviderKind::OpenaiCompatible | ProviderKind::Ollama, Err(reason)) => {
                unreachable((*reason).to_string())
            }
            _ => hosted(key),
        }
    };
    tokio::time::timeout(DISCOVERY_DEADLINE, ask)
        .await
        .unwrap_or_else(|_| unreachable("the server took too long to answer".to_string()))
}

/// A hosted service is never asked (that would be a request to a third
/// party the user didn't make).
fn hosted(key: Option<&str>) -> Discovery {
    Discovery {
        capabilities: Capabilities {
            tools: true,
            vision: true,
            context_window: None,
        },
        message: key
            .is_none()
            .then(|| "Set an API key to use this service.".to_string()),
        ..Discovery::default()
    }
}

async fn openai_compatible(
    http: &reqwest::Client,
    base: &Url,
    model: Option<&str>,
    key: Option<&str>,
) -> Discovery {
    let Ok(url) = base.join("models") else {
        return unreachable("the URL can't be extended with /models".to_string());
    };
    let body = match fetch_json(with_key(http.get(url), key)).await {
        Ok(body) => body,
        Err(message) => return unreachable(message),
    };
    let (models, multimodal) = parse_openai_models(&body, model.unwrap_or_default());
    let listed = model.and_then(|model| parse_listed_model(&body, model));
    // llama-server serves `/props` at the server root, beside `/v1`. In
    // router mode (several models behind one server) it describes the router,
    // whose n_ctx is 0; the model's own entry in `/v1/models` is the truth.
    let context_window = match listed.as_ref().and_then(|found| found.context_window) {
        Some(window) => Some(window),
        None => match base.join("/props") {
            Ok(url) => fetch_json(with_key(http.get(url), key))
                .await
                .ok()
                .and_then(|props| parse_llama_props(&props)),
            Err(_) => None,
        },
    };
    let vision = multimodal
        .or_else(|| listed.as_ref().and_then(|found| found.vision))
        .unwrap_or(false);
    finish(
        models,
        model,
        Capabilities {
            // OpenAI-compatible servers take `tools`; whether the model uses
            // them well is the eval's question, not discovery's.
            tools: true,
            vision,
            context_window,
        },
    )
}

async fn ollama(http: &reqwest::Client, base: &Url, model: Option<&str>) -> Discovery {
    let Ok(tags) = base.join("api/tags") else {
        return unreachable("the URL can't be extended with /api/tags".to_string());
    };
    let models = match fetch_json(http.get(tags)).await {
        Ok(body) => body
            .get("models")
            .and_then(Json::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(|model| model.get("name").and_then(Json::as_str))
                    .take(200)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        Err(message) => return unreachable(message),
    };
    let show = match (model, base.join("api/show")) {
        (Some(model), Ok(url)) => fetch_json(http.post(url).json(&json!({ "model": model })))
            .await
            .ok(),
        _ => None,
    };
    let capabilities = show.as_ref().map(parse_ollama_show).unwrap_or_default();
    finish(models, model, capabilities)
}

fn unreachable(message: String) -> Discovery {
    Discovery {
        checked: true,
        message: Some(format!("Couldn't reach the server: {message}.")),
        ..Discovery::default()
    }
}

/// What a server's answer means for `model`; with no model picked yet only
/// the list is reported (capabilities are the model's, so they're unknown).
fn finish(models: Vec<String>, model: Option<&str>, capabilities: Capabilities) -> Discovery {
    let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) else {
        return Discovery {
            reachable: true,
            checked: true,
            models,
            model_found: None,
            capabilities,
            message: None,
        };
    };
    let model_found = (!models.is_empty()).then(|| models.iter().any(|name| name == model));
    let message = match model_found {
        Some(false) => Some(format!(
            "The server doesn't list a model named \"{model}\"."
        )),
        _ if !capabilities.tools => Some(
            "This model doesn't support tool calls, so it can only answer from what you type."
                .to_string(),
        ),
        _ => None,
    };
    Discovery {
        reachable: true,
        checked: true,
        models,
        model_found,
        capabilities,
        message,
    }
}

/// Model ids from an OpenAI `/models` body, and whether `model` is marked
/// multimodal (llama-server's extension), `None` when the server doesn't say.
fn parse_openai_models(body: &Json, model: &str) -> (Vec<String>, Option<bool>) {
    let ids = body
        .get("data")
        .and_then(Json::as_array)
        .map(|data| {
            data.iter()
                .filter_map(|entry| entry.get("id").and_then(Json::as_str))
                .take(200)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let multimodal = body
        .get("models")
        .and_then(Json::as_array)
        .and_then(|models| {
            let entry = models
                .iter()
                .find(|entry| {
                    ["name", "model", "id"]
                        .iter()
                        .any(|key| entry.get(key).and_then(Json::as_str) == Some(model))
                })
                .or_else(|| models.first().filter(|_| models.len() == 1))?;
            let capabilities = entry.get("capabilities")?.as_array()?;
            Some(
                capabilities
                    .iter()
                    .any(|c| c.as_str() == Some("multimodal")),
            )
        });
    (ids, multimodal)
}

/// A context size, or none: 0 is "not known" (a llama-server router's own
/// `/props`), never a window to fit a conversation into.
fn context(n: Option<u64>) -> Option<u32> {
    n.filter(|&n| n > 0).and_then(|n| u32::try_from(n).ok())
}

fn parse_llama_props(props: &Json) -> Option<u32> {
    if props.get("role").and_then(Json::as_str) == Some("router") {
        return None;
    }
    context(
        props
            .pointer("/default_generation_settings/n_ctx")
            .or_else(|| props.get("n_ctx"))
            .and_then(Json::as_u64),
    )
}

/// What a llama-server router says about one model in `/v1/models`.
#[derive(Debug, PartialEq, Eq)]
struct ListedModel {
    context_window: Option<u32>,
    vision: Option<bool>,
}

/// The model's entry in an OpenAI-style `/v1/models` body, read the way
/// llama-server's router writes it. The context it will actually run with
/// wins: `--ctx-size` in its launch arguments, then `meta.n_ctx` (a loaded
/// model), then `context_length` (what the model supports, which is the
/// default when no size is set).
fn parse_listed_model(body: &Json, model: &str) -> Option<ListedModel> {
    let entry = body
        .get("data")?
        .as_array()?
        .iter()
        .find(|entry| entry.get("id").and_then(Json::as_str) == Some(model))?;
    let launched = entry
        .pointer("/status/args")
        .and_then(Json::as_array)
        .and_then(|args| {
            args.windows(2)
                .find(|pair| matches!(pair[0].as_str(), Some("--ctx-size" | "-c")))
                .and_then(|pair| pair[1].as_str())
                .and_then(|n| n.parse::<u64>().ok())
        });
    let context_window = context(launched)
        .or_else(|| context(entry.pointer("/meta/n_ctx").and_then(Json::as_u64)))
        .or_else(|| context(entry.get("context_length").and_then(Json::as_u64)));
    let vision = entry
        .pointer("/architecture/input_modalities")
        .and_then(Json::as_array)
        .map(|kinds| kinds.iter().any(|kind| kind.as_str() == Some("image")));
    Some(ListedModel {
        context_window,
        vision,
    })
}

fn parse_ollama_show(show: &Json) -> Capabilities {
    let has = |name: &str| {
        show.get("capabilities")
            .and_then(Json::as_array)
            .is_some_and(|list| list.iter().any(|c| c.as_str() == Some(name)))
    };
    let context_window = context(show.get("model_info").and_then(Json::as_object).and_then(
        |info| {
            info.iter()
                .find(|(key, _)| key.ends_with(".context_length"))
                .and_then(|(_, value)| value.as_u64())
        },
    ));
    Capabilities {
        tools: has("tools"),
        vision: has("vision"),
        context_window,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llama_server_models_and_multimodal() {
        // Shape seen from llama.cpp build 12110 in the spike.
        let body = json!({
            "models": [{"name": "q30b", "model": "q30b", "capabilities": ["completion", "multimodal"]}],
            "object": "list",
            "data": [{"id": "q30b", "object": "model"}]
        });
        let (ids, multimodal) = parse_openai_models(&body, "q30b");
        assert_eq!(ids, vec!["q30b".to_string()]);
        assert_eq!(multimodal, Some(true));
        let body = json!({"data": [{"id": "gpt"}]});
        assert_eq!(
            parse_openai_models(&body, "gpt").1,
            None,
            "plain servers don't say"
        );
    }

    #[test]
    fn llama_props_context() {
        assert_eq!(
            parse_llama_props(&json!({"default_generation_settings": {"n_ctx": 32768}})),
            Some(32768)
        );
        assert_eq!(parse_llama_props(&json!({})), None);
    }

    #[test]
    fn ollama_show_capabilities() {
        let show = json!({
            "capabilities": ["completion", "tools", "vision"],
            "model_info": {"gemma3.context_length": 131072, "general.architecture": "gemma3"}
        });
        assert_eq!(
            parse_ollama_show(&show),
            Capabilities {
                tools: true,
                vision: true,
                context_window: Some(131_072)
            }
        );
        assert!(!parse_ollama_show(&json!({"capabilities": ["completion"]})).tools);
    }

    #[test]
    fn a_missing_model_is_reported() {
        let found = finish(
            vec!["a".into()],
            Some("b"),
            Capabilities {
                tools: true,
                ..Capabilities::default()
            },
        );
        assert_eq!(found.model_found, Some(false));
        assert!(
            found
                .message
                .as_deref()
                .is_some_and(|m| m.contains("\"b\""))
        );
        let fine = finish(
            vec!["b".into()],
            Some("b"),
            Capabilities {
                tools: true,
                ..Capabilities::default()
            },
        );
        assert_eq!(fine.message, None);
        let listed = finish(vec!["b".into()], None, Capabilities::default());
        assert_eq!(
            (listed.model_found, listed.message),
            (None, None),
            "no model picked yet"
        );
    }

    #[test]
    fn a_llama_server_router_is_read_per_model() {
        // `/props` on a router describes the router: n_ctx 0 is "not known".
        assert_eq!(
            parse_llama_props(
                &json!({"role": "router", "default_generation_settings": {"n_ctx": 0}})
            ),
            None
        );
        assert_eq!(
            parse_llama_props(&json!({"default_generation_settings": {"n_ctx": 0}})),
            None
        );
        assert_eq!(
            parse_llama_props(&json!({"default_generation_settings": {"n_ctx": 32768}})),
            Some(32_768)
        );
        let body = json!({"data": [
            {"id": "sized", "context_length": 262_144,
             "status": {"args": ["llama-server", "--ctx-size", "65536"]},
             "architecture": {"input_modalities": ["text", "image"]}},
            {"id": "loaded", "context_length": 262_144, "meta": {"n_ctx": 131_072},
             "architecture": {"input_modalities": ["text"]}},
            {"id": "default", "context_length": 262_144},
        ]});
        assert_eq!(
            parse_listed_model(&body, "sized"),
            Some(ListedModel {
                context_window: Some(65_536),
                vision: Some(true)
            }),
            "the size it was launched with wins over what the model supports"
        );
        assert_eq!(
            parse_listed_model(&body, "loaded"),
            Some(ListedModel {
                context_window: Some(131_072),
                vision: Some(false)
            })
        );
        assert_eq!(
            parse_listed_model(&body, "default"),
            Some(ListedModel {
                context_window: Some(262_144),
                vision: None
            })
        );
        assert_eq!(parse_listed_model(&body, "absent"), None);
    }

    /// Where no TLS client could be built, discovering a server that would be
    /// asked says so in a sentence; a hosted one (never asked) is unchanged.
    #[tokio::test]
    async fn no_http_client_is_reported_not_a_panic() {
        let url = Url::parse("http://127.0.0.1:9/v1/").expect("url");
        let http: Http = Err(NO_TLS);
        for kind in [ProviderKind::OpenaiCompatible, ProviderKind::Ollama] {
            let found = discover_at(&http, kind, &url, Some("m"), None).await;
            assert!(found.checked && !found.reachable, "{kind:?}");
            assert_eq!(
                found.message.as_deref(),
                Some(format!("Couldn't reach the server: {NO_TLS}.").as_str())
            );
        }
        let hosted = discover_at(&http, ProviderKind::Anthropic, &url, Some("m"), Some("k")).await;
        assert_eq!(hosted, super::hosted(Some("k")));
    }
}
