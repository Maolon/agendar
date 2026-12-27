use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::*;

const LOCAL: &str = "host-local";

fn clouddocs_vault(root: &Path) -> PathBuf {
    let vault = root
        .join("Library")
        .join("Mobile Documents")
        .join("com~apple~CloudDocs")
        .join("AgendarVault");
    fs::create_dir_all(&vault).expect("create simulated icloud vault");
    vault
}

fn host_dir(vault: &Path, project: &str, host: &str) -> PathBuf {
    let dir = vault.join("projects").join(project).join(host);
    fs::create_dir_all(&dir).expect("host dir");
    dir
}

fn write_aged(path: &Path, body: &str, secs_ago: u64) {
    fs::write(path, body).expect("write");
    let when = SystemTime::now() - Duration::from_secs(secs_ago);
    File::options()
        .write(true)
        .open(path)
        .expect("open for mtime")
        .set_modified(when)
        .expect("set mtime");
}

fn targets(candidates: &[Candidate]) -> Vec<String> {
    candidates
        .iter()
        .map(|candidate| {
            let host = candidate
                .target
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let file = candidate
                .target
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            format!("{host}/{file}")
        })
        .collect()
}

fn far_deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[test]
fn operator_name_detection_covers_base_and_segments_only() {
    assert!(is_operator_stream("operator.jsonl"));
    assert!(is_operator_stream("operator.2.jsonl"));
    assert!(is_operator_stream("operator.17.jsonl"));
    assert!(!is_operator_stream("operator.x.jsonl"));
    assert!(!is_operator_stream("operator..jsonl"));
    assert!(!is_operator_stream("operators.jsonl"));
    assert!(!is_operator_stream("agent-codex.jsonl"));
    assert!(!is_operator_stream("operator.json"));
    assert!(is_event_file_name("a.jsonl"));
    assert!(!is_event_file_name(".jsonl"));
    assert!(!is_event_file_name("a.png"));
}

#[test]
fn candidates_prioritize_operator_then_stubs_then_newest_remote_streams() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let local = host_dir(&vault, "demo", LOCAL);
    let host_b = host_dir(&vault, "demo", "host-b");
    let host_c = host_dir(&vault, "other", "host-c");

    write_aged(&local.join("operator.jsonl"), "{}\n", 0);
    write_aged(&local.join(".agent-x.jsonl.icloud"), "stub", 0);
    write_aged(&host_b.join("operator.jsonl"), "{}\n", 600);
    write_aged(&host_b.join("agent-codex.jsonl"), "{}\n", 300);
    write_aged(&host_b.join("agent-claude.jsonl"), "{}\n", 10);
    write_aged(&host_c.join(".operator.2.jsonl.icloud"), "stub", 900);
    write_aged(&host_c.join(".agent-claude.jsonl.icloud"), "stub", 1200);
    let blobs = host_b.join("blobs");
    fs::create_dir_all(&blobs).expect("blobs");
    write_aged(&blobs.join(".abc.png.icloud"), "stub", 0);
    write_aged(&blobs.join("def.jsonl"), "{}\n", 0);
    write_aged(&host_b.join("notes.md"), "x", 0);
    write_aged(&host_b.join(".DS_Store"), "x", 0);
    write_aged(&host_c.join(".photo.png.icloud"), "stub", 0);
    write_aged(&vault.join("vault.json"), "{}", 0);

    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);
    assert_eq!(
        targets(&candidates),
        [
            "host-b/operator.jsonl",
            "host-c/operator.2.jsonl",
            "host-c/agent-claude.jsonl",
            "host-b/agent-claude.jsonl",
            "host-b/agent-codex.jsonl",
        ]
    );

    let stubbed = &candidates[1];
    assert!(stubbed.operator && stubbed.unmaterialized);
    assert_eq!(
        stubbed.stub.as_deref(),
        Some(host_c.join(".operator.2.jsonl.icloud").as_path())
    );
    assert_eq!(stubbed.target, host_c.join("operator.2.jsonl"));
    assert!(!candidates[0].unmaterialized);
    assert!(candidates[0].stub.is_none());
    assert!(
        candidates
            .iter()
            .all(|candidate| !candidate.target.starts_with(&local)
                && !candidate.target.starts_with(&blobs)),
        "local host and blobs/ never nudged: {candidates:?}"
    );
}

#[test]
fn candidates_are_truncated_to_max_files_keeping_priority() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    for i in 0..30 {
        write_aged(&host_b.join(format!("agent-{i}.jsonl")), "{}\n", 100 + i);
    }
    write_aged(&host_b.join(".agent-stub.jsonl.icloud"), "stub", 5_000);
    write_aged(&host_b.join("operator.jsonl"), "{}\n", 9_000);

    let candidates = collect_remote_event_candidates(&vault, LOCAL, 4);
    assert_eq!(
        targets(&candidates),
        [
            "host-b/operator.jsonl",
            "host-b/agent-stub.jsonl",
            "host-b/agent-0.jsonl",
            "host-b/agent-1.jsonl",
        ]
    );
    assert!(collect_remote_event_candidates(&vault, LOCAL, 0).is_empty());
}

#[test]
fn a_stub_and_its_materialized_file_yield_one_candidate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    write_aged(&host_b.join(".operator.jsonl.icloud"), "stub", 0);
    write_aged(&host_b.join("operator.jsonl"), "{}\n", 0);
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);
    assert_eq!(targets(&candidates), ["host-b/operator.jsonl"]);
}

#[test]
fn a_vault_without_projects_has_no_candidates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    assert!(collect_remote_event_candidates(&vault, LOCAL, 16).is_empty());
    assert!(collect_remote_event_candidates(&dir.path().join("missing"), LOCAL, 16).is_empty());
}

#[cfg(unix)]
#[test]
fn symlinks_are_skipped_at_every_level() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let outside = dir.path().join("outside");
    let outside_host = outside.join("host-z");
    fs::create_dir_all(&outside_host).expect("outside host");
    write_aged(&outside_host.join("operator.jsonl"), "{}\n", 0);
    write_aged(&outside.join("operator.jsonl"), "{}\n", 0);

    fs::create_dir_all(vault.join("projects")).expect("projects");
    symlink(&outside, vault.join("projects/linked-project")).expect("link project");
    let host_b = host_dir(&vault, "demo", "host-b");
    symlink(&outside_host, vault.join("projects/demo/linked-host")).expect("link host");
    symlink(
        outside.join("operator.jsonl"),
        host_b.join("operator.jsonl"),
    )
    .expect("link file");
    write_aged(&host_b.join("agent.jsonl"), "{}\n", 0);

    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);
    assert_eq!(targets(&candidates), ["host-b/agent.jsonl"]);
}

struct FakeNudger<F: FnMut(&Candidate) -> Nudged> {
    effect: F,
    seen: Vec<PathBuf>,
}

impl<F: FnMut(&Candidate) -> Nudged> Nudger for FakeNudger<F> {
    fn nudge(&mut self, candidate: &Candidate) -> Nudged {
        self.seen.push(candidate.target.clone());
        (self.effect)(candidate)
    }
}

fn fake<F: FnMut(&Candidate) -> Nudged>(effect: F) -> FakeNudger<F> {
    FakeNudger {
        effect,
        seen: Vec::new(),
    }
}

const ACCEPTED: Nudged = Nudged {
    accepted: true,
    pending: false,
};

#[test]
fn a_stub_materialized_by_the_nudge_counts_as_changed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    write_aged(&host_b.join(".operator.jsonl.icloud"), "stub", 0);
    write_aged(&host_b.join("agent.jsonl"), "{}\n", 0);
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);

    let mut nudger = fake(|candidate| {
        if let Some(stub) = &candidate.stub {
            fs::remove_file(stub).expect("drop stub");
            fs::write(&candidate.target, "{\"answer\":1}\n").expect("materialize");
        }
        ACCEPTED
    });
    let report = run_nudge(
        &candidates,
        far_deadline(),
        &mut nudger,
        Duration::from_millis(5),
    );
    assert_eq!(
        report,
        NudgeReport {
            candidates: 2,
            nudged: 2,
            changed: 1,
            timed_out: false,
        }
    );
    assert_eq!(nudger.seen[0], host_b.join("operator.jsonl"));
}

#[test]
fn a_download_landing_while_the_pass_waits_counts_as_changed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    let target = host_b.join("operator.jsonl");
    write_aged(&target, "{}\n", 60);
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);

    let mut nudger = fake(|_| Nudged {
        accepted: true,
        pending: true,
    });
    let writer_target = target.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        fs::write(&writer_target, "{}\n{\"answer\":1}\n").expect("append");
    });
    let started = Instant::now();
    let report = run_nudge(
        &candidates,
        far_deadline(),
        &mut nudger,
        Duration::from_millis(10),
    );
    writer.join().expect("writer");
    assert_eq!(report.changed, 1);
    assert!(!report.timed_out);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the pass ends as soon as the watched download lands"
    );
}

#[test]
fn a_download_that_never_lands_stops_at_the_deadline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    write_aged(&host_b.join(".operator.jsonl.icloud"), "stub", 0);
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);

    let mut nudger = fake(|_| ACCEPTED);
    let timeout = Duration::from_millis(200);
    let started = Instant::now();
    let report = run_nudge(
        &candidates,
        started + timeout,
        &mut nudger,
        Duration::from_millis(20),
    );
    let elapsed = started.elapsed();
    assert_eq!(report.nudged, 1);
    assert_eq!(report.changed, 0);
    assert!(report.timed_out, "an offline bird must not hold the pass");
    assert!(elapsed >= timeout, "waited for the download: {elapsed:?}");
    assert!(
        elapsed < timeout + Duration::from_millis(500),
        "bounded by the deadline: {elapsed:?}"
    );
}

#[test]
fn a_hung_provider_leaves_later_candidates_unnudged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    for i in 0..5 {
        write_aged(&host_b.join(format!("agent-{i}.jsonl")), "{}\n", i);
    }
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);
    let mut nudger = fake(|_| {
        std::thread::sleep(Duration::from_millis(120));
        ACCEPTED
    });
    let started = Instant::now();
    let report = run_nudge(
        &candidates,
        started + Duration::from_millis(100),
        &mut nudger,
        Duration::from_millis(10),
    );
    assert_eq!(report.candidates, 5);
    assert_eq!(report.nudged, 1);
    assert_eq!(nudger.seen.len(), 1);
    assert!(report.timed_out);
}

#[test]
fn rejected_or_current_items_are_not_waited_for() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    write_aged(&host_b.join(".operator.jsonl.icloud"), "stub", 0);
    write_aged(&host_b.join("agent.jsonl"), "{}\n", 0);
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);

    let mut nudger = fake(|candidate| Nudged {
        accepted: candidate.stub.is_none(),
        pending: false,
    });
    let started = Instant::now();
    let report = run_nudge(
        &candidates,
        started + Duration::from_secs(10),
        &mut nudger,
        Duration::from_millis(10),
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        report,
        NudgeReport {
            candidates: 2,
            nudged: 1,
            changed: 0,
            timed_out: false,
        }
    );
}

#[test]
fn an_expired_deadline_nudges_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    write_aged(&host_b.join("operator.jsonl"), "{}\n", 0);
    let candidates = collect_remote_event_candidates(&vault, LOCAL, 16);
    let mut nudger = fake(|_| ACCEPTED);
    let report = run_nudge(&candidates, Instant::now(), &mut nudger, Duration::ZERO);
    assert_eq!(report.nudged, 0);
    assert!(report.timed_out);
    assert!(nudger.seen.is_empty());

    let (collected, stopped) =
        collect_until(&vault, LOCAL, 16, Instant::now(), &mut NudgeHistory::new());
    assert!(collected.is_empty());
    assert!(stopped, "an expired deadline stops the walk");
}

#[test]
fn the_public_nudge_is_a_noop_outside_clouddocs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = dir.path().join("AgendarVault");
    let host_b = vault.join("projects/demo/host-b");
    fs::create_dir_all(&host_b).expect("host dir");
    fs::write(host_b.join("operator.jsonl"), "{}\n").expect("write");
    let report = nudge_remote_events(&vault, LOCAL, DEFAULT_NUDGE_FILES, Duration::from_secs(1));
    assert_eq!(report, NudgeReport::default());
}

#[test]
fn the_public_nudge_is_bounded_and_leaves_files_untouched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    let operator = host_b.join("operator.jsonl");
    let stub = host_b.join(".agent.jsonl.icloud");
    write_aged(&operator, "{}\n", 30);
    write_aged(&stub, "stub", 30);
    let local = host_dir(&vault, "demo", LOCAL);
    write_aged(&local.join("operator.jsonl"), "{}\n", 30);
    let before = fs::metadata(&operator).expect("meta").modified().ok();

    let timeout = Duration::from_millis(750);
    let started = Instant::now();
    let report = nudge_remote_events(&vault, LOCAL, DEFAULT_NUDGE_FILES, timeout);
    assert!(
        started.elapsed() < timeout + Duration::from_secs(1),
        "bounded by its timeout"
    );
    if cfg!(target_os = "macos") {
        assert_eq!(report.candidates, 2);
        assert_eq!(report.changed, 0);
    } else {
        assert_eq!(report, NudgeReport::default());
    }
    assert_eq!(fs::read_to_string(&operator).expect("read"), "{}\n");
    assert_eq!(
        fs::metadata(&operator).expect("meta").modified().ok(),
        before
    );
    assert_eq!(fs::read(&stub).expect("stub"), b"stub");
    assert!(!host_b.join("agent.jsonl").exists());
}

#[test]
fn older_streams_get_their_turn_over_successive_passes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    for i in 0..40 {
        write_aged(
            &host_b.join(format!("agent-{i:02}.jsonl")),
            "{}\n",
            100 + i * 60,
        );
    }
    let mut history = NudgeHistory::new();
    let mut nudged = std::collections::HashSet::new();
    for pass in 0..3 {
        let picked = collect_rotating(&vault, LOCAL, 16, &mut history);
        assert_eq!(picked.len(), 16, "pass {pass}");
        nudged.extend(targets(&picked));
    }
    assert_eq!(
        nudged.len(),
        40,
        "every stream nudged within ceil(40/16) passes"
    );
    assert!(
        nudged.contains("host-b/agent-39.jsonl"),
        "the stalest stream is reached"
    );
}

#[test]
fn operator_streams_keep_priority_while_the_rest_rotate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    let host_b = host_dir(&vault, "demo", "host-b");
    write_aged(&host_b.join("operator.jsonl"), "{}\n", 9_000);
    for i in 0..10 {
        write_aged(&host_b.join(format!("agent-{i}.jsonl")), "{}\n", 100 + i);
    }
    let mut history = NudgeHistory::new();
    let first = targets(&collect_rotating(&vault, LOCAL, 4, &mut history));
    let second = targets(&collect_rotating(&vault, LOCAL, 4, &mut history));
    assert_eq!(first[0], "host-b/operator.jsonl");
    assert_eq!(second[0], "host-b/operator.jsonl");
    for target in &second[1..] {
        assert!(
            !first.contains(target),
            "{target} repeated: {first:?} {second:?}"
        );
    }
}

#[test]
fn a_large_first_tier_cannot_starve_the_others() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = clouddocs_vault(dir.path());
    for i in 0..20 {
        let host = host_dir(&vault, "demo", &format!("host-{i:02}"));
        write_aged(&host.join("operator.jsonl"), "{}\n", 10 + i);
    }
    let lone = host_dir(&vault, "demo", "host-z");
    write_aged(&lone.join("agent-old.jsonl"), "{}\n", 50_000);

    let mut history = NudgeHistory::new();
    let first = targets(&collect_rotating(&vault, LOCAL, 8, &mut history));
    assert!(
        first.iter().all(|t| t.ends_with("/operator.jsonl")),
        "{first:?}"
    );
    let reached = (0..2).any(|_| {
        targets(&collect_rotating(&vault, LOCAL, 8, &mut history))
            .contains(&"host-z/agent-old.jsonl".to_owned())
    });
    assert!(reached, "a fair slot reaches the lower tier");
}
