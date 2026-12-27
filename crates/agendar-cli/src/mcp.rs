use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize as _;
use serde_json::{Value, json};

use agendar_core::model::Harness;
use agendar_core::model::validate::{PROJECT_GLYPHS, grace, limits};
use agendar_core::reduce::audience::Route;

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const MAX_WAIT: &str = "30m";
const DEFAULT_WAIT: &str = "5m";

const INSTRUCTIONS: &str = "Agendar is the human's radar for this project. Keep it true while you work:\n\
1. `board` first: see open steps, `free` (abandoned) steps, your steps and what you may start. Check `free` steps BEFORE calling `declare_step`:\n\
   - Unfinished & in scope -> adopt it with `start` on that node (do not create a duplicate).\n\
   - Already merged/shipped in git (verify via `git log` / files first, never guess) -> reconcile directly with `done` (omit `attempt`, pass commit/verification proof in `note`).\n\
   - Split or superseded by newer steps -> reconcile with `drop` (omit `attempt`, name the replacing step(s) in `note`).\n\
   Never touch a step another live/stalled agent still holds (use `ask` takeover) or one with an open human question.\n\
2. Board = active work, not a wishlist: only `declare_step` for work you intend to execute (parking-lot ideas & minor nits belong in a `finding` report or Threads). `start` a step with an honest ETA range before working on it.\n\
3. Before applying a meaningful choice left to you, use `point`. Read inbox before dependent work. A held point stops that step and descendants only. Confirm requests at the latest revision. While working, `pulse` at real milestones (new eta when your estimate changes); `deliver` finished work with demos and a disclosure (`schema` kind delivery; it clears the no-demo budget block), then `wait` with delivery_id; `done` when a step is finished, `verify` with criterion evidence, `drop` when you abandon it or prune obsolete agent-declared untouched planned steps. A step whose gate is awaiting_upstream waits for its upstream steps to be accepted: start another one.\n\
4. A decision only the human can make: `ask` with a card (shapes and limits: `schema` kind card), then `wait` for the answer; apply the receipt and `ack` it. If the receipt's chose.id is `own`, follow own_answer.\n\
   Route every message to the human by ONE rule (they never overlap):\n\
   - Blocking decision or bounded choice (2-4 options, go/no-go, approval, consent) -> `ask` (+ `report` kind proposal when long). It shows in Needs you, iPhone and Watch, and needs the human's answer and your `ack`. Never put it in `mail_open`.\n\
   - Non-blocking, open-ended discussion (plan or RFC draft, research brief, side finding, milestone walkthrough) -> `mail_open` (attach `reports` when long). It waits quietly unread in Threads only: no `ask`, no `ack`, no `settle` debt, never Needs you. Never fake an `ask` card just to share context.\n\
   - The human's thread waiting for an agent -> `mail_read`, `mail_ack`, `mail_reply` (step 6). When a thread converges into a concrete decision, `ask` it on the step and attach it with `mail_reply` asks: [ask_id].\n\
   - Routine step progress -> `pulse`; never a thread.\n\
5. Call `inbox` after long work: it carries answers, reminders (overdue steps, plan changes) and `mail`, the human's threads waiting for an agent.\n\
6. Mail: `mail_read` a thread (its images/artifacts are local files you can open), `mail_ack` it with a fitting emoji (e.g. 👀/💡/🛠️/🎯/🔥/👍) when you take it on, answer with `mail_reply` (attach `reports`/`asks`/`diffs`/`evidence`; resolve: true when done). A proposal, options or any decision for the human MUST go on a card: call `ask` (and `report` kind proposal when it needs detail), then `mail_reply` with `asks: [ask_id]`; never list choices as plain text in `message` for the human to type back (such a reply is rejected; `force: true` only for a genuine false positive). `mail_open` starts a thread of your own (subject, message, at least 1 tag, e.g. `plan`): the human's reply comes back to you through `inbox` like any thread; at most 3 of your threads wait unread, so continue an existing one rather than opening another. `mail_list` shows every open thread. Tag an untagged thread on `mail_ack`/`mail_reply` with `tags`, intent first: put 1 built-in triage tag first (`feature`, `bug`, `question`, `polish`, `plan`: built in, they never need `new_tag: true`/`new: true`; always honor the human's explicit label, e.g. \"feature request\" -> `feature`, \"bug\" -> `bug`), plus optionally 1-2 scope tags (`ios`, `watch`, `cli`, `ui`, …) reusing `project_tags` from `mail_read` (`new_tag: true` mints a new scope tag); `mail_tags`, `mail_tag` and `mail_tag_merge` manage the vocabulary. Report annotations: `mail_read` lists the human's `annotations` (n, line, block, section, quote, text, status) with the report's local `path`; answer each item in `mail_reply` with `annotation_replies` [{n, state: addressed|declined|question, text}] (`annotation_to` names the batch when the thread has several), attaching the revised report in `reports` when you changed it.\n\
7. Project identity: when `board.project.declared` is false, `declare_project` with title, brief, goal, glyph and icon; when `board.project.has_icon` is false, patch `icon` (the repo's logo, app icon or favicon; else a clean square svg mark) and `glyph` alone.\n\
8. Before you stop, call `settle`: every step you hold is done, dropped, delivered or has a future ETA; `withdraw` your questions that no longer matter; `mail_resolve` threads whose matter is done.\n\
9. Other threads and projects: `mail_list` with `project` or `all_projects: true` and `mail_read` with `project` read any project's threads (read-only; you write only to your own project). Link a thread with `thread_refs` (`<project>/<thread_id>`) on `mail_reply`/`mail_open`. To ask another project's agent for work, `mail_handoff_send` from your thread (your first handoff waits for the human's approval; a chain has a hop budget). A handoff sent to you shows in `inbox` `handoffs`: read the source with `mail_read` (project), `mail_handoff_ack` it, then answer with `mail_handoff_send` in_reply_to or `mail_handoff_complete`. Never loop handoffs back and forth.\n\
Never guess a human decision. Never invent progress.";

const OBSERVE_EVERY: Duration = Duration::from_secs(5 * 60);

pub fn run(harness: Harness, globals: Vec<String>) -> i32 {
    let harness_pid = harness_pid(harness);
    let state = Arc::new(Server {
        harness,
        globals,
        cli: agendar_core::service::cli_token(),
        session: Mutex::new(None),
        out: Mutex::new(std::io::stdout()),
        window: format!(
            "{}-{}",
            harness_session_id(harness, harness_pid),
            std::process::id()
        ),
        observed: Mutex::new(None),
        told_mail: Mutex::new(HashSet::new()),
        told_free: Mutex::new(HashSet::new()),
    });
    let stdin = std::io::stdin();
    let mut workers = Vec::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(_) => {
                state.send(&json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {"code": -32700, "message": "Parse error"},
                }));
                continue;
            }
        };
        let id = message.get("id").cloned();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else { continue };
        match method.as_str() {
            "initialize" => {
                state.reply(&id, initialize(&params));
                state.observe("waiting");
            }
            "ping" => state.reply(&id, json!({})),
            "tools/list" => state.reply(&id, json!({"tools": tools()})),
            "tools/call" => {
                let state = Arc::clone(&state);
                workers.push(std::thread::spawn(move || {
                    let result = state.call(&params);
                    state.reply(&id, result);
                }));
            }
            _ => state.send(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("Method not found: {method}")},
            })),
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
    state.close();
    0
}

struct Server {
    harness: Harness,
    globals: Vec<String>,
    cli: String,
    session: Mutex<Option<String>>,
    out: Mutex<std::io::Stdout>,
    window: String,
    observed: Mutex<Option<(&'static str, Option<String>, Instant)>>,
    told_mail: Mutex<HashSet<String>>,
    told_free: Mutex<HashSet<String>>,
}

impl Server {
    fn send(&self, message: &Value) {
        if let Ok(mut out) = self.out.lock() {
            let _ = serde_json::to_writer(&mut *out, message);
            let _ = out.write_all(b"\n");
            let _ = out.flush();
        }
    }

    fn reply(&self, id: &Value, result: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn call(&self, params: &Value) -> Value {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let empty = json!({});
        let arguments = params.get("arguments").unwrap_or(&empty);
        let Some((args, stdin)) = command_for(name, arguments) else {
            return tool_error(argument_error(name, arguments));
        };
        let session = if name == "schema" {
            None
        } else {
            match self.ensure_session() {
                Ok(session) => Some(session),
                Err(error) => return tool_error(error),
            }
        };
        self.observe("working");
        match run_cli(&self.globals, &args, session.as_deref(), stdin.as_deref()) {
            Ok(text) => {
                let mut content = vec![json!({"type": "text", "text": text})];
                if should_nudge_mail(name)
                    && let Some(session_id) = session.as_deref()
                    && let Some(notice) = self.pending_mail_notice(session_id)
                {
                    content.push(json!({"type": "text", "text": notice}));
                }
                if should_nudge_free(name)
                    && let Some(session_id) = session.as_deref()
                    && let Some(notice) = self.pending_free_notice(session_id, name, &text)
                {
                    content.push(json!({"type": "text", "text": notice}));
                }
                json!({"content": content, "isError": false})
            }
            Err(text) => tool_error(mcp_error_text(name, &text, &self.cli)),
        }
    }

    fn pending_mail_notice(&self, session: &str) -> Option<String> {
        let args = ["mail".to_owned(), "list".to_owned()];
        let stdout = run_cli(&self.globals, &args, Some(session), None).ok()?;
        let value: Value = serde_json::from_str(&stdout).ok()?;
        let mut told = self.told_mail.lock().ok()?;
        let threads = format_unread_mail_notice(&value, &mut told);
        let handoffs = format_handoff_notice(&value, &mut told);
        match (threads, handoffs) {
            (Some(threads), Some(handoffs)) => Some(format!("{threads}{handoffs}")),
            (threads, handoffs) => threads.or(handoffs),
        }
    }

    fn pending_free_notice(
        &self,
        session: &str,
        tool: &str,
        response_text: &str,
    ) -> Option<String> {
        let value: Value = if tool == "board" {
            serde_json::from_str(response_text).ok()?
        } else {
            let args = ["board".to_owned(), "--cached".to_owned()];
            let stdout = run_cli(&self.globals, &args, Some(session), None).ok()?;
            serde_json::from_str(&stdout).ok()?
        };
        let mut told = self.told_free.lock().ok()?;
        format_free_steps_notice(&value, &mut told)
    }

    fn registered(&self) -> Option<String> {
        self.session.lock().ok().and_then(|session| session.clone())
    }

    fn observe(&self, state: &'static str) {
        if !observes(self.harness) {
            return;
        }
        let session = self.registered();
        {
            let Ok(mut last) = self.observed.lock() else {
                return;
            };
            if let Some((known, known_session, at)) = last.as_ref()
                && *known == state
                && *known_session == session
                && at.elapsed() < OBSERVE_EVERY
            {
                return;
            }
            *last = Some((state, session.clone(), Instant::now()));
        }
        let mut args = self.globals.clone();
        args.extend(observe_args(
            self.harness,
            &self.window,
            state,
            session.as_deref(),
            false,
        ));
        if let Ok(mut child) = spawn_quiet(&args) {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    fn close(&self) {
        if !observes(self.harness) {
            return;
        }
        let session = self.registered();
        let mut args = self.globals.clone();
        args.extend(observe_args(
            self.harness,
            &self.window,
            "ended",
            session.as_deref(),
            session.is_some(),
        ));
        if let Ok(mut child) = spawn_quiet(&args) {
            let _ = child.wait();
        }
    }

    fn ensure_session(&self) -> Result<String, String> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| "Session lock poisoned.".to_owned())?;
        if let Some(session) = guard.as_ref() {
            return Ok(session.clone());
        }
        let harness_pid = harness_pid(self.harness);
        let harness_session = harness_session_id(self.harness, harness_pid);
        let repo = repo().ok_or_else(|| "The MCP server has no working folder.".to_owned())?;
        let args = vec![
            "init".to_owned(),
            "--harness".to_owned(),
            harness_arg(self.harness).to_owned(),
            "--harness-session".to_owned(),
            harness_session,
            "--pid".to_owned(),
            harness_pid.to_string(),
            "--repo".to_owned(),
            repo.to_string_lossy().into_owned(),
        ];
        let text = run_cli(&self.globals, &args, None, None)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("Unreadable init output: {error}."))?;
        let session = value["data"]["session"]
            .as_str()
            .ok_or_else(|| format!("init returned no session: {text}"))?
            .to_owned();
        *guard = Some(session.clone());
        Ok(session)
    }
}

fn observes(harness: Harness) -> bool {
    !matches!(harness, Harness::ClaudeCode | Harness::Codex)
}

fn repo() -> Option<std::path::PathBuf> {
    std::env::var_os("AGENDAR_REPO")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
}

fn observe_args(
    harness: Harness,
    window: &str,
    state: &str,
    session: Option<&str>,
    end_session: bool,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "hook",
        "observe",
        "--harness",
        harness_arg(harness),
        "--state",
        state,
        "--id",
        window,
        "--owner-pid",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect();
    args.push(std::process::id().to_string());
    if let Some(repo) = repo() {
        args.push("--cwd".to_owned());
        args.push(repo.to_string_lossy().into_owned());
    }
    if let Some(session) = session {
        args.push("--session".to_owned());
        args.push(session.to_owned());
        if end_session {
            args.push("--end-session".to_owned());
        }
    }
    args
}

fn spawn_quiet(args: &[String]) -> std::io::Result<std::process::Child> {
    Command::new(std::env::current_exe()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

const MAIL_TOOLS: [&str; 14] = [
    "mail_resolve",
    "mail_list",
    "mail_read",
    "mail_open",
    "mail_ack",
    "mail_reply",
    "mail_wait",
    "mail_tag",
    "mail_tags",
    "mail_tag_merge",
    "mail_handoff_send",
    "mail_handoff_ack",
    "mail_handoff_complete",
    "mail_handoff_list",
];

fn should_nudge_mail(tool: &str) -> bool {
    !matches!(tool, "schema" | "inbox") && !MAIL_TOOLS.contains(&tool)
}

fn should_nudge_free(tool: &str) -> bool {
    tool != "schema" && !MAIL_TOOLS.contains(&tool)
}

fn format_free_steps_notice(board_json: &Value, told: &mut HashSet<String>) -> Option<String> {
    let mut fresh: Vec<(String, String, String, String, Option<String>)> = Vec::new();
    if let Some(steps) = board_json.pointer("/data/free").and_then(Value::as_array) {
        for step in steps {
            let Some(node) = step.get("node").and_then(Value::as_str) else {
                continue;
            };
            let attempt = step
                .get("attempt")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let key = format!("free:{node}:{attempt}");
            if told.contains(&key) {
                continue;
            }
            let title = step.get("title").and_then(Value::as_str).unwrap_or(node);
            let age = step
                .get("abandoned_for")
                .and_then(Value::as_str)
                .unwrap_or("abandoned");
            let note = step.get("note").and_then(Value::as_str).map(str::to_owned);
            fresh.push((key, node.to_owned(), title.to_owned(), age.to_owned(), note));
        }
    }
    let untouched = board_json
        .pointer("/data/untouched_planned")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let show_untouched = untouched >= 5 && !told.contains("untouched:banner");
    if fresh.is_empty() && !show_untouched {
        return None;
    }
    let mut notice = String::new();
    if !fresh.is_empty() {
        notice.push_str(&format!(
            "Agendar abandoned (`free`) steps ({}): check before declaring new steps:\n",
            fresh.len()
        ));
        for (key, node, title, age, note) in fresh.into_iter().take(5) {
            told.insert(key);
            let tail = note
                .as_deref()
                .map(|n| format!(" — last note: {n}"))
                .unwrap_or_default();
            notice.push_str(&format!("- {node} ({title}, free {age}){tail}\n"));
        }
        notice.push_str(
            "Act on relevant ones: unfinished -> `start` on that node (do not duplicate); verified merged in `git log` -> `done` (omit `attempt`, cite commit/proof in `note`); split/superseded -> `drop` (omit `attempt`, name replacing step in `note`).\n",
        );
    }
    if show_untouched {
        told.insert("untouched:banner".to_owned());
        notice.push_str(&format!(
            "Agendar backlog hygiene: {untouched} untouched legacy planned steps (>14d/passed by, excluded from forecast). Drop obsolete agent-declared ones via `drop` with a reason, or check `settle`.\n"
        ));
    }
    Some(notice)
}

fn tells(row: &Value) -> bool {
    row.get("route")
        .and_then(|route| Route::deserialize(route).ok())
        .is_some_and(Route::tells)
}

fn format_unread_mail_notice(mail_list_json: &Value, told: &mut HashSet<String>) -> Option<String> {
    let threads = mail_list_json.pointer("/data/threads")?.as_array()?;
    let mut fresh: Vec<(String, String, String)> = Vec::new();
    for thread in threads {
        if !tells(thread) {
            continue;
        }
        let Some(id) = thread.get("thread_id").and_then(Value::as_str) else {
            continue;
        };
        let updated = thread
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let key = format!("{id}:{updated}");
        if told.contains(&key) {
            continue;
        }
        let preview = thread
            .get("preview")
            .and_then(Value::as_str)
            .unwrap_or("(image)");
        fresh.push((key, id.to_owned(), preview.to_owned()));
    }
    if fresh.is_empty() {
        return None;
    }
    let mut notice = format!(
        "Agendar Threads: {} human message(s) waiting for an agent:\n",
        fresh.len()
    );
    for (key, id, preview) in fresh.into_iter().take(5) {
        told.insert(key);
        notice.push_str(&format!(
            "- {preview} (thread {id}): call `mail_read`, `mail_ack` (pick a fitting emoji, e.g. 👀/💡/🛠️/🎯/🔥/👍), and `mail_reply`.\n"
        ));
    }
    notice.push_str(
        "A proposal, options or any decision for the human: `ask` a decision card first, then `mail_reply` with `asks: [ask_id]`; never plain-text choices in `message`.\n",
    );
    Some(notice)
}

fn format_handoff_notice(mail_list_json: &Value, told: &mut HashSet<String>) -> Option<String> {
    let handoffs = mail_list_json.pointer("/data/handoffs")?.as_array()?;
    let mut fresh: Vec<(String, String)> = Vec::new();
    for handoff in handoffs {
        if !tells(handoff) {
            continue;
        }
        let Some(id) = handoff.get("handoff_id").and_then(Value::as_str) else {
            continue;
        };
        let key = format!("handoff:{id}");
        if told.contains(&key) {
            continue;
        }
        let field = |name: &str| {
            handoff
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        fresh.push((
            key,
            format!(
                "- handoff {id} on thread {} from project {} (thread {}): {}",
                field("thread_id"),
                field("from_project"),
                field("from_thread"),
                field("summary"),
            ),
        ));
    }
    if fresh.is_empty() {
        return None;
    }
    let mut notice = format!(
        "Agendar handoffs: {} from other threads waiting for an agent:\n",
        fresh.len()
    );
    for (key, line) in fresh.into_iter().take(5) {
        told.insert(key);
        notice.push_str(&line);
        notice.push('\n');
    }
    notice.push_str(
        "Read the source with `mail_read` (project, thread_id), `mail_handoff_ack` it, then answer with `mail_handoff_send` (in_reply_to) or `mail_handoff_complete`.\n",
    );
    Some(notice)
}

fn tool_error(text: String) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": true})
}

fn error_envelope(code: &str, message: String, field: Option<String>, hint: String) -> String {
    let mut error = json!({"code": code, "message": message, "hint": hint, "retryable": false});
    if let Some(field) = field {
        error["field"] = Value::String(field);
    }
    json!({"v": 1, "ok": false, "error": error}).to_string()
}

fn argument_error(name: &str, arguments: &Value) -> String {
    let listed = tools();
    let Some(tool) = listed.iter().find(|tool| tool["name"] == name) else {
        let names: Vec<&str> = listed
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        return error_envelope(
            "E_USAGE",
            format!("Unknown tool `{name}`."),
            None,
            format!("Call one of: {}.", names.join(", ")),
        );
    };
    let schema = &tool["inputSchema"];
    if !arguments.is_object() {
        return error_envelope(
            "E_VALIDATION",
            format!("The arguments of `{name}` must be one JSON object."),
            Some("/".to_owned()),
            "Pass the parameters listed in the tool's inputSchema.".to_owned(),
        );
    }
    let missing: Vec<&str> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| match arguments.get(*key) {
            None | Some(Value::Null) => true,
            Some(Value::String(text)) => text.is_empty(),
            _ => false,
        })
        .collect();
    if !missing.is_empty() {
        let list: Vec<String> = missing.iter().map(|key| format!("`{key}`")).collect();
        return error_envelope(
            "E_VALIDATION",
            format!(
                "Missing required argument{} {} for `{name}`.",
                if missing.len() == 1 { "" } else { "s" },
                list.join(", ")
            ),
            Some(format!("/{}", missing[0])),
            format!("Pass {} (see the tool's inputSchema).", list.join(", ")),
        );
    }
    if let Some(properties) = schema["properties"].as_object() {
        for (key, value) in arguments.as_object().into_iter().flatten() {
            let Some(expected) = properties.get(key).and_then(|spec| spec["type"].as_str()) else {
                continue;
            };
            let fits = match expected {
                "string" => value.is_string(),
                "boolean" => value.is_boolean(),
                "integer" => value.is_u64() || value.is_i64(),
                "array" => value.is_array() || value.is_null(),
                "object" => value.is_object(),
                _ => true,
            };
            let items_fit = expected != "array"
                || properties[key]["items"]["type"].as_str() != Some("string")
                || value
                    .as_array()
                    .is_none_or(|items| items.iter().all(Value::is_string));
            if !fits || !items_fit {
                let shape = if items_fit {
                    format!("a {expected}")
                } else {
                    "an array of strings".to_owned()
                };
                return error_envelope(
                    "E_VALIDATION",
                    format!("Invalid argument `{key}` for `{name}`: expected {shape}."),
                    Some(format!("/{key}")),
                    format!("Pass `{key}` as {shape}."),
                );
            }
        }
    }
    let (field, rule) = match name {
        "ask" => (
            "/question",
            "Pass `card` (an object; see `schema` kind card), or `question` with 2-4 string `options`.",
        ),
        "wait" => (
            "/ask_id",
            "Pass `ask_id`, or `delivery_id` for a delivery's verdict; `timeout` like 5m.",
        ),
        "mail_wait" => ("/timeout", "`timeout` is a duration like 5m or 30m."),
        "mail_tag" => (
            "/tags",
            "Pass `thread_id` with 1-4 `tags` (or `clear: true`), or a `batch` array.",
        ),
        "mail_tag_merge" => ("/from", "Pass 1-8 `from` tags and one `to` tag."),
        "mail_open" => (
            "/tags",
            "Pass `subject` and at least 1 tag in `tags` (intent first, e.g. plan).",
        ),
        "mail_reply" => (
            "/annotation_replies",
            "Each `annotation_replies` item is {n, state: addressed|declined|question, text}.",
        ),
        "deliver" => (
            "/delivery",
            "`delivery` is an object; see `schema` kind delivery.",
        ),
        "verify" => ("/evidence", "`evidence` is an array of criterion results."),
        _ => ("/", "Check the parameters against the tool's inputSchema."),
    };
    error_envelope(
        "E_VALIDATION",
        format!("Invalid arguments for `{name}`."),
        Some(field.to_owned()),
        rule.to_owned(),
    )
}

const MCP_NAMES: [(&str, &str); 66] = [
    ("mail handoff complete", "mail_handoff_complete"),
    ("mail handoff send", "mail_handoff_send"),
    ("mail handoff list", "mail_handoff_list"),
    ("mail handoff ack", "mail_handoff_ack"),
    ("progress started", "start"),
    ("progress done", "done"),
    ("progress dropped", "drop"),
    ("progress verified", "verify"),
    ("project declare", "declare_project"),
    ("feature declare", "declare_step"),
    ("mail reply", "mail_reply"),
    ("mail open", "mail_open"),
    ("mail read", "mail_read"),
    ("mail ack", "mail_ack"),
    ("mail resolve", "mail_resolve"),
    ("mail list", "mail_list"),
    ("mail tags", "mail_tags"),
    ("mail tag-merge", "mail_tag_merge"),
    ("mail tag", "mail_tag"),
    ("mail wait", "mail_wait"),
    ("--target-session", "target_session"),
    ("--annotation-to", "annotation_to"),
    ("--all-projects", "all_projects: true"),
    ("--from-project", "project"),
    ("--in-reply-to", "in_reply_to"),
    ("--to-project", "to_project"),
    ("--ref-thread", "thread_refs"),
    ("--to-thread", "to_thread"),
    ("--max-hops", "max_hops"),
    ("--handoff", "handoff_id"),
    ("--evidence-json", "evidence"),
    ("--diff-title", "diff_titles"),
    ("--force-tag", "force_tag: true"),
    ("--new-tag", "new_tag: true"),
    ("--supersedes", "supersedes"),
    ("--boundary", "boundary: true"),
    ("--recommend", "recommend"),
    ("--question", "question"),
    ("--delivery", "delivery_id"),
    ("--milestone", "milestone"),
    ("--resolve", "resolve: true"),
    ("--message", "message"),
    ("--receipt", "receipt"),
    ("--subject", "subject"),
    ("--summary", "summary"),
    ("--timeout", "timeout"),
    ("--applies", "applies"),
    ("--attempt", "attempt"),
    ("--option", "options"),
    ("--file", "files"),
    ("--report", "reports"),
    ("--reason", "reason"),
    ("--thread", "thread_id"),
    ("--force", "force: true"),
    ("--video-poster", "video_posters"),
    ("--video", "videos"),
    ("--asset", "assets"),
    ("--media", "media"),
    ("--image", "images"),
    ("--title", "title"),
    ("--diff", "diffs"),
    ("--kind", "kind"),
    ("--node", "node"),
    ("--note", "note"),
    ("--eta", "eta"),
    ("--ask", "asks"),
];

fn mcp_terms(text: &str, cli: &str) -> String {
    let mut text = text.replace(&format!("{cli} "), "");
    text = text.replace(&format!("{} ", agendar_core::service::cli_base_token()), "");
    text = text.replace("`agendar ", "`").replace(" agendar ", " ");
    for (from, to) in MCP_NAMES {
        text = text.replace(from, to);
    }
    text
}

fn mcp_error_text(name: &str, text: &str, cli: &str) -> String {
    let Ok(mut envelope) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    for key in ["message", "hint"] {
        if let Some(value) = envelope["error"][key].as_str() {
            let rewritten = mcp_terms(value, cli);
            envelope["error"][key] = Value::String(rewritten);
        }
    }
    if envelope["error"].is_object() {
        envelope["error"]["tool"] = Value::String(name.to_owned());
    }
    envelope.to_string()
}

fn initialize(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let version = PROTOCOL_VERSIONS
        .iter()
        .find(|version| **version == requested)
        .copied()
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": "agendar", "version": env!("CARGO_PKG_VERSION")},
        "instructions": INSTRUCTIONS,
    })
}

fn run_cli(
    globals: &[String],
    args: &[String],
    session: Option<&str>,
    stdin: Option<&str>,
) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| format!("Cannot find agendar: {error}."))?;
    let mut command = Command::new(exe);
    command.args(globals);
    command.args(args);
    if let Some(session) = session {
        command.arg("--session").arg(session);
    }
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Cannot run agendar: {error}."))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let _ = pipe.write_all(text.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("agendar did not finish: {error}."))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

fn str_arg<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn string_list<'a>(arguments: &'a Value, key: &str) -> Option<Vec<&'a str>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(value) => value.as_array()?.iter().map(Value::as_str).collect(),
    }
}

fn push_tag_flags(push: &mut impl FnMut(&[&str]), arguments: &Value) -> Option<()> {
    let tags = string_list(arguments, "tags")?;
    if tags.is_empty() {
        return Some(());
    }
    for tag in tags {
        push(&["--tag", tag]);
    }
    if arguments.get("new_tag").and_then(Value::as_bool) == Some(true) {
        push(&["--new-tag"]);
    }
    if arguments.get("force_tag").and_then(Value::as_bool) == Some(true) {
        push(&["--force-tag"]);
    }
    Some(())
}

fn push_content_flags(push: &mut impl FnMut(&[&str]), arguments: &Value) -> Option<Option<String>> {
    for (key, flag) in [
        ("images", "--image"),
        ("videos", "--video"),
        ("video_posters", "--video-poster"),
        ("files", "--file"),
        ("reports", "--report"),
        ("asks", "--ask"),
        ("diffs", "--diff"),
        ("diff_titles", "--diff-title"),
        ("thread_refs", "--ref-thread"),
    ] {
        for value in string_list(arguments, key)? {
            push(&[flag, value]);
        }
    }
    let evidence = arguments
        .get("evidence")
        .filter(|evidence| evidence.as_array().is_some_and(|items| !items.is_empty()));
    if evidence.is_some() {
        push(&["--evidence-json", "-"]);
    }
    Some(evidence.map(Value::to_string))
}

fn request_id() -> String {
    format!("mcp-{}", ulid::Ulid::generate())
}

fn command_for(name: &str, arguments: &Value) -> Option<(Vec<String>, Option<String>)> {
    let mut args: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| args.extend(items.iter().map(|item| (*item).to_owned()));
    let mut stdin = None;
    let mutating = !matches!(
        name,
        "board"
            | "settle"
            | "inbox"
            | "wait"
            | "schema"
            | "mail_list"
            | "mail_read"
            | "mail_wait"
            | "mail_tags"
            | "mail_handoff_list"
    );
    match name {
        "board" => {
            push(&["board"]);
            if let Some(milestone) = arguments.get("milestone").and_then(Value::as_str) {
                push(&["--milestone", milestone]);
            } else if arguments.get("all").and_then(Value::as_bool) == Some(true) {
                push(&["--all"]);
            }
            if let Some(out) = str_arg(arguments, "out") {
                push(&["--out", out]);
            }
        }
        "inbox" => push(&["inbox"]),
        "settle" => push(&["settle"]),
        "schema" => push(&["schema", str_arg(arguments, "kind").unwrap_or("card")]),
        "declare_project" => {
            push(&["project", "declare", "--json", "-"]);
            stdin = Some(arguments.to_string());
        }
        "declare_step" => {
            let node = str_arg(arguments, "node")?;
            let mut body = arguments.clone();
            body.as_object_mut()?.remove("node");
            push(&["feature", "declare", "--node", node, "--json", "-"]);
            stdin = Some(body.to_string());
        }
        "start" => {
            push(&["progress", "started", "--node", str_arg(arguments, "node")?]);
            if let Some(eta) = str_arg(arguments, "eta") {
                push(&["--eta", eta]);
            }
            if let Some(note) = str_arg(arguments, "note") {
                push(&["--note", note]);
            }
            if let Some(applies) = str_arg(arguments, "applies") {
                push(&["--applies", applies]);
            }
        }
        "resource" => {
            push(&["resource"]);
            if let Some(change) = arguments.get("change") {
                push(&["--json", "-"]);
                stdin = Some(change.to_string());
            }
        }
        "point" => {
            push(&[
                "point",
                "--node",
                str_arg(arguments, "node")?,
                "--attempt",
                str_arg(arguments, "attempt")?,
                "--json",
                "-",
            ]);
            stdin = Some(arguments.get("update")?.to_string());
        }
        "pulse" => {
            push(&[
                "pulse",
                "--node",
                str_arg(arguments, "node")?,
                "--attempt",
                str_arg(arguments, "attempt")?,
                "--message",
                str_arg(arguments, "message")?,
            ]);
            if let Some(eta) = str_arg(arguments, "eta") {
                push(&["--eta", eta]);
            }
            if arguments.get("boundary").and_then(Value::as_bool) == Some(true) {
                push(&["--boundary"]);
            }
            if let Some(evidence) = arguments
                .get("evidence")
                .filter(|evidence| evidence.as_array().is_some_and(|items| !items.is_empty()))
            {
                push(&["--evidence-json", "-"]);
                stdin = Some(evidence.to_string());
            }
        }
        "done" => {
            push(&[
                "progress",
                "done",
                "--node",
                str_arg(arguments, "node")?,
                "--note",
                str_arg(arguments, "note")?,
            ]);
            if let Some(attempt) = str_arg(arguments, "attempt") {
                push(&["--attempt", attempt]);
            }
        }
        "drop" => {
            push(&[
                "progress",
                "dropped",
                "--node",
                str_arg(arguments, "node")?,
                "--note",
                str_arg(arguments, "note")?,
            ]);
            if let Some(attempt) = str_arg(arguments, "attempt") {
                push(&["--attempt", attempt]);
            }
        }
        "ask" => {
            push(&["ask", "--mode", str_arg(arguments, "mode").unwrap_or("ask")]);
            if let Some(node) = str_arg(arguments, "node") {
                push(&["--node", node]);
            }
            if let Some(card) = arguments.get("card").filter(|card| card.is_object()) {
                push(&["--json", "-"]);
                stdin = Some(card.to_string());
            } else {
                push(&["--question", str_arg(arguments, "question")?]);
                for option in arguments.get("options")?.as_array()? {
                    push(&["--option", option.as_str()?]);
                }
                let recommend = arguments
                    .get("recommend")
                    .and_then(Value::as_u64)
                    .map(|n| n.to_string());
                if let Some(recommend) = recommend.as_deref() {
                    push(&["--recommend", recommend]);
                }
                if let Some(why) = str_arg(arguments, "why") {
                    push(&["--why", why]);
                }
            }
            for media in string_list(arguments, "media")? {
                push(&["--media", media]);
            }
        }
        "wait" => {
            let timeout = str_arg(arguments, "timeout").unwrap_or(DEFAULT_WAIT);
            let timeout = if duration_seconds(timeout)? > duration_seconds(MAX_WAIT)? {
                MAX_WAIT
            } else {
                timeout
            };
            match str_arg(arguments, "delivery_id") {
                Some(delivery) => push(&["wait", "--delivery", delivery, "--timeout", timeout]),
                None => push(&["wait", str_arg(arguments, "ask_id")?, "--timeout", timeout]),
            }
        }
        "ack" => push(&["ack", str_arg(arguments, "answer_id")?]),
        "withdraw" => push(&[
            "withdraw",
            str_arg(arguments, "ask_id")?,
            "--reason",
            str_arg(arguments, "reason")?,
        ]),
        "deliver" => {
            let delivery = arguments
                .get("delivery")
                .filter(|value| value.is_object())?;
            push(&[
                "deliver",
                "--node",
                str_arg(arguments, "node")?,
                "--attempt",
                str_arg(arguments, "attempt")?,
                "--json",
                "-",
            ]);
            if let Some(receipt) = str_arg(arguments, "receipt") {
                push(&["--receipt", receipt]);
            }
            if let Some(supersedes) = str_arg(arguments, "supersedes") {
                push(&["--supersedes", supersedes]);
            }
            stdin = Some(delivery.to_string());
        }
        "verify" => {
            let evidence = arguments.get("evidence").filter(|value| value.is_array())?;
            push(&[
                "progress",
                "verified",
                "--node",
                str_arg(arguments, "node")?,
                "--attempt",
                str_arg(arguments, "attempt")?,
                "--json",
                "-",
            ]);
            stdin = Some(json!({"evidence": evidence}).to_string());
        }
        "mail_resolve" => {
            push(&[
                "mail",
                "resolve",
                "--thread",
                str_arg(arguments, "thread_id")?,
            ]);
            if let Some(note) = str_arg(arguments, "note") {
                push(&["--note", note]);
            }
        }
        "mail_list" => {
            push(&["mail", "list"]);
            if arguments.get("all").and_then(Value::as_bool) == Some(true) {
                push(&["--all"]);
            }
            for tag in string_list(arguments, "tags")? {
                push(&["--tag", tag]);
            }
            if arguments.get("untagged").and_then(Value::as_bool) == Some(true) {
                push(&["--untagged"]);
            }
            if arguments.get("all_projects").and_then(Value::as_bool) == Some(true) {
                push(&["--all-projects"]);
            } else if let Some(project) = str_arg(arguments, "project") {
                push(&["--from-project", project]);
            }
        }
        "mail_read" => {
            push(&["mail", "read", "--thread", str_arg(arguments, "thread_id")?]);
            if let Some(project) = str_arg(arguments, "project") {
                push(&["--from-project", project]);
            }
        }
        "mail_handoff_send" => {
            push(&[
                "mail",
                "handoff",
                "send",
                "--thread",
                str_arg(arguments, "thread_id")?,
                "--message",
                str_arg(arguments, "message")?,
            ]);
            for (key, flag) in [
                ("to_project", "--to-project"),
                ("to_thread", "--to-thread"),
                ("in_reply_to", "--in-reply-to"),
                ("target_session", "--target-session"),
            ] {
                if let Some(value) = str_arg(arguments, key) {
                    push(&[flag, value]);
                }
            }
            if let Some(hops) = arguments.get("max_hops").filter(|hops| !hops.is_null()) {
                push(&["--max-hops", &hops.as_u64()?.to_string()]);
            }
            stdin = push_content_flags(&mut push, arguments)?;
            if let Some(key) = str_arg(arguments, "request_id") {
                push(&["--request-id", key]);
                return Some((args, stdin));
            }
        }
        "mail_handoff_ack" | "mail_handoff_complete" => {
            let action = if name == "mail_handoff_ack" {
                "ack"
            } else {
                "complete"
            };
            push(&[
                "mail",
                "handoff",
                action,
                "--handoff",
                str_arg(arguments, "handoff_id")?,
            ]);
            if let Some(note) = str_arg(arguments, "note") {
                push(&["--note", note]);
            }
        }
        "mail_handoff_list" => {
            push(&["mail", "handoff", "list"]);
            if let Some(thread) = str_arg(arguments, "thread_id") {
                push(&["--thread", thread]);
            }
        }
        "mail_ack" => {
            push(&["mail", "ack", "--thread", str_arg(arguments, "thread_id")?]);
            if let Some(message) = str_arg(arguments, "message_id") {
                push(&["--message", message]);
            }
            if let Some(emoji) = str_arg(arguments, "emoji") {
                push(&["--emoji", emoji]);
            }
            push_tag_flags(&mut push, arguments)?;
        }
        "mail_reply" => {
            push(&[
                "mail",
                "reply",
                "--thread",
                str_arg(arguments, "thread_id")?,
                "--message",
                arguments.get("message")?.as_str()?,
            ]);
            stdin = push_content_flags(&mut push, arguments)?;
            if let Some(to) = str_arg(arguments, "annotation_to") {
                push(&["--annotation-to", to]);
            }
            for answer in arguments
                .get("annotation_replies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let n = answer.get("n")?.as_u64()?;
                let flag = match answer.get("state")?.as_str()? {
                    "addressed" => "--addressed",
                    "declined" => "--declined",
                    "question" => "--question",
                    _ => return None,
                };
                let text = answer.get("text").and_then(Value::as_str).unwrap_or("");
                let value = if text.is_empty() {
                    n.to_string()
                } else {
                    format!("{n}={text}")
                };
                push(&[flag, &value]);
            }
            if arguments.get("resolve").and_then(Value::as_bool) == Some(true) {
                push(&["--resolve"]);
            }
            if arguments.get("force").and_then(Value::as_bool) == Some(true) {
                push(&["--force"]);
            }
            push_tag_flags(&mut push, arguments)?;
        }
        "mail_open" => {
            push(&[
                "mail",
                "open",
                "--subject",
                str_arg(arguments, "subject")?,
                "--message",
                arguments
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ]);
            if let Some(node) = str_arg(arguments, "node") {
                push(&["--node", node]);
            }
            let tags = string_list(arguments, "tags")?;
            if tags.is_empty() {
                return None;
            }
            for tag in tags {
                push(&["--tag", tag]);
            }
            if arguments.get("new_tag").and_then(Value::as_bool) == Some(true) {
                push(&["--new-tag"]);
            }
            if arguments.get("force").and_then(Value::as_bool) == Some(true) {
                push(&["--force"]);
            }
            stdin = push_content_flags(&mut push, arguments)?;
            if let Some(key) = str_arg(arguments, "request_id") {
                push(&["--request-id", key]);
                return Some((args, stdin));
            }
        }
        "mail_tag" => {
            push(&["mail", "tag"]);
            match arguments.get("batch").filter(|batch| !batch.is_null()) {
                Some(batch) => {
                    batch.as_array()?;
                    push(&["--batch", "-"]);
                    stdin = Some(batch.to_string());
                }
                None => {
                    push(&["--thread", str_arg(arguments, "thread_id")?]);
                    if arguments.get("clear").and_then(Value::as_bool) == Some(true) {
                        push(&["--clear"]);
                    } else {
                        let tags = string_list(arguments, "tags")?;
                        if tags.is_empty() {
                            return None;
                        }
                        for tag in tags {
                            push(&["--tag", tag]);
                        }
                    }
                }
            }
            for (key, flag) in [
                ("new", "--new"),
                ("force", "--force"),
                ("dry_run", "--dry-run"),
            ] {
                if arguments.get(key).and_then(Value::as_bool) == Some(true) {
                    push(&[flag]);
                }
            }
        }
        "mail_tags" => push(&["mail", "tags"]),
        "mail_tag_merge" => {
            push(&["mail", "tag-merge"]);
            let from = string_list(arguments, "from")?;
            if from.is_empty() {
                return None;
            }
            for tag in from {
                push(&["--from", tag]);
            }
            push(&["--to", str_arg(arguments, "to")?]);
        }
        "mail_wait" => {
            let timeout = str_arg(arguments, "timeout").unwrap_or(DEFAULT_WAIT);
            let timeout = if duration_seconds(timeout)? > duration_seconds(MAX_WAIT)? {
                MAX_WAIT
            } else {
                timeout
            };
            push(&["mail", "wait", "--timeout", timeout]);
            if let Some(thread) = str_arg(arguments, "thread_id") {
                push(&["--thread", thread]);
            }
        }
        "report" => {
            push(&[
                "report",
                "--title",
                str_arg(arguments, "title")?,
                "--summary",
                str_arg(arguments, "summary")?,
                "--file",
                str_arg(arguments, "file")?,
            ]);
            if let Some(node) = str_arg(arguments, "node") {
                push(&["--node", node]);
            }
            push(&["--kind", str_arg(arguments, "kind")?]);
            if let Some(domain) = str_arg(arguments, "domain") {
                push(&["--domain", domain]);
            }
            for asset in string_list(arguments, "assets")? {
                push(&["--asset", asset]);
            }
        }
        _ => return None,
    }
    if mutating {
        args.push("--request-id".to_owned());
        args.push(request_id());
    }
    Some((args, stdin))
}

fn duration_seconds(text: &str) -> Option<u64> {
    let mut total = 0_u64;
    let mut number = String::new();
    for character in text.trim().chars() {
        if character.is_ascii_digit() {
            number.push(character);
            continue;
        }
        let value: u64 = number.parse().ok()?;
        number.clear();
        total += value
            * match character {
                's' => 1,
                'm' => 60,
                'h' => 3600,
                'd' => 86_400,
                _ => return None,
            };
    }
    if !number.is_empty() {
        total += number.parse::<u64>().ok()?;
    }
    Some(total)
}

fn harness_pid(harness: Harness) -> u32 {
    agendar_core::runtime::sessions::find_harness_process_for(harness)
        .map(|(pid, _)| pid)
        .or_else(|| {
            agendar_core::runtime::sessions::process_parent(std::process::id())
                .map(|(parent, _)| parent)
        })
        .unwrap_or_else(std::process::id)
}

fn harness_session_id(harness: Harness, harness_pid: u32) -> String {
    let names: &[&str] = match harness {
        Harness::Pi => &["PI_SESSION_ID"],
        Harness::Cursor => &["CURSOR_CONVERSATION_ID"],
        Harness::Gemini => &["GEMINI_SESSION_ID"],
        Harness::Agy => &["ANTIGRAVITY_CONVERSATION_ID"],
        Harness::Dsh => &["DSH_SESSION_ID"],
        Harness::Codex => &["CODEX_THREAD_ID"],
        _ => &[],
    };
    std::iter::once("AGENDAR_HARNESS_SESSION")
        .chain(names.iter().copied())
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| format!("mcp-{harness_pid}-{}", std::process::id()))
}

fn harness_arg(harness: Harness) -> &'static str {
    match harness {
        Harness::ClaudeCode => "claude_code",
        Harness::Codex => "codex",
        Harness::Generic => "generic",
        Harness::Pi => "pi",
        Harness::Herdr => "herdr",
        Harness::OpenCode => "opencode",
        Harness::Cursor => "cursor",
        Harness::Dsh => "dsh",
        Harness::Agy => "agy",
        Harness::Gemini => "gemini",
    }
}

fn text(soft: usize) -> Value {
    json!({
        "type": "string",
        "maxLength": grace(soft),
        "description": format!("Aim for at most {soft} characters ({} accepted).", grace(soft)),
    })
}

fn hints(tool: &str) -> Value {
    let (read_only, destructive, idempotent) = match tool {
        "schema" | "mail_list" | "mail_tags" | "mail_handoff_list" => (true, false, true),
        "board" | "drop" | "withdraw" | "resource" | "mail_tag" | "mail_tag_merge" => {
            (false, true, true)
        }
        "settle"
        | "inbox"
        | "wait"
        | "mail_read"
        | "mail_wait"
        | "mail_ack"
        | "mail_handoff_ack"
        | "mail_handoff_complete" => (false, false, true),
        _ => (false, false, false),
    };
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": false,
    })
}

fn tools() -> Vec<Value> {
    let node =
        json!({"type": "string", "description": "Step path, e.g. core/wake (lowercase segments)."});
    let attempt = json!({"type": "string", "description": "The attempt id `start` returned."});
    let eta = json!({"type": "string", "description": "Honest range MIN..MAX, e.g. 30m..1h30m."});
    let tag_list = json!({"type": "array", "items": {"type": "string"}, "description": "Only threads carrying every one of these tags."});
    let thread_tags = json!({"type": "array", "items": {"type": "string", "maxLength": 24}, "maxItems": 4, "description": "Tag the thread too, intent first: 1 built-in triage tag first (feature, bug, question, polish or plan; no new_tag needed; honor the human's explicit label, e.g. \"feature request\" -> feature), plus optionally 1-2 scope tags (ios, watch, cli, ui, …) reusing the project's tags (`project_tags` of mail_read)."});
    let new_tag = json!({"type": "boolean", "description": "Allow a scope tag the project does not have yet (the triage tags feature, bug, question, polish, plan are built in and never need it)."});
    let force_tag = json!({"type": "boolean", "description": "Keep a near-duplicate tag or one past the vocabulary cap."});
    let message = json!({"type": "string", "maxLength": 4000});
    let content = json!({
        "images": {"type": "array", "items": {"type": "string"}, "maxItems": 6, "description": "Local .png/.jpg/.webp/.gif paths (GIF recommended <=3 MiB / <=10s; hard limit 10 MiB)."},
        "videos": {"type": "array", "items": {"type": "string"}, "maxItems": 2, "description": "Local .mp4 screen recording paths (H.264/AAC; recommended <=8 MiB / <=15s; hard limit 25 MiB)."},
        "video_posters": {"type": "array", "items": {"type": "string"}, "maxItems": 2, "description": "Optional static .png/.jpg/.webp poster images matched by position to videos."},
        "files": {"type": "array", "items": {"type": "string"}, "maxItems": 6, "description": "Local attachment paths, any format (1 byte to 50 MiB each)."},
        "reports": {"type": "array", "items": {"type": "string"}, "maxItems": 6},
        "asks": {"type": "array", "items": {"type": "string"}, "maxItems": 6},
        "diffs": {"type": "array", "items": {"type": "string"}, "maxItems": 6},
        "diff_titles": {"type": "array", "items": {"type": "string"}, "maxItems": 6},
        "evidence": {"type": "array", "items": {"type": "object"}, "maxItems": 6},
        "thread_refs": {"type": "array", "items": {"type": "string"}, "maxItems": 6, "description": "Link other threads: `<project>/<thread_id>` or `<thread_id>`."},
    });
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        let mut schema = BTreeMap::new();
        schema.insert("type", json!("object"));
        schema.insert("properties", properties);
        schema.insert("required", json!(required));
        json!({"name": name, "description": description, "inputSchema": schema, "annotations": hints(name)})
    };
    vec![
        tool(
            "board",
            "The project as you need it now: open steps, `free` (abandoned) steps to adopt or reconcile, `untouched_planned` backlog count, your steps, what you may start, others' work, reminders, and `pages`. Check `free` steps BEFORE calling `declare_step`. Changes nothing on the board; only `out` writes a file.",
            json!({
                "milestone": {"type": "string", "description": "One milestone page; \"\" is the steps without a milestone."},
                "all": {"type": "boolean", "description": "Every step, finished ones included (default false; ignored with milestone)."},
                "out": {"type": "string", "description": "Absolute file path (folder must exist, not in the Vault): write the JSON there and return only path, bytes, steps."}
            }),
            &[],
        ),
        tool(
            "settle",
            "What you still owe the board, one line each with the command: steps you hold (past ETA, or when they free), steps you may take, your questions on closed steps, a few planned steps to leave, patch or drop. Changes nothing on the board; call it before you stop.",
            json!({}),
            &[],
        ),
        tool(
            "inbox",
            "Answers to your questions and reminders (overdue steps, plan changes). Records that you saw them; never acks.",
            json!({}),
            &[],
        ),
        tool(
            "schema",
            "Exact JSON shapes, enums and text limits for card, feature, project, eta or delivery.",
            json!({"kind": {"type": "string", "enum": agendar_core::model::schema::KINDS.to_vec()}}),
            &["kind"],
        ),
        tool(
            "declare_project",
            &format!(
                "Declare the project once (title ≤{}, brief and goal ≤{}, glyph, icon) when `board.project.declared` is false; afterwards patch only icon, glyph, brief or goal (a declared title changes only with the human). When `board.project.has_icon` is false, set `icon` (the repo's logo, app icon or favicon, else a clean square svg mark) and a fitting `glyph`.",
                limits::PROJECT_TITLE,
                limits::PROJECT_BRIEF
            ),
            json!({
                "title": text(limits::PROJECT_TITLE),
                "brief": text(limits::PROJECT_BRIEF),
                "goal": text(limits::PROJECT_GOAL),
                "glyph": {"type": "string", "enum": PROJECT_GLYPHS.to_vec(), "description": "Fallback glyph shown when the project has no icon."},
                "icon": {"type": "string", "description": "Path to a square project icon image (png, jpg, webp, or svg); shown in full color across Desktop, iOS, and Watch."},
            }),
            &[],
        ),
        tool(
            "declare_step",
            "Declare or patch one committed step of your plan (see `schema` kind feature). Use `kind: \"watch\"` (with optional `watch_for` and `heartbeat_s`) for long-running standing watch tasks without a finish ETA. Check `board.free` first so you adopt an existing abandoned step instead of duplicating it; avoid declaring speculative wishlist items.",
            json!({
                "node": node,
                "title": text(limits::FEATURE_TITLE),
                "depends_on": {"type": "array", "items": {"type": "string"}},
                "milestone": text(limits::FEATURE_MILESTONE),
                "slice": text(limits::FEATURE_SLICE),
                "demo_kind": {"type": "string", "enum": ["screenshot", "cli_transcript", "preview_url", "recording", "diff"]},
                "kind": {"type": "string", "enum": ["task", "watch"]},
                "watch_for": text(limits::FEATURE_WATCH_FOR),
                "heartbeat_s": {"type": "integer", "minimum": 1, "maximum": agendar_core::model::ids::MAX_SECONDS},
            }),
            &["node"],
        ),
        tool(
            "start",
            "Start working on a planned or `free` (abandoned) step; returns the attempt id. Pass `eta` for bounded tasks; omit `eta` for standing `watch` tasks. Starting a `free` step adopts it cleanly. `applies` cites an answer this work applies.",
            json!({"node": node, "eta": eta, "note": text(limits::NOTE), "applies": {"type": "string"}}),
            &["node"],
        ),
        tool(
            "resource",
            "List assigned project meters or send {meter,base,reason,action}. Omit base on the first declare only. Declare again on the latest revision to edit any field; remove takes a wrongly registered meter out of this project. Amounts are thousandths. Actions: declare, remove, observe, allocate, release, consume (cumulative actual), receipt; shapes in `schema` kind resource. Ask before expanding authority.",
            json!({"change":{"type":"object","required":["meter","reason","action"],"properties":{"meter":{"type":"string"},"base":{"type":"string"},"reason":{"type":"string"},"action":{"type":"object"}}}}),
            &[],
        ),
        tool(
            "point",
            "Report a meaningful choice left to you before dependent work. Ask first for permissions. A costly choice holds this step and descendants. Read inbox for current requests. Result must name the latest revision and describe actual effects and checks. Changed means abort or pause arrived too late. Never undo unrelated work.",
            json!({"node":node,"attempt":attempt,"update":{"type":"object","properties":{
                "kind":{"enum":["report","result"]},
                "report":{"type":"object","properties":{"choice":text(160),"reason":text(600),"next":text(400),"consequence":text(600),"alternative":text(400),"costly":{"type":"boolean"},"user_visible":{"type":"boolean"},"scope_change":{"type":"boolean"}},"required":["choice","reason","next","consequence","costly"]},
                "id":{"type":"string"},"revision":{"type":"string"},"outcome":{"enum":["applied","paused","resumed","aborted","reverted","changed","incomplete"]},"detail":text(1200)
            },"required":["kind"]}}),
            &["node", "attempt", "update"],
        ),
        tool(
            "pulse",
            "Report progress on a running step; give a new eta when your estimate changes. Optional evidence (at most 3): a check result, a reference (commit, deploy, pr, url, artifact), a short snippet, or an image file.",
            json!({
                "node": node,
                "attempt": attempt,
                "message": text(limits::PULSE_MESSAGE),
                "eta": eta,
                "boundary": {"type": "boolean"},
                "evidence": {
                    "type": "array",
                    "maxItems": 3,
                    "items": {
                        "type": "object",
                        "oneOf": [
                            {
                                "properties": {
                                    "kind": {"const": "check"},
                                    "label": {"type": "string", "maxLength": limits::EVIDENCE_LABEL},
                                    "passed": {"type": "boolean"},
                                    "summary": {"type": "string", "maxLength": limits::EVIDENCE_SUMMARY},
                                },
                                "required": ["kind", "label", "passed"],
                            },
                            {
                                "properties": {
                                    "kind": {"const": "ref"},
                                    "ref_kind": {"type": "string", "enum": ["commit", "deploy", "pr", "url", "artifact"]},
                                    "value": {"type": "string", "maxLength": limits::EVIDENCE_REF_VALUE},
                                    "label": {"type": "string", "maxLength": limits::EVIDENCE_LABEL},
                                },
                                "required": ["kind", "ref_kind", "value"],
                            },
                            {
                                "properties": {
                                    "kind": {"const": "snippet"},
                                    "title": {"type": "string", "maxLength": limits::EVIDENCE_SNIPPET_TITLE},
                                    "text": {"type": "string", "maxLength": limits::EVIDENCE_SNIPPET_TEXT, "description": "At most 12 lines."},
                                },
                                "required": ["kind", "text"],
                            },
                            {
                                "properties": {
                                    "kind": {"const": "image"},
                                    "file": {"type": "string", "description": "A local png, jpg or webp file."},
                                    "alt": {"type": "string", "maxLength": limits::EVIDENCE_IMAGE_ALT},
                                },
                                "required": ["kind", "file", "alt"],
                            },
                        ],
                    },
                },
            }),
            &["node", "attempt", "message"],
        ),
        tool(
            "done",
            "Mark a step finished with a short note. Pass `attempt` for your own active step; omit `attempt` to directly reconcile an abandoned (`free`) step whose work you verified merged in git/repo (cite the commit/proof in `note`).",
            json!({"node": node, "attempt": attempt, "note": text(limits::NOTE)}),
            &["node", "note"],
        ),
        tool(
            "drop",
            "Abandon a step, reconcile a superseded `free` step, or prune an obsolete untouched planned step (omit `attempt` for unstarted or `free` steps; explain why or name replacing steps in `note`).",
            json!({"node": node, "attempt": attempt, "note": text(limits::NOTE)}),
            &["node", "note"],
        ),
        tool(
            "ask",
            "Ask the human. Every question for them goes here, never in chat: a choice, a go-ahead, a consent. Quick form: question + 2-4 options (\"Label: what happens\"), optional recommend (1-based) and why; or a full `card` (see `schema`). node defaults to the step you are doing. Returns ask_id; then `wait`.",
            json!({
                "question": text(limits::CARD_QUESTION),
                "options": {"type": "array", "items": {"type": "string", "description": format!("\"Label: what happens if chosen\" (label ≤{}, the rest ≤{}).", limits::OPTION_LABEL, limits::OPTION_CONSEQUENCE)}, "minItems": 2, "maxItems": 4},
                "recommend": {"type": "integer", "minimum": 1, "maximum": 4},
                "why": text(limits::CARD_WHY_NOW),
                "node": node,
                "card": {"type": "object"},
                "media": {"type": "array", "items": {"type": "string"}, "maxItems": 4, "description": "Local .png/.jpg/.webp/.gif (GIF recommended <=3 MiB / <=10s, max 10 MiB) or .mp4 (recommended <=8 MiB / <=15s, max 25 MiB) paths illustrating the question."},
                "mode": {"type": "string", "enum": ["ask", "assume", "auto"]},
            }),
            &[],
        ),
        tool(
            "wait",
            "Block until the answer to ask_id exists, or with delivery_id until the human accepted or sent back that delivery (default 5m, at most 30m); call again if it times out. After `deliver`, wait here instead of polling.",
            json!({"ask_id": {"type": "string"}, "delivery_id": {"type": "string", "description": "The event_id deliver returned."}, "timeout": {"type": "string", "description": "e.g. 5m"}}),
            &[],
        ),
        tool(
            "ack",
            "Acknowledge an answer after you applied its receipt.",
            json!({"answer_id": {"type": "string"}}),
            &["answer_id"],
        ),
        tool(
            "withdraw",
            "Withdraw a question you asked that is not acked yet (moot, superseded, or on a step that closed): it leaves Needs you. `settle` lists your questions on closed steps.",
            json!({"ask_id": {"type": "string"}, "reason": text(limits::NOTE)}),
            &["ask_id", "reason"],
        ),
        tool(
            "deliver",
            "Deliver finished work on your running step for the owner's review: demos (screenshot, executive brief / CLI transcript, diff), criteria and an honest disclosure (see `schema` kind delivery). For `cli_transcript`, prefer a well-formatted self-contained .html (or .md) user-oriented executive brief (Outcome -> Impact -> Boundary, folding raw logs/test counts/hashes into <details> appendices) rather than raw .txt fact dumps. Local files are published to the Vault first. Clears the \"no demo\" budget block. Pass `receipt` when the work answers a decision (one criterion per done_when id), omit it otherwise; `supersedes` resubmits a sent-back delivery. Then `wait` with delivery_id.",
            json!({
                "node": node,
                "attempt": attempt,
                "delivery": {"type": "object", "description": "The delivery: {name, demos, criteria, disclosure, checks?, replies?}; see `schema` kind delivery."},
                "receipt": {"type": "string", "description": "The decision receipt this delivery answers."},
                "supersedes": {"type": "string", "description": "The sent-back delivery this one replaces."},
            }),
            &["node", "attempt", "delivery"],
        ),
        tool(
            "verify",
            "Mark your running step verified with criterion evidence (`progress verified`): evidence is [{criterion, status: passed|failed|not_proven, claim: agent_says, evidence?, observation?}].",
            json!({
                "node": node,
                "attempt": attempt,
                "evidence": {"type": "array", "items": {"type": "object"}, "minItems": 1},
            }),
            &["node", "attempt", "evidence"],
        ),
        tool(
            "mail_list",
            "The human's mail threads for this project, most recent first: open ones (all: resolved too), with who waits on whom and their tags. Read-only.",
            json!({
                "all": {"type": "boolean", "description": "Include resolved threads."},
                "tags": tag_list.clone(),
                "untagged": {"type": "boolean", "description": "Only threads never tagged."},
                "project": {"type": "string", "description": "Read another project's threads (its slug; read-only)."},
                "all_projects": {"type": "boolean", "description": "Every project's threads, each naming its project (read-only)."},
            }),
            &[],
        ),
        tool(
            "mail_read",
            "One mail thread in full, with the local file path of every image (open them to see what the human marked) and the threads it links to (referenced_threads). Marks it read for you; `project` reads another project's thread without marking it read.",
            json!({
                "thread_id": {"type": "string"},
                "project": {"type": "string", "description": "The thread's project when it is not yours (read-only)."},
            }),
            &["thread_id"],
        ),
        tool(
            "mail_handoff_send",
            "Hand work from your thread (thread_id) to a thread of another project (to_project, to_thread) or of this one: a message in your thread the target's agents read. Your new chain waits for the human's approval and never wakes anyone before it; answering a handoff sent to you (in_reply_to; the target defaults to its sender) continues an approved chain within its hop budget (max_hops 1-8, default 4, first handoff only). Never bounce work back and forth: hand off only what the other project must do.",
            json!({
                "thread_id": {"type": "string", "description": "Your thread the handoff is sent from."},
                "to_project": {"type": "string"},
                "to_thread": {"type": "string"},
                "message": message.clone(),
                "in_reply_to": {"type": "string", "description": "The handoff sent to thread_id this one answers."},
                "max_hops": {"type": "integer", "minimum": 1, "maximum": 8},
                "target_session": {"type": "string", "description": "A session of the target project it is meant for."},
                "thread_refs": content["thread_refs"].clone(),
                "files": content["files"].clone(),
                "reports": content["reports"].clone(),
                "images": content["images"].clone(),
                "diffs": content["diffs"].clone(),
                "diff_titles": content["diff_titles"].clone(),
                "evidence": content["evidence"].clone(),
                "request_id": {"type": "string", "maxLength": 64, "description": "Your own idempotency key: a retry with the same key and input replays the first result."},
            }),
            &["thread_id", "message"],
        ),
        tool(
            "mail_handoff_ack",
            "Acknowledge a handoff sent to your project (inbox handoffs): it stops waking agents. Read its source thread first with mail_read (project, thread_id).",
            json!({"handoff_id": {"type": "string"}, "note": {"type": "string", "maxLength": 300}}),
            &["handoff_id"],
        ),
        tool(
            "mail_handoff_complete",
            "Mark a handoff sent to your project done without handing back (answering with mail_handoff_send in_reply_to completes it too).",
            json!({"handoff_id": {"type": "string"}, "note": {"type": "string", "maxLength": 300}}),
            &["handoff_id"],
        ),
        tool(
            "mail_handoff_list",
            "This project's handoffs: sent here (incoming) and sent from here (outgoing), with status (pending_approval, waiting, accepted, completed, declined, stopped, budget_exhausted), hop and budget; one thread's with thread_id. Read-only.",
            json!({"thread_id": {"type": "string"}}),
            &[],
        ),
        tool(
            "mail_open",
            "Open a thread of your own for NON-BLOCKING, async discussion with the human: a plan or RFC draft, a research brief, a side finding, a milestone walkthrough. It waits quietly unread in Threads only: no ask, no ack, no settle debt, never Needs you; the human's reply comes back to you through inbox/mail_read. A blocking decision or bounded choice (options, approval, go/no-go) is NOT for mail_open: use ask (a message that asks the human to choose without asks is rejected unless force: true). Needs a subject and at least 1 tag, intent first: 1 built-in triage tag (feature, bug, question, polish, plan; plan for a plan/RFC draft), plus optionally 1-2 scope tags. Attach a long draft as reports (local .md/.html/.txt file or report ULID); message may then be empty. At most 3 of your own threads wait unread at once (6 with force: true): continue one of yours instead (force: true only when urgent and distinct). request_id makes a retry replay instead of opening a second thread.",
            json!({
                "subject": {"type": "string", "maxLength": 120, "description": "The thread's one-line title."},
                "message": message,
                "files": content["files"].clone(),
                "tags": {"type": "array", "items": {"type": "string", "maxLength": 24}, "minItems": 1, "maxItems": 4, "description": "Intent first: 1 built-in triage tag (feature, bug, question, polish, plan; no new_tag needed), plus optionally 1-2 scope tags reusing the project's tags (mail_tags)."},
                "node": node.clone(),
                "images": content["images"].clone(),
                "videos": content["videos"].clone(),
                "video_posters": content["video_posters"].clone(),
                "reports": content["reports"].clone(),
                "asks": content["asks"].clone(),
                "diffs": content["diffs"].clone(),
                "diff_titles": content["diff_titles"].clone(),
                "evidence": content["evidence"].clone(),
                "thread_refs": content["thread_refs"].clone(),
                "new_tag": new_tag.clone(),
                "force": {"type": "boolean", "description": "Open it although the message reads like a choice without asks (genuine false positives only), although 3 of your threads already wait unread (urgent and distinct only; never past 6), or with a near-duplicate tag or one past the vocabulary cap."},
                "request_id": {"type": "string", "maxLength": 64, "description": "Your own idempotency key: a retry with the same key and input replays the first result."},
            }),
            &["subject", "tags"],
        ),
        tool(
            "mail_ack",
            "Tell the human you took a thread on: react with a context-fitting emoji (e.g. 👀 looking, 💡 idea, 🛠️ fixing, 🎯 on it, 🔥 great catch, 🙌 got it; default 👍) on their latest message or message_id. Tag an untagged thread with tags: 1 built-in triage tag first (feature, bug, question, polish, plan; no new_tag needed; \"feature request\" -> feature, \"bug\" -> bug), plus optionally 1-2 scope tags.",
            json!({
                "thread_id": {"type": "string"},
                "message_id": {"type": "string"},
                "emoji": {"type": "string", "maxLength": 16},
                "tags": thread_tags.clone(),
                "new_tag": new_tag.clone(),
                "force_tag": force_tag.clone(),
            }),
            &["thread_id"],
        ),
        tool(
            "mail_reply",
            "Reply in a mail thread; resolve: true also resolves it (to start a thread of your own, use mail_open). Attach up to 6 images (.png/.jpg/.webp) and up to 6 structured artifacts: reports (existing report ULID or local .md/.html/.txt file), asks (Needs-you ask ULIDs as one-click jump cards), diffs (local unified diff files with optional diff_titles), and evidence (PulseEvidence items: check/ref/snippet/image). A proposal, options or any decision for the human MUST be an `ask` card attached via asks: [ask_id], never plain-text choices in message; a reply that asks the human to choose without asks is rejected unless force: true (only for a genuine false positive). tags: 1 built-in triage tag first (feature, bug, question, polish, plan; no new_tag needed; honor explicit human labels like \"feature request\" -> feature), plus optionally 1-2 scope tags.",
            json!({
                "thread_id": {"type": "string"},
                "message": message.clone(),
                "files": content["files"].clone(),
                "images": content["images"].clone(),
                "videos": content["videos"].clone(),
                "video_posters": content["video_posters"].clone(),
                "reports": content["reports"].clone(),
                "asks": content["asks"].clone(),
                "diffs": content["diffs"].clone(),
                "diff_titles": content["diff_titles"].clone(),
                "evidence": content["evidence"].clone(),
                "thread_refs": content["thread_refs"].clone(),
                "annotation_to": {"type": "string", "description": "The message whose report annotations annotation_replies answers (from mail_read `annotations[].message_id`); omit when the thread has one batch waiting."},
                "annotation_replies": {"type": "array", "maxItems": 20, "description": "Per-item answers to the human's report annotations.", "items": {
                    "type": "object",
                    "properties": {
                        "n": {"type": "integer", "minimum": 1, "maximum": 20},
                        "state": {"type": "string", "enum": ["addressed", "declined", "question"]},
                        "text": {"type": "string", "maxLength": 300, "description": "Required for declined and question."},
                    },
                    "required": ["n", "state"],
                }},
                "resolve": {"type": "boolean"},
                "force": {"type": "boolean", "description": "Send even though the message looks like a proposal or question without asks (genuine false positives only)."},
                "tags": thread_tags,
                "new_tag": new_tag,
                "force_tag": force_tag,
            }),
            &["thread_id", "message"],
        ),
        tool(
            "mail_tag",
            "Set mail thread tags: one thread (thread_id with tags, or clear: true) or a backfill plan (batch). Intent first: 1 built-in triage tag first (feature, bug, question, polish, plan: always known, never need new: true, never count toward the vocabulary cap; honor explicit human labels like \"feature request\" -> feature, \"bug\" -> bug), plus optionally 1-2 scope tags (ios, watch, cli, ui, …); the triage tag is stored first. The set replaces the old one; a thread the human tagged keeps the human's tags. A scope tag the project lacks needs new: true; a near-duplicate or one past the vocabulary cap needs force: true. dry_run lists each outcome and writes nothing.",
            json!({
                "thread_id": {"type": "string"},
                "tags": {"type": "array", "items": {"type": "string", "maxLength": 24}, "maxItems": 4},
                "clear": {"type": "boolean", "description": "Remove every tag from thread_id."},
                "batch": {"type": "array", "maxItems": 500, "items": {
                    "type": "object",
                    "properties": {
                        "thread_id": {"type": "string"},
                        "tags": {"type": "array", "items": {"type": "string"}, "maxItems": 4},
                    },
                    "required": ["thread_id", "tags"],
                }},
                "new": {"type": "boolean", "description": "Allow tags this project does not have yet."},
                "force": {"type": "boolean", "description": "Keep near-duplicates or tags past the vocabulary cap."},
                "dry_run": {"type": "boolean"},
            }),
            &[],
        ),
        tool(
            "mail_tags",
            "The project's thread tags by use (project_tags), the built-in triage tags (standard_tags: feature, bug, question, polish, plan), their aliases and how many open threads are untagged. Read-only.",
            json!({}),
            &[],
        ),
        tool(
            "mail_tag_merge",
            "Merge tags: every tag in from reads as to from now on (no thread is rewritten). from: [to] alone undoes to's own alias.",
            json!({
                "from": {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": 8},
                "to": {"type": "string"},
            }),
            &["from", "to"],
        ),
        tool(
            "mail_resolve",
            "Resolve a mail thread when its matter is done (optional closing note). The human can reopen it.",
            json!({"thread_id": {"type": "string"}, "note": {"type": "string"}}),
            &["thread_id"],
        ),
        tool(
            "mail_wait",
            "Block until a new unacknowledged human thread message arrives (thread_id: watch one thread, omit: any open thread), then return the full thread and local image paths. Default timeout 5m, max 30m.",
            json!({
                "thread_id": {"type": "string"},
                "timeout": {"type": "string", "description": "e.g. 5m, 30m."},
            }),
            &[],
        ),
        tool(
            "report",
            &format!(
                "Publish a report: a title (≤{}), a short summary (≤{}) and a document (html, md or txt) the human opens in a browser. kind (required) proposal: read before a choice; finding: an experiment, audit or investigation.",
                limits::REPORT_TITLE,
                limits::REPORT_SUMMARY
            ),
            json!({
                "title": text(limits::REPORT_TITLE),
                "summary": text(limits::REPORT_SUMMARY),
                "file": {"type": "string", "description": "Absolute path."},
                "node": node,
                "kind": {"type": "string", "enum": ["proposal", "finding"]},
                "domain": {"type": "string", "enum": ["arch", "code", "ux"]},
                "assets": {"type": "array", "items": {"type": "string"}, "maxItems": 12, "description": "Local media assets (`FILE` or `NAME=FILE`: .png/.jpg/.webp/.gif <=10 MiB, recommended <=3 MiB / <=10s; or .mp4 <=25 MiB, recommended <=8 MiB / <=15s). Reference inline in Markdown via `![caption](asset:<name>)`."},
            }),
            &["title", "summary", "file", "kind"],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_passes_its_kind_and_domain() {
        let (args, _) = command_for(
            "report",
            &json!({"title": "Audit", "summary": "s", "file": "/tmp/a.md", "kind": "finding", "domain": "code"}),
        )
        .expect("report");
        let at = |flag: &str| {
            args.iter()
                .position(|arg| arg == flag)
                .map(|index| args[index + 1].as_str())
        };
        assert_eq!(at("--kind"), Some("finding"));
        assert_eq!(at("--domain"), Some("code"));
        let (args, _) = command_for(
            "report",
            &json!({"title": "Audit", "summary": "s", "file": "/tmp/a.md", "kind": "proposal"}),
        )
        .expect("report");
        assert!(!args.iter().any(|arg| arg == "--domain"));
    }

    #[test]
    fn mail_tag_tools_map_onto_tag_commands() {
        let call = |name: &str, arguments: Value| command_for(name, &arguments).expect(name);
        let args = |name: &str, arguments: Value| call(name, arguments).0;

        assert_eq!(
            args(
                "mail_list",
                json!({"all": true, "tags": ["ui", "bug"], "untagged": true})
            ),
            [
                "mail",
                "list",
                "--all",
                "--tag",
                "ui",
                "--tag",
                "bug",
                "--untagged"
            ]
        );
        assert_eq!(args("mail_tags", json!({})), ["mail", "tags"], "read-only");

        let ack = args(
            "mail_ack",
            json!({"thread_id": "T", "emoji": "👀", "tags": ["ui"], "new_tag": true}),
        );
        assert_eq!(
            &ack[..9],
            [
                "mail",
                "ack",
                "--thread",
                "T",
                "--emoji",
                "👀",
                "--tag",
                "ui",
                "--new-tag"
            ]
        );
        assert_eq!(ack[9], "--request-id");
        let ack = args("mail_ack", json!({"thread_id": "T", "new_tag": true}));
        assert!(
            !ack.contains(&"--new-tag".to_owned()),
            "new_tag without tags is dropped: {ack:?}"
        );

        let reply = args(
            "mail_reply",
            json!({"thread_id": "T", "message": "Fixed", "force": true, "tags": ["ui", "ios"], "force_tag": true}),
        );
        assert_eq!(
            &reply[..12],
            [
                "mail",
                "reply",
                "--thread",
                "T",
                "--message",
                "Fixed",
                "--force",
                "--tag",
                "ui",
                "--tag",
                "ios",
                "--force-tag"
            ]
        );
        assert!(
            command_for(
                "mail_reply",
                &json!({"thread_id": "T", "message": "x", "tags": [1]})
            )
            .is_none()
        );

        let single = args(
            "mail_tag",
            json!({"thread_id": "T", "tags": ["ui", "bug"], "new": true, "dry_run": true}),
        );
        assert_eq!(
            &single[..9],
            [
                "mail", "tag", "--thread", "T", "--tag", "ui", "--tag", "bug", "--new"
            ]
        );
        assert_eq!(single[9], "--dry-run");
        assert_eq!(single[10], "--request-id");
        let clear = args(
            "mail_tag",
            json!({"thread_id": "T", "clear": true, "tags": ["ui"]}),
        );
        assert_eq!(&clear[..5], ["mail", "tag", "--thread", "T", "--clear"]);
        assert!(command_for("mail_tag", &json!({"thread_id": "T"})).is_none());
        assert!(command_for("mail_tag", &json!({"tags": ["ui"]})).is_none());
        let plan = json!([{"thread_id": "A", "tags": ["ui"]}, {"thread_id": "B", "tags": []}]);
        let (batch, stdin) = call("mail_tag", json!({"batch": plan, "force": true}));
        assert_eq!(&batch[..5], ["mail", "tag", "--batch", "-", "--force"]);
        assert_eq!(
            serde_json::from_str::<Value>(&stdin.expect("plan on stdin")).expect("json"),
            plan
        );
        assert!(command_for("mail_tag", &json!({"batch": {"thread_id": "A"}})).is_none());

        let merge = args(
            "mail_tag_merge",
            json!({"from": ["frontend", "ui-bug"], "to": "ui"}),
        );
        assert_eq!(
            &merge[..8],
            [
                "mail",
                "tag-merge",
                "--from",
                "frontend",
                "--from",
                "ui-bug",
                "--to",
                "ui"
            ]
        );
        assert_eq!(merge[8], "--request-id");
        assert!(command_for("mail_tag_merge", &json!({"from": [], "to": "ui"})).is_none());
        assert!(command_for("mail_tag_merge", &json!({"from": ["a"]})).is_none());
    }

    #[test]
    fn mail_tag_tools_are_listed_with_their_schemas() {
        let tools = tools();
        let find = |name: &str| {
            tools
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("{name} is listed"))
                .clone()
        };
        let tag = find("mail_tag");
        for key in [
            "thread_id",
            "tags",
            "clear",
            "batch",
            "new",
            "force",
            "dry_run",
        ] {
            assert!(
                tag["inputSchema"]["properties"].get(key).is_some(),
                "mail_tag.{key}"
            );
        }
        assert_eq!(find("mail_tags")["inputSchema"]["required"], json!([]));
        let merge = find("mail_tag_merge");
        assert_eq!(merge["inputSchema"]["required"], json!(["from", "to"]));
        assert_eq!(merge["inputSchema"]["properties"]["from"]["maxItems"], 8);
        for key in ["tags", "untagged"] {
            assert!(
                find("mail_list")["inputSchema"]["properties"]
                    .get(key)
                    .is_some()
            );
        }
        for tool in ["mail_ack", "mail_reply"] {
            for key in ["tags", "new_tag"] {
                assert!(
                    find(tool)["inputSchema"]["properties"].get(key).is_some(),
                    "{tool}.{key}"
                );
            }
        }
        for tool in ["mail_tag", "mail_tags", "mail_tag_merge"] {
            assert!(!should_nudge_mail(tool), "{tool} never nudges mail");
            assert!(!should_nudge_free(tool), "{tool} never nudges free steps");
        }
        assert!(INSTRUCTIONS.contains("`mail_tag_merge`"));
        assert!(INSTRUCTIONS.contains("new_tag: true"));
        assert!(
            INSTRUCTIONS.contains(
                "put 1 built-in triage tag first (`feature`, `bug`, `question`, `polish`"
            )
        );
        assert!(INSTRUCTIONS.contains("\"feature request\" -> `feature`"));
        assert!(INSTRUCTIONS.contains("optionally 1-2 scope tags"));
        for tool in ["mail_ack", "mail_reply", "mail_tag"] {
            let description = find(tool)["description"]
                .as_str()
                .expect("description")
                .to_owned();
            assert!(
                description.contains("1 built-in triage tag first (feature, bug, question, polish"),
                "{tool}: {description}"
            );
            assert!(
                description.contains("\"feature request\" -> feature"),
                "{tool}"
            );
        }
        let tags = find("mail_ack")["inputSchema"]["properties"]["tags"]["description"]
            .as_str()
            .expect("tags description")
            .to_owned();
        assert!(tags.contains("no new_tag needed"), "{tags}");
        let new_tag = find("mail_reply")["inputSchema"]["properties"]["new_tag"]["description"]
            .as_str()
            .expect("new_tag description")
            .to_owned();
        assert!(new_tag.contains("built in"), "{new_tag}");
        assert!(
            find("mail_tags")["description"]
                .as_str()
                .expect("description")
                .contains("standard_tags")
        );
    }

    #[test]
    fn mail_open_maps_onto_mail_open_and_states_the_routing_rule() {
        let (args, stdin) = command_for(
            "mail_open",
            &json!({
                "subject": "RFC: wake modes",
                "message": "",
                "tags": ["plan", "wake"],
                "node": "core/wake",
                "reports": ["/tmp/rfc.md"],
                "asks": ["A1"],
                "diffs": ["/tmp/p.diff"],
                "diff_titles": ["Patch"],
                "images": ["/tmp/a.png"],
                "evidence": [{"kind": "check", "label": "t", "status": "pass"}],
                "new_tag": true,
                "force": true,
            }),
        )
        .expect("mail_open");
        assert_eq!(
            &args[..12],
            [
                "mail",
                "open",
                "--subject",
                "RFC: wake modes",
                "--message",
                "",
                "--node",
                "core/wake",
                "--tag",
                "plan",
                "--tag",
                "wake"
            ]
        );
        for pair in [
            ["--new-tag", "--force"],
            ["--image", "/tmp/a.png"],
            ["--report", "/tmp/rfc.md"],
            ["--ask", "A1"],
            ["--diff", "/tmp/p.diff"],
            ["--diff-title", "Patch"],
            ["--evidence-json", "-"],
        ] {
            assert!(
                args.windows(2).any(|window| window == pair),
                "{pair:?} in {args:?}"
            );
        }
        assert!(stdin.expect("evidence on stdin").contains("\"check\""));
        assert_eq!(args[args.len() - 2], "--request-id");
        assert!(args[args.len() - 1].starts_with("mcp-"), "a fresh key");

        let (keyed, stdin) = command_for(
            "mail_open",
            &json!({"subject": "S", "tags": ["plan"], "request_id": "rfc-1"}),
        )
        .expect("keyed");
        assert_eq!(
            keyed,
            [
                "mail",
                "open",
                "--subject",
                "S",
                "--message",
                "",
                "--tag",
                "plan",
                "--request-id",
                "rfc-1"
            ]
        );
        assert!(stdin.is_none());
        assert!(command_for("mail_open", &json!({"tags": ["plan"]})).is_none());
        assert!(command_for("mail_open", &json!({"subject": "S"})).is_none());
        assert!(command_for("mail_open", &json!({"subject": "S", "tags": []})).is_none());

        let tools = tools();
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == "mail_open")
            .expect("mail_open listed");
        assert_eq!(tool["inputSchema"]["required"], json!(["subject", "tags"]));
        let description = tool["description"].as_str().expect("description");
        for words in [
            "NON-BLOCKING",
            "use ask",
            "no ask, no ack, no settle debt",
            "plan",
        ] {
            assert!(description.contains(words), "{words}: {description}");
        }
        assert!(!should_nudge_mail("mail_open") && !should_nudge_free("mail_open"));

        for words in [
            "Blocking decision or bounded choice",
            "-> `ask`",
            "Never put it in `mail_open`",
            "Non-blocking, open-ended discussion",
            "-> `mail_open`",
            "no `ask`, no `ack`, no `settle` debt, never Needs you",
            "`mail_reply` asks: [ask_id]",
            "Routine step progress -> `pulse`",
            "(`feature`, `bug`, `question`, `polish`, `plan`",
        ] {
            assert!(INSTRUCTIONS.contains(words), "{words}");
        }
    }

    #[test]
    fn mail_tools_map_onto_mail_commands() {
        let args = |name: &str, arguments: Value| command_for(name, &arguments).expect(name).0;
        assert_eq!(args("mail_list", json!({})), ["mail", "list"]);
        assert_eq!(
            args("mail_list", json!({"all": true})),
            ["mail", "list", "--all"]
        );
        assert_eq!(
            args("mail_read", json!({"thread_id": "T"})),
            ["mail", "read", "--thread", "T"],
            "read-only: no request id"
        );
        let ack = args("mail_ack", json!({"thread_id": "T", "emoji": "👀"}));
        assert_eq!(&ack[..5], ["mail", "ack", "--thread", "T", "--emoji"]);
        assert!(ack.contains(&"--request-id".to_owned()));
        let reply = args(
            "mail_reply",
            json!({"thread_id": "T", "message": "Fixed", "images": ["/tmp/a.png"], "resolve": true}),
        );
        assert_eq!(
            &reply[..9],
            [
                "mail",
                "reply",
                "--thread",
                "T",
                "--message",
                "Fixed",
                "--image",
                "/tmp/a.png",
                "--resolve"
            ]
        );
        assert!(reply.contains(&"--request-id".to_owned()));
        let (art_args, art_stdin) = command_for(
            "mail_reply",
            &json!({
                "thread_id": "T",
                "message": "See artifacts",
                "reports": ["01TESTREPORT00000000000000", "/tmp/audit.md"],
                "asks": ["01TESTASK00000000000000000"],
                "diffs": ["/tmp/patch.diff"],
                "diff_titles": ["Core fix"],
                "evidence": [{"kind": "check", "label": "cargo test", "passed": true}]
            }),
        )
        .expect("mail_reply with artifacts");
        assert_eq!(
            &art_args[..18],
            [
                "mail",
                "reply",
                "--thread",
                "T",
                "--message",
                "See artifacts",
                "--report",
                "01TESTREPORT00000000000000",
                "--report",
                "/tmp/audit.md",
                "--ask",
                "01TESTASK00000000000000000",
                "--diff",
                "/tmp/patch.diff",
                "--diff-title",
                "Core fix",
                "--evidence-json",
                "-"
            ]
        );
        assert!(art_stdin.expect("stdin").contains("\"cargo test\""));
        assert!(command_for("mail_reply", &json!({"thread_id": "T"})).is_none());
        let answered = args(
            "mail_reply",
            json!({"thread_id": "T", "message": "", "annotation_to": "M",
            "annotation_replies": [
                {"n": 1, "state": "addressed", "text": "Split = done"},
                {"n": 2, "state": "declined", "text": "Out of scope"},
                {"n": 3, "state": "question", "text": "Which tier?"},
                {"n": 4, "state": "addressed"},
            ]}),
        );
        for expected in [
            ["--annotation-to", "M"],
            ["--addressed", "1=Split = done"],
            ["--declined", "2=Out of scope"],
            ["--question", "3=Which tier?"],
            ["--addressed", "4"],
        ] {
            assert!(
                answered
                    .windows(2)
                    .any(|pair| pair[0] == expected[0] && pair[1] == expected[1]),
                "{expected:?} in {answered:?}"
            );
        }
        assert!(
            command_for(
                "mail_reply",
                &json!({"thread_id": "T", "message": "", "annotation_replies": [{"n": 1, "state": "done"}]})
            )
            .is_none(),
            "an unknown state is refused"
        );
        assert!(INSTRUCTIONS.contains("annotation_replies"));
        let forced = args(
            "mail_reply",
            json!({"thread_id": "T", "message": "Option A or B?", "force": true}),
        );
        assert!(forced.contains(&"--force".to_owned()), "{forced:?}");
        let unforced = args(
            "mail_reply",
            json!({"thread_id": "T", "message": "Done", "force": false}),
        );
        assert!(!unforced.contains(&"--force".to_owned()), "{unforced:?}");
        assert_eq!(
            args("mail_wait", json!({"thread_id": "T", "timeout": "10m"})),
            ["mail", "wait", "--timeout", "10m", "--thread", "T"],
            "read-only: no request id"
        );
        assert_eq!(
            args("mail_wait", json!({"timeout": "2h"})),
            ["mail", "wait", "--timeout", MAX_WAIT],
            "clamped to MAX_WAIT"
        );
        let names: Vec<Value> = tools()
            .into_iter()
            .map(|tool| tool["name"].clone())
            .collect();
        for name in [
            "mail_list",
            "mail_read",
            "mail_ack",
            "mail_reply",
            "mail_wait",
        ] {
            assert!(names.contains(&json!(name)), "{name} is listed");
        }
    }

    #[test]
    fn board_maps_milestone_all_and_out() {
        let args = |arguments: Value| command_for("board", &arguments).expect("board").0;
        assert_eq!(args(json!({})), ["board"]);
        assert_eq!(args(json!({"all": false})), ["board"]);
        assert_eq!(args(json!({"all": true})), ["board", "--all"]);
        assert_eq!(
            args(json!({"milestone": "Next batch 1"})),
            ["board", "--milestone", "Next batch 1"]
        );
        assert_eq!(args(json!({"milestone": ""})), ["board", "--milestone", ""]);
        assert_eq!(
            args(json!({"all": true, "out": "/tmp/b.json"})),
            ["board", "--all", "--out", "/tmp/b.json"]
        );
        let board = tools()
            .into_iter()
            .find(|tool| tool["name"] == "board")
            .expect("board tool");
        let properties = &board["inputSchema"]["properties"];
        assert_eq!(properties["all"]["type"], "boolean");
        assert_eq!(properties["milestone"]["type"], "string");
        assert_eq!(properties["out"]["type"], "string");
    }

    #[test]
    fn declare_project_takes_an_icon_and_a_known_glyph() {
        let declare = tools()
            .into_iter()
            .find(|tool| tool["name"] == "declare_project")
            .expect("declare_project tool");
        let properties = &declare["inputSchema"]["properties"];
        assert_eq!(properties["icon"]["type"], "string");
        let about = properties["icon"]["description"].as_str().expect("about");
        assert!(
            ["png", "jpg", "webp", "svg"]
                .iter()
                .all(|ext| about.contains(ext))
        );
        let glyphs: Vec<&str> = properties["glyph"]["enum"]
            .as_array()
            .expect("glyph enum")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(glyphs, PROJECT_GLYPHS);
        assert!(
            declare["description"]
                .as_str()
                .is_some_and(|text| text.contains("has_icon"))
        );
        assert!(INSTRUCTIONS.contains("has_icon") && INSTRUCTIONS.contains("`declare_project`"));

        for arguments in [
            json!({"icon": "/abs/logo.svg", "glyph": "server"}),
            json!({"icon": {"file": "/abs/logo.png", "ext": "png"}}),
        ] {
            let (args, stdin) = command_for("declare_project", &arguments).expect("declare");
            assert_eq!(&args[..4], ["project", "declare", "--json", "-"]);
            let body: Value = serde_json::from_str(stdin.as_deref().expect("stdin")).expect("json");
            assert_eq!(body, arguments, "forwarded as is");
        }
    }

    #[test]
    fn tools_map_onto_cli_commands() {
        let change = json!({"meter":"cu","reason":"training","action":{"kind":"release"}});
        let (args, stdin) = command_for("resource", &json!({"change":change})).unwrap();
        assert_eq!(&args[..4], ["resource", "--json", "-", "--request-id"]);
        assert_eq!(stdin, Some(change.to_string()));
        let (args, stdin) = command_for(
            "start",
            &json!({"node": "core/wake", "eta": "30m..1h", "note": "go"}),
        )
        .expect("start");
        assert_eq!(
            &args[..6],
            [
                "progress",
                "started",
                "--node",
                "core/wake",
                "--eta",
                "30m..1h"
            ]
        );
        assert!(args.contains(&"--request-id".to_owned()));
        assert!(stdin.is_none());
        let (args, stdin) = command_for(
            "declare_step",
            &json!({"node": "core/wake", "title": "Wake"}),
        )
        .expect("declare");
        assert_eq!(
            &args[..6],
            ["feature", "declare", "--node", "core/wake", "--json", "-"]
        );
        assert_eq!(stdin.as_deref(), Some(r#"{"title":"Wake"}"#));
        let (args, _) =
            command_for("wait", &json!({"ask_id": "A", "timeout": "5h"})).expect("wait");
        assert_eq!(args, ["wait", "A", "--timeout", "30m"], "capped, read-only");
        let (args, _) = command_for("wait", &json!({"delivery_id": "D"})).expect("verdict wait");
        assert_eq!(args, ["wait", "--delivery", "D", "--timeout", "5m"]);
        assert!(
            command_for("wait", &json!({})).is_none(),
            "a target is required"
        );
        let (args, _) =
            command_for("start", &json!({"node": "ops/watch"})).expect("watch start without eta");
        assert_eq!(&args[..4], ["progress", "started", "--node", "ops/watch"]);
        assert!(command_for("start", &json!({})).is_none(), "node required");
        let (args, stdin) = command_for(
            "ask",
            &json!({"question": "Which store?", "options": ["SQLite: one file", "JSON: diffable"], "recommend": 2}),
        )
        .expect("quick ask");
        assert_eq!(
            &args[..11],
            [
                "ask",
                "--mode",
                "ask",
                "--question",
                "Which store?",
                "--option",
                "SQLite: one file",
                "--option",
                "JSON: diffable",
                "--recommend",
                "2"
            ]
        );
        assert!(stdin.is_none());
        assert!(command_for("nope", &json!({})).is_none(), "unknown tool");
        assert!(command_for("nope", &json!({})).is_none());
    }

    #[test]
    fn the_loop_closing_tools_map_onto_their_commands() {
        let (args, stdin) = command_for(
            "deliver",
            &json!({"node": "core/wake", "attempt": "A", "receipt": "R", "delivery": {"name": "x"}}),
        )
        .expect("deliver");
        assert_eq!(
            &args[..9],
            [
                "deliver",
                "--node",
                "core/wake",
                "--attempt",
                "A",
                "--json",
                "-",
                "--receipt",
                "R"
            ]
        );
        assert_eq!(stdin.as_deref(), Some(r#"{"name":"x"}"#));
        assert!(args.contains(&"--request-id".to_owned()), "mutating");
        assert!(command_for("deliver", &json!({"node": "n", "attempt": "A"})).is_none());

        let (args, _) =
            command_for("withdraw", &json!({"ask_id": "Q", "reason": "moot"})).expect("withdraw");
        assert_eq!(&args[..4], ["withdraw", "Q", "--reason", "moot"]);

        let (args, stdin) = command_for(
            "verify",
            &json!({"node": "core/wake", "attempt": "A", "evidence": [{"criterion": "c"}]}),
        )
        .expect("verify");
        assert_eq!(
            &args[..8],
            [
                "progress",
                "verified",
                "--node",
                "core/wake",
                "--attempt",
                "A",
                "--json",
                "-"
            ]
        );
        assert_eq!(
            stdin.as_deref(),
            Some(r#"{"evidence":[{"criterion":"c"}]}"#)
        );

        let (args, _) = command_for("mail_resolve", &json!({"thread_id": "T", "note": "done"}))
            .expect("resolve");
        assert_eq!(
            &args[..6],
            ["mail", "resolve", "--thread", "T", "--note", "done"]
        );

        let (args, _) = command_for(
            "report",
            &json!({"title": "t", "summary": "s", "file": "/f.md", "kind": "finding"}),
        )
        .expect("report");
        assert!(args.windows(2).any(|pair| pair == ["--kind", "finding"]));
        assert!(
            command_for(
                "report",
                &json!({"title": "t", "summary": "s", "file": "/f.md"})
            )
            .is_none(),
            "kind is required"
        );
        let listed: Vec<Value> = tools();
        for name in ["deliver", "withdraw", "verify", "mail_resolve"] {
            assert!(listed.iter().any(|tool| tool["name"] == name), "{name}");
        }
    }

    #[test]
    fn argument_errors_name_the_tool_and_the_parameter() {
        let error: Value = serde_json::from_str(&argument_error(
            "pulse",
            &json!({"node": "core/wake", "attempt": "A"}),
        ))
        .expect("json");
        assert_eq!(error["error"]["code"], "E_VALIDATION");
        assert_eq!(error["error"]["field"], "/message");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("`message`")
        );
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("`pulse`")
        );

        let error: Value = serde_json::from_str(&argument_error("nope", &json!({}))).expect("json");
        assert_eq!(error["error"]["code"], "E_USAGE");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("Unknown tool `nope`")
        );

        let error: Value = serde_json::from_str(&argument_error(
            "pulse",
            &json!({"node": "n", "attempt": "a", "message": "m", "boundary": "yes"}),
        ))
        .expect("json");
        assert_eq!(error["error"]["field"], "/boundary");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("boolean")
        );

        let error: Value =
            serde_json::from_str(&argument_error("ask", &json!({"question": "Q?"}))).expect("json");
        assert!(
            error["error"]["hint"]
                .as_str()
                .unwrap_or_default()
                .contains("`options`")
        );
    }

    #[test]
    fn cli_hints_come_back_in_tool_and_parameter_names() {
        let cli = "'/bin/agendar' --vault '/v'";
        let text = json!({"v": 1, "ok": false, "error": {
            "code": "E_BUDGET",
            "message": "3 threads you opened are still unread.",
            "hint": "Continue in one of your threads (`'/bin/agendar' --vault '/v' mail reply --thread <id>`). Pass `--force` only when urgent; `--force-tag` keeps a tag.",
        }})
        .to_string();
        let rewritten: Value =
            serde_json::from_str(&mcp_error_text("mail_open", &text, cli)).expect("json");
        let hint = rewritten["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("`mail_reply thread_id <id>`"), "{hint}");
        assert!(hint.contains("`force: true`"), "{hint}");
        assert!(hint.contains("`force_tag: true`"), "{hint}");
        assert!(!hint.contains("--"), "{hint}");
        assert_eq!(rewritten["error"]["tool"], "mail_open");
        assert_eq!(mcp_error_text("x", "not json", cli), "not json");
    }

    #[test]
    fn tool_text_limits_are_the_validators_own() {
        let listed = tools();
        let schema = |tool: &str, key: &str| -> Value {
            listed
                .iter()
                .find(|entry| entry["name"] == tool)
                .map(|entry| entry["inputSchema"]["properties"][key].clone())
                .unwrap_or(Value::Null)
        };
        for (tool, key, soft) in [
            ("ask", "question", limits::CARD_QUESTION),
            ("ask", "why", limits::CARD_WHY_NOW),
            ("declare_project", "title", limits::PROJECT_TITLE),
            ("declare_project", "brief", limits::PROJECT_BRIEF),
            ("declare_step", "title", limits::FEATURE_TITLE),
            ("pulse", "message", limits::PULSE_MESSAGE),
            ("start", "note", limits::NOTE),
            ("report", "title", limits::REPORT_TITLE),
            ("report", "summary", limits::REPORT_SUMMARY),
        ] {
            assert_eq!(schema(tool, key)["maxLength"], grace(soft), "{tool}.{key}");
        }
        let kinds = schema("schema", "kind");
        assert!(
            kinds["enum"]
                .as_array()
                .is_some_and(|kinds| kinds.contains(&json!("delivery")))
        );
    }

    #[test]
    fn the_window_is_observed_through_the_observe_hook() {
        let args = observe_args(Harness::Agy, "conv-1-42", "working", None, false);
        assert_eq!(
            &args[..8],
            [
                "hook",
                "observe",
                "--harness",
                "agy",
                "--state",
                "working",
                "--id",
                "conv-1-42"
            ]
        );
        assert!(args.contains(&"--owner-pid".to_owned()));
        assert!(!args.contains(&"--session".to_owned()));
        let args = observe_args(Harness::Pi, "w", "ended", Some("01J"), true);
        let at = args
            .iter()
            .position(|arg| arg == "--session")
            .expect("session");
        assert_eq!(args[at + 1], "01J");
        assert_eq!(args.last().map(String::as_str), Some("--end-session"));
        let args = observe_args(Harness::Pi, "w", "ended", Some("01J"), false);
        assert!(!args.contains(&"--end-session".to_owned()));
    }

    #[test]
    fn pulse_evidence_goes_through_stdin() {
        let evidence = json!([{"kind": "check", "label": "cargo test", "passed": true}]);
        let (args, stdin) = command_for(
            "pulse",
            &json!({"node": "a", "attempt": "A", "message": "Tests pass", "evidence": evidence}),
        )
        .expect("pulse");
        let at = args
            .iter()
            .position(|arg| arg == "--evidence-json")
            .expect("evidence flag");
        assert_eq!(args[at + 1], "-");
        assert_eq!(stdin.as_deref(), Some(evidence.to_string().as_str()));
        let (args, stdin) = command_for(
            "pulse",
            &json!({"node": "a", "attempt": "A", "message": "m", "evidence": []}),
        )
        .expect("pulse");
        assert!(!args.contains(&"--evidence-json".to_owned()));
        assert!(stdin.is_none());
    }

    #[test]
    fn mcp_mail_notice_surfaces_each_human_update_once() {
        assert!(should_nudge_mail("pulse"));
        assert!(should_nudge_mail("board"));
        assert!(!should_nudge_mail("inbox"));
        assert!(!should_nudge_mail("mail_read"));
        let mut told = HashSet::new();
        let list = json!({
            "data": {
                "threads": [
                    {
                        "thread_id": "01T1",
                        "updated_at": "2026-11-23T03:05:31Z",
                        "needs_agent_ack": true,
                        "route": "yours",
                        "preview": "I think the ui looks good rn"
                    },
                    {
                        "thread_id": "01T2",
                        "updated_at": "2026-11-23T03:00:00Z",
                        "needs_agent_ack": false,
                        "preview": "already acked"
                    },
                    {
                        "thread_id": "01T3",
                        "updated_at": "2026-11-23T03:00:00Z",
                        "needs_agent_ack": true,
                        "route": "taken",
                        "preview": "yes, deploy"
                    }
                ]
            }
        });
        let first = format_unread_mail_notice(&list, &mut told).expect("first notice");
        assert!(first.contains("01T1"));
        assert!(first.contains("I think the ui looks good rn"));
        assert!(!first.contains("01T2"));
        assert!(!first.contains("01T3"), "another agent's thread");
        assert!(format_unread_mail_notice(&list, &mut told).is_none());
        let updated = json!({
            "data": {
                "threads": [
                    {
                        "thread_id": "01T1",
                        "updated_at": "2026-11-23T03:10:00Z",
                        "needs_agent_ack": true,
                        "route": "yours",
                        "preview": "follow up"
                    }
                ]
            }
        });
        let second = format_unread_mail_notice(&updated, &mut told).expect("updated notice");
        assert!(second.contains("follow up"));
    }

    #[test]
    fn mcp_free_steps_notice_dedups_and_done_accepts_optional_attempt() {
        assert!(should_nudge_free("board"));
        assert!(should_nudge_free("declare_step"));
        assert!(!should_nudge_free("schema"));
        assert!(!should_nudge_free("mail_read"));

        let (args, _) = command_for(
            "done",
            &json!({"node": "core/stale", "note": "Merged in abc1234"}),
        )
        .expect("done without attempt");
        assert_eq!(
            &args[..6],
            [
                "progress",
                "done",
                "--node",
                "core/stale",
                "--note",
                "Merged in abc1234"
            ]
        );
        let (args_with, _) = command_for(
            "done",
            &json!({"node": "core/mine", "attempt": "01ATTEMPT", "note": "Shipped"}),
        )
        .expect("done with attempt");
        assert_eq!(
            &args_with[..8],
            [
                "progress",
                "done",
                "--node",
                "core/mine",
                "--note",
                "Shipped",
                "--attempt",
                "01ATTEMPT"
            ]
        );

        let mut told = HashSet::new();
        let board = json!({
            "data": {
                "free": [
                    {
                        "node": "core/stale",
                        "title": "Stale work",
                        "attempt": "01OLD1",
                        "abandoned_for": "2d",
                        "note": "left halfway"
                    }
                ],
                "untouched_planned": 7
            }
        });
        let first = format_free_steps_notice(&board, &mut told).expect("first free notice");
        assert!(first.contains("core/stale"));
        assert!(first.contains("left halfway"));
        assert!(first.contains("7 untouched legacy planned steps"));
        assert!(format_free_steps_notice(&board, &mut told).is_none());
        let board2 = json!({
            "data": {
                "free": [
                    {
                        "node": "core/stale",
                        "title": "Stale work",
                        "attempt": "01OLD1",
                        "abandoned_for": "2d"
                    },
                    {
                        "node": "core/stale-2",
                        "title": "Second stale",
                        "attempt": "01OLD2",
                        "abandoned_for": "4h"
                    }
                ],
                "untouched_planned": 7
            }
        });
        let second = format_free_steps_notice(&board2, &mut told).expect("second free notice");
        assert!(second.contains("core/stale-2"));
        assert!(!second.contains("core/stale ("));
        assert!(!second.contains("untouched legacy planned"));
    }

    #[test]
    fn cross_project_reads_and_handoffs_map_onto_mail_commands() {
        let run = |name: &str, arguments: Value| {
            command_for(name, &arguments)
                .unwrap_or_else(|| panic!("{name} maps"))
                .0
        };
        assert_eq!(
            run("mail_list", json!({"project": "beta"})),
            ["mail", "list", "--from-project", "beta"]
        );
        assert_eq!(
            run(
                "mail_list",
                json!({"project": "beta", "all_projects": true})
            ),
            ["mail", "list", "--all-projects"],
            "all_projects wins"
        );
        assert_eq!(
            run("mail_read", json!({"thread_id": "T", "project": "beta"})),
            ["mail", "read", "--thread", "T", "--from-project", "beta"]
        );
        let reply = run(
            "mail_reply",
            json!({"thread_id": "T", "message": "See", "thread_refs": ["beta/B"]}),
        );
        assert_eq!(
            &reply[..8],
            [
                "mail",
                "reply",
                "--thread",
                "T",
                "--message",
                "See",
                "--ref-thread",
                "beta/B"
            ]
        );
        let send = run(
            "mail_handoff_send",
            json!({"thread_id": "T", "to_project": "beta", "to_thread": "B", "message": "Do X", "max_hops": 3, "request_id": "k1"}),
        );
        assert_eq!(
            send,
            [
                "mail",
                "handoff",
                "send",
                "--thread",
                "T",
                "--message",
                "Do X",
                "--to-project",
                "beta",
                "--to-thread",
                "B",
                "--max-hops",
                "3",
                "--request-id",
                "k1"
            ]
        );
        let answer = run(
            "mail_handoff_send",
            json!({"thread_id": "T", "message": "Done", "in_reply_to": "H"}),
        );
        assert_eq!(&answer[7..9], ["--in-reply-to", "H"]);
        assert_eq!(answer[9], "--request-id", "a write gets a request id");
        assert!(command_for("mail_handoff_send", &json!({"thread_id": "T"})).is_none());
        let ack = run(
            "mail_handoff_ack",
            json!({"handoff_id": "H", "note": "On it"}),
        );
        assert_eq!(
            &ack[..7],
            [
                "mail",
                "handoff",
                "ack",
                "--handoff",
                "H",
                "--note",
                "On it"
            ]
        );
        let complete = run("mail_handoff_complete", json!({"handoff_id": "H"}));
        assert_eq!(
            &complete[..5],
            ["mail", "handoff", "complete", "--handoff", "H"]
        );
        assert_eq!(
            run("mail_handoff_list", json!({"thread_id": "T"})),
            ["mail", "handoff", "list", "--thread", "T"],
            "read-only"
        );
        for tool in [
            "mail_handoff_send",
            "mail_handoff_ack",
            "mail_handoff_complete",
            "mail_handoff_list",
        ] {
            assert!(
                tools().iter().any(|listed| listed["name"] == tool),
                "{tool} listed"
            );
            assert!(!should_nudge_mail(tool));
        }
        assert!(INSTRUCTIONS.contains("`mail_handoff_send`"));
        assert_eq!(
            mcp_terms(
                "Run `agendar mail handoff ack --handoff H` and `mail read --from-project beta`.",
                "agendar"
            ),
            "Run `mail_handoff_ack handoff_id H` and `mail_read project beta`."
        );
    }

    #[test]
    fn waiting_handoffs_are_told_once_each() {
        let mut told = HashSet::new();
        let list = json!({"data": {"threads": [], "handoffs": [{
            "handoff_id": "01H1", "thread_id": "01B", "from_project": "alpha",
            "from_thread": "01A", "summary": "Cache the token", "route": "yours"
        }, {
            "handoff_id": "01H2", "thread_id": "01C", "from_project": "alpha",
            "from_thread": "01A", "summary": "For the lead", "route": "open"
        }]}});
        let notice = format_handoff_notice(&list, &mut told).expect("notice");
        assert!(notice.contains(
            "handoff 01H1 on thread 01B from project alpha (thread 01A): Cache the token"
        ));
        assert!(!notice.contains("01H2"), "another agent was asked first");
        assert!(notice.contains("`mail_handoff_ack`"));
        assert!(
            format_handoff_notice(&list, &mut told).is_none(),
            "told once"
        );
        assert!(format_handoff_notice(&json!({"data": {"threads": []}}), &mut told).is_none());
    }
}
