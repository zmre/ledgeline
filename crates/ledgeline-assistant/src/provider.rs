//! The one seam between the assistant and an LLM wire protocol (plan 49 §2).
//!
//! Everything past this file speaks our types — [`ChatRequest`],
//! [`ChatEvent`], [`ToolCall`] — never `genai`'s, so replacing the crate
//! (with rig, or async-openai plus a hand-written Anthropic adapter) is a
//! change to [`GenaiProvider`] alone.
//!
//! Cancellation is dropping the stream: the spike (§2.4) showed `llama-server`
//! logs `cancel task` and stops generating within ~40 ms of the connection
//! closing. The agent loop selects on its cancel signal and drops.
//!
//! Structured output goes through tool calls, never `response_format`: a
//! grammar-constrained run made one local model's output worse (§2.4).

use std::pin::Pin;
use std::sync::Arc;
#[cfg(any(test, feature = "test-fakes"))]
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use serde::Serialize;
use serde_json::Value as Json;

use super::config::{Profile, ProviderKind};

/// A stream of events for one model turn.
pub(crate) type EventStream = Pin<Box<dyn Stream<Item = Result<ChatEvent, ProviderError>> + Send>>;

/// What a model can do, as far as we know. Filled in by discovery
/// ([`super::discover`]); a hosted kind is assumed capable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Capabilities {
    pub(crate) tools: bool,
    pub(crate) vision: bool,
    /// Tokens, when the server says.
    pub(crate) context_window: Option<u32>,
}

/// An image sent to a vision model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Image {
    pub(crate) mime: String,
    pub(crate) base64: String,
}

/// A tool the model may call. The schema is JSON Schema for its arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub schema: Json,
}

/// A tool call the model made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Json,
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Message {
    User {
        text: String,
        images: Vec<Image>,
    },
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
    },
    ToolResult {
        call_id: String,
        content: String,
    },
}

/// One model turn's request.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ChatRequest {
    pub(crate) system: String,
    pub(crate) messages: Vec<Message>,
    pub(crate) tools: Vec<ToolSpec>,
}

/// What a turn streams back.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChatEvent {
    /// Answer text.
    Text(String),
    /// Thinking text, shown dimmed and never fed back.
    Reasoning(String),
    /// The turn's tool calls, complete, once at the end of the turn.
    ToolCalls(Vec<ToolCall>),
    /// Token counts, when the server reports them.
    Usage {
        prompt: Option<u32>,
        completion: Option<u32>,
    },
}

/// Why a turn failed, for the user. Never carries an API key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ProviderError {
    #[error("Couldn't reach the model server: {0}")]
    Unreachable(String),
    #[error("The model server refused the API key: {0}")]
    Auth(String),
    #[error("The model server answered with an error: {0}")]
    Server(String),
    #[error("{0}")]
    Other(String),
}

/// A chat model.
#[async_trait]
pub(crate) trait ChatProvider: Send + Sync {
    /// Start a turn. The stream ends when the turn does; dropping it cancels.
    async fn chat_stream(&self, request: ChatRequest) -> Result<EventStream, ProviderError>;
}

/// Builds a provider for a profile and its key. A seam so tests and e2e can
/// script a model with no network.
pub(crate) trait ProviderFactory: Send + Sync {
    fn build(
        &self,
        profile: &Profile,
        key: Option<String>,
    ) -> Result<Arc<dyn ChatProvider>, ProviderError>;
}

// ---------------------------------------------------------------------------
// genai
// ---------------------------------------------------------------------------

/// The HTTP client every model request goes through.
///
/// - No redirects: a local server answering with a redirect to the internet
///   would otherwise carry the conversation along.
/// - A connect timeout, and a generous read timeout between chunks (a local
///   model can take a minute to read a long prompt before the first token);
///   no total timeout, because a streamed answer legitimately runs long.
///
/// Trusts the OS certificate store, else the bundled roots
/// ([`ledgeline_shell::http_client::build`]); when neither builds, the client is
/// [`NO_TLS`] and every model request fails with that sentence instead of the
/// server panicking at startup.
pub(crate) fn http_client() -> Http {
    ledgeline_shell::http_client::build(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(300))
    })
    .map_err(|_| NO_TLS)
}

/// Why there is no HTTP client, phrased to follow "Couldn't reach the
/// server: ".
pub(crate) const NO_TLS: &str =
    "secure connections can't be set up on this computer (no TLS certificates could be loaded)";

/// An HTTP client, or why none could be built ([`NO_TLS`]).
pub(crate) type Http = Result<reqwest::Client, &'static str>;

/// The real factory: `genai` over [`http_client`].
pub(crate) struct GenaiFactory {
    http: Http,
}

impl GenaiFactory {
    pub(crate) fn new(http: Http) -> Self {
        Self { http }
    }
}

impl ProviderFactory for GenaiFactory {
    fn build(
        &self,
        profile: &Profile,
        key: Option<String>,
    ) -> Result<Arc<dyn ChatProvider>, ProviderError> {
        use genai::adapter::AdapterKind;
        use genai::resolver::{AuthData, Endpoint, ServiceTargetResolver};
        use genai::{ModelIden, ServiceTarget};

        let adapter = match profile.kind {
            ProviderKind::OpenaiCompatible | ProviderKind::Openai => AdapterKind::OpenAI,
            ProviderKind::Ollama => AdapterKind::Ollama,
            ProviderKind::Anthropic => AdapterKind::Anthropic,
            ProviderKind::Gemini => AdapterKind::Gemini,
            ProviderKind::Openrouter => AdapterKind::OpenRouter,
        };
        if profile.kind.needs_key() && key.is_none() {
            return Err(ProviderError::Auth(
                "no API key is set for this profile".to_string(),
            ));
        }
        let http = self
            .http
            .clone()
            .map_err(|reason| ProviderError::Unreachable(reason.to_string()))?;
        let endpoint = profile.url.to_string();
        // A local server usually wants no key; genai's OpenAI adapter sends a
        // bearer regardless, and servers ignore an unused one.
        let auth = key.unwrap_or_else(|| "no-key".to_string());
        let resolver = ServiceTargetResolver::from_resolver_fn(
            move |target: ServiceTarget| -> Result<ServiceTarget, genai::resolver::Error> {
                Ok(ServiceTarget {
                    endpoint: Endpoint::from_owned(endpoint.clone()),
                    auth: AuthData::from_single(auth.clone()),
                    model: ModelIden::new(adapter, target.model.model_name),
                })
            },
        );
        let client = genai::Client::builder()
            .with_reqwest(http)
            .with_service_target_resolver(resolver)
            .build()
            .map_err(|error| {
                ProviderError::Other(format!("Couldn't set up the model client: {error}"))
            })?;
        Ok(Arc::new(GenaiProvider {
            client,
            model: profile.model.clone(),
        }))
    }
}

struct GenaiProvider {
    client: genai::Client,
    model: String,
}

fn to_genai(request: ChatRequest) -> genai::chat::ChatRequest {
    use genai::chat::{
        ChatMessage, ContentPart, MessageContent, Tool, ToolCall as GToolCall, ToolResponse,
    };
    let messages = request
        .messages
        .into_iter()
        .flat_map(|message| -> Vec<ChatMessage> {
            match message {
                Message::User { text, images } if images.is_empty() => {
                    vec![ChatMessage::user(text)]
                }
                Message::User { text, images } => {
                    let parts = std::iter::once(ContentPart::from_text(text))
                        .chain(images.into_iter().map(|image| {
                            ContentPart::from_binary_base64(image.mime, image.base64, None)
                        }))
                        .collect::<Vec<_>>();
                    vec![ChatMessage::user(MessageContent::from_parts(parts))]
                }
                Message::Assistant { text, tool_calls } if tool_calls.is_empty() => {
                    vec![ChatMessage::assistant(text)]
                }
                Message::Assistant { text, tool_calls } => {
                    let calls = tool_calls
                        .into_iter()
                        .map(|call| GToolCall {
                            call_id: call.id,
                            fn_name: call.name,
                            fn_arguments: call.arguments,
                            thought_signatures: None,
                        })
                        .collect::<Vec<_>>();
                    let mut out = Vec::new();
                    if !text.trim().is_empty() {
                        out.push(ChatMessage::assistant(text));
                    }
                    out.push(ChatMessage::from(calls));
                    out
                }
                Message::ToolResult { call_id, content } => {
                    vec![ChatMessage::from(ToolResponse::new(call_id, content))]
                }
            }
        })
        .collect::<Vec<_>>();
    let tools = request
        .tools
        .into_iter()
        .map(|tool| {
            Tool::new(tool.name)
                .with_description(tool.description)
                .with_schema(tool.schema)
        })
        .collect::<Vec<_>>();
    let mut out = genai::chat::ChatRequest::new(messages).with_system(request.system);
    if !tools.is_empty() {
        out = out.with_tools(tools);
    }
    out
}

/// genai's error, as ours: the variant from the status, the text from its
/// `Display` (which names the URL and status, never the key).
fn from_genai(error: &genai::Error) -> ProviderError {
    let text = error.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("401") || lower.contains("403") || lower.contains("unauthorized") {
        ProviderError::Auth(text)
    } else if lower.contains("connect") || lower.contains("dns") || lower.contains("timed out") {
        ProviderError::Unreachable(text)
    } else {
        ProviderError::Server(text)
    }
}

#[async_trait]
impl ChatProvider for GenaiProvider {
    async fn chat_stream(&self, request: ChatRequest) -> Result<EventStream, ProviderError> {
        use genai::chat::{ChatOptions, ChatStreamEvent, ContentPart};
        let options = ChatOptions::default()
            .with_capture_content(true)
            .with_capture_tool_calls(true)
            .with_capture_usage(true)
            .with_normalize_reasoning_content(true)
            .with_temperature(0.2);
        let response = self
            .client
            .exec_chat_stream(&self.model, to_genai(request), Some(&options))
            .await
            .map_err(|error| from_genai(&error))?;
        let stream = response
            .stream
            .map(|event| -> Vec<Result<ChatEvent, ProviderError>> {
                match event {
                    Ok(ChatStreamEvent::Chunk(chunk)) => vec![Ok(ChatEvent::Text(chunk.content))],
                    Ok(ChatStreamEvent::ReasoningChunk(chunk)) => {
                        vec![Ok(ChatEvent::Reasoning(chunk.content))]
                    }
                    Ok(ChatStreamEvent::End(end)) => {
                        let calls = end
                            .captured_content
                            .map(|content| {
                                content
                                    .into_parts()
                                    .into_iter()
                                    .filter_map(|part| match part {
                                        ContentPart::ToolCall(call) => Some(ToolCall {
                                            id: call.call_id,
                                            name: call.fn_name,
                                            arguments: call.fn_arguments,
                                        }),
                                        _ => None,
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let usage = end.captured_usage.map(|usage| ChatEvent::Usage {
                            prompt: usage.prompt_tokens.and_then(|n| u32::try_from(n).ok()),
                            completion: usage.completion_tokens.and_then(|n| u32::try_from(n).ok()),
                        });
                        (!calls.is_empty())
                            .then(|| ChatEvent::ToolCalls(calls))
                            .into_iter()
                            .chain(usage)
                            .map(Ok)
                            .collect()
                    }
                    Ok(_) => Vec::new(),
                    Err(error) => vec![Err(from_genai(&error))],
                }
            })
            .flat_map(futures::stream::iter);
        Ok(Box::pin(stream))
    }
}

// ---------------------------------------------------------------------------
// The scripted fake
// ---------------------------------------------------------------------------

/// One scripted model turn: what the fake answers to the next request.
#[cfg(any(test, feature = "test-fakes"))]
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptedTurn {
    /// Stream this text (in a few chunks) and end.
    Text(String),
    /// Ask for these tool calls and end.
    Calls(Vec<ToolCall>),
    /// Fail the turn.
    Fail(String),
}

#[cfg(any(test, feature = "test-fakes"))]
impl ScriptedTurn {
    /// A turn from JSON, for the e2e bridge and the integration tests:
    /// `{"text": "…"}`, `{"calls": [{"name": "…", "arguments": {…}}]}` or
    /// `{"fail": "…"}`.
    #[must_use]
    pub fn from_json(turn: &Json) -> Option<Self> {
        if let Some(text) = turn.get("text").and_then(Json::as_str) {
            return Some(Self::Text(text.to_string()));
        }
        if let Some(message) = turn.get("fail").and_then(Json::as_str) {
            return Some(Self::Fail(message.to_string()));
        }
        let calls = turn.get("calls")?.as_array()?;
        Some(Self::Calls(
            calls
                .iter()
                .enumerate()
                .map(|(index, call)| ToolCall {
                    id: call
                        .get("id")
                        .and_then(Json::as_str)
                        .map_or_else(|| format!("scripted-{index}"), str::to_string),
                    name: call
                        .get("name")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    arguments: call.get("arguments").cloned().unwrap_or(Json::Null),
                })
                .collect(),
        ))
    }

    /// Default call ids made unique per step (`scripted-<step>-<n>`), so a
    /// conversation's calls never share an id with an earlier round's.
    fn with_step_ids(self, step: usize) -> Self {
        match self {
            Self::Calls(calls) => Self::Calls(
                calls
                    .into_iter()
                    .enumerate()
                    .map(|(index, call)| ToolCall {
                        id: if call.id == format!("scripted-{index}") {
                            format!("scripted-{step}-{index}")
                        } else {
                            call.id
                        },
                        ..call
                    })
                    .collect(),
            ),
            other => other,
        }
    }
}

/// A model that answers from a script, recording every request it saw. For
/// the server's tests and the e2e bridge; it reaches no network.
#[cfg(any(test, feature = "test-fakes"))]
#[derive(Default)]
pub struct ScriptedProvider {
    /// Answered in order, one per request, across every session.
    turns: Mutex<std::collections::VecDeque<ScriptedTurn>>,
    /// Or, when not empty: conversations picked by the user's message.
    keyed: Vec<Conversation>,
    seen: Mutex<Vec<ChatRequest>>,
}

/// One scripted exchange of an `LEDGELINE_AI_FAKE` script: the model turns
/// answering a user message that contains `when`.
#[cfg(any(test, feature = "test-fakes"))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Conversation {
    /// Lowercased; matched as a substring of the lowercased user message.
    when: String,
    turns: Vec<ScriptedTurn>,
}

#[cfg(any(test, feature = "test-fakes"))]
impl ScriptedProvider {
    pub fn new(turns: impl IntoIterator<Item = ScriptedTurn>) -> Self {
        Self {
            turns: Mutex::new(turns.into_iter().collect()),
            ..Self::default()
        }
    }

    /// A provider from an `LEDGELINE_AI_FAKE` script (the e2e bridge).
    ///
    /// # Format
    ///
    /// Either a JSON array of turns, answered in order across every
    /// conversation (as [`crate::Host::with_scripted_ai`] takes them):
    ///
    /// ```json
    /// [{"text": "Hello."}]
    /// ```
    ///
    /// or, so parallel specs can't take each other's turns, an object of
    /// conversations picked by the user's message:
    ///
    /// ```json
    /// {"conversations": [
    ///   {"when": "net worth",
    ///    "turns": [
    ///      {"calls": [{"name": "hledger", "arguments": {"command": "balance"}}]},
    ///      {"calls": [{"name": "show_chart", "arguments": {"dataset": "d1", "kind": "bar"}}]},
    ///      {"text": "Here it is."}]}
    /// ]}
    /// ```
    ///
    /// A turn is `{"text": "…"}` (streamed word by word), `{"calls": [{"name":
    /// "…", "arguments": {…}, "id"?: "…"}]}` (tool calls, run by the real
    /// tools under the real tier checks) or `{"fail": "…"}` (a provider
    /// error). For each request the provider takes the conversation's last
    /// user message, picks the first conversation whose `when` it contains
    /// (case-insensitive), and answers with the turn numbered by how many
    /// model turns that message already has; past the end, or with no match,
    /// it answers a short text saying so. Stateless, so retries and parallel
    /// sessions see the same script.
    ///
    /// # Errors
    /// A sentence naming what's wrong with the script.
    /// # Errors
    /// A script that isn't one, with why.
    pub fn from_script(script: &Json) -> Result<Self, String> {
        let turns = |list: &Json, at: &str| -> Result<Vec<ScriptedTurn>, String> {
            list.as_array()
                .ok_or_else(|| format!("{at}: turns must be an array"))?
                .iter()
                .enumerate()
                .map(|(index, turn)| {
                    ScriptedTurn::from_json(turn).ok_or_else(|| {
                        format!("{at}, turn {index}: expected {{\"text\"}}, {{\"calls\"}} or {{\"fail\"}}")
                    })
                })
                .collect()
        };
        if script.is_array() {
            return Ok(Self::new(turns(script, "script")?));
        }
        let conversations = script
            .get("conversations")
            .and_then(Json::as_array)
            .ok_or_else(|| {
                "a script is an array of turns or {\"conversations\": [...]}".to_string()
            })?;
        let keyed = conversations
            .iter()
            .enumerate()
            .map(|(index, conversation)| {
                let at = format!("conversation {index}");
                let when = conversation
                    .get("when")
                    .and_then(Json::as_str)
                    .filter(|when| !when.trim().is_empty())
                    .ok_or_else(|| format!("{at}: \"when\" must be a non-empty string"))?;
                let turns = turns(conversation.get("turns").unwrap_or(&Json::Null), &at)?
                    .into_iter()
                    .enumerate()
                    .map(|(step, turn)| turn.with_step_ids(step))
                    .collect();
                Ok(Conversation {
                    when: when.trim().to_lowercase(),
                    turns,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self {
            keyed,
            ..Self::default()
        })
    }

    /// The keyed script's answer to `request`.
    fn keyed_turn(&self, request: &ChatRequest) -> ScriptedTurn {
        let last_user = request
            .messages
            .iter()
            .rposition(|message| matches!(message, Message::User { .. }));
        let (text, step) = match last_user {
            Some(at) => {
                let Message::User { text, .. } = &request.messages[at] else {
                    unreachable!("rposition found a user message")
                };
                let step = request.messages[at..]
                    .iter()
                    .filter(|message| matches!(message, Message::Assistant { .. }))
                    .count();
                (text.to_lowercase(), step)
            }
            None => (String::new(), 0),
        };
        match self
            .keyed
            .iter()
            .find(|conversation| text.contains(&conversation.when))
        {
            Some(conversation) => conversation
                .turns
                .get(step)
                .cloned()
                .unwrap_or_else(|| ScriptedTurn::Text("(the script has ended)".to_string())),
            None => {
                ScriptedTurn::Text("(no scripted conversation matches this message)".to_string())
            }
        }
    }

    /// Every request so far, oldest first.
    #[cfg(test)]
    pub(crate) fn seen(&self) -> Vec<ChatRequest> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(any(test, feature = "test-fakes"))]
#[async_trait]
impl ChatProvider for ScriptedProvider {
    async fn chat_stream(&self, request: ChatRequest) -> Result<EventStream, ProviderError> {
        let turn = if self.keyed.is_empty() {
            self.turns
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()
                .unwrap_or_else(|| ScriptedTurn::Text("(the script has ended)".to_string()))
        } else {
            self.keyed_turn(&request)
        };
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        let events: Vec<Result<ChatEvent, ProviderError>> = match turn {
            ScriptedTurn::Text(text) => {
                let words: Vec<String> = text.split_inclusive(' ').map(str::to_string).collect();
                words
                    .into_iter()
                    .map(|word| Ok(ChatEvent::Text(word)))
                    .collect()
            }
            ScriptedTurn::Calls(calls) => vec![Ok(ChatEvent::ToolCalls(calls))],
            ScriptedTurn::Fail(message) => vec![Err(ProviderError::Server(message))],
        };
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

/// A factory handing out one shared [`ScriptedProvider`].
#[cfg(any(test, feature = "test-fakes"))]
pub(crate) struct ScriptedFactory(pub(crate) Arc<ScriptedProvider>);

#[cfg(any(test, feature = "test-fakes"))]
impl ProviderFactory for ScriptedFactory {
    fn build(
        &self,
        _profile: &Profile,
        _key: Option<String>,
    ) -> Result<Arc<dyn ChatProvider>, ProviderError> {
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(text: &str) -> Message {
        Message::User {
            text: text.into(),
            images: vec![],
        }
    }

    #[tokio::test]
    async fn a_keyed_script_answers_by_message_and_step() {
        let provider = ScriptedProvider::from_script(&json!({"conversations": [
            {"when": "Net Worth", "turns": [
                {"calls": [{"name": "accounts", "arguments": {}}]},
                {"text": "done"}
            ]},
            {"when": "hello", "turns": [{"text": "hi"}]}
        ]}))
        .expect("script");
        let ask = |messages: Vec<Message>| ChatRequest {
            messages,
            ..ChatRequest::default()
        };
        let first = provider.keyed_turn(&ask(vec![user("what is my net worth?")]));
        assert!(matches!(&first, ScriptedTurn::Calls(calls) if calls[0].id == "scripted-0-0"));
        let call = ToolCall {
            id: "scripted-0-0".into(),
            name: "accounts".into(),
            arguments: json!({}),
        };
        let second = provider.keyed_turn(&ask(vec![
            user("what is my net worth?"),
            Message::Assistant {
                text: String::new(),
                tool_calls: vec![call],
            },
            Message::ToolResult {
                call_id: "scripted-0-0".into(),
                content: "x".into(),
            },
        ]));
        assert_eq!(second, ScriptedTurn::Text("done".into()));
        // A later message picks its own conversation; the earlier one stays put.
        let third = provider.keyed_turn(&ask(vec![
            user("what is my net worth?"),
            Message::Assistant {
                text: "done".into(),
                tool_calls: vec![],
            },
            user("hello again"),
        ]));
        assert_eq!(third, ScriptedTurn::Text("hi".into()));
        assert!(
            matches!(provider.keyed_turn(&ask(vec![user("?")])), ScriptedTurn::Text(t) if t.contains("no scripted"))
        );
    }

    #[test]
    fn bad_scripts_are_named() {
        assert!(ScriptedProvider::from_script(&json!([{"text": "a"}])).is_ok());
        for bad in [
            json!({}),
            json!({"conversations": [{"turns": []}]}),
            json!([{"say": "x"}]),
        ] {
            assert!(ScriptedProvider::from_script(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_sample_e2e_script_parses() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/ai-e2e/script.json"
        );
        let text = std::fs::read_to_string(path).expect("fixtures/ai-e2e/script.json");
        let script: Json = serde_json::from_str(&text).expect("JSON");
        let provider = ScriptedProvider::from_script(&script).expect("a valid script");
        assert!(provider.keyed.len() >= 2);
    }

    #[test]
    fn our_messages_map_onto_genai_in_order() {
        let request = ChatRequest {
            system: "sys".to_string(),
            messages: vec![
                Message::User {
                    text: "q".to_string(),
                    images: vec![],
                },
                Message::Assistant {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "c1".to_string(),
                        name: "accounts".to_string(),
                        arguments: json!({}),
                    }],
                },
                Message::ToolResult {
                    call_id: "c1".to_string(),
                    content: "assets".to_string(),
                },
                Message::User {
                    text: "and this".to_string(),
                    images: vec![Image {
                        mime: "image/png".to_string(),
                        base64: "AAAA".to_string(),
                    }],
                },
            ],
            tools: vec![ToolSpec {
                name: "accounts".to_string(),
                description: "d".to_string(),
                schema: json!({"type": "object"}),
            }],
        };
        let out = to_genai(request);
        assert_eq!(out.system.as_deref(), Some("sys"));
        assert_eq!(
            out.messages.len(),
            4,
            "an empty assistant text adds no message"
        );
        assert_eq!(out.tools.as_ref().map(Vec::len), Some(1));
    }

    #[tokio::test]
    async fn the_scripted_provider_follows_its_script() {
        let provider = ScriptedProvider::new([
            ScriptedTurn::Calls(vec![ToolCall {
                id: "1".into(),
                name: "t".into(),
                arguments: json!({}),
            }]),
            ScriptedTurn::Text("hello there".to_string()),
        ]);
        let first: Vec<_> = provider
            .chat_stream(ChatRequest::default())
            .await
            .expect("turn")
            .collect()
            .await;
        assert!(matches!(&first[..], [Ok(ChatEvent::ToolCalls(calls))] if calls.len() == 1));
        let second: Vec<_> = provider
            .chat_stream(ChatRequest::default())
            .await
            .expect("turn")
            .collect()
            .await;
        let text: String = second
            .into_iter()
            .filter_map(|event| match event {
                Ok(ChatEvent::Text(text)) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(text, "hello there");
        assert_eq!(provider.seen().len(), 2);
    }

    /// Where no TLS client could be built, a model request is a sentence,
    /// not a panic.
    #[test]
    fn no_http_client_is_an_unreachable_server() {
        use super::super::config::{ProfileId, ProfileInput};
        let profile = Profile::check(
            ProfileId::parse("c").expect("id"),
            &ProfileInput {
                name: "C".into(),
                kind: "anthropic".into(),
                model: "m".into(),
                ..ProfileInput::default()
            },
        )
        .expect("profile");
        let factory = GenaiFactory::new(Err(NO_TLS));
        let Err(error) = factory.build(&profile, Some("k".into())) else {
            panic!("built a provider with no HTTP client");
        };
        assert!(matches!(error, ProviderError::Unreachable(_)));
        assert_eq!(
            error.to_string(),
            format!("Couldn't reach the model server: {NO_TLS}")
        );
    }

    #[test]
    fn a_hosted_profile_without_a_key_is_refused() {
        use super::super::config::{ProfileId, ProfileInput};
        let profile = Profile::check(
            ProfileId::parse("c").expect("id"),
            &ProfileInput {
                name: "C".into(),
                kind: "anthropic".into(),
                model: "m".into(),
                ..ProfileInput::default()
            },
        )
        .expect("profile");
        let factory = GenaiFactory::new(http_client());
        assert!(matches!(
            factory.build(&profile, None),
            Err(ProviderError::Auth(_))
        ));
        assert!(factory.build(&profile, Some("k".into())).is_ok());
    }
}
