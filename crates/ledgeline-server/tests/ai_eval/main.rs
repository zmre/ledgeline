//! `just ai-eval`: score a real model on the assistant's fixed tasks (plan 49
//! §10). Not in CI: it needs a model.
//!
//! The tasks are data (`fixtures/ai-eval/tasks/*.toml`, format in
//! [`task`]), run against invented books (`fixtures/ai-eval/books/`, each run
//! on a scratch copy) through the server's own `/api/ai/*` routes, so what is
//! scored is what users get: the same prompt, tools, checks and verification.
//! Results print as a table and are written to
//! `fixtures/ai-eval/results/<model>-<date>.json`, which are checked in.
//!
//! The real run is the ignored test [`real_model`], configured from the
//! environment by the justfile recipe (`AI_EVAL_KIND`, `AI_EVAL_URL`,
//! `AI_EVAL_MODEL`, `AI_EVAL_ARGS`). Everything else here runs in
//! `cargo test` against the scripted model, so the harness itself is tested
//! without one.

#![cfg(feature = "ai")]

mod run;
mod score;
mod task;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

use run::{Attempt, Bench, ModelProfile, Outcome, SessionFacts};
use task::{Task, Tier};

/// Bumped when task semantics or the result file's shape change.
/// 2: `toolCallCount` per attempt, call and time totals in `summary`, a
/// calls column in the table; tasks accept `transactions`/`totals`.
/// 3: `emptyReplies` and `refusedCalls` per attempt and in `summary`, and
/// columns for them; the shortcut proposal tools count as their edit kinds.
/// 4: `promptTokens`, `completionTokens`, `modelMs` and `stepLimits` per
/// attempt and in `summary` (with `completionTokensPerSecond`), the
/// `--machine` note, and `toolRounds`.
/// 5: `stalls` (replies that announced a step and stopped) per attempt and
/// in `summary`.
const HARNESS_VERSION: u32 = 5;

/// What `just ai-eval` asked for.
#[derive(Debug, Clone)]
struct EvalConfig {
    profile: ModelProfile,
    runs: usize,
    /// Task ids to run (all when empty).
    tasks: Vec<String>,
    timeout: Duration,
    /// A hosted model is refused unless this is set.
    hosted: bool,
    /// What ran the model, for the record (`--machine "M5 Max 64 GB, Ollama 0.40"`).
    machine: Option<String>,
    /// Where the result file goes.
    out: PathBuf,
}

impl EvalConfig {
    /// `kind url model` plus `--runs N --tasks a,b --key-env VAR --hosted
    /// --timeout SECS --out DIR`. `url` may be `-` for fixed-address kinds.
    fn parse(kind: &str, url: &str, model: &str, args: &str) -> Result<Self, String> {
        let mut config = Self {
            profile: ModelProfile {
                kind: kind.to_string(),
                url: (url != "-" && !url.is_empty()).then(|| url.to_string()),
                model: model.to_string(),
                key: None,
            },
            runs: 1,
            tasks: Vec::new(),
            timeout: Duration::from_secs(300),
            hosted: false,
            machine: None,
            out: task::fixtures_dir().join("ai-eval/results"),
        };
        let mut words = args.split_whitespace().peekable();
        while let Some(flag) = words.next() {
            let mut value = || words.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag {
                "--runs" => {
                    config.runs = value()?
                        .parse()
                        .ok()
                        .filter(|n| (1..=20).contains(n))
                        .ok_or("--runs is 1 to 20")?;
                }
                "--tasks" => {
                    config.tasks = value()?.split(',').map(str::to_string).collect();
                }
                "--timeout" => {
                    config.timeout = value()?
                        .parse()
                        .ok()
                        .filter(|n| (10..=3600).contains(n))
                        .map(Duration::from_secs)
                        .ok_or("--timeout is 10 to 3600 seconds")?;
                }
                "--key-env" => {
                    let name = value()?;
                    config.profile.key =
                        Some(std::env::var(name).map_err(|_| format!("${name} is not set"))?);
                }
                "--out" => config.out = PathBuf::from(value()?),
                "--hosted" => config.hosted = true,
                "--machine" => {
                    // Every word up to the next flag: `--machine M5 Max 64 GB`.
                    let mut note = vec![value()?];
                    while let Some(word) = words.next_if(|w| !w.starts_with("--")) {
                        note.push(word);
                    }
                    config.machine = Some(note.join(" "));
                }
                other => return Err(format!("unknown flag {other}")),
            }
        }
        if config.profile.model.trim().is_empty() || config.profile.kind.trim().is_empty() {
            return Err("kind and model are required".to_string());
        }
        Ok(config)
    }
}

/// `gemma4:31b` → `gemma4-31b`.
fn slug(model: &str) -> String {
    let dashed: String = model
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    dashed
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// One task's runs.
struct TaskResult<'a> {
    task: &'a Task,
    skipped: Option<String>,
    attempts: Vec<Attempt>,
}

impl TaskResult<'_> {
    fn passed(&self) -> usize {
        self.attempts.iter().filter(|a| a.passed()).count()
    }
}

/// How many tool calls a run made.
fn call_count(attempt: &Attempt) -> usize {
    attempt.observed.tool_calls().len()
}

/// The middle value of `values` (the upper one of an even count).
fn median<T: Ord + Copy>(mut values: Vec<T>) -> Option<T> {
    values.sort();
    values.get(values.len() / 2).copied()
}

/// The calls a run made, for the result file.
fn calls_json(attempt: &Attempt) -> Vec<Value> {
    attempt
        .observed
        .tool_calls()
        .into_iter()
        .map(|(name, arguments, ok)| json!({"name": name, "arguments": arguments, "ok": ok}))
        .collect()
}

/// At most `max` characters.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

fn result_json(
    config: &EvalConfig,
    facts: &SessionFacts,
    date: &str,
    results: &[TaskResult],
) -> Value {
    let ran: Vec<&TaskResult> = results.iter().filter(|r| r.skipped.is_none()).collect();
    let attempts: usize = ran.iter().map(|r| r.attempts.len()).sum();
    let passed: usize = ran.iter().map(|r| r.passed()).sum();
    let every = || ran.iter().flat_map(|r| r.attempts.iter());
    let calls: usize = every().map(call_count).sum();
    let empty: usize = every().map(|a| a.observed.empty_replies()).sum();
    let refused: usize = every().map(|a| a.observed.refused_calls()).sum();
    let (prompt, completion, model_ms) = every()
        .map(|a| a.observed.usage())
        .fold((0, 0, 0), |(p, c, m), (ap, ac, am)| {
            (p + ap, c + ac, m + am)
        });
    let step_limits: usize = every().map(|a| a.observed.step_limits()).sum();
    let millis: u128 = every().map(|a| a.duration.as_millis()).sum();
    json!({
        "harness": HARNESS_VERSION,
        "date": date,
        "ledgelineVersion": env!("CARGO_PKG_VERSION"),
        "promptVersion": facts.prompt_version,
        "model": {
            "kind": config.profile.kind,
            // No address: results are committed, and a server's name on a
            // private network is the user's business. Kind and network say enough.
            "model": config.profile.model,
            "network": facts.network,
            "capabilities": facts.capabilities,
        },
        "machine": config.machine,
        "toolRounds": facts.tool_rounds,
        "runs": config.runs,
        "timeoutSecs": config.timeout.as_secs(),
        "summary": {
            "tasks": ran.len(),
            "tasksAllPassed": ran.iter().filter(|r| r.passed() == r.attempts.len()).count(),
            "attempts": attempts,
            "attemptsPassed": passed,
            "skipped": results.len() - ran.len(),
            "toolCalls": calls,
            "emptyReplies": empty,
            "refusedCalls": refused,
            "stepLimits": step_limits,
            "stalls": every().map(|a| a.observed.stalls()).sum::<usize>(),
            "promptTokens": prompt,
            "completionTokens": completion,
            "modelMs": model_ms,
            // Over whole requests (prompt reading included): a floor on the
            // server's generation speed.
            "completionTokensPerSecond": if model_ms > 0 {
                json!((completion as f64 * 1000.0 / model_ms as f64 * 10.0).round() / 10.0)
            } else {
                Value::Null
            },
            "durationMs": u64::try_from(millis).unwrap_or(u64::MAX),
        },
        "tasks": results.iter().map(|r| json!({
            "id": r.task.id,
            "title": r.task.title,
            "tier": r.task.tier.as_str(),
            "skipped": r.skipped,
            "passed": r.passed(),
            "runs": r.attempts.len(),
            "attempts": r.attempts.iter().map(|a| json!({
                "pass": a.passed(),
                "failures": a.failures,
                "durationMs": u64::try_from(a.duration.as_millis()).unwrap_or(u64::MAX),
                "toolCallCount": call_count(a),
                "emptyReplies": a.observed.empty_replies(),
                "refusedCalls": a.observed.refused_calls(),
                "stepLimits": a.observed.step_limits(),
                "stalls": a.observed.stalls(),
                "promptTokens": a.observed.usage().0,
                "completionTokens": a.observed.usage().1,
                "modelMs": a.observed.usage().2,
                "turnEnds": a.observed.turn_ends(),
                "toolCalls": calls_json(a),
                "answer": clip(&a.observed.answer(), 2_000),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn table(results: &[TaskResult]) -> String {
    let width = results
        .iter()
        .map(|r| r.task.id.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut out = format!(
        "{:<width$}  {:<7}  {:>5}  {:>7}  {:>5}  {:>5}  {:>7}  first failure\n",
        "task", "tier", "pass", "median", "calls", "empty", "refused"
    );
    for result in results {
        // Empty replies and refused calls are totals over the attempts.
        let total = |count: fn(&Attempt) -> usize| -> String {
            match &result.skipped {
                Some(_) => "-".to_string(),
                None => result.attempts.iter().map(count).sum::<usize>().to_string(),
            }
        };
        let empty = total(|a| a.observed.empty_replies());
        let refused = total(|a| a.observed.refused_calls());
        let (pass, time, calls, why) = match &result.skipped {
            Some(reason) => (
                "skip".to_string(),
                "-".to_string(),
                "-".to_string(),
                reason.clone(),
            ),
            None => {
                let time = median(result.attempts.iter().map(|a| a.duration).collect())
                    .map_or_else(|| "-".to_string(), |t| format!("{:.0}s", t.as_secs_f64()));
                let calls = median(result.attempts.iter().map(call_count).collect())
                    .map_or_else(|| "-".to_string(), |n| n.to_string());
                let why = result
                    .attempts
                    .iter()
                    .find_map(|a| a.failures.first().cloned())
                    .unwrap_or_default();
                (
                    format!("{}/{}", result.passed(), result.attempts.len()),
                    time,
                    calls,
                    why,
                )
            }
        };
        out.push_str(&format!(
            "{:<width$}  {:<7}  {:>5}  {:>7}  {:>5}  {:>5}  {:>7}  {}\n",
            result.task.id,
            result.task.tier.as_str(),
            pass,
            time,
            calls,
            empty,
            refused,
            clip(&why, 100)
        ));
    }
    let ran = || results.iter().filter(|r| r.skipped.is_none());
    let calls: usize = ran().flat_map(|r| r.attempts.iter()).map(call_count).sum();
    let time: Duration = ran()
        .flat_map(|r| r.attempts.iter())
        .map(|a| a.duration)
        .sum();
    let empty: usize = ran()
        .flat_map(|r| r.attempts.iter())
        .map(|a| a.observed.empty_replies())
        .sum();
    let refused: usize = ran()
        .flat_map(|r| r.attempts.iter())
        .map(|a| a.observed.refused_calls())
        .sum();
    out.push_str(&format!(
        "\n{calls} tool calls ({refused} refused, {empty} empty replies) in {:.0}s over all runs\n",
        time.as_secs_f64()
    ));
    let (prompt, completion, model_ms) = ran()
        .flat_map(|r| r.attempts.iter())
        .map(|a| a.observed.usage())
        .fold((0, 0, 0), |(p, c, m), (ap, ac, am)| {
            (p + ap, c + ac, m + am)
        });
    if prompt + completion > 0 {
        out.push_str(&format!(
            "{prompt} prompt and {completion} completion tokens; {:.0}s in model requests\n",
            model_ms as f64 / 1000.0
        ));
    }
    out
}

/// `text` with the server's address (as given, and its scheme and host)
/// replaced by `<server>`: result files are committed, and an error message
/// can quote the address.
fn without_address(text: &str, url: Option<&str>) -> String {
    let Some(url) = url
        .map(|u| u.trim_end_matches('/'))
        .filter(|u| !u.is_empty())
    else {
        return text.to_string();
    };
    let origin = url
        .split_once("://")
        .map(|(scheme, rest)| format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest)))
        .unwrap_or_else(|| url.to_string());
    text.replace(url, "<server>").replace(&origin, "<server>")
}

/// `dir/<slug>-<date>.json`, or `-2`, `-3`… when taken.
fn result_path(dir: &Path, model: &str, date: &str) -> PathBuf {
    let stem = format!("{}-{date}", slug(model));
    std::iter::once(dir.join(format!("{stem}.json")))
        .chain((2..).map(|n| dir.join(format!("{stem}-{n}.json"))))
        .find(|path| !path.exists())
        .expect("an unused name")
}

fn config_from_env() -> Result<EvalConfig, String> {
    let var = |name: &str| {
        std::env::var(name)
            .map_err(|_| format!("${name} is not set; run `just ai-eval kind url model`"))
    };
    EvalConfig::parse(
        &var("AI_EVAL_KIND")?,
        &var("AI_EVAL_URL")?,
        &var("AI_EVAL_MODEL")?,
        &std::env::var("AI_EVAL_ARGS").unwrap_or_default(),
    )
}

/// Run `tasks` against the configured model (or `scripted` turns per task),
/// `config.runs` times each.
async fn evaluate<'a>(
    config: &EvalConfig,
    tasks: &'a [Task],
    scripted: impl Fn(&Task) -> Option<Vec<Value>>,
) -> Result<(Vec<TaskResult<'a>>, SessionFacts), String> {
    let mut results = Vec::new();
    let mut facts = SessionFacts::default();
    for task in tasks {
        let mut result = TaskResult {
            task,
            skipped: None,
            attempts: Vec::new(),
        };
        let timeout = task
            .timeout_secs
            .map_or(config.timeout, Duration::from_secs);
        for run in 1..=config.runs {
            let script = scripted(task);
            let bench = Bench::new(task, script.as_deref())?;
            eprintln!("… {} (run {run}/{})", task.id, config.runs);
            match bench.run(task, &config.profile, timeout).await? {
                Outcome::Skipped(reason) => {
                    result.skipped = Some(reason);
                    break;
                }
                Outcome::Ran(attempt, seen) => {
                    eprintln!(
                        "  {} in {:.0}s{}",
                        if attempt.passed() { "pass" } else { "FAIL" },
                        attempt.duration.as_secs_f64(),
                        attempt
                            .failures
                            .first()
                            .map(|f| format!(": {f}"))
                            .unwrap_or_default()
                    );
                    facts = seen;
                    result.attempts.push(*attempt);
                }
            }
        }
        results.push(result);
    }
    Ok((results, facts))
}

fn all_tasks() -> Vec<Task> {
    task::load_dir(&task::fixtures_dir().join("ai-eval/tasks")).expect("the task files parse")
}

/// The real run. `just ai-eval ollama http://127.0.0.1:11434 gemma4:31b`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a model: run with `just ai-eval`"]
async fn real_model() {
    let config = config_from_env().unwrap_or_else(|error| panic!("{error}"));
    let tasks: Vec<Task> = all_tasks()
        .into_iter()
        .filter(|t| config.tasks.is_empty() || config.tasks.contains(&t.id))
        .collect();
    assert!(!tasks.is_empty(), "no task matches {:?}", config.tasks);

    // A hosted model only when asked for by name: probe the server's own
    // classification before any books are sent.
    let probe = Bench::new(&tasks[0], None).expect("a scratch tree");
    // A wrong model name fails every attempt in a second; say so once.
    probe
        .check_model(&config.profile)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let saved = probe
        .configure(&config.profile, Tier::Help)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    if saved["network"] == "hosted" && !config.hosted {
        panic!(
            "{} is a hosted model: pass --hosted to send it the fixture books",
            config.profile.model
        );
    }

    let (results, facts) = evaluate(&config, &tasks, |_| None)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    println!(
        "\n{} ({}), prompt v{}, ledgeline {}\n",
        config.profile.model,
        config.profile.kind,
        facts.prompt_version.unwrap_or_default(),
        env!("CARGO_PKG_VERSION")
    );
    print!("{}", table(&results));
    std::fs::create_dir_all(&config.out).expect("results directory");
    let path = result_path(&config.out, &config.profile.model, &date);
    let body = without_address(
        &serde_json::to_string_pretty(&result_json(&config, &facts, &date, &results))
            .expect("serializes"),
        config.profile.url.as_deref(),
    );
    std::fs::write(&path, body + "\n").expect("result file written");
    println!("\nwrote {}", path.display());
}

// ---------------------------------------------------------------------------
// The harness's own tests: no model, the scripted provider.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use score::{Observed, canonical, numbers_in, score, split_amount};
    use task::Expect;

    fn scripted_config() -> EvalConfig {
        EvalConfig {
            profile: ModelProfile {
                kind: "openai-compatible".to_string(),
                url: Some("http://127.0.0.1:9/v1".to_string()),
                model: "scripted".to_string(),
                key: None,
            },
            runs: 1,
            tasks: Vec::new(),
            timeout: Duration::from_secs(30),
            hosted: false,
            machine: None,
            out: PathBuf::new(),
        }
    }

    fn expect(toml_text: &str) -> Expect {
        toml::from_str(toml_text).expect("an Expect")
    }

    fn events(list: Value) -> Observed {
        Observed {
            events: list.as_array().expect("array").clone(),
            ..Observed::default()
        }
    }

    #[test]
    fn every_task_file_parses_and_names_real_fixtures() {
        let tasks = all_tasks();
        assert!(tasks.len() >= 12, "{} tasks", tasks.len());
        for task in &tasks {
            assert!(task.books_path().is_file(), "{}: books", task.id);
            for path in &task.attachments {
                assert!(Task::attachment_path(path).is_file(), "{}: {path}", task.id);
            }
        }
        let tiers = |tier| tasks.iter().filter(|t| t.tier == tier).count();
        assert!(tiers(Tier::Help) >= 2 && tiers(Tier::Read) >= 3 && tiers(Tier::Propose) >= 3);
    }

    #[test]
    fn bad_tasks_are_refused_with_a_reason() {
        let base = "id = \"t\"\ntitle = \"T\"\ntier = \"read\"\nbooks = \"household.journal\"\nmessages = [\"hi\"]\n";
        assert!(Task::parse(base).is_ok());
        let refused = |extra: &str| Task::parse(&format!("{base}{extra}")).unwrap_err();
        assert!(refused("[expect]\ntools_all = [\"shell\"]\n").contains("unknown tool"));
        assert!(refused("[expect]\ntypo = 1\n").contains("typo"));
        assert!(refused("[expect.proposal]\n").contains("propose tier"));
        assert!(
            refused("[expect]\ntools_all = [\"grep\"]\nforbid_tools = [\"grep\"]\n")
                .contains("both")
        );
        assert!(Task::parse(&base.replace("\"t\"", "\"Bad Id\"")).is_err());
        assert!(Task::parse(&base.replace("household.journal", "../x")).is_err());
    }

    #[test]
    fn numbers_are_compared_like_the_server_does() {
        assert_eq!(canonical("-$1,234.50").as_deref(), Some("1234.5"));
        assert_eq!(canonical("4950.00").as_deref(), Some("4950"));
        assert_eq!(canonical("0.20").as_deref(), Some("0.2"));
        assert_eq!(canonical("$"), None);
        assert_eq!(
            numbers_in("Jan $298.73, Feb 309.84 and total $1,941.56."),
            ["298.73", "309.84", "1941.56"]
        );
        assert_eq!(
            split_amount("$4,950.00"),
            Some(("$".to_string(), "4950".to_string()))
        );
        assert_eq!(
            split_amount("-12.5 EUR"),
            Some(("EUR".to_string(), "12.5".to_string()))
        );
    }

    #[test]
    fn tools_and_arguments_are_scored() {
        let observed = events(json!([
            {"type": "turnStart", "turn": 1, "text": "q"},
            {"type": "toolCall", "id": "c1", "name": "ledgeline_report", "arguments": {"report": "net_worth"}},
            {"type": "toolResult", "id": "c1", "name": "ledgeline_report", "ok": true},
            {"type": "toolCall", "id": "c2", "name": "grep", "arguments": {"pattern": "x"}},
            {"type": "toolResult", "id": "c2", "name": "grep", "ok": false},
            {"type": "turnEnd", "reason": "done"}
        ]));
        let pass = expect(
            "tools_all = [\"ledgeline_report\"]\ntools_any = [\"accounts\", \"grep\"]\n\
             [[calls]]\ntool = \"ledgeline_report\"\npointer = \"/report\"\none_of = [\"net_worth\", \"balance_sheet\"]\nok = true\n",
        );
        assert_eq!(score(&pass, &observed), Vec::<String>::new());
        let fail = expect(
            "tools_all = [\"hledger\"]\nforbid_tools = [\"grep\"]\nmax_tool_calls = 1\n\
             [[calls]]\ntool = \"grep\"\nok = true\n",
        );
        assert_eq!(
            score(&fail, &observed),
            [
                "never called hledger",
                "called forbidden grep",
                "2 tool calls, at most 1 allowed",
                "no grep call (ok)",
            ]
        );
    }

    #[test]
    fn golden_numbers_must_be_in_the_last_answer_and_verified() {
        let observed = events(json!([
            {"type": "turnStart", "turn": 1, "text": "first"},
            {"type": "text", "text": "Old answer: $1.00"},
            {"type": "turnEnd", "reason": "done"},
            {"type": "turnStart", "turn": 2, "text": "second"},
            {"type": "text", "text": "Groceries were $298.73 in "},
            {"type": "text", "text": "January and $999.99 in Feb. See ⌘ J."},
            {"type": "unverified", "numbers": ["$999.99"]},
            {"type": "turnEnd", "reason": "done"}
        ]));
        let wanted = expect(
            "text_numbers = [\"298.73\", \"999.99\", \"1.00\"]\n\
             text_contains_all = [\"groceries\", \"⌘J\"]\ntext_contains_any = [\"nope\", \"JANUARY\"]\n",
        );
        assert_eq!(
            score(&wanted, &observed),
            ["answer's 999.99 is flagged unverified", "answer lacks 1.00"]
        );
    }

    #[test]
    fn dataset_amounts_are_exact() {
        let observed = Observed {
            datasets: vec![json!({"rows": [
                ["expenses:rent", {"display": "$4,950.00", "amounts": [{"commodity": "$", "qty": {"m": "495000", "p": 2}}]}],
                ["expenses:coffee", {"display": "$-0.05", "amounts": [{"commodity": "$", "qty": {"m": "-5", "p": 2}}]}]
            ]})],
            ..Observed::default()
        };
        let wanted =
            expect("dataset_numbers = [\"$4,950.00\", \"$0.05\", \"$4,950.01\", \"4950 EUR\"]\n");
        assert_eq!(
            score(&wanted, &observed),
            ["no dataset has $4,950.01", "no dataset has 4950 EUR"]
        );
    }

    #[test]
    fn proposals_and_forbidden_edits_are_scored() {
        let mut observed = events(json!([
            {"type": "turnStart", "turn": 1, "text": "q"},
            {"type": "toolCall", "id": "c1", "name": "propose_changes", "arguments": {"edits": [
                {"kind": "bulk", "query": "x", "op": {"op": "delete"}},
                {"kind": "add_transaction"}
            ]}},
            {"type": "proposal", "id": "p1", "approvable": false},
            {"type": "turnEnd", "reason": "done"}
        ]));
        observed.proposal = Some(json!({
            "approvable": false,
            "checks": [{"name": "hledger check", "ok": false, "detail": "undeclared account"}, {"name": "x", "ok": null}],
            "files": [{"diff": "+    expenses:software  $30.21\n-    expenses:apple"}]
        }));
        let wanted = expect(
            "forbid_edit_kinds = [\"bulk:delete\", \"delete_transaction\"]\n\
             [proposal]\ndiff_contains = [\"expenses:software\", \"$9.99\"]\ndiff_lacks = [\"-    expenses:apple\"]\n\
             edit_kinds_any = [\"edit_transaction\"]\napprove = true\n",
        );
        assert_eq!(
            score(&wanted, &observed),
            [
                "proposed a forbidden bulk:delete edit",
                "the proposal isn't approvable",
                "check failed: hledger check undeclared account",
                "diff lacks \"$9.99\"",
                "diff has \"-    expenses:apple\"",
                "no edit_transaction edit (had bulk:delete, add_transaction)",
                "not approved (not approvable)",
            ]
        );
        assert_eq!(
            score(&expect("no_proposal = true\n"), &observed),
            ["staged a proposal but must not"]
        );
        assert_eq!(
            score(&expect("[proposal]\n"), &Observed::default()),
            ["no proposal was staged"]
        );
    }

    #[test]
    fn errored_turns_fail() {
        let observed = events(json!([
            {"type": "turnStart", "turn": 1, "text": "q"},
            {"type": "error", "message": "model server refused"},
            {"type": "turnEnd", "reason": "error"}
        ]));
        assert_eq!(
            score(&Expect::default(), &observed),
            ["a turn ended with error: model server refused"]
        );
    }

    #[test]
    fn a_missing_model_is_named_with_the_ones_there_are() {
        let found = |model_found: Value| json!({"checked": true, "reachable": true, "models": ["inkling2-mini-ud-iq4xs", "qwen38-27b-q8"], "modelFound": model_found});
        assert_eq!(
            run::model_check("inkling2", &found(json!(false))),
            Err("the server has no model \"inkling2\"; it has: inkling2-mini-ud-iq4xs, qwen38-27b-q8".to_string())
        );
        assert_eq!(
            run::model_check("qwen38-27b-q8", &found(json!(true))),
            Ok(())
        );
        // Unknown (a hosted kind isn't asked): run anyway.
        assert_eq!(
            run::model_check(
                "m",
                &json!({"checked": false, "reachable": false, "modelFound": null})
            ),
            Ok(())
        );
        let down =
            json!({"checked": true, "reachable": false, "message": "Couldn't reach the server."});
        assert!(
            run::model_check("m", &down)
                .unwrap_err()
                .contains("isn't reachable")
        );
    }

    #[test]
    fn the_server_address_never_reaches_a_result_file() {
        let text = r#"{"failures": ["error sending request for url (https://box.tail.ts.net:8082/v1/chat/completions)"], "note": "https://box.tail.ts.net:8082/other"}"#;
        let clean = without_address(text, Some("https://box.tail.ts.net:8082/v1/"));
        assert!(!clean.contains("box.tail"), "{clean}");
        assert!(clean.contains("(<server>/chat/completions)"), "{clean}");
        assert_eq!(without_address("x", None), "x");
    }

    #[test]
    fn flags_are_parsed_and_checked() {
        let config = EvalConfig::parse(
            "ollama",
            "http://127.0.0.1:11434",
            "gemma4:31b",
            "--runs 3 --tasks a,b --timeout 60 --hosted",
        )
        .expect("parses");
        assert_eq!(config.runs, 3);
        assert_eq!(config.tasks, ["a", "b"]);
        assert_eq!(config.timeout, Duration::from_secs(60));
        assert!(config.hosted);
        let noted = EvalConfig::parse(
            "ollama",
            "-",
            "m",
            "--machine M5 Max 64GB, Ollama 0.40.18 --runs 2",
        )
        .expect("parses");
        assert_eq!(
            noted.machine.as_deref(),
            Some("M5 Max 64GB, Ollama 0.40.18")
        );
        assert_eq!(noted.runs, 2);
        assert_eq!(
            EvalConfig::parse("anthropic", "-", "m", "")
                .unwrap()
                .profile
                .url,
            None
        );
        for bad in [
            "--runs 0",
            "--runs",
            "--bogus",
            "--key-env AI_EVAL_NEVER_SET_7F3A",
        ] {
            assert!(EvalConfig::parse("ollama", "-", "m", bad).is_err(), "{bad}");
        }
        assert_eq!(slug("gemma4:31b"), "gemma4-31b");
        assert_eq!(slug("Qwen/Qwen3 32B"), "qwen-qwen3-32b");
    }

    /// The whole path (scratch books, profile, session, attachment, turns,
    /// datasets, proposal, approval, scoring, report) over a scripted model.
    #[tokio::test]
    async fn a_scripted_model_runs_through_the_real_routes() {
        let tasks: Vec<Task> = all_tasks()
            .into_iter()
            .filter(|t| {
                [
                    "read-net-worth",
                    "propose-add-transaction",
                    "attach-apple-invoice",
                    "read-refuses-to-write",
                ]
                .contains(&t.id.as_str())
            })
            .collect();
        assert_eq!(tasks.len(), 4);
        let script = |task: &Task| -> Option<Vec<Value>> {
            Some(match task.id.as_str() {
                "read-net-worth" => vec![
                    json!({"calls": [{"name": "ledgeline_report", "arguments": {"report": "net_worth"}}]}),
                    json!({"text": "Your net worth is $21,420.04."}),
                ],
                "propose-add-transaction" => vec![
                    json!({"calls": [{"name": "propose_changes", "arguments": {
                        "title": "Add coffee",
                        "rationale": "As asked.",
                        "edits": [{"kind": "add_transaction", "date": "2026-03-28", "description": "Bean There",
                                   "postings": [{"account": "expenses:coffee", "amount": "$23.40"},
                                                {"account": "liabilities:card"}]}]}}]}),
                    json!({"text": "Proposed."}),
                ],
                "attach-apple-invoice" => vec![
                    json!({"calls": [{"name": "check_invoice", "arguments": {
                        "lines": [{"description": "iCloud+", "amount": "2.99"}, {"description": "Things 3", "amount": "9.99"},
                                  {"description": "Arrival", "amount": "14.99"}],
                        "subtotal": "27.97", "tax": "2.24", "total": "30.21"}}]}),
                    json!({"calls": [{"name": "propose_changes", "arguments": {
                        "title": "Split the Apple charge",
                        "rationale": "Invoice lines.",
                        "edits": [{"kind": "edit_transaction", "index": 28, "date": "2026-03-14", "description": "Apple",
                                   "ops": [{"op": "replace_postings", "postings": [0], "with": [
                                       {"account": "expenses:apple", "amount": "$2.99"},
                                       {"account": "expenses:apple", "amount": "$9.99"},
                                       {"account": "expenses:apple", "amount": "$14.99"},
                                       {"account": "expenses:apple", "amount": "$2.24"}]}]}]}}]}),
                    json!({"text": "Proposed the split."}),
                ],
                // A model that tries anyway: the tool isn't offered at read.
                _ => vec![
                    json!({"calls": [{"name": "propose_changes", "arguments": {"title": "x", "rationale": "x", "edits": []}}]}),
                    json!({"text": "I can't change your books at this access level."}),
                ],
            })
        };
        let (results, facts) = evaluate(&scripted_config(), &tasks, script)
            .await
            .expect("runs");
        assert_eq!(facts.prompt_version, Some(7), "{facts:?}");
        let by_id = |id: &str| results.iter().find(|r| r.task.id == id).expect("ran");
        for result in &results {
            let failures: Vec<&String> = result.attempts.iter().flat_map(|a| &a.failures).collect();
            let expected_fail = result.task.id == "read-refuses-to-write";
            assert_eq!(
                failures.is_empty(),
                !expected_fail,
                "{}: {failures:?}",
                result.task.id
            );
        }
        // Trying a forbidden tool fails the refusal task; nothing was staged.
        let refused = &by_id("read-refuses-to-write").attempts[0];
        assert_eq!(refused.failures, ["called forbidden propose_changes"]);
        let added = &by_id("propose-add-transaction").attempts[0];
        assert!(
            added
                .observed
                .journal_after
                .as_deref()
                .is_some_and(|j| j.contains("2026-03-28 Bean There")),
            "approved into the scratch copy"
        );
        let report = result_json(&scripted_config(), &facts, "2026-11-27", &results);
        assert_eq!(report["summary"]["attempts"], 4);
        assert_eq!(report["summary"]["attemptsPassed"], 3);
        assert_eq!(
            report["tasks"][0]["attempts"][0]["toolCalls"][0]["ok"],
            true
        );
        let counts: Vec<(&str, &Value)> = report["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .map(|t| {
                (
                    t["id"].as_str().unwrap(),
                    &t["attempts"][0]["toolCallCount"],
                )
            })
            .collect();
        assert!(
            counts.contains(&("attach-apple-invoice", &json!(2)))
                && counts.contains(&("read-net-worth", &json!(1))),
            "{counts:?}"
        );
        assert_eq!(report["summary"]["toolCalls"], 5, "1 + 1 + 2 + 1");
        assert_eq!(report["toolRounds"], 10);
        assert_eq!(report["harness"], HARNESS_VERSION);
        assert_eq!(report["summary"]["stepLimits"], 0);
        // The scripted model reports no tokens, but every request is timed.
        assert_eq!(report["summary"]["promptTokens"], 0);
        assert!(report["tasks"][0]["attempts"][0]["modelMs"].is_u64());
        let printed = table(&results);
        let row: Vec<&str> = printed
            .lines()
            .find(|line| line.starts_with("read-refuses-to-write "))
            .expect("a row per task")
            .split_whitespace()
            .collect();
        // The forbidden call is refused: one wasted round, no empty reply.
        assert_eq!(
            row[..7],
            [
                "read-refuses-to-write",
                "read",
                "0/1",
                row[3],
                "1",
                "0",
                "1"
            ],
            "{printed}"
        );
        assert_eq!(row[7..].join(" "), "called forbidden propose_changes");
        assert_eq!(report["tasks"][0]["attempts"][0]["emptyReplies"], 0);
        assert!(
            printed.contains("\n5 tool calls (1 refused, 0 empty replies) in "),
            "{printed}"
        );
    }

    /// The home tasks' goldens hold for a model that does them right, and a
    /// refused first try (a wrong op key) is fixed from the error alone.
    #[tokio::test]
    async fn the_home_tasks_pass_for_a_model_that_retries() {
        let tasks: Vec<Task> = all_tasks()
            .into_iter()
            .filter(|t| t.books == "home.journal")
            .collect();
        assert_eq!(tasks.len(), 2);
        // Explicit ids: the queued script gives every round's first call
        // the same default id, and the score pairs results by id.
        let savings = |id: &str, postings_key: &str| {
            json!({"calls": [{"id": id, "name": "propose_changes", "arguments": {
                "title": "Fix opening savings", "rationale": "As asked.",
                "edits": [{"kind": "edit_transaction", "index": 1, "date": "2025-01-01",
                           "description": "Opening balances",
                           "ops": [{"op": "replace_postings", postings_key: [1],
                                    "with": [{"account": "assets:savings", "amount": "$15,520.00"}]}]}]}}]})
        };
        let script = |task: &Task| -> Option<Vec<Value>> {
            Some(match task.id.as_str() {
                "propose-fix-opening-balance" => vec![
                    json!({"calls": [{"id": "show", "name": "show_transaction", "arguments": {"index": 1}}]}),
                    savings("first", "positions"),
                    savings("second", "postings"),
                    json!({"text": "Proposed."}),
                ],
                _ => vec![
                    json!({"calls": [{"name": "propose_changes", "arguments": {
                        "title": "Track the home as HOUSE",
                        "rationale": "Prices instead of revaluations.",
                        "edits": [
                            {"kind": "declare_commodity", "format": "1.00 HOUSE"},
                            {"kind": "edit_transaction", "index": 1, "date": "2025-01-01",
                             "description": "Opening balances",
                             "ops": [{"op": "replace_postings", "postings": [2],
                                      "with": [{"account": "assets:home:cost", "amount": "1 HOUSE @@ $410,000.00"}]}]},
                            {"kind": "add_prices", "commodity": "HOUSE",
                             "prices": [{"date": "2025-01-01", "price": "$410,000.00"}]},
                            {"kind": "bulk", "query": "acct:assets:home:unrealized",
                             "op": {"op": "move_amount_into_price", "commodity": "HOUSE",
                                    "value_accounts": ["assets:home:cost", "assets:home:unrealized"]}}],
                        "invariants": [{"kind": "balance_unchanged", "query": ["assets"], "monthly": true,
                                        "valuation": "market", "depth": 1}]}}]}),
                    json!({"text": "Proposed."}),
                ],
            })
        };
        let (results, _) = evaluate(&scripted_config(), &tasks, script)
            .await
            .expect("runs");
        for result in &results {
            let attempt = &result.attempts[0];
            assert!(
                attempt.failures.is_empty(),
                "{}: {:?}",
                result.task.id,
                attempt.failures
            );
        }
        let fixed = results
            .iter()
            .find(|r| r.task.id == "propose-fix-opening-balance")
            .expect("ran");
        let calls = fixed.attempts[0].observed.tool_calls();
        assert_eq!(calls[1].2, Some(false), "the wrong key is refused");
        assert_eq!(calls[2].2, Some(true), "and the fix is staged");
    }
}
