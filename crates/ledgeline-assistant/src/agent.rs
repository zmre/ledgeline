//! The agent loop (plan 49 WP2): send, stream, dispatch tool calls, repeat,
//! within the profile's tool-round limit, a context budget and the
//! session's tier.
//!
//! The loop is ours, not a library's, because the rules live here: which
//! tools the model sees, what a tool result may send, when to stop.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::oneshot;

use super::config::Network;
use super::provider::{ChatEvent, ChatRequest, Image, Message, ToolCall};
use super::session::{ChatSession, EventBody, TurnEnd};
use super::tools::{self, Budget, Tool, ToolContext};
use crate::Host;

/// How long one tool may run.
const TOOL_TIMEOUT: Duration = Duration::from_secs(60);

/// The context window assumed when the server doesn't say: small for a
/// local server (safe), large for a hosted one.
fn window(session: &ChatSession) -> u32 {
    session
        .capabilities
        .context_window
        // 0 is "not known" (older discovery stored a llama-server router's 0).
        .filter(|&window| window > 0)
        .unwrap_or(match session.profile.network {
            Network::Local => 8_192,
            Network::Hosted => 128_000,
        })
}

/// Rough size of a message, in bytes of text.
fn message_bytes(message: &Message) -> usize {
    match message {
        Message::User { text, images } => text.len() + images.len() * 3_000,
        Message::Assistant { text, tool_calls } => {
            text.len()
                + tool_calls
                    .iter()
                    .map(|call| call.name.len() + call.arguments.to_string().len())
                    .sum::<usize>()
        }
        Message::ToolResult { content, .. } => content.len(),
    }
}

/// How many times one turn asks again after an empty reply.
pub(crate) const EMPTY_RETRIES: u32 = 2;

/// What the model is told after an empty reply. Local servers drop a tool
/// call they can't parse (Ollama's gemma4 parser, on an unquoted value) and
/// send nothing, so the usual cause is named.
pub(crate) const EMPTY_NUDGE: &str = "Your last reply was empty: no text and no tool call \
reached {app}. If you called a tool, the call couldn't be read and was dropped. Call it \
again with arguments that are valid JSON matching the tool's schema: every string value in \
double quotes (\"op\": \"set_posting_account\", not op:set_posting_account), and nothing \
nested that the schema doesn't show. Otherwise, answer the user.";

/// Added to the last request of a turn, when the tool rounds are used up:
/// a model still researching would otherwise call tools that won't run and
/// end with no answer at all. Sent with that request only, never kept.
pub(crate) const LAST_ROUND: &str = "That was the last tool round for this message: tools \
won't run any more. Answer the user now with what you found. If the task isn't finished, say \
what is done, what is left, and what you'd do next.";

/// What the model is told when it announced a next step and stopped.
pub(crate) const STALLED_NUDGE: &str = "You said what you'd do next but didn't call a tool, \
so nothing ran. If you meant to call one, call it now. Otherwise, give your answer.";

fn is_exchange_start(message: &Message) -> bool {
    // The empty-reply nudge is sent with the host's name filled in: compare
    // up to it.
    let (nudge, _) = EMPTY_NUDGE.split_once("{app}").unwrap_or((EMPTY_NUDGE, ""));
    matches!(message, Message::User { text, .. } if !text.starts_with(nudge) && text != STALLED_NUDGE)
}

/// Whether a reply with no tool call ends by announcing one: its last line
/// ends with a colon ("Now let me check the purchase:"), or its last
/// sentence says what it will do now ("Let me show the transaction."). A
/// local server that can't parse a tool call may pass its text through
/// and drop the call, so the turn ends on a promise.
pub(crate) fn announces_next_step(text: &str) -> bool {
    let Some(line) = text.lines().map(str::trim).rfind(|line| !line.is_empty()) else {
        return false;
    };
    if line.ends_with(':') {
        return true;
    }
    if line.ends_with('?') {
        return false;
    }
    let sentence = line
        .trim_end_matches(['.', '!'])
        .rsplit(['.', '!'])
        .next()
        .unwrap_or(line)
        .trim()
        .to_lowercase()
        .replace(['*', '_', '`'], "");
    let sentence = sentence.trim_start_matches(['-', ' ']);
    if sentence.starts_with("let me know") {
        return false;
    }
    [
        "let me ",
        "now let me ",
        "now i'll ",
        "now i will ",
        "next, i'll ",
        "next i'll ",
        "i'll now ",
        "i will now ",
        "i'll start by ",
        "i'll begin by ",
    ]
    .iter()
    .any(|start| sentence.starts_with(start))
}

/// What an earlier tool result becomes when the conversation must shrink.
pub(crate) const ELIDED: &str = "[Earlier tool result left out to fit the model's context. Call the tool again if you need it.]";

/// The transcript made to fit `max_bytes`, and how many whole exchanges had
/// to be left out.
///
/// Earlier tool results go first, oldest first: they are most of the bytes,
/// and a tool can be called again, while the user's words and the
/// assistant's answers (a plan it proposed, a question it asked) are what a
/// follow-up like "yes, do it" refers to. Only when that isn't enough are
/// whole exchanges dropped from the front (an exchange starts at a user
/// message, so a result is never separated from its call). The current
/// exchange is always kept whole.
pub(crate) fn fit(transcript: &[Message], max_bytes: usize) -> (Vec<Message>, usize) {
    let total = |messages: &[Message]| messages.iter().map(message_bytes).sum::<usize>();
    let mut messages = transcript.to_vec();
    if total(&messages) <= max_bytes {
        return (messages, 0);
    }
    let current = messages.iter().rposition(is_exchange_start).unwrap_or(0);
    for index in 0..current {
        if total(&messages) <= max_bytes {
            break;
        }
        if let Message::ToolResult { content, .. } = &mut messages[index]
            && content.len() > ELIDED.len()
        {
            *content = ELIDED.to_string();
        }
    }
    let starts: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| is_exchange_start(message))
        .map(|(index, _)| index)
        .collect();
    let from = starts
        .iter()
        .copied()
        .find(|&start| total(&messages[start..]) <= max_bytes)
        .or_else(|| starts.last().copied())
        .unwrap_or(0);
    let dropped = starts.iter().filter(|&&start| start < from).count();
    (messages.split_off(from), dropped)
}

/// Tool results sent to the model are clipped to the budget; the chat's
/// disclosure shows exactly the clipped bytes.
fn clip_result(content: &str, budget: Budget) -> String {
    tools::clip(content, budget.max_bytes).0
}

/// One user message to answer.
pub(crate) struct Turn {
    /// From [`ChatSession::begin_turn`].
    pub(crate) number: u32,
    pub(crate) text: String,
    pub(crate) images: Vec<Image>,
    /// Fires when the user stops the turn.
    pub(crate) cancel: oneshot::Receiver<()>,
}

/// One user message, start to finish. Logs everything it does on the
/// session; ends the turn on every path.
pub(crate) async fn run_turn(
    state: Host,
    session: Arc<ChatSession>,
    tools: Vec<Arc<dyn Tool>>,
    system: String,
    turn: Turn,
) {
    let Turn {
        number: turn,
        text,
        images,
        mut cancel,
    } = turn;
    session.log(EventBody::TurnStart {
        turn,
        text: text.clone(),
    });
    session.push_message(Message::User { text, images });
    // A profile allowing no tool rounds offers no tools at all, not even
    // the docs: the model answers from its own knowledge in one step.
    let rounds = session.profile.max_tool_rounds;
    let tools = if rounds > 0
        && (session.capabilities.tools || session.profile.network == Network::Hosted)
    {
        tools::for_tier(&tools, session.tier())
    } else {
        Vec::new()
    };
    let window = window(&session);
    let budget = Budget::for_window(window);
    // System prompt and tool specs come out of the same window.
    let fixed = system.len()
        + tools
            .iter()
            .map(|tool| tool.description().len() + tool.schema().to_string().len())
            .sum::<usize>();
    let history_bytes = (usize::try_from(window)
        .unwrap_or(usize::MAX)
        .saturating_mul(3))
    .saturating_sub(fixed)
    .max(budget.max_bytes * 2);
    let ctx = ToolContext {
        state,
        session: session.clone(),
        budget,
    };

    // `rounds` rounds of tool calls, then one more request for the answer.
    // Tools stay offered on that last request (some providers refuse a
    // transcript with tool calls but no tools), but its calls aren't run.
    let mut told = 0;
    let mut empties = 0;
    let mut nudged = false;
    for step in 0..=rounds {
        let (mut messages, dropped) = fit(&session.transcript(), history_bytes);
        if step == rounds && rounds > 0 {
            messages.push(Message::User {
                text: LAST_ROUND.to_string(),
                images: Vec::new(),
            });
        }
        if dropped > told {
            // Once per turn, and again only if more had to go.
            told = dropped;
            session.log(EventBody::Trimmed { dropped });
        }
        let request = ChatRequest {
            system: system.clone(),
            messages,
            tools: tools
                .iter()
                .map(|tool| tools::spec_for(&**tool, ctx.state.prompt()))
                .collect(),
        };
        let asked = std::time::Instant::now();
        // `biased`, cancel first: a cancel that has landed always wins.
        let started = tokio::select! {
            biased;
            _ = &mut cancel => return session.end_turn(TurnEnd::Cancelled),
            started = session.provider.chat_stream(request) => started,
        };
        let mut stream = match started {
            Ok(stream) => stream,
            Err(error) => {
                session.log(EventBody::Error {
                    message: error.to_string(),
                });
                return session.end_turn(TurnEnd::Error);
            }
        };
        let mut answer = String::new();
        let mut calls: Vec<ToolCall> = Vec::new();
        let mut tokens = (None, None);
        loop {
            let event = tokio::select! {
                biased;
                _ = &mut cancel => {
                    drop(stream);
                    if !answer.is_empty() {
                        session.push_message(Message::Assistant { text: answer, tool_calls: Vec::new() });
                    }
                    return session.end_turn(TurnEnd::Cancelled);
                }
                event = stream.next() => event,
            };
            match event {
                None => break,
                Some(Ok(ChatEvent::Text(text))) => {
                    answer.push_str(&text);
                    session.log(EventBody::Text { text });
                }
                Some(Ok(ChatEvent::Reasoning(text))) => session.log(EventBody::Reasoning { text }),
                Some(Ok(ChatEvent::ToolCalls(more))) => calls.extend(more),
                Some(Ok(ChatEvent::Usage { prompt, completion })) => tokens = (prompt, completion),
                Some(Err(error)) => {
                    session.log(EventBody::Error {
                        message: error.to_string(),
                    });
                    return session.end_turn(TurnEnd::Error);
                }
            }
        }
        session.log(EventBody::Usage {
            prompt_tokens: tokens.0,
            completion_tokens: tokens.1,
            ms: u64::try_from(asked.elapsed().as_millis()).unwrap_or(u64::MAX),
        });
        // Some servers leave ids empty; the result must still pair with its call.
        let calls: Vec<ToolCall> = calls
            .into_iter()
            .enumerate()
            .map(|(index, call)| ToolCall {
                id: if call.id.is_empty() {
                    format!("call-{turn}-{index}")
                } else {
                    call.id
                },
                ..call
            })
            .collect();
        if calls.is_empty() && answer.trim().is_empty() {
            // Nothing to keep: an empty assistant message is refused by some
            // providers. Ask again while rounds remain; each retry is a round.
            let retried = step < rounds && empties < EMPTY_RETRIES;
            session.log(EventBody::EmptyReply { retried });
            if retried {
                empties += 1;
                session.push_message(Message::User {
                    text: ctx.state.prompt().fill(EMPTY_NUDGE),
                    images: Vec::new(),
                });
                continue;
            }
            session.log(EventBody::Error {
                message: "The model sent an empty reply. If it was calling a tool, its server \
                          couldn't read the call. Try again, or try another model."
                    .to_string(),
            });
            return session.end_turn(TurnEnd::Error);
        }
        session.push_message(Message::Assistant {
            text: answer.clone(),
            tool_calls: calls.clone(),
        });
        if step == rounds && !calls.is_empty() {
            // Out of rounds: answer each call (unrun) so the transcript stays
            // well formed for the next message.
            for call in calls {
                session.push_message(Message::ToolResult {
                    call_id: call.id,
                    content: "error: not run; this message's tool rounds are used up".to_string(),
                });
            }
            break;
        }
        if calls.is_empty() && step < rounds && !nudged && announces_next_step(&answer) {
            // Once a turn: a model that only talks this way isn't stuck.
            nudged = true;
            session.log(EventBody::Stalled);
            session.push_message(Message::User {
                text: STALLED_NUDGE.to_string(),
                images: Vec::new(),
            });
            continue;
        }
        if calls.is_empty() {
            let known = super::verify::known(&session.transcript(), &session.datasets.all());
            let numbers = super::verify::unverified(&answer, &known);
            if !numbers.is_empty() {
                session.log(EventBody::Unverified { numbers });
            }
            return session.end_turn(TurnEnd::Done);
        }
        for (at, call) in calls.iter().enumerate() {
            let call = call.clone();
            session.log(EventBody::ToolCall {
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            });
            let run = tools::dispatch(&tools, &ctx, &call.name, call.arguments.clone());
            let result = tokio::select! {
                biased;
                _ = &mut cancel => {
                    // Answer this call and every one after it, unrun, so the
                    // transcript stays well formed for the next message (a
                    // tool call with no result is refused by most servers).
                    for unrun in &calls[at..] {
                        session.push_message(Message::ToolResult {
                            call_id: unrun.id.clone(),
                            content: "error: not run; the user stopped this message".to_string(),
                        });
                    }
                    return session.end_turn(TurnEnd::Cancelled);
                }
                result = tokio::time::timeout(TOOL_TIMEOUT, run) => result
                    .unwrap_or_else(|_| Err(tools::ToolError("the tool took too long and was stopped".to_string()))),
            };
            let (ok, content, summary) = match result {
                Ok(output) => (true, clip_result(&output.content, budget), output.summary),
                Err(error) => (false, format!("error: {error}"), error.0),
            };
            session.log(EventBody::ToolResult {
                id: call.id.clone(),
                name: call.name.clone(),
                ok,
                summary,
                sent: content.clone(),
            });
            session.push_message(Message::ToolResult {
                call_id: call.id,
                content,
            });
        }
    }
    session.log(EventBody::Error {
        message: if rounds == 0 {
            "The model asked for tools, but this assistant profile allows none.".to_string()
        } else {
            format!("Stopped after {rounds} tool rounds without an answer.")
        },
    });
    session.end_turn(TurnEnd::StepLimit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Profile, ProfileId, ProfileInput, Tier};
    use crate::provider::{Capabilities, ScriptedProvider, ScriptedTurn};
    use crate::tools::{ToolError, ToolOutput};
    use async_trait::async_trait;
    use serde_json::{Value as Json, json};

    struct Echo(Tier);

    #[async_trait]
    impl Tool for Echo {
        fn name(&self) -> &'static str {
            match self.0 {
                Tier::Help => "echo",
                Tier::Read => "read_echo",
                Tier::Propose => "propose_echo",
            }
        }
        fn tier(&self) -> Tier {
            self.0
        }
        fn description(&self) -> &'static str {
            "echo"
        }
        fn schema(&self) -> Json {
            json!({"type": "object"})
        }
        async fn call(&self, _ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput {
                content: format!("echo {arguments}"),
                summary: "echoed".to_string(),
            })
        }
    }

    fn session(access: &str, provider: Arc<ScriptedProvider>) -> Arc<ChatSession> {
        session_with_rounds(access, None, provider)
    }

    fn session_with_rounds(
        access: &str,
        rounds: Option<i64>,
        provider: Arc<ScriptedProvider>,
    ) -> Arc<ChatSession> {
        let profile = Profile::check(
            ProfileId::parse("t").expect("id"),
            &ProfileInput {
                name: "T".into(),
                kind: "openai-compatible".into(),
                url: Some("http://127.0.0.1:1/v1".into()),
                model: "m".into(),
                access: Some(access.into()),
                max_tool_rounds: rounds,
                ..ProfileInput::default()
            },
        )
        .expect("profile");
        let capabilities = Capabilities {
            tools: true,
            vision: false,
            context_window: Some(8_192),
        };
        Arc::new(ChatSession::new(profile, capabilities, provider))
    }

    fn state() -> Host {
        crate::testing::host()
    }

    fn call(name: &str) -> ToolCall {
        ToolCall {
            id: String::new(),
            name: name.into(),
            arguments: json!({"x": 1}),
        }
    }

    async fn run(session: &Arc<ChatSession>, text: &str) -> Vec<EventBody> {
        let (turn, cancel) = session.begin_turn().expect("idle");
        let tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(Echo(Tier::Help)),
            Arc::new(Echo(Tier::Read)),
            Arc::new(Echo(Tier::Propose)),
        ];
        run_turn(
            state(),
            session.clone(),
            tools,
            "sys".into(),
            Turn {
                number: turn,
                text: text.into(),
                images: vec![],
                cancel,
            },
        )
        .await;
        session
            .events_after(0, Duration::ZERO)
            .await
            .into_iter()
            .map(|event| event.body)
            // Timing differs run to run; `usage_is_logged_per_request` checks it.
            .filter(|body| !matches!(body, EventBody::Usage { .. }))
            .collect()
    }

    #[tokio::test]
    async fn usage_is_logged_per_request() {
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Calls(vec![call("echo")]),
            ScriptedTurn::Text("done".into()),
        ]));
        let session = session("help", provider);
        let (turn, cancel) = session.begin_turn().expect("idle");
        run_turn(
            state(),
            session.clone(),
            vec![Arc::new(Echo(Tier::Help))],
            "sys".into(),
            Turn {
                number: turn,
                text: "hi".into(),
                images: vec![],
                cancel,
            },
        )
        .await;
        let usage: Vec<EventBody> = session
            .events_after(0, Duration::ZERO)
            .await
            .into_iter()
            .map(|event| event.body)
            .filter(|body| matches!(body, EventBody::Usage { .. }))
            .collect();
        assert_eq!(usage.len(), 2, "one per model request: {usage:?}");
    }

    #[tokio::test]
    async fn a_tool_round_then_an_answer() {
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Calls(vec![call("echo")]),
            ScriptedTurn::Text("all done".into()),
        ]));
        let session = session("help", provider.clone());
        let events = run(&session, "hi").await;
        assert!(matches!(&events[0], EventBody::TurnStart { turn: 1, .. }));
        assert!(matches!(&events[1], EventBody::ToolCall { name, .. } if name == "echo"));
        assert!(
            matches!(&events[2], EventBody::ToolResult { ok: true, sent, id, .. } if sent.contains("echo") && id == "call-1-0")
        );
        assert_eq!(
            events[3],
            EventBody::Text {
                text: "all done".into()
            }
        );
        assert_eq!(
            events[4],
            EventBody::TurnEnd {
                reason: TurnEnd::Done
            }
        );
        // The second request carried the tool result, paired by id.
        let seen = provider.seen();
        assert_eq!(seen.len(), 2);
        assert!(
            matches!(seen[1].messages.last(), Some(Message::ToolResult { call_id, .. }) if call_id == "call-1-0")
        );
        assert!(!session.is_busy());
    }

    #[tokio::test]
    async fn tools_above_the_tier_are_neither_offered_nor_run() {
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Calls(vec![call("read_echo"), call("invented")]),
            ScriptedTurn::Text("ok".into()),
        ]));
        let session = session("help", provider.clone());
        let events = run(&session, "hi").await;
        let offered: Vec<_> = provider.seen()[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert_eq!(offered, vec!["echo".to_string()]);
        let refused = events
            .iter()
            .filter(|event| matches!(event, EventBody::ToolResult { ok: false, .. }))
            .count();
        assert_eq!(refused, 2, "{events:?}");
    }

    #[tokio::test]
    async fn propose_sees_every_tier() {
        let provider = Arc::new(ScriptedProvider::new([ScriptedTurn::Text("ok".into())]));
        let session = session("propose", provider.clone());
        run(&session, "hi").await;
        assert_eq!(provider.seen()[0].tools.len(), 3);
    }

    #[tokio::test]
    async fn the_step_limit_stops_a_loop() {
        let provider = Arc::new(ScriptedProvider::new(
            std::iter::repeat_with(|| ScriptedTurn::Calls(vec![call("echo")])).take(20),
        ));
        let session = session("help", provider.clone());
        let events = run(&session, "loop").await;
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::StepLimit
            })
        );
        let ran = events
            .iter()
            .filter(|event| matches!(event, EventBody::ToolResult { .. }))
            .count();
        assert_eq!(ran, crate::config::DEFAULT_TOOL_ROUNDS as usize);
        assert_eq!(
            provider.seen().len(),
            ran + 1,
            "one last request for an answer"
        );
    }

    #[tokio::test]
    async fn the_last_request_says_the_rounds_are_used_up() {
        // From a real eval run (inkling2-mini): ten rounds of doc searches,
        // then an eleventh call that couldn't run, and no answer.
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Calls(vec![call("echo")]),
            ScriptedTurn::Calls(vec![call("echo")]),
            ScriptedTurn::Text("Here is what I found so far.".into()),
        ]));
        let session = session_with_rounds("help", Some(2), provider.clone());
        let events = run(&session, "research").await;
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Done
            })
        );
        let seen = provider.seen();
        let last_is_warning = |request: &ChatRequest| matches!(request.messages.last(), Some(Message::User { text, .. }) if text == LAST_ROUND);
        assert_eq!(
            seen.iter().map(last_is_warning).collect::<Vec<_>>(),
            [false, false, true],
            "only the last request"
        );
        assert!(
            !session
                .transcript()
                .iter()
                .any(|m| matches!(m, Message::User { text, .. } if text == LAST_ROUND)),
            "never kept"
        );
    }

    #[tokio::test]
    async fn the_profile_sets_the_round_limit() {
        let provider = Arc::new(ScriptedProvider::new(
            std::iter::repeat_with(|| ScriptedTurn::Calls(vec![call("echo")])).take(20),
        ));
        let session = session_with_rounds("help", Some(2), provider.clone());
        let events = run(&session, "loop").await;
        let ran = events
            .iter()
            .filter(|event| matches!(event, EventBody::ToolResult { .. }))
            .count();
        assert_eq!(ran, 2);
        assert_eq!(provider.seen().len(), 3);
        assert!(events.iter().any(|event| matches!(event, EventBody::Error { message } if message.contains("after 2 tool rounds"))));
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::StepLimit
            })
        );
    }

    #[tokio::test]
    async fn zero_rounds_offers_no_tools_and_answers_in_one_step() {
        let provider = Arc::new(ScriptedProvider::new([ScriptedTurn::Text(
            "from memory".into(),
        )]));
        let session = session_with_rounds("propose", Some(0), provider.clone());
        let events = run(&session, "hi").await;
        let seen = provider.seen();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].tools.is_empty(), "no tools, not even the docs");
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Done
            })
        );

        // A model that invents a call anyway gets nothing run.
        let provider = Arc::new(ScriptedProvider::new([ScriptedTurn::Calls(vec![call(
            "echo",
        )])]));
        let session = session_with_rounds("propose", Some(0), provider.clone());
        let events = run(&session, "hi").await;
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, EventBody::ToolResult { .. }))
        );
        assert_eq!(provider.seen().len(), 1);
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::StepLimit
            })
        );
    }

    #[tokio::test]
    async fn an_empty_reply_is_asked_again_with_the_likely_cause() {
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Calls(vec![call("echo")]),
            ScriptedTurn::Text(String::new()),
            ScriptedTurn::Text("answered".into()),
        ]));
        let session = session("help", provider.clone());
        let events = run(&session, "hi").await;
        assert!(events.contains(&EventBody::EmptyReply { retried: true }));
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Done
            })
        );
        let seen = provider.seen();
        let last = seen.last().expect("three requests").messages.clone();
        assert!(
            matches!(last.last(), Some(Message::User { text, .. }) if *text == EMPTY_NUDGE.replace("{app}", "Testapp")),
            "the nudge is the last message: {last:?}"
        );
        // The empty reply itself isn't kept.
        assert!(!last.iter().any(
            |m| matches!(m, Message::Assistant { text, tool_calls } if text.is_empty() && tool_calls.is_empty())
        ));
    }

    #[test]
    fn an_announced_step_is_told_from_an_answer() {
        // From real eval runs (qwen3.6 35B-A3B on llama-server).
        assert!(announces_next_step(
            "I'll start by understanding your setup.\nNow let me check the home purchase transaction to understand the cost basis:"
        ));
        assert!(announces_next_step(
            "Found it — tindex 1. Let me show the full transaction before proposing the fix."
        ));
        assert!(announces_next_step("**Next, I'll** declare the commodity."));
        for answer in [
            "Your net worth is $21,420.04.",
            "Here is the breakdown:\n\n| a | b |\n|---|---|\n| 1 | 2 |",
            "Done. Let me know if you want it monthly.",
            "Shall I propose the change?",
            "",
        ] {
            assert!(!announces_next_step(answer), "{answer}");
        }
    }

    #[tokio::test]
    async fn a_reply_that_announces_a_step_and_stops_is_nudged_once() {
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Text("Let me look that up:".into()),
            ScriptedTurn::Calls(vec![call("echo")]),
            ScriptedTurn::Text("Let me check one more thing:".into()),
        ]));
        let session = session("help", provider.clone());
        let events = run(&session, "hi").await;
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, EventBody::Stalled))
                .count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Done
            }),
            "the second one stands as the answer"
        );
        let second = &provider.seen()[1].messages;
        assert!(matches!(second.last(), Some(Message::User { text, .. }) if text == STALLED_NUDGE));
        assert!(
            second.iter().any(
                |m| matches!(m, Message::Assistant { text, .. } if text == "Let me look that up:")
            ),
            "the announcement is kept"
        );
    }

    #[tokio::test]
    async fn empty_replies_stop_after_two_retries_with_an_error() {
        let provider = Arc::new(ScriptedProvider::new([
            ScriptedTurn::Text(String::new()),
            ScriptedTurn::Text(String::new()),
            ScriptedTurn::Text(String::new()),
            ScriptedTurn::Text("never reached".into()),
        ]));
        let session = session("help", provider.clone());
        let events = run(&session, "hi").await;
        let empties: Vec<&EventBody> = events
            .iter()
            .filter(|e| matches!(e, EventBody::EmptyReply { .. }))
            .collect();
        assert_eq!(
            empties,
            [
                &EventBody::EmptyReply { retried: true },
                &EventBody::EmptyReply { retried: true },
                &EventBody::EmptyReply { retried: false },
            ]
        );
        assert!(events.iter().any(
            |e| matches!(e, EventBody::Error { message } if message.starts_with("The model sent an empty reply"))
        ));
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Error
            })
        );
        assert_eq!(provider.seen().len(), 3);
    }

    #[test]
    fn the_nudge_never_starts_an_exchange_so_trimming_keeps_the_question() {
        let big = "x".repeat(400);
        let transcript = vec![
            Message::User {
                text: "old".into(),
                images: vec![],
            },
            Message::Assistant {
                text: big.clone(),
                tool_calls: vec![],
            },
            Message::User {
                text: "question".into(),
                images: vec![],
            },
            Message::Assistant {
                text: big,
                tool_calls: vec![],
            },
            Message::User {
                text: EMPTY_NUDGE.into(),
                images: vec![],
            },
        ];
        let (kept, dropped) = fit(&transcript, 10);
        assert_eq!(dropped, 1);
        assert!(matches!(&kept[0], Message::User { text, .. } if text == "question"));
    }

    #[tokio::test]
    async fn a_failing_model_ends_the_turn_with_an_error() {
        let provider = Arc::new(ScriptedProvider::new([ScriptedTurn::Fail("boom".into())]));
        let session = session("help", provider);
        let events = run(&session, "hi").await;
        assert!(events.iter().any(
            |event| matches!(event, EventBody::Error { message } if message.contains("boom"))
        ));
        assert_eq!(
            events.last(),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Error
            })
        );
    }

    #[tokio::test]
    async fn a_cancelled_turn_ends_cancelled() {
        let provider = Arc::new(ScriptedProvider::new([ScriptedTurn::Text("never".into())]));
        let session = session("help", provider);
        let (turn, cancel) = session.begin_turn().expect("idle");
        assert!(session.cancel());
        run_turn(
            state(),
            session.clone(),
            vec![],
            "sys".into(),
            Turn {
                number: turn,
                text: "hi".into(),
                images: vec![],
                cancel,
            },
        )
        .await;
        let events = session.events_after(0, Duration::ZERO).await;
        assert_eq!(
            events.last().map(|event| &event.body),
            Some(&EventBody::TurnEnd {
                reason: TurnEnd::Cancelled
            })
        );
    }

    /// Stops the turn while it runs, then never finishes: the user pressing
    /// Stop during a slow tool.
    struct Stopped;

    #[async_trait]
    impl Tool for Stopped {
        fn name(&self) -> &'static str {
            "stopped"
        }
        fn tier(&self) -> Tier {
            Tier::Help
        }
        fn description(&self) -> &'static str {
            "stopped"
        }
        fn schema(&self) -> Json {
            json!({"type": "object"})
        }
        async fn call(&self, ctx: &ToolContext, _arguments: Json) -> Result<ToolOutput, ToolError> {
            ctx.session.cancel();
            std::future::pending().await
        }
    }

    /// A turn stopped during a tool call still answers every call it made,
    /// so the next message's transcript is one a server accepts.
    #[tokio::test]
    async fn a_turn_stopped_in_a_tool_answers_every_call() {
        let provider = Arc::new(ScriptedProvider::new([ScriptedTurn::Calls(vec![
            call("stopped"),
            call("stopped"),
        ])]));
        let session = session("help", provider);
        let (turn, cancel) = session.begin_turn().expect("idle");
        run_turn(
            state(),
            session.clone(),
            vec![Arc::new(Stopped)],
            "sys".into(),
            Turn {
                number: turn,
                text: "hi".into(),
                images: vec![],
                cancel,
            },
        )
        .await;
        let transcript = session.transcript();
        let asked: Vec<String> = transcript
            .iter()
            .flat_map(|message| match message {
                Message::Assistant { tool_calls, .. } => {
                    tool_calls.iter().map(|call| call.id.clone()).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        let answered: Vec<String> = transcript
            .iter()
            .filter_map(|message| match message {
                Message::ToolResult { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(asked.len(), 2);
        assert_eq!(answered, asked, "{transcript:?}");
        assert!(!session.is_busy());
    }

    #[test]
    fn fitting_cuts_old_tool_results_before_dropping_exchanges() {
        let user = |text: &str| Message::User {
            text: text.into(),
            images: vec![],
        };
        let transcript = vec![
            user(&"a".repeat(100)),
            Message::Assistant {
                text: String::new(),
                tool_calls: vec![ToolCall {
                    id: "1".into(),
                    name: "t".into(),
                    arguments: json!({}),
                }],
            },
            Message::ToolResult {
                call_id: "1".into(),
                content: "r".repeat(1_000),
            },
            user("b"),
            Message::Assistant {
                text: "c".into(),
                tool_calls: vec![],
            },
            user("now"),
        ];
        assert_eq!(fit(&transcript, 10_000), (transcript.clone(), 0));
        // Tight: the old tool result is cut to a stub first, and the user's
        // and assistant's words all stay.
        let (fitted, dropped) = fit(&transcript, 400);
        assert_eq!((fitted.len(), dropped), (6, 0));
        assert!(matches!(&fitted[2], Message::ToolResult { content, .. } if content == ELIDED));
        assert!(matches!(&fitted[0], Message::User { text, .. } if text.len() == 100));
        // Tighter: whole exchanges go from the front, and it's counted.
        let (fitted, dropped) = fit(&transcript, 10);
        assert_eq!(
            (fitted.len(), dropped),
            (3, 1),
            "starts at the user message 'b'"
        );
        assert!(matches!(&fitted[0], Message::User { text, .. } if text == "b"));
        let (fitted, dropped) = fit(&transcript, 1);
        assert_eq!(
            (fitted.len(), dropped),
            (1, 2),
            "the current message always stays"
        );
    }
}
