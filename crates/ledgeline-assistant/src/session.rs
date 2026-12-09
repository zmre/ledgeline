//! A conversation (plan 49 §3, A4): its transcript, its event log and its
//! cancel switch. In memory only — gone when the session is closed, evicted
//! or the app quits. Nothing here is written anywhere.
//!
//! # Events
//!
//! Everything a turn does is appended to the session's event log with a
//! sequence number: the user's message, streamed text, each tool call and
//! what its result sent to the model, and how the turn ended. The SPA reads
//! the log by long-polling `GET /api/ai/sessions/{id}/events?after=N`, one
//! code path for the desktop webview, a browser and the iOS in-process
//! router (which can't stream). Events are never changed once logged, so a
//! client that reconnects catches up exactly.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value as Json;
use tokio::sync::{Notify, oneshot};

use super::config::{Profile, Tier};
use super::provider::{Capabilities, ChatProvider, Message};

/// The most sessions kept at once; opening one more drops the least
/// recently used.
const MAX_SESSIONS: usize = 12;

/// The most events a session's log keeps (streamed text arrives a few words
/// at a time). Past it the session refuses new turns: start a new chat.
pub(crate) const MAX_EVENTS: usize = 50_000;

/// A session id: 16 random bytes, hex.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub(crate) struct SessionId(String);

impl SessionId {
    fn random() -> Self {
        let mut bytes = [0u8; 16];
        // A failed CSPRNG falls back to time + a counter: ids only need to be
        // unique within this process, and every route is token-gated anyway.
        if getrandom::fill(&mut bytes).is_err() {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let nanos = std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |since| since.as_nanos());
            bytes[..8].copy_from_slice(&(nanos as u64).to_le_bytes());
            bytes[8..].copy_from_slice(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        }
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        (text.len() == 32
            && text
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
        .then(|| Self(text.to_string()))
    }
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TurnEnd {
    Done,
    Cancelled,
    Error,
    /// The model kept calling tools past the step limit.
    StepLimit,
}

/// One logged event's body.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum EventBody {
    /// A turn began with this user message.
    TurnStart {
        turn: u32,
        text: String,
    },
    /// Answer text, a few words at a time.
    Text {
        text: String,
    },
    /// Thinking text, a few words at a time.
    Reasoning {
        text: String,
    },
    /// The model asked for a tool.
    ToolCall {
        id: String,
        name: String,
        arguments: Json,
    },
    /// A tool's result. `sent` is exactly what went to the model, for the
    /// "Sent to <provider>" disclosure (§4.2).
    ToolResult {
        id: String,
        name: String,
        ok: bool,
        summary: String,
        sent: String,
    },
    /// A tool result was kept as a dataset (fetched by id).
    Dataset {
        id: String,
        title: String,
        rows: usize,
    },
    /// A dataset put in the results pane: `spec.kind` is `table` or a chart
    /// kind, with `x` and `y` columns for a chart.
    View {
        dataset: String,
        title: String,
        spec: Json,
    },
    /// A proposal was staged (or restaged): fetch it by id for the diff.
    Proposal {
        id: String,
        title: String,
        approvable: bool,
        files: usize,
        failed: Vec<String>,
    },
    /// A proposal was applied, discarded, superseded or sent back.
    ProposalState {
        id: String,
        state: ProposalState,
    },
    /// Numbers in the answer that no tool result, dataset or user message
    /// contained (§6.4): shown with a "not from your books" mark.
    Unverified {
        numbers: Vec<String>,
    },
    /// The conversation outgrew the model's context: the oldest `dropped`
    /// exchanges weren't sent this time, so the model can't see them. Shown
    /// in the chat, never silent.
    Trimmed {
        dropped: usize,
    },
    /// A model reply had no text and no tool call: usually a tool call the
    /// server couldn't parse and dropped. `retried` when the model was asked
    /// again (at most [`super::agent::EMPTY_RETRIES`] times a turn).
    EmptyReply {
        retried: bool,
    },
    /// A reply with no tool call ended by announcing one ("Let me check
    /// the purchase:"); the model was asked to make the call or answer.
    /// Once a turn.
    Stalled,
    /// One model request finished: the tokens the server reported (when it
    /// does) and how long the request took, start to end of its stream.
    /// Not shown in the chat; the eval reads it.
    Usage {
        prompt_tokens: Option<u32>,
        completion_tokens: Option<u32>,
        ms: u64,
    },
    /// Something went wrong; shown in the chat.
    Error {
        message: String,
    },
    TurnEnd {
        reason: TurnEnd,
    },
}

/// Where a proposal stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ProposalState {
    Pending,
    Applied { changeset: String },
    Discarded,
    Superseded { by: String },
    SentBack,
}

/// A staged proposal in a conversation.
#[derive(Debug, Clone)]
pub(crate) struct Proposal {
    pub(crate) id: String,
    pub(crate) input: super::proposal::ProposalInput,
    pub(crate) staged: super::proposal::Staged,
    pub(crate) state: ProposalState,
    /// A host proposal that writes whole files (plan 57 §8); `None` for a
    /// journal proposal.
    pub(crate) files: Option<Arc<super::files::FileProposal>>,
}

/// One logged event.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Event {
    pub(crate) seq: u64,
    #[serde(flatten)]
    pub(crate) body: EventBody,
}

/// A conversation.
pub struct ChatSession {
    pub(crate) id: SessionId,
    pub(crate) profile: Profile,
    pub(crate) capabilities: Capabilities,
    pub(crate) provider: Arc<dyn ChatProvider>,
    /// What the model has been sent and has said, in order.
    transcript: Mutex<Vec<Message>>,
    events: Mutex<Vec<Event>>,
    /// Woken on every new event, for long polls.
    changed: Notify,
    /// A turn is running.
    busy: AtomicBool,
    /// Fires the running turn's cancel.
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    turns: AtomicU64,
    last_used: Mutex<Instant>,
    /// Tool results kept as tables (WP5).
    pub(crate) datasets: super::datasets::DatasetStore,
    /// Proposals, in the order made (WP6).
    proposals: Mutex<Vec<Proposal>>,
    /// Attachments the user added (WP9), extracted.
    attachments: Mutex<Vec<super::attach::Attachment>>,
    /// Attachment ids handed out so far (`a1`, `a2`, …).
    attachment_ids: AtomicU64,
}

impl ChatSession {
    pub(crate) fn new(
        profile: Profile,
        capabilities: Capabilities,
        provider: Arc<dyn ChatProvider>,
    ) -> Self {
        Self {
            id: SessionId::random(),
            profile,
            capabilities,
            provider,
            transcript: Mutex::default(),
            events: Mutex::default(),
            changed: Notify::new(),
            busy: AtomicBool::new(false),
            cancel: Mutex::default(),
            turns: AtomicU64::new(0),
            last_used: Mutex::new(Instant::now()),
            datasets: super::datasets::DatasetStore::default(),
            proposals: Mutex::default(),
            attachments: Mutex::default(),
            attachment_ids: AtomicU64::new(0),
        }
    }

    /// Keep an attachment; its id is made from a count (`a1`, `a2`, …).
    ///
    /// `make` (PDF and email extraction: seconds for a large file) runs with
    /// no lock held, so a message being sent meanwhile isn't kept waiting.
    pub(crate) fn add_attachment(
        &self,
        make: impl FnOnce(String) -> Result<super::attach::Attachment, String>,
    ) -> Result<super::attach::Attachment, String> {
        const MAX_ATTACHMENTS: u64 = 20;
        const FULL: &str = "a conversation holds at most 20 attachments; start a new one";
        // Each id is taken once, even by an attachment that fails to extract.
        let number = self.attachment_ids.fetch_add(1, Ordering::Relaxed) + 1;
        let full = |attachments: &Vec<super::attach::Attachment>| {
            attachments.len() as u64 >= MAX_ATTACHMENTS
        };
        if full(
            &self
                .attachments
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        ) {
            return Err(FULL.to_string());
        }
        let made = make(format!("a{number}"))?;
        let mut attachments = self
            .attachments
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if full(&attachments) {
            return Err(FULL.to_string());
        }
        attachments.push(made.clone());
        Ok(made)
    }

    pub(crate) fn attachments(&self) -> Vec<super::attach::Attachment> {
        self.attachments
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keep a staged proposal; its id (`p1`, `p2`, …).
    pub(crate) fn add_proposal(
        &self,
        input: super::proposal::ProposalInput,
        staged: super::proposal::Staged,
        files: Option<Arc<super::files::FileProposal>>,
    ) -> String {
        let mut proposals = self
            .proposals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let id = format!("p{}", proposals.len() + 1);
        proposals.push(Proposal {
            id: id.clone(),
            input,
            staged,
            state: ProposalState::Pending,
            files,
        });
        id
    }

    pub(crate) fn proposal(&self, id: &str) -> Option<Proposal> {
        self.proposals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|proposal| proposal.id == id)
            .cloned()
    }

    /// Change proposal `id` with `change`; `false` when there is none.
    pub(crate) fn update_proposal(&self, id: &str, change: impl FnOnce(&mut Proposal)) -> bool {
        let mut proposals = self
            .proposals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match proposals.iter_mut().find(|proposal| proposal.id == id) {
            Some(proposal) => {
                change(proposal);
                true
            }
            None => false,
        }
    }

    /// The tier the model works at.
    pub(crate) fn tier(&self) -> Tier {
        self.profile.access
    }

    fn touch(&self) {
        *self
            .last_used
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// Append an event and wake pollers.
    pub(crate) fn log(&self, body: EventBody) {
        {
            let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
            let seq = events.last().map_or(1, |event| event.seq + 1);
            events.push(Event { seq, body });
        }
        self.changed.notify_waiters();
    }

    /// Events after `after`, waiting up to `wait` for one when there are
    /// none yet. Consecutive text (and reasoning) events are merged, so a
    /// poll that catches up gets one event per run of words.
    pub(crate) async fn events_after(&self, after: u64, wait: Duration) -> Vec<Event> {
        self.touch();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            // Registered before the check, so an event logged in between
            // still wakes this poll.
            let notified = self.changed.notified();
            let found = self.collect_after(after);
            if !found.is_empty() {
                return found;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Vec::new();
            }
            // Let a burst of streamed words land together.
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    fn collect_after(&self, after: u64) -> Vec<Event> {
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let start = events.partition_point(|event| event.seq <= after);
        events[start..].iter().fold(Vec::new(), |mut out: Vec<Event>, event| {
            match (out.last_mut().map(|last| &mut last.body), &event.body) {
                (Some(EventBody::Text { text }), EventBody::Text { text: more })
                | (Some(EventBody::Reasoning { text }), EventBody::Reasoning { text: more }) => {
                    text.push_str(more);
                    // The merged event carries the last seq it covers.
                    if let Some(last) = out.last_mut() {
                        last.seq = event.seq;
                    }
                }
                _ => out.push(event.clone()),
            }
            out
        })
    }

    pub(crate) fn event_count(&self) -> usize {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// Claim the session for a turn: `None` when one is already running.
    /// The receiver fires when the turn is cancelled.
    pub(crate) fn begin_turn(&self) -> Option<(u32, oneshot::Receiver<()>)> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let (sender, receiver) = oneshot::channel();
        *self.cancel.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
        let turn = self.turns.fetch_add(1, Ordering::Relaxed) + 1;
        self.touch();
        Some((u32::try_from(turn).unwrap_or(u32::MAX), receiver))
    }

    /// The turn is over.
    pub(crate) fn end_turn(&self, reason: TurnEnd) {
        self.cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.log(EventBody::TurnEnd { reason });
        self.busy.store(false, Ordering::Release);
        self.changed.notify_waiters();
    }

    /// Cancel the running turn, if any.
    pub(crate) fn cancel(&self) -> bool {
        self.cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .is_some_and(|sender| sender.send(()).is_ok())
    }

    pub(crate) fn transcript(&self) -> Vec<Message> {
        self.transcript
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn push_message(&self, message: Message) {
        self.transcript
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(message);
    }
}

/// Every open session.
#[derive(Default)]
pub(crate) struct Sessions {
    open: Mutex<HashMap<SessionId, Arc<ChatSession>>>,
}

impl Sessions {
    /// Keep `session`, dropping the least recently used one past the cap.
    pub(crate) fn insert(&self, session: Arc<ChatSession>) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.len() >= MAX_SESSIONS {
            let oldest = open
                .values()
                .filter(|session| !session.is_busy())
                .min_by_key(|session| {
                    *session
                        .last_used
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                })
                .map(|session| session.id.clone());
            if let Some(oldest) = oldest {
                open.remove(&oldest);
            }
        }
        open.insert(session.id.clone(), session);
    }

    pub(crate) fn get(&self, id: &SessionId) -> Option<Arc<ChatSession>> {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// Close a session, cancelling its turn.
    pub(crate) fn remove(&self, id: &SessionId) -> bool {
        let removed = self
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        removed
            .inspect(|session| {
                session.cancel();
            })
            .is_some()
    }

    /// Close every session (the profiles changed, or the books did).
    pub(crate) fn clear(&self) {
        let drained: Vec<_> = self
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, session)| session)
            .collect();
        drained.iter().for_each(|session| {
            session.cancel();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ProfileId, ProfileInput};
    use crate::provider::ScriptedProvider;

    pub(crate) fn session() -> ChatSession {
        let profile = Profile::check(
            ProfileId::parse("t").expect("id"),
            &ProfileInput {
                name: "T".into(),
                kind: "openai-compatible".into(),
                url: Some("http://127.0.0.1:1/v1".into()),
                model: "m".into(),
                ..ProfileInput::default()
            },
        )
        .expect("profile");
        ChatSession::new(
            profile,
            Capabilities::default(),
            Arc::new(ScriptedProvider::default()),
        )
    }

    #[test]
    fn ids_are_random_hex() {
        let a = SessionId::random();
        let b = SessionId::random();
        assert_ne!(a, b);
        assert!(SessionId::parse(&a.0).is_some());
        assert!(SessionId::parse("../x").is_none());
        assert!(SessionId::parse(&"A".repeat(32)).is_none());
    }

    #[tokio::test]
    async fn text_runs_merge_and_polls_resume_exactly() {
        let session = session();
        session.log(EventBody::Text { text: "Hel".into() });
        session.log(EventBody::Text { text: "lo".into() });
        session.log(EventBody::Error {
            message: "n".into(),
        });
        session.log(EventBody::Text { text: "!".into() });
        let events = session.events_after(0, Duration::ZERO).await;
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[0].body,
            EventBody::Text {
                text: "Hello".into()
            }
        );
        assert_eq!(events[0].seq, 2, "a merged event carries its last seq");
        let rest = session.events_after(2, Duration::ZERO).await;
        assert_eq!(rest.len(), 2);
        assert!(session.events_after(4, Duration::ZERO).await.is_empty());
    }

    #[tokio::test]
    async fn a_long_poll_wakes_on_a_new_event() {
        let session = Arc::new(session());
        let poller = {
            let session = session.clone();
            tokio::spawn(async move { session.events_after(0, Duration::from_secs(5)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        session.log(EventBody::Error {
            message: "hi".into(),
        });
        let events = tokio::time::timeout(Duration::from_secs(2), poller)
            .await
            .expect("woke")
            .expect("joined");
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn one_turn_at_a_time_and_cancel_reaches_it() {
        let session = session();
        let (turn, mut cancelled) = session.begin_turn().expect("first");
        assert_eq!(turn, 1);
        assert!(session.begin_turn().is_none(), "busy");
        assert!(session.cancel());
        assert!(cancelled.try_recv().is_ok());
        session.end_turn(TurnEnd::Cancelled);
        assert!(!session.is_busy());
        assert_eq!(session.begin_turn().map(|(turn, _)| turn), Some(2));
    }

    #[test]
    fn the_registry_drops_the_least_recently_used() {
        let sessions = Sessions::default();
        let first = Arc::new(session());
        let first_id = first.id.clone();
        sessions.insert(first);
        std::thread::sleep(Duration::from_millis(2));
        for _ in 1..MAX_SESSIONS {
            sessions.insert(Arc::new(session()));
        }
        assert!(sessions.get(&first_id).is_some());
        sessions.insert(Arc::new(session()));
        assert!(sessions.get(&first_id).is_none());
    }
}
