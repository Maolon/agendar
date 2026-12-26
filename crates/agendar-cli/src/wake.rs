use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{EventId, HostId, WakeTrigger};
use agendar_core::runtime::wake::{
    ProcessWakeLauncher, WakeConfig, WakeLauncher, WakeRuntime, inspect_wake, linked_projects,
    wake_tick,
};
use agendar_core::runtime::{VaultWatch, ensure_dir};
use agendar_core::vault::{Clock as _, SystemClock};

use crate::args::{Cli, Context, WakeCommand, parse_duration};
use crate::commands::{finish, open};
use crate::output;

pub fn run_init_sample(cli: &Cli, yes: bool) -> i32 {
    match init_sample(cli, yes) {
        Ok(code) => code,
        Err(error) => output::error(&error),
    }
}

fn init_sample(cli: &Cli, yes: bool) -> Result<i32> {
    let data_root = crate::args::resolve_data_root(cli)?;
    let path = WakeConfig::path(&data_root);
    let sample = WakeConfig::sample();
    if !yes {
        return Ok(output::success(
            "wake init-sample",
            json!({"path": path, "written": false, "sample": sample}),
            None,
        ));
    }
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(AgendarError::new(
            ErrorCode::Context,
            "wake.json already exists; it was left as it is.",
        )
        .with_detail("wake_config_exists")
        .with_hint("Edit it, or move it away and run `agendar wake init-sample --yes` again."));
    }
    ensure_dir(&data_root)?;
    sample.save(&data_root)?;
    Ok(output::success(
        "wake init-sample",
        json!({"path": path, "written": true, "sample": sample}),
        None,
    ))
}

pub fn run(context: &Context, action: WakeCommand) -> i32 {
    match execute(context, action) {
        Ok(code) => code,
        Err(error) => output::error(&error),
    }
}

fn execute(context: &Context, action: WakeCommand) -> Result<i32> {
    let service = open(context)?;
    match action {
        WakeCommand::Status => {
            let data_root = service.local().data_root();
            let config = WakeConfig::load(data_root)?;
            let runtime = WakeRuntime::load(data_root)?;
            let launcher = ProcessWakeLauncher::new(data_root);
            let linked = linked_projects(data_root);
            let armed = config
                .as_ref()
                .map(|config| config.armed_projects(&linked))
                .unwrap_or_default();
            let modes = config
                .as_ref()
                .map(|config| config.project_modes(&linked))
                .unwrap_or_default();
            let children: Vec<_> = runtime
                .children
                .iter()
                .filter(|child| launcher.is_alive(child.pid, child.process_start))
                .collect();
            let vault = match &context.project {
                Some(project) => {
                    let fresh = service.refresh(SystemClock.now(), context.cached)?;
                    let state = service.project(&fresh, project)?;
                    json!({"project": project, "wake": state.wake})
                }
                None => Value::Null,
            };
            let data = json!({
                "host": service.host(),
                "config_path": WakeConfig::path(data_root),
                "enabled": config.as_ref().is_some_and(|config| config.enabled),
                "config": config,
                "armed_projects": armed,
                "project_modes": modes,
                "warm_wake_herdr": config.as_ref().is_some_and(|config| config.warm_wake_herdr),
                "advertised": runtime.advertised.keys().collect::<Vec<_>>(),
                "children": children,
                "vault": vault,
            });
            Ok(finish(&service, "wake status", data, context.cached))
        }
        WakeCommand::Tick => {
            let launcher = ProcessWakeLauncher::new(service.local().data_root());
            let report = wake_tick(&service, &launcher, SystemClock.now())?;
            Ok(finish(&service, "wake tick", json!(report), false))
        }
        WakeCommand::Inspect => {
            let project = context.require_project()?;
            let launcher = ProcessWakeLauncher::new(service.local().data_root());
            let report = inspect_wake(&service, &project, &launcher, SystemClock.now())?;
            Ok(finish(&service, "wake inspect", json!(report), false))
        }
        WakeCommand::Watch { interval } => watch(context, &service, &interval),
        WakeCommand::Request {
            thread,
            host,
            profile,
        } => {
            let project = context.require_project()?;
            let trigger = match thread.as_deref() {
                Some(id) => WakeTrigger::Thread {
                    thread_id: EventId::parse(id).map_err(|error| error.with_field("/thread"))?,
                },
                None => WakeTrigger::Manual,
            };
            let target = host
                .as_deref()
                .map(|id| HostId::parse(id).map_err(|error| error.with_field("/host")))
                .transpose()?;
            let request = service.wake_request_human(&project, trigger, target, profile)?;
            Ok(finish(
                &service,
                "wake request",
                json!({"project": project, "request_id": request}),
                false,
            ))
        }
        WakeCommand::InitSample { .. } => Ok(2),
    }
}

fn watch(
    context: &Context,
    service: &agendar_core::service::Service,
    interval: &str,
) -> Result<i32> {
    let interval =
        parse_duration(interval)?.clamp(Duration::from_secs(1), Duration::from_secs(600));
    let data_root = service.local().data_root().to_path_buf();
    let enabled = WakeConfig::load(&data_root)?.is_some_and(|config| config.enabled);
    let code = output::success(
        "wake watch",
        json!({"enabled": enabled, "interval_s": interval.as_secs()}),
        None,
    );
    if code != 0 {
        return Ok(code);
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }
    let launcher = ProcessWakeLauncher::new(&data_root);
    let watcher = VaultWatch::start(service.vault()).ok();
    while !stop.load(Ordering::SeqCst) {
        match wake_tick(service, &launcher, SystemClock.now()) {
            Ok(report) if !report.actions.is_empty() || !report.advertised.is_empty() => {
                output::success("wake watch", json!(report), None);
            }
            Ok(report) if context.verbose && !report.deferred.is_empty() => {
                eprintln!("agendar wake: deferred {:?}", report.deferred);
            }
            Ok(_) => {}
            Err(error) => eprintln!(
                "agendar wake: tick failed: {} ({})",
                error.message(),
                error.code().as_str()
            ),
        }
        let deadline = Instant::now() + interval;
        while !stop.load(Ordering::SeqCst) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let slice = left.min(Duration::from_millis(250));
            let changed = match &watcher {
                Some(watcher) => {
                    matches!(
                        watcher.wait(slice),
                        agendar_core::runtime::WaitOutcome::Changed
                    )
                }
                None => {
                    std::thread::sleep(slice);
                    false
                }
            };
            if changed {
                break;
            }
        }
    }
    Ok(0)
}
