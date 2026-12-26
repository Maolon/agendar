#![cfg(unix)]

mod support;
mod workload;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use agendar_core::model::{Harness, ProjectSlug, SessionId, UtcTime};
use agendar_core::probe::{Work, work};
use agendar_core::runtime::Config;
use agendar_core::runtime::sessions::{RuntimeState, process_identity};
use agendar_core::runtime::steward::{
    DELIVERY_RECHECK_S, SessionRegistration, StewardReport, register_session, steward_tick_at,
};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock, UlidIdSource, Vault};

struct Scratch {
    _root: tempfile::TempDir,
    repo: PathBuf,
    runs: PathBuf,
    service: Service,
}

fn project() -> ProjectSlug {
    ProjectSlug::parse(workload::PROJECT).expect("project")
}

fn fake_codex(dir: &Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let script = dir.join("codex");
    let runs = dir.join("runs.txt");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho run >> '{}'\nprintf 'Queued message m-1 for thread t.\\n'\nexit 0\n",
            runs.display()
        ),
    )
    .expect("fake codex");
    let mut permissions = fs::metadata(&script).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("executable fake");
    (script, runs)
}

fn scratch(features: usize) -> Scratch {
    let root = tempfile::tempdir().expect("temp root");
    let vault_root = root.path().join("vault");
    let data = root.path().join("data");
    let repo = root.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (events, _) = workload::workload(&workload::Shape::bench(features, false));
    let vault = Vault::init(&vault_root, &SystemClock, &mut UlidIdSource).expect("vault init");
    for event in &events {
        support::append_event_to_vault(&vault, event, 1).expect("append event");
    }
    let (service, _) = Service::init(&vault_root, &data).expect("init");
    let (script, runs) = fake_codex(root.path());
    Config::update(service.local().data_root(), |config| {
        config.codex_bin = Some(script.to_string_lossy().into_owned());
        Ok(())
    })
    .expect("set local codex path");
    Scratch {
        _root: root,
        repo,
        runs,
        service,
    }
}

fn codex_threads(scratch: &Scratch, count: usize) -> Vec<SessionId> {
    let mut child = Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("spawn sleep");
    let pid = child.id();
    let process_start = process_identity(pid).expect("child identity");
    let sessions = (0..count)
        .map(|index| {
            register_session(
                &scratch.service,
                SessionRegistration {
                    project: project(),
                    harness: Harness::Codex,
                    harness_session_id: format!("thread-{index}"),
                    pid,
                    process_start,
                    repo_root: scratch.repo.clone(),
                    terminal_id: None,
                },
            )
            .expect("register codex thread")
        })
        .collect();
    child.kill().expect("kill child");
    child.wait().expect("reap child");
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while process_identity(pid).is_some() && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    sessions
}

fn tick(scratch: &Scratch, now: UtcTime) -> (StewardReport, Work) {
    let before = work();
    let report = steward_tick_at(&scratch.service, now).expect("steward tick");
    (report, work().since(before))
}

fn runs(scratch: &Scratch) -> usize {
    fs::read_to_string(&scratch.runs)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

fn first_and_idle(threads: usize) -> (Work, Work) {
    let scratch = scratch(40);
    let sessions = codex_threads(&scratch, threads);
    let now = SystemClock.now();
    let (report, first) = tick(&scratch, now);
    assert_eq!(report.resumable as usize, threads, "every thread is quiet");
    assert_eq!(report.delivered, 0);
    let (report, idle) = tick(&scratch, now.add_seconds(30));
    assert_eq!((report.resumable, report.delivered), (0, 0));
    let runtime =
        RuntimeState::load(scratch.service.local(), scratch.service.vault()).expect("runtime");
    assert!(
        sessions
            .iter()
            .all(|id| runtime.sessions[id].resumable && !runtime.sessions[id].lost),
        "a quiet Codex thread is resumable, never lost"
    );
    (first, idle)
}

#[test]
fn a_tick_reads_the_history_as_often_for_twelve_codex_threads_as_for_one() {
    let (first_one, idle_one) = first_and_idle(1);
    let (first_twelve, idle_twelve) = first_and_idle(12);
    assert_eq!(
        first_one.vault_reads(),
        first_twelve.vault_reads(),
        "one thread {first_one:?}, twelve {first_twelve:?}"
    );
    assert!(
        first_twelve.index_loads <= 1 && first_twelve.reductions <= 2,
        "a tick converges the Vault once: {first_twelve:?}"
    );
    assert_eq!(idle_one, idle_twelve, "an idle tick is the same work");
}

#[test]
fn an_idle_tick_reads_no_history_and_the_runtime_store_once() {
    let (_, idle) = first_and_idle(12);
    assert_eq!(idle.vault_reads(), 0, "{idle:?}");
    assert_eq!(idle.runtime_loads, 1, "{idle:?}");
    assert_eq!(idle.process_scans, 1, "{idle:?}");
}

#[test]
fn a_change_ends_the_idle_tick_and_a_quiet_vault_is_still_read_again_in_time() {
    let scratch = scratch(40);
    codex_threads(&scratch, 3);
    let now = SystemClock.now();
    tick(&scratch, now);
    let (_, idle) = tick(&scratch, now.add_seconds(30));
    assert_eq!(idle.vault_reads(), 0, "{idle:?}");

    let (_, due) = tick(&scratch, now.add_seconds(DELIVERY_RECHECK_S));
    assert!(due.reductions >= 1, "{due:?}");
    let (_, idle) = tick(&scratch, now.add_seconds(DELIVERY_RECHECK_S + 30));
    assert_eq!(idle.vault_reads(), 0, "{idle:?}");

    let mut pulse = support::valid_event("pulse.session");
    pulse["project"] = serde_json::json!(workload::PROJECT);
    pulse["id"] = serde_json::json!(ulid::Ulid::generate().to_string());
    pulse["seq"] = serde_json::json!(900_000);
    let pulse = support::parse_value(&pulse).expect("pulse");
    support::append_event_to_vault(scratch.service.vault(), &pulse, 1).expect("append pulse");
    let (_, changed) = tick(&scratch, now.add_seconds(DELIVERY_RECHECK_S + 60));
    assert!(changed.reductions >= 1, "{changed:?}");

    let (_, idle) = tick(&scratch, now.add_seconds(DELIVERY_RECHECK_S + 90));
    assert_eq!(idle.vault_reads(), 0, "{idle:?}");
    let session = RuntimeState::load(scratch.service.local(), scratch.service.vault())
        .expect("runtime")
        .sessions
        .keys()
        .next()
        .cloned()
        .expect("a session");
    assert!(
        agendar_core::runtime::steward::record_session_terminal(
            &scratch.service,
            &session,
            "term-1"
        )
        .expect("record terminal")
    );
    let (_, local) = tick(&scratch, now.add_seconds(DELIVERY_RECHECK_S + 120));
    assert!(local.reductions >= 1, "{local:?}");
    assert_eq!(runs(&scratch), 0, "nothing was ever queued");
}

#[test]
#[ignore = "release-mode timing; prints the tick time per Codex thread count"]
fn steward_tick_timings() {
    let features: usize = std::env::var("STEWARD_SCALING_FEATURES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(2500);
    for threads in [1_usize, 5, 20] {
        let scratch = scratch(features);
        codex_threads(&scratch, threads);
        let events = scratch
            .service
            .refresh(SystemClock.now(), false)
            .expect("refresh")
            .events
            .len();
        let now = SystemClock.now();
        let mut line = format!("{events} events, {threads:>2} codex threads:");
        for (label, at) in [("first", 0), ("idle", 30), ("idle", 60)] {
            let start = Instant::now();
            let (_, done) = tick(&scratch, now.add_seconds(at));
            line.push_str(&format!(
                " {label} {:.1} ms (index {}, reduce {}, runtime {}, ps {})",
                start.elapsed().as_secs_f64() * 1000.0,
                done.index_loads,
                done.reductions,
                done.runtime_loads,
                done.process_scans
            ));
        }
        println!("{line}");
    }
}
