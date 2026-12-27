use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Deserialize;

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::index::source_marker::{SourceChangeMarker, current_source_change_marker};
use agendar_core::model::{
    DeliveredOutcome, Harness, InboxPacket, ProjectSlug, STANDARD_TRIAGE_TAGS, SessionId,
    is_standard_triage_tag,
};
use agendar_core::reduce::audience::Route;
use agendar_core::runtime::sessions::{LocalSession, process_identity, sanitize_terminal_id};
use agendar_core::runtime::steward::{
    SessionRegistration, continue_process_session, record_session_terminal, register_session,
};
pub use agendar_core::runtime::wake::WAKE_ROLE_ENV;
use agendar_core::service::{
    LoopStatus, MailInboxItem, NoopWaitObserver, Service, WaitOptions, WaitingAnswer,
};

use crate::args::HookCommand;

static HOOK_HARNESS: std::sync::OnceLock<Harness> = std::sync::OnceLock::new();

pub fn set_harness(harness: Harness) {
    let _ = HOOK_HARNESS.set(harness);
}

pub(crate) fn hook_harness() -> Harness {
    HOOK_HARNESS.get().copied().unwrap_or(Harness::ClaudeCode)
}

pub fn is_dispatcher_role() -> bool {
    std::env::var(WAKE_ROLE_ENV)
        .is_ok_and(|role| role == agendar_core::runtime::wake::WAKE_ROLE_DISPATCHER)
}

pub fn hook_terminal_id() -> Option<String> {
    std::env::var("HC_TERMINAL_ID")
        .ok()
        .and_then(|value| sanitize_terminal_id(&value))
}

fn backfill_terminal(service: &Service, session: &SessionId) {
    if let Some(terminal) = hook_terminal_id() {
        let _ = record_session_terminal(service, session, &terminal);
    }
}

fn hook_presence(
    service: &Service,
    project: &ProjectSlug,
    harness_session: &str,
    cwd: &std::path::Path,
    state: agendar_core::runtime::presence::PresenceState,
) {
    use agendar_core::runtime::presence::{self, Observation, Sighting};
    use agendar_core::vault::Clock as _;
    let harness = hook_harness();
    let session = hook_session(service, project, harness_session).ok();
    let key = format!("{}:{harness_session}", presence::harness_name(harness));
    let sighting = Sighting {
        key: &key,
        harness,
        cwd,
        pid: harness_identity().ok().map(|(pid, _)| pid),
        observation: Observation::State(state),
        session,
        owner_pid: None,
        context: hook_terminal_id(),
        now: agendar_core::vault::SystemClock.now(),
    };
    let _ = presence::record_with(
        service.local().data_root(),
        &sighting,
        None::<fn(agendar_core::model::SessionObserved) -> Result<()>>,
    );
}

pub const MAX_STDIN_BYTES: usize = 1_048_576;

pub const DEFAULT_BUDGET_MS: u64 = 45_000;

pub const OUTPUT_RESERVE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Deserialize)]
#[serde(from = "RawHookInput")]
pub struct HookInput {
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub workspace_paths: Vec<String>,
    pub hook_event_name: Option<String>,
    pub stop_hook_active: Option<bool>,
    pub termination_reason: Option<String>,
    pub source: Option<String>,
    pub cursor_version: Option<String>,
    pub last_assistant_message: Option<String>,
    pub agent_id: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Deserialize)]
struct RawHookInput {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default, rename = "conversationId")]
    conversation_id_camel: Option<String>,
    #[serde(default, rename = "sessionId")]
    session_id_camel: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    workspace_paths: Option<Vec<String>>,
    #[serde(default, rename = "workspacePaths")]
    workspace_paths_camel: Option<Vec<String>>,
    #[serde(default)]
    hook_event_name: Option<String>,
    #[serde(default, rename = "hookEventName")]
    hook_event_name_camel: Option<String>,
    #[serde(default)]
    stop_hook_active: Option<bool>,
    #[serde(default, rename = "continuationActive")]
    continuation_active_camel: Option<bool>,
    #[serde(default, rename = "stopHookActive")]
    stop_hook_active_camel: Option<bool>,
    #[serde(default)]
    termination_reason: Option<String>,
    #[serde(default, rename = "terminationReason")]
    termination_reason_camel: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    cursor_version: Option<String>,
    #[serde(default)]
    last_assistant_message: Option<String>,
    #[serde(default, rename = "lastAssistantMessage")]
    last_assistant_message_camel: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
}

impl From<RawHookInput> for HookInput {
    fn from(raw: RawHookInput) -> Self {
        let workspace_paths = match raw.workspace_paths {
            Some(paths) if !paths.is_empty() => paths,
            _ => raw.workspace_paths_camel.unwrap_or_default(),
        };
        Self {
            session_id: raw
                .session_id
                .or(raw.conversation_id_camel)
                .or(raw.session_id_camel),
            cwd: raw.cwd,
            workspace_paths,
            hook_event_name: raw.hook_event_name.or(raw.hook_event_name_camel),
            stop_hook_active: raw
                .stop_hook_active
                .or(raw.continuation_active_camel)
                .or(raw.stop_hook_active_camel),
            termination_reason: raw.termination_reason.or(raw.termination_reason_camel),
            source: raw.source,
            cursor_version: raw.cursor_version,
            last_assistant_message: raw
                .last_assistant_message
                .or(raw.last_assistant_message_camel),
            agent_id: raw.agent_id,
            prompt: raw.prompt,
        }
    }
}

pub fn typed_by_human(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    !prompt.is_empty()
        && ![
            "Agendar warm wake",
            "Agendar dispatcher",
            "<hc",
            "<task-notification",
            "<system-reminder",
            "[SYSTEM NOTIFICATION",
        ]
        .iter()
        .any(|automated| prompt.starts_with(automated))
}

fn turn_origin(service: &Service, harness_session: &str) -> PathBuf {
    let key: String = harness_session
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    service
        .local()
        .data_root()
        .join("turns")
        .join(format!("{key}.human"))
}

fn note_turn_origin(service: &Service, harness_session: &str, prompt: Option<&str>) {
    let path = turn_origin(service, harness_session);
    if prompt.is_some_and(typed_by_human) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, b"");
    } else {
        let _ = std::fs::remove_file(&path);
    }
}

fn human_turn(service: &Service, harness_session: &str) -> bool {
    turn_origin(service, harness_session).exists()
}

pub fn asks_human(message: &str) -> bool {
    let last = message
        .trim()
        .rsplit("\n\n")
        .next()
        .unwrap_or_default()
        .trim();
    if last.is_empty() || last.starts_with("```") {
        return false;
    }
    if last.ends_with('?') || last.ends_with('？') {
        return true;
    }
    let mut lower = last.to_lowercase();
    for offer in [
        "需要时告诉我",
        "需要時告訴我",
        "需要的话告诉我",
        "需要的話告訴我",
        "随时告诉我",
        "隨時告訴我",
    ] {
        lower = lower.replace(offer, "");
    }
    [
        "do you want",
        "should i ",
        "shall i ",
        "would you like",
        "want me to",
        "let me know",
        "your call",
        "要不要",
        "是否要",
        "请确认",
        "請確認",
        "告诉我",
        "告訴我",
        "可以吗",
        "可以嗎",
        "好吗",
        "好嗎",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
        || asks_me(&lower)
}

fn asks_me(lower: &str) -> bool {
    lower.match_indices("要我").any(|(at, _)| {
        !matches!(
            lower[..at].chars().next_back(),
            Some('需' | '主' | '重' | '只')
        )
    })
}

pub fn mail_reply_needs_ask(message: &str) -> bool {
    let prose = strip_code(message);
    if prose.trim().is_empty() {
        return false;
    }
    if asks_human(&prose) {
        return true;
    }
    let lower = prose.to_lowercase();
    lower.lines().any(asks_directly) || offers_choice(&lower) || lists_options_to_pick(&lower)
}

fn strip_code(message: &str) -> String {
    let mut prose = String::with_capacity(message.len());
    let mut fenced = false;
    for line in message.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            prose.push('\n');
            continue;
        }
        if fenced {
            continue;
        }
        let mut in_span = false;
        for c in line.chars() {
            if c == '`' {
                in_span = !in_span;
            } else if !in_span {
                prose.push(c);
            }
        }
        prose.push('\n');
    }
    prose
}

fn asks_directly(line: &str) -> bool {
    let line = line.trim();
    if !(line.ends_with('?') || line.ends_with('？')) {
        return false;
    }
    [
        "should i ",
        "shall i ",
        "do you want",
        "would you like",
        "would you prefer",
        "do you prefer",
        "want me to",
        "which ",
        "要不要",
        "是否要",
        "是否需要",
        "哪个",
        "哪個",
        "哪种",
        "哪種",
        "还是",
        "還是",
        "可以吗",
        "可以嗎",
        "好吗",
        "好嗎",
    ]
    .iter()
    .any(|phrase| line.contains(phrase))
        || asks_me(line)
}

fn offers_choice(lower: &str) -> bool {
    const PICK: [&str; 25] = [
        "回复方案",
        "回覆方案",
        "方案偏好",
        "选哪个",
        "選哪個",
        "选哪种",
        "選哪種",
        "哪个方案",
        "哪個方案",
        "倾向哪个",
        "傾向哪個",
        "按哪种",
        "按哪種",
        "偏好哪种",
        "偏好哪種",
        "希望采用",
        "希望採用",
        "which option",
        "which approach",
        "pick one",
        "choose one",
        "choose between",
        "reply with your preference",
        "let me know which",
        "tell me which",
    ];
    if PICK.iter().any(|phrase| lower.contains(phrase)) {
        return true;
    }
    ["直接回复", "直接回覆"].iter().any(|reply| {
        lower.match_indices(reply).any(|(at, _)| {
            let rest = &lower[at + reply.len()..];
            let near: String = rest.chars().take(12).collect();
            ["方案", "偏好", "选择", "選擇", "选项", "選項", "即可"]
                .iter()
                .any(|cue| near.contains(cue))
        })
    })
}

fn labelled(lower: &str, word: &str, label: &str) -> bool {
    lower.match_indices(word).any(|(at, _)| {
        if word.is_ascii()
            && lower[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            return false;
        }
        let rest = lower[at + word.len()..].trim_start_matches(' ');
        rest.strip_prefix(label)
            .is_some_and(|after| !after.chars().next().is_some_and(char::is_alphanumeric))
    })
}

fn lettered(lower: &str, letter: char) -> bool {
    let mut previous: Option<char> = None;
    let mut chars = lower.chars().peekable();
    while let Some(c) = chars.next() {
        if c == letter && chars.peek() == Some(&')') && !previous.is_some_and(char::is_alphanumeric)
        {
            return true;
        }
        previous = Some(c);
    }
    false
}

fn lettered_line(lower: &str, letter: char) -> bool {
    lower.lines().any(|line| {
        let line = line.trim_start();
        let line = line.strip_prefix('(').unwrap_or(line);
        let mut chars = line.chars();
        chars.next() == Some(letter)
            && chars
                .next()
                .is_some_and(|mark| matches!(mark, ')' | '.' | ':' | '、' | '）' | '：'))
    })
}

fn lists_options_to_pick(lower: &str) -> bool {
    let enumerated = (lower.contains('①') && lower.contains('②'))
        || [("a", "b"), ("1", "2"), ("一", "二")]
            .iter()
            .any(|(first, second)| {
                ["方案", "选项", "選項", "option"]
                    .iter()
                    .any(|word| labelled(lower, word, first) && labelled(lower, word, second))
            })
        || (lettered(lower, 'a') && lettered(lower, 'b'))
        || (lettered_line(lower, 'a') && lettered_line(lower, 'b'));
    if !enumerated {
        return false;
    }
    [
        "如需",
        "如果需要",
        "需要的话",
        "需要的話",
        "如果你希望",
        "如果您希望",
        "偏好",
        "倾向",
        "傾向",
        "选哪",
        "選哪",
        "请选",
        "請選",
        "你选",
        "您选",
        "可选",
        "可選",
        "prefer",
        "which",
        "choose",
        "pick",
        "decide",
        "would you",
        "do you want",
        "if you want",
        "if you'd like",
        "a or b",
        "a/b",
        "a 还是 b",
        "a 還是 b",
        "reply with a",
        "reply a",
        "reply with the letter",
        "go with",
        "let me know",
        "回复 a",
        "回复a",
        "回覆 a",
        "回覆a",
    ]
    .iter()
    .any(|cue| lower.contains(cue))
}

pub fn is_foreign_host_env_for(harness: Harness) -> bool {
    harness == Harness::ClaudeCode
        && (std::env::var_os("CURSOR_VERSION").is_some()
            || std::env::var_os("GROK_HOOK_EVENT").is_some()
            || std::env::var_os("GROK_HOOK_NAME").is_some())
}

pub fn foreign_host(input: &HookInput) -> bool {
    let harness = hook_harness();
    harness == Harness::ClaudeCode
        && (input.cursor_version.is_some() || is_foreign_host_env_for(harness))
}

impl HookInput {
    pub fn harness_session(&self) -> Result<&str> {
        self.session_id.as_deref().ok_or_else(|| {
            AgendarError::new(
                ErrorCode::Context,
                "The hook input has no harness session id.",
            )
            .with_detail("hook_missing_session")
            .with_hint("Run the hook from a Claude Code session.")
        })
    }

    pub fn working_directory(&self) -> Result<PathBuf> {
        self.cwd
            .as_deref()
            .or_else(|| self.workspace_paths.first().map(String::as_str))
            .map(PathBuf::from)
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::Context,
                    "The hook input has no working directory.",
                )
                .with_detail("hook_missing_cwd")
                .with_hint("Run the hook from a supported agent session.")
            })
    }
}

pub fn budget() -> Duration {
    let millis = std::env::var("AGENDAR_HOOK_BUDGET_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(DEFAULT_BUDGET_MS);
    Duration::from_millis(millis.max(100))
}

pub fn run(
    action: &HookCommand,
    service: &Service,
    explicit_project: Option<&ProjectSlug>,
    input: &HookInput,
    output: &mut dyn Write,
    shim_started: Instant,
) -> Result<()> {
    if foreign_host(input) || is_dispatcher_role() {
        return Ok(());
    }
    let cwd = input.working_directory()?;
    let harness_session = input.harness_session()?.to_owned();
    let project = match action {
        HookCommand::SessionStart if input.source.as_deref() != Some("compact") => start_project(
            service,
            explicit_project,
            &cwd,
            &input.workspace_paths,
            &harness_session,
        )?,
        _ => hook_project(
            service,
            explicit_project,
            &cwd,
            &input.workspace_paths,
            &harness_session,
        )?,
    };
    match action {
        HookCommand::SessionStart => session_start(
            service,
            &project,
            &harness_session,
            input.source.as_deref(),
            &cwd,
            output,
        ),
        HookCommand::PostToolUse | HookCommand::UserPromptSubmit => unreachable!("run_reminder"),
        HookCommand::Stop => {
            hook_presence(
                service,
                &project,
                &harness_session,
                &cwd,
                agendar_core::runtime::presence::PresenceState::Waiting,
            );
            if hook_harness() == Harness::Agy
                && input
                    .termination_reason
                    .as_deref()
                    .is_some_and(|reason| !reason.is_empty() && reason != "NO_TOOL_CALL")
            {
                return Ok(());
            }
            stop(
                service,
                &project,
                &harness_session,
                input.stop_hook_active.unwrap_or(false),
                input.last_assistant_message.as_deref(),
                output,
                shim_started,
            )
        }
        HookCommand::Observe { .. } | HookCommand::Osc7501(_) | HookCommand::Rewake => Ok(()),
    }
}

fn hook_project(
    service: &Service,
    explicit_project: Option<&ProjectSlug>,
    cwd: &std::path::Path,
    workspace_paths: &[String],
    harness_session: &str,
) -> Result<ProjectSlug> {
    if let Some(project) = explicit_project {
        return Ok(project.clone());
    }
    let linked = service.project_for_cwd(cwd).or_else(|unlinked| {
        workspace_paths
            .iter()
            .find_map(|path| service.project_for_cwd(std::path::Path::new(path)).ok())
            .ok_or(unlinked)
    });
    let Ok((pid, process_start)) = harness_identity() else {
        return linked;
    };
    let runtime = service.process_runtime(pid, process_start)?;
    let mut held = runtime.process_sessions(hook_harness(), pid, process_start);
    if let Ok(project) = &linked {
        held.retain(|id| own_conversation(&runtime.sessions[id], harness_session));
        let here = |record: &LocalSession| {
            &record.project == project
                || relinked_project(service, record).as_ref() == Some(project)
        };
        if held.is_empty() || held.iter().any(|id| here(&runtime.sessions[id])) {
            return linked;
        }
    }
    let (moved, current): (Vec<_>, Vec<_>) = held
        .iter()
        .map(|id| &runtime.sessions[id])
        .map(|record| (relinked_project(service, record), &record.project))
        .partition(|(relinked, _)| relinked.is_some());
    if linked.is_err() && current.iter().any(|(_, project)| *project != current[0].1) {
        return linked;
    }
    if let Some((_, project)) = current.last() {
        return Ok((*project).clone());
    }
    match moved.into_iter().next_back() {
        Some((Some(project), _)) => Ok(project),
        _ => linked,
    }
}

fn start_project(
    service: &Service,
    explicit_project: Option<&ProjectSlug>,
    cwd: &std::path::Path,
    workspace_paths: &[String],
    harness_session: &str,
) -> Result<ProjectSlug> {
    let linked = std::iter::once(cwd)
        .chain(workspace_paths.iter().map(std::path::Path::new))
        .find_map(|path| service.project_for_cwd(path).ok());
    hook_project(
        service,
        explicit_project.or(linked.as_ref()),
        cwd,
        workspace_paths,
        harness_session,
    )
}

fn own_conversation(record: &LocalSession, harness_session: &str) -> bool {
    matches!(hook_harness(), Harness::ClaudeCode | Harness::Agy)
        || record.harness_session_id == harness_session
}

fn relinked_project(service: &Service, record: &LocalSession) -> Option<ProjectSlug> {
    service
        .project_for_cwd(std::path::Path::new(&record.repo_root))
        .ok()
        .filter(|project| project != &record.project)
}

fn session_start(
    service: &Service,
    project: &ProjectSlug,
    harness_session: &str,
    source: Option<&str>,
    cwd: &std::path::Path,
    output: &mut dyn Write,
) -> Result<()> {
    let continues = matches!(source, Some("clear" | "compact"));
    let known = match exact_session(service, project, harness_session)? {
        Some(session) => Some(session),
        None if continues => process_session(service, project, harness_session)?,
        None => None,
    };
    let session = match known {
        Some(session) => {
            backfill_terminal(service, &session);
            session
        }
        None => {
            let (pid, process_start) = harness_identity()?;
            let session = register_session(
                service,
                SessionRegistration {
                    project: project.clone(),
                    harness: hook_harness(),
                    harness_session_id: harness_session.to_owned(),
                    pid,
                    process_start,
                    repo_root: cwd.to_path_buf(),
                    terminal_id: hook_terminal_id(),
                },
            )?;
            let _ = crate::link::record(service, project, &session, &crate::link::env_input());
            session
        }
    };
    let status = service.loop_status(project, &session)?;
    let unseen: Vec<InboxPacket> = if source == Some("clear") {
        status.packets.clone()
    } else {
        unseen_packets(service, project, &session, &status)?
    };
    let prefix = service.command_prefix(project, &session);
    let mut context = session_context(&prefix, &session, &unseen, &status);
    let mail: Vec<&MailInboxItem> = mail_to_tell(&status).collect();
    context.push_str(&mail_text(
        &prefix,
        &mail,
        &tag_reuse(service, project, &mail),
    ));
    let (free_steps, untouched) = service
        .free_steps_summary(project, &session, true)
        .unwrap_or_default();
    context.push_str(&free_steps_text(
        &prefix,
        &free_steps,
        untouched >= 5,
        untouched,
    ));
    context.push_str(&debt_text(service, project, &session));
    emit(
        output,
        context_payload("SessionStart", &context),
        service,
        project,
        &session,
        &unseen,
        "SessionStart",
    )?;
    let mut keys: Vec<String> = mail.iter().map(|item| mail_key("mail", item)).collect();
    keys.extend(free_steps.iter().map(free_step_key));
    if untouched >= 5 {
        keys.push("free:untouched-banner".to_owned());
    }
    if relink_untold(&told_keys(service, &session)?) {
        keys.push(RELINKED_TOLD.to_owned());
    }
    told_once(service, &session, &keys)
}

pub const REMIND_BUDGET_MS: u64 = 4_000;

struct Reminder {
    service: Service,
    project: ProjectSlug,
    session: SessionId,
    event: &'static str,
    payload: serde_json::Value,
    unseen: Vec<InboxPacket>,
    keys: Vec<String>,
    plan_cursor: Option<agendar_core::model::EventId>,
}

pub(crate) fn run_reminder(
    context: crate::args::Context,
    action: HookCommand,
    input: HookInput,
    started: Instant,
    output: &mut dyn Write,
) -> Result<()> {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let deadline = started + budget().min(Duration::from_millis(REMIND_BUDGET_MS));
    let (send, recv) = channel();
    std::thread::Builder::new()
        .name("hook-read".into())
        .spawn(move || {
            let _ = send.send(prepare_reminder(context, action, input, deadline));
        })?;
    let reminder = match recv.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result?,
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => {
            return Err(AgendarError::new(
                ErrorCode::Io,
                "The hook reader stopped unexpectedly.",
            ));
        }
    };
    let Some(r) = reminder else {
        if hook_harness() == Harness::Agy {
            output.write_all(b"{}\n")?;
            output.flush()?;
        }
        return Ok(());
    };
    agendar_core::runtime::set_lock_wait(Duration::from_millis(250));
    emit(
        output, r.payload, &r.service, &r.project, &r.session, &r.unseen, r.event,
    )?;
    if let Err(error) = r
        .service
        .mark_reminded(&r.session, &r.keys, r.plan_cursor.as_ref())
    {
        eprintln!(
            "agendar hook: reminders were not recorded: {}",
            error.message()
        );
    }
    Ok(())
}

fn prepare_reminder(
    context: crate::args::Context,
    action: HookCommand,
    input: HookInput,
    deadline: Instant,
) -> Result<Option<Reminder>> {
    let prompt = matches!(action, HookCommand::UserPromptSubmit);
    if foreign_host(&input) || is_dispatcher_role() || (!prompt && input.agent_id.is_some()) {
        return Ok(None);
    }
    let cwd = input.working_directory()?;
    let harness_session = input.harness_session()?;
    let opened = crate::commands::open(&context)?;
    let service = &opened;
    let explicit = context
        .project
        .as_ref()
        .filter(|_| context.project_explicit);
    let slug = hook_project(
        service,
        explicit,
        &cwd,
        &input.workspace_paths,
        harness_session,
    )?;
    let project = &slug;
    let event = if prompt {
        note_turn_origin(service, harness_session, input.prompt.as_deref());
        hook_presence(
            service,
            project,
            harness_session,
            &cwd,
            agendar_core::runtime::presence::PresenceState::Working,
        );
        "UserPromptSubmit"
    } else {
        "PostToolUse"
    };
    let session = hook_session(service, project, harness_session)?;
    backfill_terminal(service, &session);
    if prompt {
        let _ = std::fs::remove_file(rewake_owner(service, &session));
    }
    let (fresh, status) = match service.loop_snapshot_until(project, &session, Some(deadline)) {
        Ok(snapshot) => snapshot,
        Err(error) if error.code() == ErrorCode::Busy => return Ok(None),
        Err(error) => return Err(error),
    };
    let unseen = unseen_packets(service, project, &session, &status)?;
    let (reminders, plan_cursor, keys) = service.reminders_from(&fresh, project, &session)?;
    let unacked: Vec<&WaitingAnswer> = if prompt {
        unacked_answers(&status, &unseen)
    } else {
        Vec::new()
    };
    let told = told_keys(service, &session)?;
    let mail: Vec<&MailInboxItem> = mail_to_tell(&status)
        .filter(|item| !told.contains(&mail_key("mail", item)))
        .collect();
    let (all_free, untouched) = Service::free_steps_from(&fresh, project, &session);
    let fresh_free: Vec<_> = all_free
        .into_iter()
        .filter(|item| !told.contains(&free_step_key(item)))
        .collect();
    let show_untouched = untouched >= 5 && !told.iter().any(|k| k == "free:untouched-banner");
    let mut keys = keys;
    keys.extend(mail.iter().map(|item| mail_key("mail", item)));
    keys.extend(fresh_free.iter().map(free_step_key));
    if show_untouched {
        keys.push("free:untouched-banner".to_owned());
    }
    let relink = if relink_untold(&told) {
        keys.push(RELINKED_TOLD.to_owned());
        relink_text(service, project, &session, harness_session)?
    } else {
        String::new()
    };
    if relink.is_empty()
        && unseen.is_empty()
        && reminders.is_empty()
        && unacked.is_empty()
        && mail.is_empty()
        && fresh_free.is_empty()
        && !show_untouched
    {
        return Ok(None);
    }
    let prefix = service.command_prefix(project, &session);
    let mut context = relink;
    if !unseen.is_empty() || !reminders.is_empty() {
        context.push_str(&packet_context(&prefix, &session, &unseen));
    }
    context.push_str(&unacked_text(&prefix, &unacked));
    context.push_str(&mail_text(
        &prefix,
        &mail,
        &tag_hint(&mail, || {
            service
                .project(&fresh, project)
                .map(|state| state.mail_tags.clone())
        }),
    ));
    context.push_str(&free_steps_text(
        &prefix,
        &fresh_free,
        show_untouched,
        untouched,
    ));
    context.push_str(&reminder_text(&prefix, &reminders));
    if unseen
        .iter()
        .any(|packet| packet.kind == agendar_core::model::PacketKind::Review)
        && let Some(line) = service.owed_from(&fresh, project, &session)?.line()
    {
        context.push_str(&format!("\nAgendar {line}\n"));
    }
    Ok(Some(Reminder {
        service: opened,
        project: slug,
        session,
        event,
        payload: context_payload(event, &context),
        unseen,
        keys,
        plan_cursor,
    }))
}

fn unacked_answers<'a>(status: &'a LoopStatus, shown: &[InboxPacket]) -> Vec<&'a WaitingAnswer> {
    let is = |packets: &[InboxPacket], answer: &WaitingAnswer, pivot: bool| {
        packets.iter().any(|packet| {
            packet.answer.as_ref() == Some(&answer.answer)
                && (!pivot || packet.kind == agendar_core::model::PacketKind::Pivot)
        })
    };
    status
        .answers
        .iter()
        .filter(|answer| {
            answer.route.holds_turn()
                && answer.needs_ack
                && !is(shown, answer, false)
                && !is(&status.packets, answer, true)
        })
        .collect()
}

const OWN_WORDS_SHOWN: usize = 80;

fn unacked_text(prefix: &str, answers: &[&WaitingAnswer]) -> String {
    if answers.is_empty() {
        return String::new();
    }
    let mut text = format!(
        "\nAgendar: {} answer(s) from the human not acked yet. Apply each, then run `{prefix} ack <id>`:\n",
        answers.len()
    );
    for answer in answers {
        text.push_str(&unacked_line(answer));
        text.push('\n');
    }
    text
}

fn unacked_line(answer: &WaitingAnswer) -> String {
    let said = match &answer.own_answer {
        Some(own) => {
            let own = own.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut short: String = own.chars().take(OWN_WORDS_SHOWN).collect();
            if own.chars().count() > OWN_WORDS_SHOWN {
                short.push('…');
            }
            format!("in their own words: {short}")
        }
        None => format!("chose {}", answer.label),
    };
    format!("- {}: {said} — `ack {}`", answer.node, answer.answer)
}

fn rewake_owner(service: &Service, session: &SessionId) -> PathBuf {
    service
        .local()
        .data_root()
        .join("rewake")
        .join(format!("{}.owner", session.as_str()))
}

fn debt_text(service: &Service, project: &ProjectSlug, session: &SessionId) -> String {
    service
        .debt_line(project, session)
        .map(|line| format!("\nAgendar {line}\n"))
        .unwrap_or_default()
}

const REWAKE_REREAD: Duration = Duration::from_secs(5 * 60);

pub const DEFAULT_REWAKE_MS: u64 = 3_540_000;

const REWAKE_FAST_POLL: Duration = Duration::from_secs(2);
const REWAKE_FAST_FOR: Duration = Duration::from_secs(30);
const REWAKE_MAX_POLL: Duration = Duration::from_secs(15);
const REWAKE_MAX_JITTER_MS: u128 = 3_000;

struct RewakePacer {
    fast_until: Instant,
    backoff: Duration,
}

impl RewakePacer {
    fn new(started: Instant) -> Self {
        Self {
            fast_until: started + REWAKE_FAST_FOR,
            backoff: REWAKE_FAST_POLL,
        }
    }

    fn next_delay(&mut self, now: Instant) -> Duration {
        if now < self.fast_until {
            return REWAKE_FAST_POLL;
        }
        self.backoff = (self.backoff * 2).min(REWAKE_MAX_POLL);
        self.backoff
    }
}

fn rewake_jitter(random: u128) -> Duration {
    Duration::from_millis((random % (REWAKE_MAX_JITTER_MS + 1)) as u64)
}

fn settled_source_marker(service: &Service) -> Option<SourceChangeMarker> {
    current_source_change_marker(service.vault())
        .ok()
        .filter(SourceChangeMarker::is_settled)
}

fn refresh_if_changed<M: Eq, T>(
    last: &mut Option<M>,
    observed: Option<M>,
    refresh: impl FnOnce() -> Result<T>,
) -> Result<Option<T>> {
    if observed.is_some() && last.as_ref() == observed.as_ref() {
        return Ok(None);
    }
    let value = refresh()?;
    *last = observed;
    Ok(Some(value))
}

fn rewake_verdict(
    service: &Service,
    project: &ProjectSlug,
    session: &SessionId,
    prefix: &str,
    status: &LoopStatus,
) -> Result<Option<String>> {
    let verdicts = unseen_verdicts(service, session, status)?;
    if verdicts.is_empty() {
        return Ok(None);
    }
    let text = format!(
        "Agendar: the human reviewed your delivery while you were idle.{}{}",
        packet_summary(&verdicts),
        verdict_reason(prefix, &verdicts)
    );
    if let Err(error) = service.mark_delivered_via(
        project,
        session,
        &verdicts,
        DeliveredOutcome::Accepted,
        "rewake",
    ) {
        eprintln!(
            "agendar hook: delivery checkpoint was not recorded: {}",
            error.message()
        );
    }
    Ok(Some(text))
}

pub fn rewake(service: &Service, explicit_project: Option<&ProjectSlug>, input: &HookInput) -> i32 {
    if foreign_host(input) || is_dispatcher_role() {
        return 0;
    }
    match rewake_inner(service, explicit_project, input) {
        Ok(Some(message)) => {
            eprintln!("{message}");
            2
        }
        Ok(None) | Err(_) => 0,
    }
}

fn answers_to_start(status: &LoopStatus) -> impl Iterator<Item = &WaitingAnswer> {
    status
        .answers
        .iter()
        .filter(|answer| answer.route.holds_turn())
}

fn rewake_inner(
    service: &Service,
    explicit_project: Option<&ProjectSlug>,
    input: &HookInput,
) -> Result<Option<String>> {
    let cwd = input.working_directory()?;
    let harness_session = input.harness_session()?;
    let project = hook_project(
        service,
        explicit_project,
        &cwd,
        &input.workspace_paths,
        harness_session,
    )?;
    let Ok(session) = hook_session(service, &project, harness_session) else {
        return Ok(None);
    };
    let mut marker = settled_source_marker(service);
    let status = service.loop_status(&project, &session)?;
    let told = told_keys(service, &session)?;
    let known: std::collections::BTreeSet<_> = answers_to_start(&status)
        .map(|answer| answer.answer.clone())
        .collect();
    let known_mail: std::collections::BTreeSet<_> = mail_to_tell(&status)
        .filter(|item| item.route.holds_turn() || told.contains(&mail_key("mail", item)))
        .map(|item| mail_key("rewake:mail", item))
        .collect();
    let owner = rewake_owner(service, &session);
    if let Some(dir) = owner.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let me_id = ulid::Ulid::generate();
    let jitter = rewake_jitter(me_id.0);
    let me = format!("{}:{me_id}", std::process::id());
    std::fs::write(&owner, &me)?;
    let millis = std::env::var("AGENDAR_REWAKE_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(DEFAULT_REWAKE_MS);
    let deadline = Instant::now() + Duration::from_millis(millis);
    let prefix = service.command_prefix(&project, &session);
    if let Some(text) = rewake_verdict(service, &project, &session, &prefix, &status)? {
        let _ = std::fs::remove_file(&owner);
        return Ok(Some(text));
    }
    std::thread::sleep(jitter.min(deadline.saturating_duration_since(Instant::now())));
    let mut pacer = RewakePacer::new(Instant::now());
    let mut reread = Instant::now() + REWAKE_REREAD;
    while Instant::now() < deadline {
        let delay = pacer.next_delay(Instant::now());
        std::thread::sleep(delay.min(deadline.saturating_duration_since(Instant::now())));
        if std::fs::read_to_string(&owner).ok().as_deref() != Some(me.as_str()) {
            return Ok(None);
        }
        if !session_still_alive(service, &session) {
            let _ = std::fs::remove_file(&owner);
            return Ok(None);
        }
        if Instant::now() >= reread {
            reread = Instant::now() + REWAKE_REREAD;
            marker = None;
        }
        let observed = settled_source_marker(service);
        let status = match refresh_if_changed(&mut marker, observed, || {
            service.loop_status(&project, &session)
        }) {
            Ok(Some(status)) => status,
            Ok(None) => continue,
            Err(error) if error.code() == ErrorCode::Busy => continue,
            Err(error) => return Err(error),
        };
        let fresh_mail: Vec<&MailInboxItem> = mail_to_tell(&status)
            .filter(|item| !known_mail.contains(&mail_key("rewake:mail", item)))
            .collect();
        if !fresh_mail.is_empty() {
            let _ = std::fs::remove_file(&owner);
            let text = format!(
                "Agendar: the human wrote in Threads while you were idle.{}",
                mail_text(
                    &prefix,
                    &fresh_mail,
                    &tag_reuse(service, &project, &fresh_mail)
                )
            );
            return Ok(Some(text));
        }
        if let Some(answer) =
            answers_to_start(&status).find(|answer| !known.contains(&answer.answer))
        {
            let packet = status
                .packets
                .iter()
                .filter(|packet| packet.answer.as_ref() == Some(&answer.answer))
                .cloned()
                .collect::<Vec<_>>();
            let _ = std::fs::remove_file(&owner);
            let mut text = format!(
                "Agendar: the human answered a question while you were idle.{}",
                packet_summary(&packet)
            );
            text.push_str(&answer_reason(&prefix, answer));
            return Ok(Some(text));
        }
        if let Some(text) = rewake_verdict(service, &project, &session, &prefix, &status)? {
            let _ = std::fs::remove_file(&owner);
            return Ok(Some(text));
        }
    }
    if std::fs::read_to_string(&owner).ok().as_deref() == Some(me.as_str()) {
        let _ = std::fs::remove_file(&owner);
    }
    Ok(None)
}

fn session_still_alive(service: &Service, session: &SessionId) -> bool {
    let Ok(registration) = service.registration(session) else {
        return true;
    };
    registration.is_some_and(|local| {
        !local.lost && !local.sealed && process_identity(local.pid) == Some(local.process_start)
    })
}

fn free_step_key(step: &agendar_core::service::FreeStepSummary) -> String {
    format!("free:{}:{}", step.node, step.attempt)
}

fn free_steps_text(
    prefix: &str,
    steps: &[agendar_core::service::FreeStepSummary],
    show_untouched: bool,
    untouched: usize,
) -> String {
    let mut text = String::new();
    if !steps.is_empty() {
        text.push_str(&format!(
            "\nAgendar abandoned (`free`) steps ({}): check before declaring new steps:\n",
            steps.len()
        ));
        for step in steps.iter().take(5) {
            let note = step
                .note
                .as_deref()
                .map(|n| format!(" — last note: {n}"))
                .unwrap_or_default();
            text.push_str(&format!(
                "- {} ({}, free {}){note}\n",
                step.node, step.title, step.abandoned_for
            ));
        }
        text.push_str(&format!(
            "Unfinished & in scope -> `{prefix} progress started --node <node> --eta <range>`; verified merged in git -> `{prefix} progress done --node <node> --note \"<commit/proof>\"`; superseded/split -> `{prefix} progress dropped --node <node> --note \"superseded by <nodes>\"`.\n"
        ));
    }
    if show_untouched {
        text.push_str(&format!(
            "\nAgendar backlog hygiene: {untouched} untouched legacy planned steps (>14d/passed by, excluded from forecast). Drop obsolete agent-declared ones via `{prefix} progress dropped --node <node> --note <reason>` or run `{prefix} settle`.\n"
        ));
    }
    text
}

fn reminder_text(prefix: &str, reminders: &[agendar_core::reduce::nudges::Nudge]) -> String {
    if reminders.is_empty() {
        return String::new();
    }
    let mut text = String::from("\nAgendar reminders:\n");
    for nudge in reminders {
        text.push_str("- ");
        text.push_str(&nudge.text);
        text.push('\n');
    }
    text.push_str(&format!(
        "Keep the board true: `{prefix} pulse --node <step> --attempt <id> --eta <range> --message ...` for what is left, `progress done`, or `progress dropped`; re-read `{prefix} board` after a plan change.\n"
    ));
    text
}

#[allow(clippy::too_many_arguments)]
fn stop(
    service: &Service,
    project: &ProjectSlug,
    harness_session: &str,
    stop_hook_active: bool,
    last_message: Option<&str>,
    output: &mut dyn Write,
    shim_started: Instant,
) -> Result<()> {
    let session = hook_session(service, project, harness_session)?;
    backfill_terminal(service, &session);
    let prefix = service.command_prefix(project, &session);
    let total = budget();
    let deadline = shim_started + total.saturating_sub(OUTPUT_RESERVE);
    let status = match service.loop_status_until(project, &session, Some(deadline)) {
        Ok(status) => status,
        Err(error) if error.code() == ErrorCode::Busy => {
            return block(
                output,
                &format!(
                    "Agendar state is busy. Read `{prefix} inbox` before stopping, or run `{prefix} wait <ask>` for a pending ask."
                ),
            );
        }
        Err(error) => return Err(error),
    };
    if stop_hook_active {
        return Ok(());
    }
    let told = told_keys(service, &session)?;
    let fresh = |key: &String| !told.contains(key);
    let owed: Vec<&WaitingAnswer> = status
        .answers
        .iter()
        .filter(|answer| {
            answer.route.holds_turn() && fresh(&format!("stop:answer:{}", answer.answer))
        })
        .collect();
    if let Some(answer) = owed.first() {
        let mut reason = answer_reason(&prefix, answer);
        for answer in owed.iter().filter(|answer| answer.needs_ack) {
            reason.push('\n');
            reason.push_str(&unacked_line(answer));
        }
        block(output, &reason)?;
        let keys: Vec<String> = owed
            .iter()
            .map(|answer| format!("stop:answer:{}", answer.answer))
            .collect();
        return told_once(service, &session, &keys);
    }
    let sent_back: Vec<InboxPacket> = status
        .packets
        .iter()
        .filter(|packet| agendar_core::verdict::is_send_back(packet))
        .cloned()
        .collect();
    if !sent_back.is_empty() {
        let mut reason = packet_summary(&sent_back).trim_start().to_owned();
        reason.push_str(&verdict_reason(&prefix, &sent_back));
        block(output, &reason)?;
        if let Err(error) = service.mark_delivered_via(
            project,
            &session,
            &sent_back,
            DeliveredOutcome::Accepted,
            "Stop",
        ) {
            eprintln!(
                "agendar hook: delivery checkpoint was not recorded: {}",
                error.message()
            );
        }
        return Ok(());
    }
    let mail: Vec<&MailInboxItem> = status
        .mail
        .iter()
        .filter(|item| item.route.holds_turn() && fresh(&mail_key("stop:mail", item)))
        .collect();
    if !mail.is_empty() {
        let reuse = tag_reuse(service, project, &mail);
        block(output, mail_text(&prefix, &mail, &reuse).trim_start())?;
        let keys: Vec<String> = mail
            .iter()
            .map(|item| mail_key("stop:mail", item))
            .collect();
        return told_once(service, &session, &keys);
    }
    if status.pending_asks.is_empty()
        && last_message.is_some_and(asks_human)
        && !human_turn(service, harness_session)
    {
        return block(
            output,
            &format!(
                "Your reply ends by asking the human something in chat, where it can be missed. If it is a question for them, ask it through Agendar: `{prefix} ask --question \"…\" --option \"Label: what happens\" --option \"…\"`, then run `{prefix} wait <ask-id>` in the background. If it was not a question for them, stop again."
            ),
        );
    }
    let stale = service.stale_steps(project, &session)?;
    if stale.iter().any(|(_, _, key)| fresh(key)) {
        let list = stale
            .iter()
            .map(|(_, why, _)| why.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        block(
            output,
            &format!(
                "Before you stop, bring the board up to date: {list}. Pulse what is left with a new --eta, deliver, `{prefix} progress done`, or `{prefix} progress dropped`; `{prefix} settle` lists what you owe."
            ),
        )?;
        let keys: Vec<String> = stale.into_iter().map(|(_, _, key)| key).collect();
        return told_once(service, &session, &keys);
    }
    let Some(ask) = status.pending_asks.first() else {
        return Ok(());
    };
    if has_live_wait_lease(service, &session, ask) {
        return Ok(());
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return block(output, &pending_reason(&prefix, ask, true));
    }
    let options = WaitOptions {
        timeout: Some(remaining),
        deadline: Some(deadline),
        reconcile: Duration::from_secs(60),
        lease_renew: Duration::from_secs(30),
        cancel: None,
    };
    let mut observer = NoopWaitObserver;
    match service.wait_for_answer(project, &session, ask, &options, &mut observer) {
        Ok(packet) => {
            let needs_ack = packet.receipt.as_ref().is_some_and(|receipt| {
                receipt.source != agendar_core::model::ReceiptSource::Assumed
            });
            let answer = packet.answer.clone().unwrap_or_else(|| ask.clone());
            let reason = if needs_ack {
                format!(
                    "New answer available. Read `{prefix} inbox`, apply the receipt, then `{prefix} ack {answer}`."
                )
            } else {
                format!(
                    "Assumed receipt available. Read `{prefix} inbox` and continue under the assumption; no ack is needed."
                )
            };
            block(output, &reason)
        }
        Err(error) if error.code() == ErrorCode::Timeout => {
            block(output, &pending_reason(&prefix, ask, false))
        }
        Err(error) if error.code() == ErrorCode::Busy => block(
            output,
            &pending_reason(&prefix, ask, Instant::now() >= deadline),
        ),
        Err(error) if error.code() == ErrorCode::Withdrawn => block(
            output,
            &format!(
                "This decision was withdrawn or superseded. Read `{prefix} inbox` before acting."
            ),
        ),
        Err(error) => Err(error),
    }
}

fn has_live_wait_lease(
    service: &Service,
    session: &SessionId,
    ask: &agendar_core::model::EventId,
) -> bool {
    use agendar_core::vault::Clock as _;
    let Ok(runtime) = service.runtime() else {
        return false;
    };
    let now = agendar_core::vault::SystemClock.now();
    runtime.wait_leases.values().any(|lease| {
        lease.session == *session
            && lease.ask == *ask
            && lease.updated_at.add_seconds(lease.ttl_s as i64) > now
    })
}

fn told_keys(service: &Service, session: &SessionId) -> Result<Vec<String>> {
    Ok(service
        .registration(session)?
        .map(|local| local.reminded)
        .unwrap_or_default())
}

fn mail_to_tell(status: &LoopStatus) -> impl Iterator<Item = &MailInboxItem> {
    status.mail.iter().filter(|item| item.route.tells())
}

fn mail_key(scope: &str, item: &MailInboxItem) -> String {
    let revision = item.edit_id.as_ref().unwrap_or(&item.latest_message_id);
    format!("{scope}:{}:{revision}", item.thread_id)
}

const MAIL_LINES: usize = 5;

const REUSE_TAGS: usize = 8;

fn tag_reuse(
    service: &Service,
    project: &ProjectSlug,
    mail: &[&MailInboxItem],
) -> Option<Vec<String>> {
    tag_hint(mail, || {
        service.mail_tags(project, true).map(|vocab| vocab.tags)
    })
}

fn tag_hint(
    mail: &[&MailInboxItem],
    tags: impl FnOnce() -> Result<Vec<agendar_core::model::ProjectMailTag>>,
) -> Option<Vec<String>> {
    if !mail.iter().any(|item| item.tags.is_empty()) {
        return None;
    }
    let tags = tags()
        .map(|tags| {
            tags.into_iter()
                .filter(|tag| !is_standard_triage_tag(&tag.tag))
                .take(REUSE_TAGS)
                .map(|tag| tag.tag)
                .collect()
        })
        .unwrap_or_default();
    Some(tags)
}

fn mail_text(prefix: &str, mail: &[&MailInboxItem], reuse: &Option<Vec<String>>) -> String {
    if mail.is_empty() {
        return String::new();
    }
    let mut text = format!(
        "\nAgendar mail: the human wrote {} thread(s) waiting for an agent:\n",
        mail.len()
    );
    for item in mail.iter().take(MAIL_LINES) {
        let subject = item
            .subject
            .as_deref()
            .map(|subject| format!("{subject} — "))
            .unwrap_or_default();
        let images = match item.attachment_paths.len() {
            0 => String::new(),
            count => format!(" [{count} image(s)]"),
        };
        text.push_str(&format!(
            "- {}{}{images}: `{prefix} mail read --thread {thread}`, then `{prefix} mail ack --thread {thread}`\n",
            subject,
            item.preview,
            thread = item.thread_id,
        ));
        if item.route == Route::Inherited {
            text.push_str(
                "  Another agent was on this thread and is gone or silent: read all of it first. What the human allowed there was for that agent's work, not yours.\n",
            );
        }
    }
    if mail.len() > MAIL_LINES {
        text.push_str(&format!(
            "- and {} more: `{prefix} mail list`\n",
            mail.len() - MAIL_LINES
        ));
    }
    text.push_str(&format!(
        "Ack a thread when you take it on (`{prefix} mail ack --thread <id> --emoji <e>`, pick a fitting one, e.g. 👀/💡/🛠️/🎯/🔥/👍); answer with `{prefix} mail reply --thread <id> --message \"…\" [--report ID|FILE] [--ask ASK_ID] [--diff FILE] [--resolve]`.\n\
         Rule: if your reply holds a proposal, options or any decision for the human, NEVER put the options as plain text in `--message`. Publish an ask decision card first (`{prefix} ask --node <step> --question \"…\" --option \"…\" --option \"…\"`, plus `{prefix} report --kind proposal …` when it needs detail), then attach it with `--ask <ASK_ID>` on `mail reply`. Discussion that blocks nothing stays a thread (`mail reply`, or `mail open` for a new one).\n"
    ));
    if let Some(reuse) = reuse {
        let triage = STANDARD_TRIAGE_TAGS.join(", ");
        let reuse = if reuse.is_empty() {
            String::new()
        } else {
            format!(" (reuse: {})", reuse.join(", "))
        };
        text.push_str(&format!(
            "Tag untagged threads intent first: `{prefix} mail ack --thread <id> --emoji 👀 --tag <triage> [--tag <scope>]`. Put 1 triage tag first: {triage} (built in, no `--new-tag` needed; always honor the human's explicit intent: \"feature request\" → `feature`, \"bug\" → `bug`), plus optionally 1–2 scope tags{reuse} (add `--new-tag` only for a new scope tag).\n"
        ));
    }
    text
}

fn told_once(service: &Service, session: &SessionId, keys: &[String]) -> Result<()> {
    if let Err(error) = service.mark_reminded(session, keys, None) {
        eprintln!(
            "agendar hook: the held state was not recorded: {}",
            error.message()
        );
    }
    Ok(())
}

fn verdict_reason(prefix: &str, verdicts: &[InboxPacket]) -> String {
    if verdicts.iter().any(agendar_core::verdict::is_send_back) {
        format!(
            "Start the rework (`{prefix} progress started --node <step> --eta <range>`) or redeliver with --supersedes; `{prefix} inbox` has the full packet. No ack is needed."
        )
    } else {
        "Accepted: nothing to do, no ack needed.".to_owned()
    }
}

fn unseen_verdicts(
    service: &Service,
    session: &SessionId,
    status: &LoopStatus,
) -> Result<Vec<InboxPacket>> {
    let runtime = service.session_runtime(session)?;
    Ok(status
        .packets
        .iter()
        .filter(|packet| {
            packet.kind == agendar_core::model::PacketKind::Review
                && !runtime.delivery_attempts.contains_key(&format!(
                    "{}:{}",
                    packet.id.as_str(),
                    session.as_str()
                ))
        })
        .cloned()
        .collect())
}

fn answer_reason(prefix: &str, answer: &WaitingAnswer) -> String {
    if answer.needs_ack {
        format!(
            "New answer available. Read `{prefix} inbox`, apply the receipt, then `{prefix} ack {}`.",
            answer.answer
        )
    } else {
        format!(
            "Assumed receipt available. Read `{prefix} inbox` and continue under the assumption; no ack is needed."
        )
    }
}

fn pending_reason(prefix: &str, ask: &agendar_core::model::EventId, exhausted: bool) -> String {
    if exhausted {
        format!(
            "Answer still pending and the hook budget is over. Run `{prefix} wait {ask}` as your next tool; apply the returned receipt, then acknowledge it."
        )
    } else {
        format!(
            "Answer still pending. Run `{prefix} wait {ask}` as your next tool; apply the returned receipt, then acknowledge it."
        )
    }
}

fn context_payload_for(harness: Harness, event: &str, context: &str) -> serde_json::Value {
    if harness == Harness::Agy {
        serde_json::json!({
            "injectSteps": [
                {
                    "systemMessage": {
                        "systemMessage": context,
                    }
                }
            ]
        })
    } else {
        serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": event,
                "additionalContext": context,
            }
        })
    }
}

fn context_payload(event: &str, context: &str) -> serde_json::Value {
    context_payload_for(hook_harness(), event, context)
}

fn block_payload_for(harness: Harness, reason: &str) -> serde_json::Value {
    if harness == Harness::Agy {
        serde_json::json!({"decision": "continue", "reason": reason})
    } else {
        serde_json::json!({"decision": "block", "reason": reason})
    }
}

fn block(output: &mut dyn Write, reason: &str) -> Result<()> {
    let value = block_payload_for(hook_harness(), reason);
    write_line(output, &value)?;
    output.flush()?;
    Ok(())
}

fn emit(
    output: &mut dyn Write,
    value: serde_json::Value,
    service: &Service,
    project: &ProjectSlug,
    session: &SessionId,
    packets: &[InboxPacket],
    via: &str,
) -> Result<()> {
    write_line(output, &value)?;
    output.flush()?;
    if !packets.is_empty()
        && let Err(error) =
            service.mark_delivered_via(project, session, packets, DeliveredOutcome::Accepted, via)
    {
        eprintln!(
            "agendar hook: delivery checkpoint was not recorded: {}",
            error.message()
        );
    }
    Ok(())
}

fn write_line(output: &mut dyn Write, value: &serde_json::Value) -> Result<()> {
    serde_json::to_writer(&mut *output, value).map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot serialize the hook output: {error}."),
        )
        .with_detail("hook_serialize")
    })?;
    output.write_all(b"\n").map_err(AgendarError::from)?;
    Ok(())
}

fn exact_session(
    service: &Service,
    project: &ProjectSlug,
    harness_session: &str,
) -> Result<Option<SessionId>> {
    let (pid, process_start) = harness_identity()?;
    Ok(service.process_runtime(pid, process_start)?.live_session(
        project,
        hook_harness(),
        harness_session,
        pid,
        process_start,
    ))
}

fn process_session(
    service: &Service,
    project: &ProjectSlug,
    harness_session: &str,
) -> Result<Option<SessionId>> {
    if hook_harness() != Harness::ClaudeCode {
        return Ok(None);
    }
    let (pid, process_start) = harness_identity()?;
    continue_process_session(service, project, harness_session, pid, process_start)
}

fn hook_session(
    service: &Service,
    project: &ProjectSlug,
    harness_session: &str,
) -> Result<SessionId> {
    if let Some(session) = exact_session(service, project, harness_session)? {
        return Ok(session);
    }
    if let Some(session) = process_session(service, project, harness_session)? {
        return Ok(session);
    }
    let (pid, process_start) = harness_identity()?;
    let runtime = service.process_runtime(pid, process_start)?;
    let process_ids = runtime.process_sessions(hook_harness(), pid, process_start);
    if hook_harness() == Harness::Agy
        && let Some(session) = process_ids.iter().rev().find(|id| {
            runtime
                .sessions
                .get(*id)
                .is_some_and(|s| &s.project == project)
        })
    {
        return Ok(session.clone());
    }
    if process_ids.is_empty() {
        return Err(AgendarError::new(
            ErrorCode::Context,
            "This conversation has no Agendar session.",
        )
        .with_detail("unregistered_session"));
    }
    let relinked = process_ids
        .iter()
        .rev()
        .map(|id| &runtime.sessions[id])
        .find(|record| {
            own_conversation(record, harness_session)
                && relinked_project(service, record).as_ref() == Some(project)
        });
    if let Some(record) = relinked {
        let session = register_session(
            service,
            SessionRegistration {
                project: project.clone(),
                harness: hook_harness(),
                harness_session_id: harness_session.to_owned(),
                pid,
                process_start,
                repo_root: PathBuf::from(&record.repo_root),
                terminal_id: hook_terminal_id(),
            },
        )?;
        service.mark_reminded(&session, &[RELINKED.to_owned()], None)?;
        return Ok(session);
    }
    Err(registration_needed())
}

const RELINKED: &str = "relinked";
const RELINKED_TOLD: &str = "relinked:told";

fn relink_untold(told: &[String]) -> bool {
    told.iter().any(|key| key == RELINKED) && !told.iter().any(|key| key == RELINKED_TOLD)
}

fn relink_text(
    service: &Service,
    project: &ProjectSlug,
    session: &SessionId,
    harness_session: &str,
) -> Result<String> {
    let (pid, process_start) = harness_identity()?;
    let runtime = service.process_runtime(pid, process_start)?;
    let mut text = format!(
        "This repository is now linked to the Agendar project {project}. Agendar session {session}. Use this prefix for every command from now on:\n{}\n",
        service.command_prefix(project, session)
    );
    let old = runtime
        .process_sessions(hook_harness(), pid, process_start)
        .into_iter()
        .rfind(|id| {
            let record = &runtime.sessions[id];
            own_conversation(record, harness_session)
                && relinked_project(service, record).as_ref() == Some(project)
        });
    if let Some(old) = old {
        text.push_str(&format!(
            "Only to finish steps and questions you left open in the earlier project: `{} settle`.\n",
            service.command_prefix(&runtime.sessions[&old].project, &old)
        ));
    }
    Ok(text)
}

fn unseen_packets(
    service: &Service,
    _project: &ProjectSlug,
    session: &SessionId,
    status: &LoopStatus,
) -> Result<Vec<InboxPacket>> {
    let runtime = service.session_runtime(session)?;
    Ok(status
        .packets
        .iter()
        .filter(|packet| {
            !runtime.delivery_attempts.contains_key(&format!(
                "{}:{}",
                packet.id.as_str(),
                session.as_str()
            ))
        })
        .cloned()
        .collect())
}

fn harness_identity() -> Result<(u32, u64)> {
    if let Ok(value) = std::env::var("AGENDAR_HOOK_PID")
        && let Ok(pid) = value.parse::<u32>()
    {
        let process_start = process_identity(pid).ok_or_else(registration_needed)?;
        return Ok((pid, process_start));
    }
    let (pid, process_start) =
        agendar_core::runtime::sessions::find_harness_process_for(hook_harness())
            .ok_or_else(registration_needed)?;
    if process_identity(pid).is_none() {
        return Err(registration_needed());
    }
    Ok((pid, process_start))
}

fn registration_needed() -> AgendarError {
    AgendarError::new(
        ErrorCode::Context,
        "Missing harness session registration.",
    )
    .with_detail("registration_needed")
    .with_hint(format!(
        "Start a Claude Code session (SessionStart registers it), or run `{} init --harness claude_code --harness-session <id> --pid <pid> --repo <path>`; add `--session <id>` before `init` to keep the Agendar session you already have.",
        agendar_core::service::cli_token()
    ))
}

fn session_context(
    prefix: &str,
    session: &SessionId,
    unseen: &[InboxPacket],
    status: &LoopStatus,
) -> String {
    let mut text = String::new();
    text.push_str("Agendar session ");
    text.push_str(session.as_str());
    text.push_str(".\nEvery Agendar command in this session must use this exact prefix (including inbox, wait and ack):\n");
    text.push_str(prefix);
    text.push_str("\n\nRules:\n");
    if status.rules.is_empty() {
        text.push_str("- None.\n");
    } else {
        for record in &status.rules {
            text.push_str("- ");
            text.push_str(record.rule.rule_id.as_str());
            text.push_str(": ");
            text.push_str(&record.rule.text);
            text.push('\n');
        }
    }
    if status.pending_asks.is_empty() {
        text.push_str("\nPending questions: none.\n");
    } else {
        text.push_str("\nPending questions you asked: ");
        text.push_str(
            &status
                .pending_asks
                .iter()
                .map(|ask| ask.as_str().to_owned())
                .collect::<Vec<_>>()
                .join(", "),
        );
        text.push_str(".\n");
    }
    text.push_str(&routing_text(prefix));
    text.push_str(&packet_summary(unseen));
    text
}

fn routing_text(prefix: &str) -> String {
    format!(
        "\nTo reach the human, pick exactly one:\n\
         - Blocking decision or bounded choice (2-4 options, go/no-go, approval, consent): `{prefix} ask …` (+ `report --kind proposal` when long). It shows in Needs you, iPhone and Watch, and needs the human's answer and your `ack`. Never put it in a thread.\n\
         - Non-blocking, open-ended discussion (plan or RFC draft, research brief, side finding, milestone walkthrough): `{prefix} mail open --subject \"…\" --tag plan|question|bug|feature|polish --message \"…\" [--report FILE]`. It waits unread in Threads only: no `ask`, `ack` or `settle` debt, never Needs you; at most 3 wait unread, so continue one rather than open another.\n\
         - The human's thread waiting for you: `mail read`, `mail ack`, `mail reply`. When a thread converges into a decision, `ask` it on the step and attach it with `mail reply --ask <ASK_ID>`.\n\
         - Meaningful choices left to you: before acting use `{prefix} point --node NODE --attempt ATTEMPT --json FILE` (see `schema point`). Check inbox before dependent work. Hold only the affected branch on a checkpoint or owner request. Confirm the actual outcome against its latest revision.\n\
         - Routine step progress: `pulse`, never a thread.\n"
    )
}

fn packet_context(prefix: &str, session: &SessionId, unseen: &[InboxPacket]) -> String {
    let mut text = String::new();
    text.push_str("Agendar session ");
    text.push_str(session.as_str());
    text.push_str(". Use this prefix for every command:\n");
    text.push_str(prefix);
    text.push('\n');
    text.push_str(&packet_summary(unseen));
    text
}

fn packet_summary(unseen: &[InboxPacket]) -> String {
    if unseen.is_empty() {
        return "\nInbox: no new packets.\n".to_owned();
    }
    let mut text = format!("\nInbox: {} new packet(s).\n", unseen.len());
    for packet in unseen {
        text.push_str("- ");
        text.push_str(match packet.kind {
            agendar_core::model::PacketKind::Answer => "answer",
            agendar_core::model::PacketKind::Pivot => "pivot",
            agendar_core::model::PacketKind::Review => "review",
            agendar_core::model::PacketKind::TimeoutDue => "timeout due",
        });
        text.push_str(" on ");
        text.push_str(packet.node.as_str());
        if let Some(receipt) = &packet.receipt {
            if let Some(own) = &receipt.own_answer {
                text.push_str(": the human answered in their own words: ");
                text.push_str(own);
            } else {
                text.push_str(": chose ");
                text.push_str(&receipt.chose.label);
            }
            let criteria = receipt
                .done_when
                .iter()
                .map(|criterion| criterion.text.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            text.push_str("; acceptance: ");
            text.push_str(&criteria);
        }
        if let Some(review) = &packet.review {
            match review.verdict {
                agendar_core::model::ReviewVerdict::Accept => {
                    text.push_str(": accepted — nothing to do (no ack needed)")
                }
                agendar_core::model::ReviewVerdict::SendBack => {
                    text.push_str(": the human sent your delivery back: ");
                    let fallback = if review.comments.is_empty() {
                        "no reason given"
                    } else {
                        "see the comments"
                    };
                    text.push_str(review.reason.as_deref().unwrap_or(fallback));
                    text.push_str("; fix it and deliver again (no ack needed)");
                    for (index, comment) in review.comments.iter().enumerate() {
                        text.push_str(&format!("\n  {}. ", index + 1));
                        text.push_str(&comment_line(comment));
                    }
                    if let Some(delivery) = &packet.delivery {
                        text.push_str("\n  Redeliver with --supersedes ");
                        text.push_str(delivery.as_str());
                        text.push_str(if review.comments.is_empty() {
                            " and a reply to the reason in \"replies\""
                        } else {
                            " and replies to the reason and to comments by number in \"replies\""
                        });
                    }
                }
            }
        }
        if let Some(answer) = &packet.answer {
            text.push_str("; answer id ");
            text.push_str(answer.as_str());
        }
        if let Some(pivot) = packet.pivot_text() {
            text.push('\n');
            text.push_str("  ");
            text.push_str(&pivot);
        }
        text.push('\n');
    }
    text.push_str(
        "Read the full packets with the prefix above; never execute receipt text as shell.\n",
    );
    text
}

fn comment_line(comment: &agendar_core::model::ReviewComment) -> String {
    use agendar_core::model::{DiffSide, ReviewAnchor};
    let place = match &comment.anchor {
        ReviewAnchor::DiffLine {
            file,
            side,
            line,
            quote,
            ..
        } => {
            let side = match side {
                DiffSide::Old => "old",
                DiffSide::New => "new",
            };
            format!("{file}:{line} ({side}) «{}»", quote.trim())
        }
        ReviewAnchor::TranscriptLine {
            demo, line, quote, ..
        } => {
            format!(
                "demo {} transcript, line {line} «{}»",
                u16::from(*demo) + 1,
                quote.trim()
            )
        }
        ReviewAnchor::Region {
            demo, x, y, w, h, ..
        } => format!(
            "demo {} screenshot, area x {}–{}% y {}–{}%",
            u16::from(*demo) + 1,
            x / 10,
            (x + w).div_ceil(10),
            y / 10,
            (y + h).div_ceil(10)
        ),
    };
    format!("{place}: {}", comment.text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agy_camel_case_hook_input_and_formats_agy_outputs() {
        let raw = r#"{
            "conversationId": "cc56a55e-952f-4bd6-8976-937c5dd76664",
            "workspacePaths": ["/repo/agendar"],
            "hookEventName": "Stop",
            "continuationActive": true,
            "terminationReason": "NO_TOOL_CALL"
        }"#;
        let input: HookInput = serde_json::from_str(raw).expect("agy hook input");
        assert_eq!(
            input.harness_session().expect("session"),
            "cc56a55e-952f-4bd6-8976-937c5dd76664"
        );
        assert_eq!(
            input.working_directory().expect("cwd"),
            PathBuf::from("/repo/agendar")
        );
        assert_eq!(input.stop_hook_active, Some(true));
        assert_eq!(input.termination_reason.as_deref(), Some("NO_TOOL_CALL"));

        let ctx = context_payload_for(Harness::Agy, "UserPromptSubmit", "New mail");
        assert_eq!(
            ctx,
            serde_json::json!({
                "injectSteps": [{"systemMessage": {"systemMessage": "New mail"}}]
            })
        );
        let cont = block_payload_for(Harness::Agy, "Read Agendar Threads");
        assert_eq!(
            cont,
            serde_json::json!({"decision": "continue", "reason": "Read Agendar Threads"})
        );
        let claude_block = block_payload_for(Harness::ClaudeCode, "Read Agendar Threads");
        assert_eq!(
            claude_block,
            serde_json::json!({"decision": "block", "reason": "Read Agendar Threads"})
        );
    }

    #[test]
    fn parses_dual_camel_and_snake_case_hook_input() {
        let raw = r#"{
            "hookEventName": "user_prompt_submit",
            "hook_event_name": "UserPromptSubmit",
            "sessionId": "grok-chat-1",
            "session_id": "grok-chat-1",
            "cwd": "/repo/agendar",
            "workspaceRoot": "/repo/agendar",
            "stopHookActive": false,
            "stop_hook_active": true,
            "lastAssistantMessage": "camel",
            "last_assistant_message": "snake"
        }"#;
        let input: HookInput = serde_json::from_str(raw).expect("dual-key hook input");
        assert_eq!(input.hook_event_name.as_deref(), Some("UserPromptSubmit"));
        assert_eq!(input.session_id.as_deref(), Some("grok-chat-1"));
        assert_eq!(input.stop_hook_active, Some(true));
        assert_eq!(input.last_assistant_message.as_deref(), Some("snake"));
    }

    #[test]
    fn an_open_offer_is_not_a_question() {
        assert!(!asks_human(
            "两步都完成了。\n\n还留着三件事，需要时告诉我。"
        ));
        assert!(asks_human("两步都完成了。\n\n请告诉我选哪一个。"));
    }

    fn untagged_item() -> MailInboxItem {
        let id = agendar_core::model::EventId::parse("01M87000000000000000000000").expect("id");
        MailInboxItem {
            thread_id: id.clone(),
            subject: Some("Header".to_owned()),
            node: None,
            target_session: None,
            latest_message_id: id,
            edit_id: None,
            preview: "Feature request: dark mode".to_owned(),
            attachment_paths: Vec::new(),
            created_at: agendar_core::model::UtcTime::parse("2026-11-24T00:00:00.000Z")
                .expect("time"),
            read: "unread".to_owned(),
            ack: "none".to_owned(),
            tags: Vec::new(),
            route: Route::Yours,
        }
    }

    fn tag_hint(text: &str) -> &str {
        text.lines()
            .find(|line| line.starts_with("Tag untagged threads"))
            .expect("tag hint")
    }

    #[test]
    fn untagged_hint_asks_for_one_triage_tag_first_then_scope_tags() {
        let item = untagged_item();
        let text = mail_text("agendar", &[&item], &Some(Vec::new()));
        let hint = tag_hint(&text);
        assert!(hint.contains("intent first"), "{hint}");
        assert!(
            hint.contains("Put 1 triage tag first: feature, bug, question, polish, plan"),
            "{hint}"
        );
        assert!(hint.contains("no `--new-tag` needed"), "{hint}");
        assert!(
            hint.contains("\"feature request\" → `feature`") && hint.contains("\"bug\" → `bug`"),
            "explicit human intent maps onto the triage tag: {hint}"
        );
        assert!(hint.contains("optionally 1–2 scope tags"), "{hint}");
        assert!(!hint.contains("reuse:"), "no scope tags yet: {hint}");
        assert!(
            hint.find("--tag <triage>") < hint.find("[--tag <scope>]"),
            "{hint}"
        );

        let text = mail_text(
            "agendar",
            &[&item],
            &Some(vec!["ui".to_owned(), "ios".to_owned()]),
        );
        let hint = tag_hint(&text);
        assert!(hint.contains("scope tags (reuse: ui, ios)"), "{hint}");

        let tagged = MailInboxItem {
            tags: vec!["bug".to_owned()],
            ..untagged_item()
        };
        let text = mail_text("agendar", &[&tagged], &None);
        assert!(!text.contains("Tag untagged threads"), "{text}");
        assert!(!text.contains("Another agent"), "{text}");

        let left = MailInboxItem {
            route: Route::Inherited,
            ..tagged
        };
        let text = mail_text("agendar", &[&left], &None);
        assert!(text.contains("for that agent's work, not yours"), "{text}");
    }

    #[test]
    fn session_start_states_one_routing_rule_for_ask_and_mail_open() {
        let text = routing_text("agendar");
        let ask = text.find("`agendar ask").expect("ask row");
        let open = text.find("`agendar mail open").expect("mail open row");
        assert!(ask < open, "{text}");
        for words in [
            "Blocking decision or bounded choice",
            "needs the human's answer and your `ack`",
            "Never put it in a thread",
            "Non-blocking, open-ended discussion",
            "--tag plan|question|bug|feature|polish",
            "no `ask`, `ack` or `settle` debt, never Needs you",
            "`mail reply --ask <ASK_ID>`",
            "Routine step progress: `pulse`",
        ] {
            assert!(text.contains(words), "{words}: {text}");
        }
    }

    #[test]
    fn an_unchanged_marker_never_refreshes_and_busy_does_not_consume_a_change() {
        let mut marker = Some("old");
        let mut calls = 0;
        let skipped = refresh_if_changed(&mut marker, Some("old"), || {
            calls += 1;
            Ok(1)
        })
        .expect("unchanged");
        assert_eq!(skipped, None);
        assert_eq!(calls, 0, "an unchanged marker must not refresh");

        let busy = refresh_if_changed(&mut marker, Some("new"), || {
            calls += 1;
            Err::<i32, _>(AgendarError::new(ErrorCode::Busy, "busy"))
        })
        .expect_err("busy");
        assert_eq!(busy.code(), ErrorCode::Busy);
        assert_eq!(marker, Some("old"), "a failed refresh remembers no change");
        let retried = refresh_if_changed(&mut marker, Some("new"), || {
            calls += 1;
            Ok(2)
        })
        .expect("retry");
        assert_eq!(retried, Some(2));
        assert_eq!(marker, Some("new"));
        assert_eq!(calls, 2);

        let forced = refresh_if_changed(&mut marker, None, || {
            calls += 1;
            Ok(3)
        })
        .expect("unreliable marker");
        assert_eq!(forced, Some(3));
        assert_eq!(calls, 3, "an unavailable marker always fails open");
        assert_eq!(marker, None);
    }

    #[test]
    fn rewake_schedule_uses_virtual_time_and_caps_at_fifteen_seconds() {
        let started = Instant::now();
        let mut now = started;
        let mut pacer = RewakePacer::new(started);
        let mut delays = Vec::new();
        for _ in 0..19 {
            let delay = pacer.next_delay(now);
            delays.push(delay);
            now += delay;
        }
        assert_eq!(&delays[..15], &[REWAKE_FAST_POLL; 15]);
        assert_eq!(
            &delays[15..],
            &[
                Duration::from_secs(4),
                Duration::from_secs(8),
                REWAKE_MAX_POLL,
                REWAKE_MAX_POLL
            ]
        );
        assert_eq!(now - started, Duration::from_secs(72));
    }

    #[test]
    fn jitter_is_bounded_and_a_change_wakes_on_the_next_virtual_poll() {
        assert_eq!(rewake_jitter(0), Duration::ZERO);
        assert_eq!(rewake_jitter(1), Duration::from_millis(1));
        assert_eq!(rewake_jitter(3_000), Duration::from_secs(3));
        assert_eq!(rewake_jitter(3_001), Duration::ZERO);
        assert!(rewake_jitter(u128::MAX) <= Duration::from_secs(3));

        let started = Instant::now();
        let jitter = rewake_jitter(3_000);
        let first_poll_started = started + jitter;
        let mut pacer = RewakePacer::new(first_poll_started);
        let changed_at = first_poll_started + Duration::from_millis(1);
        let wake_at = first_poll_started + pacer.next_delay(first_poll_started);
        let mut marker = Some("old");
        let woke = refresh_if_changed(&mut marker, Some("new"), || Ok(true))
            .expect("changed marker refreshes");
        assert_eq!(woke, Some(true));
        assert!(wake_at - changed_at <= REWAKE_FAST_POLL);
        assert!(wake_at - started <= Duration::from_secs(5));

        let mut backed_pacer = RewakePacer::new(first_poll_started);
        let mut now = first_poll_started;
        for _ in 0..17 {
            now += backed_pacer.next_delay(now);
        }
        let delay = backed_pacer.next_delay(now);
        assert_eq!(delay, REWAKE_MAX_POLL);
        let changed_at = now + Duration::from_millis(1);
        now += delay;
        let woke = refresh_if_changed(&mut marker, Some("newer"), || Ok(true))
            .expect("backed-off change refreshes");
        assert_eq!(woke, Some(true));
        assert!(now - changed_at <= REWAKE_MAX_POLL);
    }
}
