//! Running a task: a scratch copy of its books, a fresh `AppState`, and the
//! assistant driven through `/api/ai/*` on the in-process router, exactly as
//! the SPA drives it (same prompt, tools, checks). Never the network, except
//! the model server the profile names.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppDirs, AppState, MemoryStore, router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tower::ServiceExt;

use crate::score::Observed;
use crate::task::{Task, Tier};

/// Which model to score.
#[derive(Debug, Clone)]
pub struct ModelProfile {
    /// A `kind` the profile route accepts (`ollama`, `openai-compatible`…).
    pub kind: String,
    /// `None` for fixed-address kinds (`anthropic`, `openai`…).
    pub url: Option<String>,
    pub model: String,
    /// The API key, read from the environment variable the user named.
    pub key: Option<String>,
}

/// One run's outcome, before reporting.
#[derive(Debug, Clone)]
pub struct Attempt {
    pub failures: Vec<String>,
    pub duration: Duration,
    pub observed: Observed,
}

impl Attempt {
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

/// What a session told us about the model.
#[derive(Debug, Clone, Default)]
pub struct SessionFacts {
    pub prompt_version: Option<u64>,
    pub capabilities: Value,
    pub network: Option<String>,
    /// The profile's tool rounds per message.
    pub tool_rounds: Option<u64>,
}

/// A scratch tree with the task's books and an app state over it.
pub struct Bench {
    dir: TempDir,
    main: String,
    state: AppState,
}

/// The skip reason, or the attempt.
pub enum Outcome {
    Skipped(String),
    Ran(Box<Attempt>, SessionFacts),
}

impl Bench {
    /// `scripted`: answer from these turns instead of a model (the harness's
    /// own tests).
    pub fn new(task: &Task, scripted: Option<&[Value]>) -> Result<Self, String> {
        let dir = TempDir::new().map_err(|e| e.to_string())?;
        let books = dir.path().join("books");
        std::fs::create_dir_all(&books).map_err(|e| e.to_string())?;
        std::fs::copy(task.books_path(), books.join(&task.books))
            .map_err(|e| format!("{}: {e}", task.books_path().display()))?;
        let mut dirs = AppDirs::under(dir.path().join("app"));
        // The Nix test build has no hledger on PATH; it passes one here.
        dirs.hledger_bin = std::env::var_os("LEDGELINE_HLEDGER").map(std::path::PathBuf::from);
        dirs.create_all().map_err(|e| e.to_string())?;
        let state = AppState::from_journal_path(books.join(&task.books))
            .map_err(|e| e.to_string())?
            .with_app_dirs(dirs)
            .with_secret_store(Arc::new(MemoryStore::new()));
        let state = match scripted {
            Some(turns) => state.with_scripted_ai(turns),
            None => state,
        };
        Ok(Self {
            dir,
            main: format!("books/{}", task.books),
            state,
        })
    }

    async fn request(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = match router_with_state(self.state.clone()).oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map(|body| body.to_bytes())
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .expect("a well-formed request");
        self.request(request).await
    }

    /// `send`, but anything but 200 is an error naming the route.
    async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Result<Value, String> {
        match self.send(method, uri, body).await {
            (StatusCode::OK, body) => Ok(body),
            (status, body) => Err(format!("{method} {uri}: {status} {body}")),
        }
    }

    /// Configure the model at `tier`. A hosted profile needs the tier
    /// acknowledged, which the caller has already allowed.
    pub async fn configure(&self, profile: &ModelProfile, tier: Tier) -> Result<Value, String> {
        let mut body = json!({"profile": {
            "name": "Eval",
            "kind": profile.kind,
            "model": profile.model,
            "access": tier.as_str(),
        }});
        if let Some(url) = &profile.url {
            body["profile"]["url"] = json!(url);
        }
        let saved = match self
            .send("PUT", "/api/ai/profiles/eval", Some(body.clone()))
            .await
        {
            (StatusCode::OK, saved) => saved,
            (StatusCode::BAD_REQUEST, _) if tier != Tier::Help => {
                body["acknowledgeAccess"] = json!(tier.as_str());
                self.ok("PUT", "/api/ai/profiles/eval", Some(body)).await?
            }
            (status, error) => return Err(format!("saving the profile: {status} {error}")),
        };
        if let Some(key) = &profile.key {
            self.ok(
                "PUT",
                "/api/ai/profiles/eval/key",
                Some(json!({"key": key})),
            )
            .await?;
        }
        Ok(saved["profiles"][0].clone())
    }

    /// Ask the server, through Ledgeline's own discovery route, whether it
    /// serves `profile.model`. `Err` when it is unreachable or doesn't have
    /// the model (naming the ones it has); `Ok` when it has it or can't say
    /// (hosted kinds aren't asked).
    pub async fn check_model(&self, profile: &ModelProfile) -> Result<(), String> {
        let mut body = json!({"kind": profile.kind, "model": profile.model});
        if let Some(url) = &profile.url {
            body["url"] = json!(url);
        }
        if let Some(key) = &profile.key {
            body["key"] = json!(key);
        }
        let found = self.ok("POST", "/api/ai/discover", Some(body)).await?;
        model_check(&profile.model, &found)
    }

    async fn attach(&self, session: &str, path: &str) -> Result<String, String> {
        let file = Task::attachment_path(path);
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment");
        let request = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/ai/sessions/{session}/attachments?name={name}"
            ))
            .body(Body::from(bytes))
            .expect("a well-formed request");
        match self.request(request).await {
            (StatusCode::OK, body) => body["id"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("attaching {path}: no id in {body}")),
            (status, body) => Err(format!("attaching {path}: {status} {body}")),
        }
    }

    /// Poll until the turn ends or `deadline`; every event seen. On the
    /// deadline the turn is cancelled and `Err` carries what was seen.
    async fn await_turn(
        &self,
        session: &str,
        after: &mut u64,
        deadline: Instant,
    ) -> Result<Vec<Value>, Vec<Value>> {
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let _ = self
                    .send("POST", &format!("/api/ai/sessions/{session}/cancel"), None)
                    .await;
                return Err(seen);
            }
            let wait = left.min(Duration::from_secs(20)).as_millis();
            let (status, body) = self
                .send(
                    "GET",
                    &format!("/api/ai/sessions/{session}/events?after={after}&wait={wait}"),
                    None,
                )
                .await;
            if status != StatusCode::OK {
                return Err(seen);
            }
            *after = body["next"].as_u64().unwrap_or(*after);
            let events = body["events"].as_array().cloned().unwrap_or_default();
            let ended = events.iter().any(|event| event["type"] == "turnEnd");
            seen.extend(events);
            if ended {
                return Ok(seen);
            }
        }
    }

    /// Run the task's conversation and gather everything scoring needs.
    pub async fn run(
        &self,
        task: &Task,
        profile: &ModelProfile,
        timeout: Duration,
    ) -> Result<Outcome, String> {
        let saved = self.configure(profile, task.tier).await?;
        let opened = self.ok("POST", "/api/ai/sessions", None).await?;
        let session = opened["id"].as_str().ok_or("no session id")?.to_string();
        let facts = SessionFacts {
            prompt_version: opened["promptVersion"].as_u64(),
            capabilities: opened["capabilities"].clone(),
            network: saved["network"].as_str().map(str::to_string),
            tool_rounds: saved["maxToolRounds"].as_u64(),
        };
        if task.needs_vision && facts.capabilities["vision"] != true {
            return Ok(Outcome::Skipped("the model has no vision".to_string()));
        }
        let started = Instant::now();
        let deadline = started + timeout;
        let mut observed = Observed::default();
        let mut attachments = Vec::new();
        for path in &task.attachments {
            attachments.push(self.attach(&session, path).await?);
        }
        let mut after = 0;
        for (n, message) in task.messages.iter().enumerate() {
            let picked = if n == 0 {
                attachments.clone()
            } else {
                Vec::new()
            };
            if let Err(error) = self
                .ok(
                    "POST",
                    &format!("/api/ai/sessions/{session}/messages"),
                    Some(json!({"text": message, "attachments": picked})),
                )
                .await
            {
                observed.harness_errors.push(error);
                break;
            }
            match self.await_turn(&session, &mut after, deadline).await {
                Ok(events) => observed.events.extend(events),
                Err(events) => {
                    observed.events.extend(events);
                    observed
                        .harness_errors
                        .push(format!("timed out after {}s", timeout.as_secs()));
                    // Let the cancel land so the session's last events are in.
                    let _ = self
                        .await_turn(
                            &session,
                            &mut after,
                            Instant::now() + Duration::from_secs(5),
                        )
                        .await
                        .map(|events| observed.events.extend(events));
                    break;
                }
            }
        }
        self.gather(&session, task, &mut observed).await;
        Ok(Outcome::Ran(
            Box::new(Attempt {
                failures: crate::score::score(&task.expect, &observed),
                duration: started.elapsed(),
                observed,
            }),
            facts,
        ))
    }

    /// Datasets, the last proposal, and (if asked) its approval.
    async fn gather(&self, session: &str, task: &Task, observed: &mut Observed) {
        let ids: Vec<String> = observed
            .events
            .iter()
            .filter(|event| event["type"] == "dataset")
            .filter_map(|event| event["id"].as_str().map(str::to_string))
            .collect();
        for id in ids {
            match self
                .ok(
                    "GET",
                    &format!("/api/ai/sessions/{session}/datasets/{id}?limit=5000"),
                    None,
                )
                .await
            {
                Ok(dataset) => observed.datasets.push(dataset),
                Err(error) => observed.harness_errors.push(error),
            }
        }
        let last = observed
            .events
            .iter()
            .rev()
            .find(|event| event["type"] == "proposal")
            .and_then(|event| event["id"].as_str().map(str::to_string));
        let Some(id) = last else {
            return;
        };
        let base = format!("/api/ai/sessions/{session}/proposals/{id}");
        match self.ok("GET", &base, None).await {
            Ok(detail) => observed.proposal = Some(detail),
            Err(error) => observed.harness_errors.push(error),
        }
        let approve = task.expect.proposal.as_ref().is_some_and(|p| p.approve);
        let approvable = observed
            .proposal
            .as_ref()
            .is_some_and(|p| p["approvable"] == true);
        if approve && approvable {
            let (_, answer) = self
                .send("POST", &format!("{base}/approve"), Some(json!({})))
                .await;
            observed.approval = Some(answer);
            observed.journal_after = std::fs::read_to_string(self.dir.path().join(&self.main)).ok();
        }
    }
}

/// [`Bench::check_model`]'s verdict on a discovery answer.
pub fn model_check(model: &str, found: &Value) -> Result<(), String> {
    if found["checked"] == true && found["reachable"] != true {
        return Err(format!(
            "the model server isn't reachable: {}",
            found["message"].as_str().unwrap_or("no answer")
        ));
    }
    if found["modelFound"] == false {
        let models: Vec<&str> = found["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        return Err(format!(
            "the server has no model \"{model}\"; it has: {}",
            if models.is_empty() {
                "(none listed)".to_string()
            } else {
                models.join(", ")
            }
        ));
    }
    Ok(())
}
