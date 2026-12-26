use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use agendar_core::board::BoardView;
use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{
    BlobExt, CriterionId, DecisionCard, DeliveredOutcome, EventId, Harness, NodePath, PlanFeature,
    ProjectDeclared, SessionId, Sha256, UtcTime, WorkStatus,
};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::steward_tick;
use agendar_core::runtime::{SessionRegistration, register_session};
use agendar_core::service::{Freshness, Service, WaitOptions, WaitTarget};
use agendar_core::vault::Clock;
use agendar_core::vault::SystemClock;

use crate::args::{
    BlobCommand, Cli, Command, Context, FeatureCommand, HarnessArg, HookCommand, IndexCommand,
    ObservedStateArg, ProgressCommand, ProjectCommand, SkillCommand, StateCommand, VerifiedInput,
    parse_duration, parse_eta, resolve,
};
use crate::delivery::{self, BlobInput, DeliveryInput, parse_blob_ext};
use crate::hooks::HookInput;
use crate::output;

pub const MAX_JSON_INPUT_BYTES: usize = 65_536;

const CLI_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

pub fn dispatch(cli: Cli) -> i32 {
    if !matches!(cli.command, Command::Hook { .. }) {
        agendar_core::runtime::set_lock_wait(CLI_LOCK_WAIT);
    }
    agendar_core::service::set_cli_context(
        cli.vault.as_deref(),
        cli.data_dir.as_deref(),
        cli.project.as_deref(),
    );
    if let Command::Mcp { harness } = &cli.command {
        return crate::mcp::run((*harness).into(), mcp_globals(&cli));
    }
    if let Command::InstallMcp { harness, yes } = &cli.command {
        return run_install_mcp((*harness).into(), *yes);
    }
    match &cli.command {
        Command::Bind {
            all: true,
            yes,
            replace,
            ..
        } => return run_bind_all(!*yes, *replace, cli.verbose),
        Command::Bind { harness, yes, .. } => {
            return if *yes {
                run_bind(harness.map(Into::into), true)
            } else {
                run_bind_plan(harness.map(Into::into))
            };
        }
        Command::Unbind { harness } => return run_bind(Some((*harness).into()), false),
        Command::Bindings => return run_bindings(),
        _ => {}
    }
    if let Command::InstallHooks {
        harness,
        yes,
        settings,
        dry_run,
    } = &cli.command
    {
        return run_install_hooks(*harness, *yes, settings.clone(), *dry_run);
    }
    if let Command::Hook {
        action: HookCommand::Osc7501(args),
        ..
    } = &cli.command
    {
        return crate::osc7501::run_osc7501(&cli, args);
    }
    if let Command::Hook { harness, action } = &cli.command
        && crate::hooks::is_dispatcher_role()
    {
        return run_dispatcher_hook(*harness, action);
    }
    if let Command::Hook { harness, .. } = &cli.command
        && crate::hooks::is_foreign_host_env_for((*harness).into())
    {
        return 0;
    }
    if let Command::Hook {
        harness,
        action: action @ HookCommand::Observe { .. },
    } = &cli.command
    {
        return run_observe(&cli, *harness, action);
    }
    if let Command::Skill { action } = &cli.command {
        return run_skill(&cli, action);
    }
    if let Command::Peer { action } = &cli.command {
        return crate::peer::run_peer(&cli, action);
    }
    if let Command::Schema { kind } = &cli.command {
        return match agendar_core::model::schema::schema(kind.as_deref()) {
            Some(value) => output::success("schema", value, None),
            None => 2,
        };
    }
    if let Command::Wake {
        action: crate::args::WakeCommand::InitSample { yes },
    } = &cli.command
    {
        return crate::wake::run_init_sample(&cli, *yes);
    }
    if let Command::Update { .. } = &cli.command {
        return run_update(&cli);
    }
    if let Command::Project {
        action: ProjectCommand::Link { repo },
    } = &cli.command
    {
        return run_project_link(&cli, repo);
    }
    let mut context = match resolve(&cli) {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    if !cli.command.is_read() {
        context.cached = false;
    }
    match cli.command {
        Command::Init {
            harness,
            harness_session,
            pid,
            repo,
            parent,
            model,
            effort,
        } => match crate::link::link_input(parent, model, effort) {
            Ok(link) => run_init(&context, harness, harness_session, pid, repo, link),
            Err(error) => output::error(&error),
        },
        Command::Project { action } => match action {
            ProjectCommand::Declare { json, fields } => {
                run_project_declare(&context, json.as_deref(), &fields)
            }
            ProjectCommand::Link { .. } => 2,
        },
        Command::Feature { action } => match action {
            FeatureCommand::Declare { node, json, fields } => {
                run_feature_declare(&context, &node, json.as_deref(), &fields)
            }
        },
        Command::Progress { action } => run_progress(&context, action),
        Command::Resource { json, xml } => {
            let run = || -> Result<i32> {
                let service = open(&context)?;
                let project = context.require_project()?;
                let session = context.require_session()?;
                let change = if xml {
                    Some(crate::resource::xml(&read_stdin_bounded(
                        MAX_JSON_INPUT_BYTES,
                    )?)?)
                } else {
                    json.as_deref()
                        .map(|path| typed(read_json_input(path)?))
                        .transpose()?
                };
                let data = if let Some(change) = change {
                    service.report_resource(
                        &project,
                        &session,
                        change,
                        context.request_id.as_deref(),
                    )?
                } else {
                    json!({"resources":service.resources(&project,&session,context.cached)?})
                };
                Ok(finish(&service, "resource", data, context.cached))
            };
            run().unwrap_or_else(|error| output::error(&error))
        }
        Command::Point {
            node,
            attempt,
            json,
        } => {
            let run = || -> Result<i32> {
                let service = open(&context)?;
                let data = service.report_point(
                    &context.require_project()?,
                    &context.require_session()?,
                    &NodePath::parse(&node)?,
                    &EventId::parse(&attempt)?,
                    typed(read_json_input(&json)?)?,
                    context.request_id.as_deref(),
                )?;
                Ok(finish(&service, "point", data, false))
            };
            run().unwrap_or_else(|error| output::error(&error))
        }
        Command::Pulse {
            node,
            attempt,
            message,
            boundary,
            eta,
            evidence_checks,
            evidence_refs,
            evidence_snippets,
            evidence_images,
            evidence_json,
        } => {
            let json = match evidence_json.as_deref().map(read_json_input).transpose() {
                Ok(json) => json,
                Err(error) => return output::error(&error),
            };
            let evidence = crate::evidence::EvidenceFlags {
                checks: evidence_checks,
                refs: evidence_refs,
                snippets: evidence_snippets,
                images: evidence_images,
                json,
            };
            run_pulse(&context, node, attempt, message, boundary, eta, evidence)
        }
        Command::Ask {
            node,
            json,
            question,
            options,
            recommend,
            why,
            takeover,
            media,
            mode,
        } => {
            let quick = QuickAsk {
                question,
                options,
                recommend,
                why,
                takeover,
            };
            run_ask(
                &context,
                node.as_deref(),
                json.as_deref(),
                quick,
                &media,
                mode.into(),
            )
        }
        Command::Inbox { node } => run_inbox(&context, node),
        Command::Wait {
            ask_id,
            delivery,
            timeout,
        } => run_wait(&context, ask_id.as_deref(), delivery.as_deref(), timeout),
        Command::Ack {
            answer_id,
            restarted,
        } => run_ack(&context, &answer_id, restarted),
        Command::Withdraw { ask_id, reason } => run_withdraw(&context, &ask_id, reason),
        Command::Mail { action } => crate::mail::run(&context, *action),
        Command::Wake { action } => crate::wake::run(&context, action),
        Command::Report {
            title,
            summary,
            file,
            node,
            kind,
            domain,
            assets,
        } => run_report(
            &context,
            title,
            summary,
            &file,
            node.as_deref(),
            kind.map(Into::into),
            domain.map(Into::into),
            &assets,
        ),
        Command::Blob { action } => match action {
            BlobCommand::Put { file, ext } => run_blob_put(&context, &file, &ext),
        },
        Command::Deliver {
            node,
            attempt,
            receipt,
            json,
            supersedes,
        } => run_deliver(
            &context,
            &node,
            &attempt,
            receipt.as_deref(),
            &json,
            supersedes.as_deref(),
        ),
        Command::Rules => run_rules(&context),
        Command::Board {
            milestone,
            all,
            out,
        } => {
            let view = match (milestone, all) {
                (Some(name), _) => BoardView::Milestone(Some(name).filter(|name| !name.is_empty())),
                (None, true) => BoardView::All,
                (None, false) => BoardView::Open,
            };
            run_board(&context, &view, out.as_deref())
        }
        Command::Settle => run_settle(&context),
        Command::Status => run_status(&context),
        Command::Prune => run_prune(&context),
        Command::Index { action } => match action {
            IndexCommand::Rebuild => run_rebuild(&context),
        },
        Command::State { action } => match action {
            StateCommand::Export { as_of } => run_state_export(&context, &as_of),
        },
        Command::Usage { action } => crate::usage::run(&context, action),
        Command::Steward { once } => run_steward(&context, once),
        Command::Hook { harness, action } => {
            crate::hooks::set_harness(harness.into());
            run_hook(&context, action)
        }
        Command::InstallHooks { .. }
        | Command::Skill { .. }
        | Command::Schema { .. }
        | Command::Mcp { .. }
        | Command::InstallMcp { .. }
        | Command::Bind { .. }
        | Command::Unbind { .. }
        | Command::Bindings
        | Command::Update { .. }
        | Command::Peer { .. } => 2,
    }
}

fn mcp_globals(cli: &Cli) -> Vec<String> {
    let absolute = |path: &std::path::Path| {
        std::path::absolute(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .into_owned()
    };
    let mut globals = Vec::new();
    if let Some(vault) = &cli.vault {
        globals.extend(["--vault".to_owned(), absolute(vault)]);
    }
    if let Some(data_dir) = &cli.data_dir {
        globals.extend(["--data-dir".to_owned(), absolute(data_dir)]);
    }
    if let Some(project) = &cli.project {
        globals.extend(["--project".to_owned(), project.clone()]);
    }
    globals
}

pub(crate) fn open(context: &Context) -> Result<Service> {
    Service::open(&context.vault, &context.data_dir)
}

fn run_project_link(cli: &Cli, repo: &std::path::Path) -> i32 {
    let data_root = match crate::args::resolve_data_root(cli) {
        Ok(root) => root,
        Err(error) => return output::error(&error),
    };
    let local = match agendar_core::runtime::LocalPaths::new(&data_root) {
        Ok(local) => local,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = validate_link_paths(cli, &local) {
        return output::error(&error);
    }
    let project = match &cli.project {
        Some(value) => agendar_core::model::ProjectSlug::parse(value),
        None => match std::env::var("AGENDAR_PROJECT") {
            Ok(value) if !value.trim().is_empty() => {
                agendar_core::model::ProjectSlug::parse(&value)
            }
            _ => Err(
                AgendarError::new(ErrorCode::Usage, "Invalid argument: --project.")
                    .with_field("/project")
                    .with_detail("project_required")
                    .with_hint(format!(
                        "Example: {} project link --repo . --project demo",
                        agendar_core::service::cli_token()
                    )),
            ),
        },
    };
    let project = match project {
        Ok(project) => project,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = agendar_core::runtime::ensure_dir(local.data_root()) {
        return output::error(&error);
    }
    match agendar_core::runtime::Config::map_repo(local.data_root(), repo, &project) {
        Ok(()) => {
            let canonical = repo
                .canonicalize()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|_| repo.to_string_lossy().into_owned());
            output::success(
                "project link",
                json!({"repo": canonical, "project": project}),
                None,
            )
        }
        Err(error) => output::error(&error),
    }
}

fn validate_link_paths(cli: &Cli, local: &agendar_core::runtime::LocalPaths) -> Result<()> {
    let data_root = local.data_root();
    let config = if data_root.exists() {
        agendar_core::runtime::Config::load_or_default(data_root)?
    } else {
        agendar_core::runtime::Config::default()
    };
    if let Some(vault) = crate::args::resolve_vault(cli, &config) {
        local.validate_against_vault_selection(&vault)?;
    }
    local.validate_not_a_vault()
}

pub(crate) fn read_json_input(value: &str) -> Result<Value> {
    let bytes = if value == "-" {
        read_stdin_bounded(MAX_JSON_INPUT_BYTES)?
    } else {
        fs::read(value).map_err(|error| {
            AgendarError::new(
                ErrorCode::Usage,
                format!("Invalid argument: --json. Cannot read the input file: {error}."),
            )
            .with_field("/json")
            .with_detail("json_input")
        })?
    };
    if bytes.len() > MAX_JSON_INPUT_BYTES {
        return Err(AgendarError::validation_at(
            "/json",
            "json_input_too_large",
            "The JSON input must be at most 64 KiB.",
        ));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        AgendarError::validation_at(
            "/json",
            "json_input_malformed",
            format!("The JSON input is not one valid object: {error}."),
        )
    })
}

fn read_stdin_bounded(limit: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    std::io::stdin()
        .lock()
        .take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut buffer)
        .map_err(AgendarError::from)?;
    Ok(buffer)
}

fn typed<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|error| {
        AgendarError::validation_at(
            "/json",
            "json_input_shape",
            format!("The JSON input has an unexpected shape: {error}."),
        )
    })
}

pub(crate) fn freshness(service: &Service, cached: bool) -> Option<Freshness> {
    service
        .refresh(SystemClock.now(), true)
        .ok()
        .and_then(|fresh| Service::freshness(&fresh, cached).ok())
}

pub(crate) fn finish(service: &Service, command: &str, data: Value, cached: bool) -> i32 {
    output::success(command, data, freshness(service, cached))
}

fn with_debt(
    service: &Service,
    project: &agendar_core::model::ProjectSlug,
    session: &agendar_core::model::SessionId,
    mut data: Value,
) -> Value {
    if let (Some(line), Some(object)) = (service.debt_line(project, session), data.as_object_mut())
    {
        object.insert("debt".into(), Value::from(line));
    }
    data
}

fn run_settle(context: &Context) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.settle(&project, &session, context.cached) {
        Ok((data, shown)) => {
            let code = finish(&service, "settle", data, context.cached);
            if code == 0
                && let Err(error) = service.mark_settle_shown(&project, &shown)
                && context.verbose
            {
                eprintln!(
                    "agendar settle: shown cursor was not recorded: {}",
                    error.message()
                );
            }
            code
        }
        Err(error) => output::error(&error),
    }
}

fn run_init(
    context: &Context,
    harness: Option<crate::args::HarnessArg>,
    harness_session: Option<String>,
    pid: Option<u32>,
    repo: Option<PathBuf>,
    link: crate::link::LinkInput,
) -> i32 {
    let plain = harness.is_none() && harness_session.is_none() && pid.is_none();
    let link_repo = repo.is_some();
    let (harness, harness_session, pid, repo) = if plain && context.project.is_some() {
        (
            Some(crate::args::HarnessArg::Generic),
            Some(
                context
                    .request_id
                    .clone()
                    .unwrap_or_else(|| format!("init-{}", ulid::Ulid::generate())),
            ),
            generic_owner_pid(),
            repo.or_else(|| std::env::current_dir().ok()),
        )
    } else {
        (harness, harness_session, pid, repo)
    };
    let harness_session = match (harness, harness_session) {
        (Some(crate::args::HarnessArg::Codex), None) => std::env::var("CODEX_THREAD_ID")
            .ok()
            .filter(|thread| !thread.trim().is_empty()),
        (Some(crate::args::HarnessArg::ClaudeCode), None) => Some(
            context
                .request_id
                .clone()
                .unwrap_or_else(|| ulid::Ulid::generate().to_string()),
        ),
        (_, explicit) => explicit,
    };
    let pid = match (harness, pid) {
        (Some(crate::args::HarnessArg::ClaudeCode), None) => {
            agendar_core::runtime::sessions::find_harness_process().map(|(pid, _)| pid)
        }
        (_, explicit) => explicit,
    };
    let registration_requested = harness.is_some() || harness_session.is_some() || pid.is_some();
    if registration_requested
        && harness == Some(crate::args::HarnessArg::ClaudeCode)
        && pid.is_none()
    {
        return output::error(
            &AgendarError::new(
                ErrorCode::Context,
                "Cannot find the running Claude Code process automatically.",
            )
            .with_detail("missing_harness_process")
            .with_hint(
                "Pass the running Claude Code process ID with --pid; do not use a shell wrapper.",
            ),
        );
    }
    if registration_requested
        && (harness.is_none() || harness_session.is_none() || pid.is_none() || repo.is_none())
    {
        let hint = if harness == Some(crate::args::HarnessArg::Codex) && harness_session.is_none() {
            "Pass --harness-session <thread-id>, or run inside a Codex session where CODEX_THREAD_ID is set; --pid and --repo are also required to register a session."
        } else {
            "Pass --harness, --harness-session, --pid and --repo together to register a session."
        };
        return output::error(
            &AgendarError::new(
                ErrorCode::Usage,
                "Invalid argument: --harness/--harness-session/--pid/--repo.",
            )
            .with_field("/harness")
            .with_detail("registration_flags")
            .with_hint(hint),
        );
    }
    let repo_project = match (&repo, &context.project, context.project_explicit) {
        (Some(_), Some(project), true) => Some(project.clone()),
        (Some(repo), fallback, _) => {
            let mapped = agendar_core::runtime::Config::load_or_default(&context.data_dir)
                .ok()
                .and_then(|config| config.project_for_cwd(repo));
            match mapped {
                Some(project) => Some(project),
                None => {
                    let inside = std::env::current_dir()
                        .ok()
                        .and_then(|cwd| {
                            let cwd = cwd.canonicalize().ok()?;
                            let repo = repo.canonicalize().ok()?;
                            Some(cwd.starts_with(&repo))
                        })
                        .unwrap_or(false);
                    if inside { fallback.clone() } else { None }
                }
            }
        }
        (None, project, _) => project.clone(),
    };
    if repo.is_some() && repo_project.is_none() {
        return output::error(
            &AgendarError::new(ErrorCode::Context, "Missing project for this repository.")
                .with_detail("repo_without_project")
                .with_hint(format!(
                    "Pass --project, or run `{} project link --repo <path> --project <slug>` first.",
                    agendar_core::service::cli_token()
                )),
        );
    }
    let (service, created) = match Service::init(&context.vault, &context.data_dir) {
        Ok(pair) => pair,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = service.select_config(repo_project.as_ref()) {
        return output::error(&error);
    }
    if link_repo
        && let Some(repo) = &repo
        && let Some(project) = &repo_project
        && let Err(error) = service.map_repo(repo, project)
    {
        return output::error(&error);
    }
    let mut session = None;
    let mut not_bound = None;
    if registration_requested {
        let project = match repo_project.clone() {
            Some(project) => project,
            None => {
                return output::error(&AgendarError::new(
                    ErrorCode::Context,
                    "Missing project for this session.",
                )
                .with_detail("missing_project")
                .with_hint(format!(
                    "Pass --project, or run `{} project link --repo <path> --project <slug>` first.",
                    agendar_core::service::cli_token()
                )))
            }
        };
        if let Err(error) = crate::link::check_flag_parent(&service, &project, &link) {
            return output::error(&error);
        }
        let harness = Harness::from(harness.expect("checked above"));
        let harness_session = harness_session.expect("checked above");
        let pid = pid.expect("checked above");
        let repo = repo.expect("checked above");
        let process_start = match process_identity(pid) {
            Some(start) => start,
            None => {
                return output::error(
                    &AgendarError::new(ErrorCode::Context, "The harness process was not found.")
                        .with_detail("missing_harness_process")
                        .with_hint("Use the running harness process id with --pid."),
                );
            }
        };
        let registration = SessionRegistration {
            project,
            harness,
            harness_session_id: harness_session,
            pid,
            process_start,
            repo_root: repo,
            terminal_id: crate::hooks::hook_terminal_id(),
        };
        if let Some(wanted) = &context.session {
            match agendar_core::runtime::steward::bind_session(&service, wanted, &registration) {
                Ok(Ok(())) => session = Some(wanted.clone()),
                Ok(Err(why)) => {
                    not_bound = Some(format!(
                        "Session {} was not kept: {why}. This is a new session.",
                        wanted.as_str()
                    ));
                }
                Err(error) => return output::error(&error),
            }
        }
        if session.is_none() {
            match register_session(&service, registration) {
                Ok(id) => session = Some(id),
                Err(error) => return output::error(&error),
            }
        }
    }
    let mut data = json!({
        "vault_id": service.vault().id(),
        "host": service.host(),
        "created": created,
    });
    if let Some(session) = session {
        if let Some(project) = repo_project.as_ref() {
            data["project"] = json!(project);
            data["context_prefix"] = json!(service.command_prefix(project, &session));
            data = with_debt(&service, project, &session, data);
        }
        if let Some(project) = repo_project.as_ref() {
            let (linked, notes) = crate::link::record(&service, project, &session, &link);
            if !linked.is_null() {
                data["linked"] = linked;
            }
            if !notes.is_empty() {
                data["link_notes"] = json!(notes);
            }
        }
        data["session"] = json!(session);
    }
    if let Some(note) = not_bound {
        data["session_note"] = json!(note);
    }
    if plain && context.project.is_none() {
        data["session_note"] = json!(format!(
            "No session was registered: no project is selected. Run `{} --project <slug> init` (or `project link --repo . --project <slug>` first) to get a session and its context_prefix.",
            agendar_core::service::cli_token()
        ));
    }
    output::success("init", data, None)
}

fn generic_owner_pid() -> Option<u32> {
    const HARNESSES: [Harness; 8] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Cursor,
        Harness::Gemini,
        Harness::OpenCode,
        Harness::Pi,
        Harness::Dsh,
        Harness::Agy,
    ];
    if let Some((pid, _)) = HARNESSES
        .iter()
        .find_map(|harness| agendar_core::runtime::sessions::find_harness_process_for(*harness))
    {
        return Some(pid);
    }
    let (parent, name) = agendar_core::runtime::sessions::process_parent(std::process::id())?;
    let stem = name.to_ascii_lowercase();
    let stem = stem.strip_suffix(".exe").unwrap_or(&stem).to_owned();
    let shell = matches!(
        stem.as_str(),
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "pwsh" | "powershell" | "cmd"
    );
    if shell
        && let Some((grandparent, _)) = agendar_core::runtime::sessions::process_parent(parent)
        && grandparent > 1
    {
        return Some(grandparent);
    }
    Some(parent)
}

fn run_project_declare(
    context: &Context,
    json: Option<&str>,
    fields: &crate::args::ProjectFields,
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let mut input = match project_declare_input(json, fields) {
        Ok(input) => input,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = service.require_session(&session, &project) {
        return output::error(&error);
    }
    if let Err(error) = delivery::resolve_project_icon(&service, &project, &mut input) {
        return output::error(&error);
    }
    let patch: ProjectDeclared = match typed(input) {
        Ok(patch) => patch,
        Err(error) => return output::error(&error),
    };
    match service.declare_project(&project, &session, patch, context.request_id.as_deref()) {
        Ok(data) => finish(&service, "project declare", data, context.cached),
        Err(error) => output::error(&error),
    }
}

fn project_declare_input(json: Option<&str>, fields: &crate::args::ProjectFields) -> Result<Value> {
    let flags = fields.to_patch();
    let mut input = match json {
        Some(json) => read_json_input(json)?,
        None if flags.is_empty() => {
            return Err(AgendarError::new(
                ErrorCode::Usage,
                "Give --json with a project patch, or at least one of --icon, --glyph, --title, --brief, --goal, --archived.",
            ));
        }
        None => Value::Object(serde_json::Map::new()),
    };
    let Some(object) = input.as_object_mut() else {
        return Err(AgendarError::validation_at(
            "/json",
            "json_input_shape",
            "The project patch must be one JSON object.",
        ));
    };
    object.extend(flags);
    Ok(input)
}

fn run_feature_declare(
    context: &Context,
    node: &str,
    json: Option<&str>,
    fields: &crate::args::FeatureFields,
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let node = match NodePath::parse(node) {
        Ok(node) => node,
        Err(error) => return output::error(&error),
    };
    let flags = match fields.to_patch() {
        Ok(flags) => flags,
        Err(error) => return output::error(&error),
    };
    let input = match (json, flags.is_empty()) {
        (None, true) => {
            return output::error(&AgendarError::validation_at(
                "/body",
                "empty_patch",
                "Pass --json <file|-> or at least one field flag (--title, --watch, --watch-for, --heartbeat, --milestone, --slice, --demo-kind).",
            ));
        }
        (None, false) => Value::Object(flags),
        (Some(source), _) => match read_json_input(source) {
            Ok(Value::Object(mut map)) => {
                map.extend(flags);
                Value::Object(map)
            }
            Ok(other) => other,
            Err(error) => return output::error(&error),
        },
    };
    let patch: PlanFeature = match typed(input) {
        Ok(patch) => patch,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.declare_feature(
        &project,
        &session,
        node,
        patch,
        context.request_id.as_deref(),
    ) {
        Ok(data) => finish(&service, "feature declare", data, context.cached),
        Err(error) => output::error(&error),
    }
}

fn run_progress(context: &Context, action: ProgressCommand) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let boundary = !matches!(action, ProgressCommand::Started { .. });
    let result = match action {
        ProgressCommand::Started {
            node,
            eta,
            note,
            applies,
        } => {
            let node = NodePath::parse(&node);
            let eta = eta.as_deref().map(parse_eta).transpose();
            let applies: Result<Vec<EventId>> =
                applies.iter().map(|id| EventId::parse(id)).collect();
            match (node, eta, applies) {
                (Ok(node), Ok(eta), Ok(applies)) => service.progress_started_applying(
                    &project,
                    &session,
                    &node,
                    eta,
                    note,
                    &applies,
                    context.request_id.as_deref(),
                ),
                (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => Err(error),
            }
        }
        ProgressCommand::Done {
            node,
            attempt,
            note,
        } => progress_finished(
            &service,
            &project,
            &session,
            &node,
            attempt.as_deref(),
            WorkStatus::Done,
            Vec::new(),
            note,
            context.request_id.as_deref(),
        ),
        ProgressCommand::Dropped {
            node,
            attempt: Some(attempt),
            note,
        } => progress_finished(
            &service,
            &project,
            &session,
            &node,
            Some(attempt.as_str()),
            WorkStatus::Dropped,
            Vec::new(),
            note,
            context.request_id.as_deref(),
        ),
        ProgressCommand::Dropped {
            node,
            attempt: None,
            note,
        } => NodePath::parse(&node).and_then(|node| {
            service.drop_unstarted(
                &project,
                &session,
                &node,
                note,
                context.request_id.as_deref(),
            )
        }),
        ProgressCommand::Verified {
            node,
            attempt,
            json,
        } => match read_json_input(&json).and_then(typed::<VerifiedInput>) {
            Ok(input) => progress_finished(
                &service,
                &project,
                &session,
                &node,
                Some(attempt.as_str()),
                WorkStatus::Verified,
                input.evidence,
                None,
                context.request_id.as_deref(),
            ),
            Err(error) => Err(error),
        },
    };
    match result {
        Ok(data) if boundary => {
            let data = with_debt(&service, &project, &session, data);
            finish(&service, "progress", data, context.cached)
        }
        Ok(data) => finish(&service, "progress", data, context.cached),
        Err(error) => output::error(&error),
    }
}

#[allow(clippy::too_many_arguments)]
fn progress_finished(
    service: &Service,
    project: &agendar_core::model::ProjectSlug,
    session: &agendar_core::model::SessionId,
    node: &str,
    attempt: Option<&str>,
    status: WorkStatus,
    evidence: Vec<agendar_core::model::CriterionResult>,
    note: Option<String>,
    request_id: Option<&str>,
) -> Result<Value> {
    let node = NodePath::parse(node)?;
    let attempt = attempt.map(EventId::parse).transpose()?;
    service.progress_finished(
        project,
        session,
        &node,
        attempt.as_ref(),
        status,
        evidence,
        note,
        request_id,
    )
}

fn run_pulse(
    context: &Context,
    node: String,
    attempt: String,
    message: String,
    boundary: bool,
    eta: Option<String>,
    evidence: crate::evidence::EvidenceFlags,
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let node = NodePath::parse(&node);
    let attempt = EventId::parse(&attempt);
    let eta = match eta {
        Some(value) => match parse_eta(&value) {
            Ok(eta) => Ok(Some(eta)),
            Err(error) => Err(error),
        },
        None => Ok(None),
    };
    let (node, attempt, eta) = match (node, attempt, eta) {
        (Ok(node), Ok(attempt), Ok(eta)) => (node, attempt, eta),
        (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
            return output::error(&error);
        }
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = service.require_session(&session, &project) {
        return output::error(&error);
    }
    let evidence = if evidence.is_empty() {
        Vec::new()
    } else {
        match crate::evidence::build(&service, &project, evidence) {
            Ok(evidence) => evidence,
            Err(error) => return output::error(&error),
        }
    };
    match service.pulse_with_evidence(
        &project,
        &session,
        &node,
        &attempt,
        message,
        boundary,
        eta,
        evidence,
        context.request_id.as_deref(),
    ) {
        Ok(data) if data["rate_limited"] == Value::Bool(true) => {
            output::rate_limited(data["retry_after_s"].as_u64().unwrap_or(0))
        }
        Ok(data) => finish(&service, "pulse", data, context.cached),
        Err(error) => output::error(&error),
    }
}

pub struct QuickAsk {
    pub question: Option<String>,
    pub options: Vec<String>,
    pub recommend: Option<usize>,
    pub why: Option<String>,
    pub takeover: Option<String>,
}

fn takeover_card(node: Option<&str>, read: &str, why: Option<&str>) -> Result<Value> {
    let node = node.ok_or_else(|| {
        AgendarError::new(ErrorCode::Usage, "Name the step you want to continue.")
            .with_detail("ask_node_missing")
            .with_hint("agendar ask --node <step> --takeover \"<what you read of its work>\"")
    })?;
    let question = format!("May I continue {node}?");
    let question = if question.chars().count() > agendar_core::validate::limits::CARD_QUESTION {
        "May I continue this step?".to_owned()
    } else {
        question
    };
    Ok(json!({
        "why_now": why.unwrap_or("Another agent holds this step; I can continue it now."),
        "question": question,
        "reversibility": "easy",
        "reach": "local",
        "external": false,
        "domain": "code",
        "options": [
            {
                "id": agendar_core::model::TAKEOVER_OPTION,
                "label": "Let this agent continue",
                "consequence": "It takes the step from where the work stands; the agent that held it is told to stop.",
                "reversibility": "easy",
                "external": false,
            },
            {
                "id": "leave",
                "label": "Leave it with its agent",
                "consequence": "The step stays with the agent that started it; this one does other work.",
                "reversibility": "easy",
                "external": false,
            },
        ],
        "recommended": {
            "option": agendar_core::model::TAKEOVER_OPTION,
            "confidence": "low",
            "because": "The agent's request; your call.",
        },
        "already_checked": [{"text": read, "claim": "agent_says"}],
        "done_when": [{"id": "answered", "text": "The step goes on with the agent you chose."}],
        "on_timeout": {"kind": "hold"},
    }))
}

const QUICK_IDS: [&str; 4] = ["a", "b", "c", "d"];

fn quick_card(quick: &QuickAsk) -> Result<Value> {
    let question = quick.question.as_deref().ok_or_else(|| {
        AgendarError::new(ErrorCode::Usage, "Give --json with a card, or --question with two to four --option.")
            .with_detail("ask_input_missing")
            .with_hint("agendar ask --question \"Which store?\" --option \"SQLite: one file\" --option \"JSON lines: diffable\"")
    })?;
    if !(2..=4).contains(&quick.options.len()) {
        return Err(AgendarError::validation_at(
            "/options",
            "quick_ask_options",
            "Give two to four --option values.",
        ));
    }
    let options: Vec<Value> = quick
        .options
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let (label, consequence) = text
                .split_once(": ")
                .or_else(|| text.split_once('：'))
                .map(|(label, rest)| (label.trim(), rest.trim()))
                .unwrap_or((text.trim(), text.trim()));
            json!({
                "id": QUICK_IDS[index],
                "label": label,
                "consequence": if consequence.is_empty() { label } else { consequence },
                "reversibility": "easy",
                "external": false,
            })
        })
        .collect();
    let recommended = quick.recommend.filter(|n| (1..=options.len()).contains(n));
    Ok(json!({
        "why_now": quick.why.as_deref().unwrap_or("Needed before the work goes on."),
        "question": question,
        "reversibility": "easy",
        "reach": "local",
        "external": false,
        "domain": "code",
        "options": options,
        "recommended": {
            "option": QUICK_IDS[recommended.unwrap_or(1) - 1],
            "confidence": if recommended.is_some() { "med" } else { "low" },
            "because": if recommended.is_some() { "The agent's pick; your call." } else { "No preference; your call." },
        },
        "already_checked": [],
        "done_when": [{"id": "answered", "text": "The work follows the chosen option."}],
        "on_timeout": {"kind": "hold"},
    }))
}

fn current_step(
    service: &Service,
    project: &agendar_core::model::ProjectSlug,
    session: &agendar_core::model::SessionId,
) -> Result<NodePath> {
    let now = agendar_core::vault::writer::Clock::now(&agendar_core::vault::writer::SystemClock);
    let state = service.export_state(now)?;
    let doing: Vec<NodePath> = state
        .projects
        .get(project)
        .map(|project| {
            project
                .features
                .values()
                .filter(|feature| {
                    feature.progress == agendar_core::model::Progress::Doing
                        && feature.session.as_ref() == Some(session)
                })
                .map(|feature| feature.node.clone())
                .collect()
        })
        .unwrap_or_default();
    match doing.as_slice() {
        [node] => Ok(node.clone()),
        [] => Err(
            AgendarError::new(ErrorCode::Usage, "Name the step this question is about.")
                .with_detail("ask_node_missing")
                .with_hint("Pass --node <step>, or start the step first."),
        ),
        _ => Err(AgendarError::new(
            ErrorCode::Usage,
            "You are doing several steps; name the one this question is about.",
        )
        .with_detail("ask_node_ambiguous")
        .with_hint("Pass --node <step>.")),
    }
}

fn run_ask(
    context: &Context,
    node: Option<&str>,
    json: Option<&str>,
    quick: QuickAsk,
    media_files: &[String],
    mode: agendar_core::model::Mode,
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let mut input = match json {
        Some(json) => match read_json_input(json) {
            Ok(input) => input,
            Err(error) => return output::error(&error),
        },
        None => {
            let card = match quick.takeover.as_deref() {
                Some(read) => takeover_card(node, read, quick.why.as_deref()),
                None => quick_card(&quick),
            };
            match card {
                Ok(input) => input,
                Err(error) => return output::error(&error),
            }
        }
    };
    let node = match node {
        Some(node) => match NodePath::parse(node) {
            Ok(node) => node,
            Err(error) => return output::error(&error),
        },
        None => {
            let service = match open(context) {
                Ok(service) => service,
                Err(error) => return output::error(&error),
            };
            match current_step(&service, &project, &session) {
                Ok(node) => node,
                Err(error) => return output::error(&error),
            }
        }
    };
    if let Err(error) = agendar_core::model::validate::normalize_card_input(&mut input) {
        return output::error(&error);
    }
    if let Err(error) = typed::<DecisionCard>(delivery::without_option_images(&input))
        .and_then(|card| agendar_core::model::validate_card_input(&card))
    {
        return output::error(&error);
    }
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = service.require_session(&session, &project) {
        return output::error(&error);
    }
    if let Err(error) = delivery::resolve_option_images(&service, &project, &mut input) {
        return output::error(&error);
    }
    let mut card: DecisionCard = match typed(input) {
        Ok(card) => card,
        Err(error) => return output::error(&error),
    };
    for file in media_files {
        match delivery::upload_card_media(&service, &project, file) {
            Ok(item) => card.media.push(item),
            Err(error) => return output::error(&error),
        }
    }
    match service.ask(
        &project,
        &session,
        &node,
        card,
        mode,
        context.request_id.as_deref(),
    ) {
        Ok(result) => match serde_json::to_value(&result) {
            Ok(data) => finish(&service, "ask", data, context.cached),
            Err(error) => output::error(&AgendarError::new(
                ErrorCode::Io,
                format!("Cannot serialize the ask result: {error}."),
            )),
        },
        Err(error) => output::error(&error),
    }
}

fn run_inbox(context: &Context, node: Option<String>) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let node = match node {
        Some(node) => match NodePath::parse(&node) {
            Ok(node) => Some(node),
            Err(error) => return output::error(&error),
        },
        None => None,
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.inbox(&project, &session, node.as_ref(), context.cached) {
        Ok((packets, rules, _)) => {
            let rules: Vec<Value> = rules.iter().map(|record| json!(record.rule)).collect();
            let (plan, plan_seen) = service
                .plan_nudges(&project, &session, true)
                .unwrap_or_default();
            let nudges: Vec<_> = plan
                .into_iter()
                .chain(service.nudges(&project, &session, true).unwrap_or_default())
                .filter(|nudge| {
                    node.as_ref()
                        .is_none_or(|node| nudge.node.as_ref().is_none_or(|own| own == node))
                })
                .collect();
            let mut body = json!({
                "packets": packets,
                "rules": rules,
                "session": session,
                "nudges": nudges,
                "mail": service.mail_waiting(&project, &session, true).unwrap_or_default(),
            });
            match service.resources(&project, &session, true) {
                Ok(rows) if !rows.is_empty() => body["resources"] = json!(rows),
                Ok(_) => {}
                Err(error) => return output::error(&error),
            }
            let points = match service.decision_points(&project, &session, node.as_ref()) {
                Ok(points) => points,
                Err(error) => return output::error(&error),
            };
            if !points.is_empty() {
                body["points"] = json!(points);
            }
            let handoffs = service
                .mail_handoff_inbox(&project, &session, true)
                .unwrap_or_default();
            if !handoffs.is_empty() {
                body["handoffs"] = json!(handoffs);
            }
            let data = with_debt(&service, &project, &session, body);
            let fresh = freshness(&service, context.cached);
            let code = output::success("inbox", data, fresh);
            if code == 0
                && let Err(error) = service.mark_delivered_via(
                    &project,
                    &session,
                    &packets,
                    DeliveredOutcome::InboxRead,
                    "inbox",
                )
                && context.verbose
            {
                eprintln!(
                    "agendar inbox: delivery checkpoint was not recorded: {}",
                    error.message()
                );
            }
            if code == 0
                && let Some(seen) = &plan_seen
                && let Err(error) = service.mark_plan_seen(&session, seen)
                && context.verbose
            {
                eprintln!(
                    "agendar inbox: plan cursor was not recorded: {}",
                    error.message()
                );
            }
            code
        }
        Err(error) => output::error(&error),
    }
}

fn run_wait(
    context: &Context,
    ask_id: Option<&str>,
    delivery: Option<&str>,
    timeout: Option<String>,
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let target = match (ask_id, delivery) {
        (_, Some(delivery)) => EventId::parse(delivery).map(WaitTarget::Verdict),
        (Some(ask), None) => EventId::parse(ask).map(WaitTarget::Answer),
        (None, None) => Err(AgendarError::validation_at(
            "/ask_id",
            "wait_target_missing",
            "Name an ask id, or --delivery <id>.",
        )),
    };
    let target = match target {
        Ok(target) => target,
        Err(error) => return output::error(&error),
    };
    let timeout = match timeout {
        Some(value) => match parse_duration(&value) {
            Ok(timeout) => Some(timeout),
            Err(error) => return output::error(&error),
        },
        None => None,
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    {
        use std::sync::atomic::Ordering;
        let cancel = cancel.clone();
        let _ = ctrlc::set_handler(move || {
            cancel.store(true, Ordering::SeqCst);
        });
    }
    if context.verbose {
        match &target {
            WaitTarget::Answer(ask) => {
                eprintln!("agendar wait: waiting for a current answer to {ask}.")
            }
            WaitTarget::Verdict(delivery) => {
                eprintln!("agendar wait: waiting for the verdict on delivery {delivery}.")
            }
        }
        if let Some(sync_health) = agendar_icloud::inspect(&context.vault) {
            eprintln!(
                "agendar wait: sync provider {} is {} ({})",
                sync_health.provider,
                sync_health.state.as_str(),
                sync_health.note,
            );
        }
    }
    let options = WaitOptions {
        timeout,
        cancel: Some(cancel),
        ..WaitOptions::default()
    };
    let mut observer = agendar_core::service::NoopWaitObserver;
    match service.wait_for(&project, &session, &target, &options, &mut observer) {
        Ok(packet) => {
            let fresh = freshness(&service, false);
            let data = match &target {
                WaitTarget::Answer(ask) => json!({"ask_id": ask, "packet": packet}),
                WaitTarget::Verdict(delivery) => {
                    json!({"delivery_id": delivery, "packet": packet})
                }
            };
            let code = output::success("wait", data, fresh);
            if matches!(target, WaitTarget::Verdict(_))
                && let Err(error) = service.mark_delivered_via(
                    &project,
                    &session,
                    std::slice::from_ref(&packet),
                    DeliveredOutcome::Accepted,
                    "wait",
                )
                && context.verbose
            {
                eprintln!(
                    "agendar wait: the sighting was not recorded: {}",
                    error.message()
                );
            }
            code
        }
        Err(error) => {
            let error = if error.code() == ErrorCode::Timeout
                && let Some(sync_health) = agendar_icloud::inspect(&context.vault)
                && let Some(sync_hint) = sync_health.wait_hint()
            {
                let combined_hint = match error.hint() {
                    Some(existing) if !existing.trim().is_empty() => {
                        format!("{existing} {sync_hint}")
                    }
                    _ => sync_hint,
                };
                error.with_hint(combined_hint)
            } else {
                error
            };
            output::error(&error)
        }
    }
}

fn run_ack(context: &Context, answer_id: &str, restarted: Vec<String>) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let answer = match EventId::parse(answer_id) {
        Ok(answer) => answer,
        Err(error) => return output::error(&error),
    };
    let mut restarted_nodes = Vec::new();
    for node in restarted {
        match NodePath::parse(&node) {
            Ok(node) => restarted_nodes.push(node),
            Err(error) => return output::error(&error),
        }
    }
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.ack(
        &project,
        &session,
        &answer,
        restarted_nodes,
        context.request_id.as_deref(),
    ) {
        Ok(data) => finish(&service, "ack", data, context.cached),
        Err(error) => output::error(&error),
    }
}

fn run_withdraw(context: &Context, ask_id: &str, reason: String) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let ask = match EventId::parse(ask_id) {
        Ok(ask) => ask,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.withdraw(
        &project,
        &session,
        &ask,
        reason,
        context.request_id.as_deref(),
    ) {
        Ok(data) => finish(&service, "withdraw", data, context.cached),
        Err(error) => output::error(&error),
    }
}

fn run_blob_put(context: &Context, file: &std::path::Path, ext: &str) -> i32 {
    let project = match context.require_project() {
        Ok(project) => project,
        Err(error) => return output::error(&error),
    };
    if let Err(error) = context.require_session() {
        return output::error(&error);
    }
    let ext = match parse_blob_ext(ext) {
        Ok(ext) => ext,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let input = BlobInput {
        file: Some(file.to_string_lossy().into_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    const ATTACHMENTS: [BlobExt; 8] = [
        BlobExt::Txt,
        BlobExt::Md,
        BlobExt::Html,
        BlobExt::Png,
        BlobExt::Jpg,
        BlobExt::Webp,
        BlobExt::Gif,
        BlobExt::Mp4,
    ];
    match delivery::upload_blob(&service, &project, &input, "/file", &ATTACHMENTS) {
        Ok(blob) => finish(
            &service,
            "blob put",
            delivery::blob_put_result(&blob),
            context.cached,
        ),
        Err(error) => output::error(&error),
    }
}

fn run_deliver(
    context: &Context,
    node: &str,
    attempt: &str,
    receipt: Option<&str>,
    json: &str,
    supersedes: Option<&str>,
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let node = match NodePath::parse(node) {
        Ok(node) => node,
        Err(error) => return output::error(&error),
    };
    let attempt = match EventId::parse(attempt) {
        Ok(attempt) => attempt,
        Err(error) => return output::error(&error),
    };
    let receipt = match receipt.map(EventId::parse).transpose() {
        Ok(receipt) => receipt,
        Err(error) => return output::error(&error),
    };
    let supersedes = match supersedes.map(EventId::parse).transpose() {
        Ok(supersedes) => supersedes,
        Err(error) => return output::error(&error),
    };
    let input: DeliveryInput = match read_json_input(json).and_then(typed) {
        Ok(input) => input,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let registration = match service.require_session(&session, &project) {
        Ok(registration) => registration,
        Err(error) => return output::error(&error),
    };
    let criteria_ids: Vec<CriterionId> = input
        .criteria
        .iter()
        .map(|criterion| criterion.criterion.clone())
        .collect();
    if let Err(error) = service.validate_delivery_target(
        &project,
        &node,
        &attempt,
        receipt.as_ref(),
        &criteria_ids,
        supersedes.as_ref(),
        &input.replies,
    ) {
        return output::error(&error);
    }
    let body =
        match delivery::build_body(&service, &project, &session, registration.harness, &input) {
            Ok((body, _uploaded)) => body,
            Err(error) => return output::error(&error),
        };
    if let Err(error) = delivery::validate_proposals(&service, &project, None, &input) {
        return output::error(&error);
    }
    match service.deliver(
        &project,
        &session,
        &node,
        &attempt,
        receipt.as_ref(),
        supersedes.as_ref(),
        body,
        context.request_id.as_deref(),
    ) {
        Ok(data) => {
            if let Some(event_id) = data
                .get("event_id")
                .and_then(Value::as_str)
                .and_then(|value| EventId::parse(value).ok())
                && let Err(error) =
                    delivery::validate_proposals(&service, &project, Some(&event_id), &input)
            {
                return output::error(&error);
            }
            let data = with_debt(&service, &project, &session, data);
            finish(&service, "deliver", data, context.cached)
        }
        Err(error) => output::error(&error),
    }
}

fn run_rules(context: &Context) -> i32 {
    let project = match context.require_project() {
        Ok(project) => project,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.rules(&project, context.cached) {
        Ok(rules) => {
            let rules: Vec<Value> = rules
                .iter()
                .map(|record| {
                    json!({
                        "rule": record.rule,
                        "event_id": record.event_id,
                    })
                })
                .collect();
            finish(&service, "rules", json!({"rules": rules}), context.cached)
        }
        Err(error) => output::error(&error),
    }
}

fn run_board(context: &Context, view: &BoardView, out: Option<&std::path::Path>) -> i32 {
    let project = match context.require_project() {
        Ok(project) => project,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let board = match service.board(&project, context.session.as_ref(), context.cached, view) {
        Ok(board) => board,
        Err(error) => return output::error(&error),
    };
    match out {
        None => finish(&service, "board", board, context.cached),
        Some(out) => match crate::board::write_out(&context.vault, out, &board) {
            Ok(saved) => finish(&service, "board", saved, context.cached),
            Err(error) => output::error(&error),
        },
    }
}

fn run_status(context: &Context) -> i32 {
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.status(context.cached) {
        Ok(mut data) => {
            if let Value::Object(object) = &mut data {
                object.insert(
                    "update".to_owned(),
                    json!(agendar_core::update::cached_status(
                        &context.data_dir,
                        false
                    )),
                );
                if let Some(sync_health) = agendar_icloud::inspect(&context.vault) {
                    object.insert("sync_health".to_owned(), json!(sync_health));
                }
            }
            finish(&service, "status", data, context.cached)
        }
        Err(error) => output::error(&error),
    }
}

fn run_prune(context: &Context) -> i32 {
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let project = context
        .project
        .as_ref()
        .filter(|_| context.project_explicit);
    let result = service
        .refresh(SystemClock.now(), context.cached)
        .and_then(|fresh| {
            let usage = service.storage_usage(&fresh, project)?;
            Ok((usage, Service::freshness(&fresh, context.cached)?))
        });
    match result {
        Ok((usage, freshness)) => output::success("prune", json!(usage), Some(freshness)),
        Err(error) => output::error(&error),
    }
}

fn run_update(cli: &Cli) -> i32 {
    use agendar_core::update;
    let data_root = match crate::args::resolve_data_root(cli) {
        Ok(root) => root,
        Err(error) => return output::error(&error),
    };
    let url = match update::endpoint() {
        Ok(url) => url,
        Err(error) => return output::error(&error),
    };
    match update::check(&data_root, &update::HttpFetcher, &url, SystemClock.now()) {
        Ok(cache) => output::success(
            "update",
            json!(update::status(
                &cache,
                update::Channel::of_build(),
                update::current_version(),
                true,
            )),
            None,
        ),
        Err(error) => output::error(&error),
    }
}

fn run_rebuild(context: &Context) -> i32 {
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.rebuild_index() {
        Ok(data) => finish(&service, "index rebuild", data, true),
        Err(error) => output::error(&error),
    }
}

fn run_state_export(context: &Context, as_of: &str) -> i32 {
    let as_of = match UtcTime::parse(as_of) {
        Ok(as_of) => as_of,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    match service.export_state(as_of) {
        Ok(state) => match serde_json::to_value(&state) {
            Ok(value) => output::raw_canonical(&value),
            Err(error) => output::error(&AgendarError::new(
                ErrorCode::Io,
                format!("Cannot serialize the canonical state: {error}."),
            )),
        },
        Err(error) => output::error(&error),
    }
}

const SKILL_BYTES: &str = include_str!("../../../skills/agendar/SKILL.md");

fn run_skill(cli: &Cli, action: &SkillCommand) -> i32 {
    match action {
        SkillCommand::Print => {
            print!("{SKILL_BYTES}");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            0
        }
        SkillCommand::Info => {
            let digest = Sha256::from_bytes(SKILL_BYTES.as_bytes());
            output::success(
                "skill info",
                json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "sha256": digest,
                }),
                None,
            )
        }
        SkillCommand::Install { .. } | SkillCommand::Status | SkillCommand::Uninstall { .. } => {
            run_skill_install(cli, action)
        }
    }
}

fn run_skill_install(cli: &Cli, action: &SkillCommand) -> i32 {
    use agendar_core::runtime::skill;
    let source = skill::SkillSource {
        bytes: SKILL_BYTES.as_bytes(),
        version: env!("CARGO_PKG_VERSION"),
    };
    let resolved = crate::args::resolve_data_root(cli)
        .and_then(agendar_core::runtime::LocalPaths::new)
        .and_then(|local| agendar_core::runtime::install::home_dir().map(|home| (local, home)));
    let (local, home) = match resolved {
        Ok(pair) => pair,
        Err(error) => return output::error(&error),
    };
    let data = local.data_root();
    let (command, result) = match action {
        SkillCommand::Install { yes: true, replace } => (
            "skill install",
            skill::install_skill(source, data, &home, *replace),
        ),
        SkillCommand::Install { replace, .. } => (
            "skill install",
            skill::plan_skill_install(source, data, &home, *replace),
        ),
        SkillCommand::Uninstall { all } => (
            "skill uninstall",
            skill::uninstall_skill(source, data, &home, *all),
        ),
        _ => ("skill status", skill::skill_status(source, data, &home)),
    };
    let installed = matches!(action, SkillCommand::Install { yes: true, .. });
    match result {
        Ok(report) => {
            let attempted: Vec<_> = report
                .agents
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.action,
                        Some(
                            skill::SkillAction::Link
                                | skill::SkillAction::Replace
                                | skill::SkillAction::Remove
                        )
                    )
                })
                .collect();
            if !attempted.is_empty() && attempted.iter().all(|entry| entry.error.is_some()) {
                let message = attempted
                    .iter()
                    .filter_map(|entry| {
                        entry
                            .error
                            .as_ref()
                            .map(|err| format!("{}: {err}", entry.agent))
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                return output::error(&agendar_core::error::AgendarError::new(
                    agendar_core::error::ErrorCode::Io,
                    message,
                ));
            }
            let mut data = json!(report);
            if let SkillCommand::Install { .. } = action {
                data["installed"] = json!(installed);
            }
            output::success(command, data, None)
        }
        Err(error) => output::error(&error),
    }
}

fn run_steward(context: &Context, once: bool) -> i32 {
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let mut usage = None;
    if once {
        return match steward_tick(&service) {
            Ok(report) => {
                let published =
                    crate::usage::publish_after_tick(&service, &context.data_dir, &mut usage).ok();
                finish(
                    &service,
                    "steward",
                    json!({
                        "processed": report.processed,
                        "delivered": report.delivered,
                        "lost": report.lost,
                        "resumable": report.resumable,
                        "queued": report.queued,
                        "capabilities": report.capabilities,
                        "wake": report.wake,
                        "usage_published": published.map(|published| json!({
                            "events": published.events,
                            "buckets": published.buckets,
                        })),
                    }),
                    false,
                )
            }
            Err(error) => output::error(&error),
        };
    }
    let capabilities: Vec<_> = [Harness::ClaudeCode, Harness::Codex, Harness::Generic]
        .into_iter()
        .map(|harness| service.capabilities_for(harness))
        .collect();
    let code = output::success(
        "steward",
        json!({
            "processed": 0,
            "delivered": 0,
            "lost": 0,
            "resumable": 0,
            "capabilities": capabilities,
        }),
        None,
    );
    if code != 0 {
        return code;
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        use std::sync::atomic::Ordering;
        let stop = stop.clone();
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }
    let _peer_daemon = match agendar_peer::daemon::PeerDaemon::start_if_enabled(
        service.local(),
        service.vault().clone(),
        service.host().clone(),
    ) {
        Ok(daemon) => daemon,
        Err(error) => {
            eprintln!("agendar steward: peer fast-sync disabled due to error: {error}");
            None
        }
    };
    let mut usage_due = std::time::Instant::now();
    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
        match steward_tick(&service) {
            Ok(report) if context.verbose => eprintln!(
                "agendar steward: processed {} delivered {} lost {} resumable {}.",
                report.processed, report.delivered, report.lost, report.resumable
            ),
            Ok(_) => {}
            Err(error) => eprintln!(
                "agendar steward: tick failed: {} ({})",
                error.message(),
                error.code().as_str()
            ),
        }
        if std::time::Instant::now() >= usage_due {
            usage_due = std::time::Instant::now() + std::time::Duration::from_secs(60);
            if let Err(error) =
                crate::usage::publish_after_tick(&service, &context.data_dir, &mut usage)
                && context.verbose
            {
                eprintln!(
                    "agendar steward: usage publish failed: {} ({})",
                    error.message(),
                    error.code().as_str()
                );
            }
        }
        for _ in 0..50 {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    0
}

fn hook_error(error: &AgendarError) -> i32 {
    if matches!(
        error.detail(),
        Some("unlinked_repository" | "unregistered_session")
    ) {
        if crate::hooks::hook_harness() == Harness::Agy {
            println!("{{}}");
        }
        return 0;
    }
    eprintln!(
        "agendar hook: {} ({})",
        error.message(),
        error.code().as_str()
    );
    if let Some(hint) = error.hint() {
        eprintln!("agendar hook: {hint}");
    }
    output::exit_code(error.code())
}

fn install_context() -> Result<(std::path::PathBuf, std::path::PathBuf)> {
    let cli = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|error| {
            AgendarError::new(
                ErrorCode::Io,
                format!("Cannot resolve the agendar executable: {error}."),
            )
            .with_detail("install_cli_path")
        })?;
    let home = agendar_core::runtime::install::home_dir()?;
    Ok((
        agendar_core::runtime::install::stable_cli_path(&cli, &home),
        home,
    ))
}

fn bind_next_step(harness: Harness) -> &'static str {
    agendar_core::runtime::install::next_step(harness)
}

fn run_bind_all(dry_run: bool, replace: bool, verbose: bool) -> i32 {
    use agendar_core::runtime::install::BindResult;
    let (cli, home) = match install_context() {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    let results = agendar_core::runtime::install::bind_all(&cli, &home, dry_run, replace);
    if verbose {
        for row in &results {
            let name = |value: Value| value.as_str().unwrap_or_default().to_owned();
            eprintln!(
                "{}: {} {}",
                name(json!(row.harness)),
                name(json!(row.result)),
                row.path.as_deref().unwrap_or_default()
            );
            if let Some(step) = &row.next_step {
                eprintln!("  {step}");
            }
        }
    }
    let found = results.iter().any(|row| row.result != BindResult::NotFound);
    let connected = results.iter().any(|row| {
        matches!(
            row.result,
            BindResult::Bound | BindResult::WouldBind | BindResult::AlreadyBound
        )
    });
    let code = output::success(
        "bind",
        json!({"results": results, "dry_run": dry_run, "cli_path": cli}),
        None,
    );
    if code == 0 && found && !connected {
        output::exit_code(ErrorCode::Io)
    } else {
        code
    }
}

fn run_bind(harness: Option<Harness>, bind: bool) -> i32 {
    let (cli, home) = match install_context() {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    let Some(harness) = harness.or_else(agendar_core::runtime::install::detect_harness) else {
        return output::error(
            &AgendarError::new(
                ErrorCode::Usage,
                "Could not tell which agent harness this shell runs in.",
            )
            .with_detail("bind_harness_unknown")
            .with_hint("Pass --harness claude_code|codex|cursor|agy|opencode|pi|dsh."),
        );
    };
    let result = if bind {
        agendar_core::runtime::install::bind(harness, &cli, &home)
    } else {
        agendar_core::runtime::install::unbind(harness, &cli, &home)
    };
    match result {
        Ok(binding) => output::success(
            if bind { "bind" } else { "unbind" },
            json!({
                "binding": binding,
                "next": if bind { bind_next_step(harness) } else { "Restart the agent so the change takes effect." },
            }),
            None,
        ),
        Err(error) => output::error(&error),
    }
}

fn run_bind_plan(harness: Option<Harness>) -> i32 {
    use agendar_core::runtime::install::{BindingKind, HookSet};
    let (cli, home) = match install_context() {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    let Some(harness) = harness.or_else(agendar_core::runtime::install::detect_harness) else {
        return output::error(
            &AgendarError::new(
                ErrorCode::Usage,
                "Could not tell which agent harness this shell runs in.",
            )
            .with_detail("bind_harness_unknown")
            .with_hint("Pass --harness claude_code|codex|cursor|agy|opencode|pi|dsh."),
        );
    };
    let plan = match agendar_core::runtime::install::binding_kind(harness) {
        Some(BindingKind::Hooks) => {
            let set = if harness == Harness::Codex {
                HookSet::Codex
            } else {
                HookSet::Skill
            };
            agendar_core::runtime::install::plan_claude_hook_set(set, &cli, None, &home)
        }
        Some(BindingKind::Mcp) => agendar_core::runtime::install::plan_mcp(harness, &cli, &home),
        Some(BindingKind::Manual) | None => {
            let detail = agendar_core::runtime::install::binding_status(harness, &cli, &home)
                .map(|binding| binding.detail)
                .unwrap_or_default();
            return output::error(
                &AgendarError::new(ErrorCode::Unsupported, "This harness is bound by hand.")
                    .with_detail("bind_manual")
                    .with_hint(detail),
            );
        }
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => return output::error(&error),
    };
    let harness_name = json!(harness);
    let apply = format!(
        "{} bind --harness {} --yes",
        agendar_core::service::cli_token(),
        harness_name.as_str().unwrap_or_default()
    );
    output::success(
        "bind",
        json!({
            "plan": plan,
            "dry_run": true,
            "installed": false,
            "binding": agendar_core::runtime::install::binding_status(harness, &cli, &home),
            "next": format!("Nothing was written. Show this plan to the human; with their consent run `{apply}`."),
        }),
        None,
    )
}

fn run_bindings() -> i32 {
    let (cli, home) = match install_context() {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    output::success(
        "bindings",
        json!({
            "bindings": agendar_core::runtime::install::bindings(&cli, &home),
            "detected": agendar_core::runtime::install::detect_harness(),
        }),
        None,
    )
}

fn run_install_mcp(harness: Harness, yes: bool) -> i32 {
    if matches!(harness, Harness::ClaudeCode | Harness::Codex) {
        let name = json!(harness);
        let name = name.as_str().unwrap_or_default();
        return output::error(
            &AgendarError::new(
                ErrorCode::Unsupported,
                format!("{name} connects through hooks, not install-mcp."),
            )
            .with_field("/harness")
            .with_detail("mcp_harness_uses_hooks")
            .with_hint(format!(
                "Run `{} install-hooks --harness {name}` (or `bind --harness {name}`). install-mcp takes pi, opencode, cursor or agy.",
                agendar_core::service::cli_token()
            )),
        );
    }
    let (cli, home) = match install_context() {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    let plan = match agendar_core::runtime::install::plan_mcp(harness, &cli, &home) {
        Ok(plan) => plan,
        Err(error) => return output::error(&error),
    };
    let result = if yes {
        agendar_core::runtime::install::install_mcp(harness, &cli, &home, &plan.plan_digest)
    } else {
        Ok(plan)
    };
    match result {
        Ok(plan) => output::success("install-mcp", json!({"plan": plan, "installed": yes}), None),
        Err(error) => output::error(&error),
    }
}

fn run_install_hooks(
    harness: crate::args::HarnessArg,
    yes: bool,
    settings: Option<PathBuf>,
    dry_run: bool,
) -> i32 {
    if yes && dry_run {
        return output::error(
            &AgendarError::new(ErrorCode::Usage, "--yes and --dry-run cannot be combined.")
                .with_detail("install_hooks_arguments"),
        );
    }
    let harness: Harness = harness.into();
    let set = match harness {
        Harness::ClaudeCode => agendar_core::runtime::install::HookSet::Skill,
        Harness::Codex => agendar_core::runtime::install::HookSet::Codex,
        _ => {
            return output::error(
                &AgendarError::new(
                    ErrorCode::Unsupported,
                    "This harness has no supported hook installer yet.",
                )
                .with_detail("hook_harness_unsupported")
                .with_hint("Use --harness claude_code or --harness codex."),
            );
        }
    };
    let (cli, home) = match install_context() {
        Ok(context) => context,
        Err(error) => return output::error(&error),
    };
    let plan = match agendar_core::runtime::install::plan_claude_hook_set(
        set,
        &cli,
        settings.as_deref(),
        &home,
    ) {
        Ok(plan) => plan,
        Err(error) => return output::error(&error),
    };
    let result = if yes && !dry_run {
        agendar_core::runtime::install::install_claude_hook_set(
            set,
            &cli,
            settings.as_deref(),
            &home,
            &plan.plan_digest,
        )
    } else {
        Ok(plan)
    };
    match result {
        Ok(plan) => output::success(
            "install-hooks",
            json!({"plan": plan, "installed": yes && !dry_run}),
            None,
        ),
        Err(error) => output::error(&error),
    }
}

fn run_observe(cli: &crate::args::Cli, hook_harness: HarnessArg, action: &HookCommand) -> i32 {
    use agendar_core::runtime::presence::{self, Observation, PresenceState, Sighting};
    if crate::hooks::is_dispatcher_role() {
        return 0;
    }
    let HookCommand::Observe {
        harness,
        state,
        id,
        cwd,
        context,
        owner_pid,
        end_session,
    } = action
    else {
        return 0;
    };
    let observe = || -> Option<()> {
        let harness: Harness = harness.unwrap_or(hook_harness).into();
        let (observation, input_id, input_cwd) = match state {
            Some(state) => (
                match state {
                    ObservedStateArg::Working => Observation::State(PresenceState::Working),
                    ObservedStateArg::Waiting => Observation::State(PresenceState::Waiting),
                    ObservedStateArg::Permission => Observation::State(PresenceState::Permission),
                    ObservedStateArg::Ended => Observation::Ended,
                },
                None,
                None,
            ),
            None => {
                let bytes = read_stdin_bounded(crate::hooks::MAX_STDIN_BYTES).ok()?;
                let input: Value = serde_json::from_slice(&bytes).ok()?;
                if input.get("cursor_version").is_some()
                    || crate::hooks::is_foreign_host_env_for(harness)
                {
                    return None;
                }
                let event = input.get("hook_event_name")?.as_str()?;
                let notification = input.get("notification_type").and_then(Value::as_str);
                (
                    presence::claude_observation(event, notification)?,
                    input
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    input
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(std::path::PathBuf::from),
                )
            }
        };
        let terminal = std::env::var("HC_TERMINAL_ID")
            .ok()
            .filter(|value| !value.trim().is_empty());
        let raw_id = id
            .clone()
            .or(input_id)
            .or_else(|| terminal.clone())
            .or_else(|| {
                agendar_core::runtime::sessions::process_parent(std::process::id())
                    .map(|(parent, _)| format!("pid-{parent}"))
            })?;
        let cwd = cwd
            .clone()
            .or(input_cwd)
            .or_else(|| std::env::current_dir().ok())?;
        let root = crate::args::resolve_data_root(cli).ok()?;
        let key = format!("{}:{raw_id}", presence::harness_name(harness));
        let session = cli
            .session
            .as_deref()
            .and_then(|session| SessionId::parse(session).ok());
        let sighting = Sighting {
            key: &key,
            harness,
            cwd: &cwd,
            pid: agendar_core::runtime::sessions::find_harness_process_for(harness)
                .map(|(pid, _)| pid),
            observation,
            session: session.clone(),
            owner_pid: *owner_pid,
            context: context.clone().or(terminal),
            now: SystemClock.now(),
        };
        let config = if root.exists() {
            agendar_core::runtime::Config::load_or_default(&root).unwrap_or_default()
        } else {
            agendar_core::runtime::Config::default()
        };
        let open = || {
            crate::args::resolve_vault(cli, &config)
                .and_then(|vault| Service::open(&vault, &root).ok())
        };
        let project = config.project_for_cwd(&cwd);
        if owner_pid.is_some() && project.is_none() && !*end_session {
            return None;
        }
        match project {
            Some(project) => presence::record_with(
                &root,
                &sighting,
                Some(|body| {
                    let service = open().ok_or_else(|| {
                        AgendarError::new(ErrorCode::Context, "Missing Vault.")
                            .with_detail("missing_vault")
                    })?;
                    service
                        .append_session_observed(&project, body, sighting.pid)
                        .map(|_| ())
                }),
            ),
            None => presence::record_with(
                &root,
                &sighting,
                None::<fn(agendar_core::model::SessionObserved) -> agendar_core::error::Result<()>>,
            ),
        }
        .ok();
        if *end_session
            && sighting.observation == Observation::Ended
            && let Some(session) = &session
        {
            open()?.end_mcp_session(&key, session).ok()?;
        }
        Some(())
    };
    let _ = observe();
    0
}

#[allow(clippy::too_many_arguments)]
fn run_report(
    context: &Context,
    title: String,
    summary: String,
    file: &str,
    node: Option<&str>,
    kind: Option<agendar_core::model::ReportKind>,
    domain: Option<agendar_core::model::Domain>,
    asset_specs: &[String],
) -> i32 {
    let (project, session) = match (context.require_project(), context.require_session()) {
        (Ok(project), Ok(session)) => (project, session),
        (Err(error), _) | (_, Err(error)) => return output::error(&error),
    };
    let node = match node.map(NodePath::parse).transpose() {
        Ok(node) => node,
        Err(error) => return output::error(&error),
    };
    let ext = std::path::Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let ext = match ext.as_str() {
        "htm" => "html".to_owned(),
        "markdown" => "md".to_owned(),
        other => other.to_owned(),
    };
    let ext = match delivery::parse_blob_ext(&ext) {
        Ok(ext) => ext,
        Err(error) => return output::error(&error),
    };
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    if let Err(error) =
        service.check_report_target(&project, &session, node.as_ref(), &title, &summary)
    {
        return output::error(&error);
    }
    let input = BlobInput {
        file: Some(file.to_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    let report = match delivery::upload_blob(
        &service,
        &project,
        &input,
        "/file",
        &[BlobExt::Html, BlobExt::Md, BlobExt::Txt],
    ) {
        Ok(report) => report,
        Err(error) => return output::error(&error),
    };
    let mut assets = Vec::with_capacity(asset_specs.len());
    for spec in asset_specs {
        match delivery::upload_report_asset(&service, &project, spec) {
            Ok(asset) => assets.push(asset),
            Err(error) => return output::error(&error),
        }
    }
    match service.publish_report(
        &project,
        &session,
        node.as_ref(),
        agendar_core::service::ReportDraft {
            title,
            summary,
            report,
            kind,
            domain,
            assets,
        },
        context.request_id.as_deref(),
    ) {
        Ok(data) => finish(&service, "report", data, context.cached),
        Err(error) => output::error(&error),
    }
}

fn run_hook(context: &Context, action: HookCommand) -> i32 {
    let shim_started = std::time::Instant::now();
    let bytes = match read_stdin_bounded(crate::hooks::MAX_STDIN_BYTES) {
        Ok(bytes) => bytes,
        Err(error) => return hook_error(&error),
    };
    if bytes.len() > crate::hooks::MAX_STDIN_BYTES {
        return hook_error(&AgendarError::validation_at(
            "/hook",
            "hook_input_too_large",
            "Hook stdin must be at most 1 MiB.",
        ));
    }
    let input: HookInput = match serde_json::from_slice(&bytes) {
        Ok(input) => input,
        Err(error) => {
            return hook_error(&AgendarError::validation_at(
                "/hook",
                "hook_input_malformed",
                format!("Hook stdin is not valid JSON: {error}."),
            ));
        }
    };
    if matches!(
        action,
        HookCommand::UserPromptSubmit | HookCommand::PostToolUse
    ) {
        return match crate::hooks::run_reminder(
            context.clone(),
            action,
            input,
            shim_started,
            &mut std::io::stdout(),
        ) {
            Ok(()) => 0,
            Err(error) => hook_error(&error),
        };
    }
    let service = match open(context) {
        Ok(service) => service,
        Err(error) => return hook_error(&error),
    };
    if matches!(action, HookCommand::Rewake) {
        let explicit_project = context
            .project
            .as_ref()
            .filter(|_| context.project_explicit);
        return crate::hooks::rewake(&service, explicit_project, &input);
    }
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    use std::io::Write as _;
    let explicit_project = context
        .project
        .as_ref()
        .filter(|_| context.project_explicit);
    let mut buffer = Vec::new();
    match crate::hooks::run(
        &action,
        &service,
        explicit_project,
        &input,
        &mut buffer,
        shim_started,
    ) {
        Ok(()) => {
            if buffer.is_empty() && crate::hooks::hook_harness() == Harness::Agy {
                buffer.extend_from_slice(b"{}\n");
            }
            if !buffer.is_empty() {
                let _ = lock.write_all(&buffer);
                let _ = lock.flush();
            }
            0
        }
        Err(error) => hook_error(&error),
    }
}

fn run_dispatcher_hook(harness: HarnessArg, action: &HookCommand) -> i32 {
    let harness: Harness = harness.into();
    if harness == Harness::Agy
        && !matches!(action, HookCommand::Rewake | HookCommand::Observe { .. })
    {
        use std::io::Write as _;
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(b"{}\n");
        let _ = stdout.flush();
    }
    0
}
