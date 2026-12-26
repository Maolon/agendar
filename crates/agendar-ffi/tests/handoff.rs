#![forbid(unsafe_code)]

use std::fs;

use agendar_core::model::{Harness, ProjectDeclared, ProjectSlug, SessionId};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::{HandoffSpec, Service};
use agendar_ffi::{
    HandoffHumanAction, HandoffStatus, MailArtifact, MailThread, NewHandoff, NewThreadRef, Session,
};

const ALPHA: &str = "alpha";
const BETA: &str = "beta";

fn slug(name: &str) -> ProjectSlug {
    ProjectSlug::parse(name).expect("slug")
}

fn open_pair() -> (tempfile::TempDir, Service, Session, SessionId) {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let mac_data = temp.path().join("mac-data");
    let ios_data = temp.path().join("ios-data");
    let repo = temp.path().join("repo");
    for dir in [&vault, &mac_data, &ios_data, &repo] {
        fs::create_dir_all(dir).expect("dir");
    }
    let (mac, _) = Service::init(&vault, &mac_data).expect("init mac");
    let pid = std::process::id();
    let mut beta_session = None;
    for (project, title) in [(ALPHA, "Alpha app"), (BETA, "Beta service")] {
        let session = register_session(
            &mac,
            SessionRegistration {
                project: slug(project),
                harness: Harness::Generic,
                harness_session_id: format!("ffi-{project}"),
                pid,
                process_start: process_identity(pid).expect("process identity"),
                repo_root: repo.clone(),
                terminal_id: None,
            },
        )
        .expect("register session");
        let patch: ProjectDeclared = serde_json::from_value(serde_json::json!({
            "title": title, "brief": "Handoffs.", "goal": "Hand work over."
        }))
        .expect("patch");
        mac.declare_project(&slug(project), &session, patch, None)
            .expect("declare");
        if project == BETA {
            beta_session = Some(session);
        }
    }
    let mobile = Session::open(
        vault.to_string_lossy().into_owned(),
        ios_data.to_string_lossy().into_owned(),
    )
    .expect("open mobile");
    (temp, mac, mobile, beta_session.expect("beta session"))
}

fn find<'a>(threads: &'a [MailThread], id: &str) -> &'a MailThread {
    threads
        .iter()
        .find(|thread| thread.id == id)
        .expect("thread listed")
}

#[test]
fn the_owner_links_threads_hands_work_over_and_stops_it_from_the_phone() {
    let (_temp, mac, mobile, beta_agent) = open_pair();
    let b = mobile
        .mail_post(
            BETA.to_owned(),
            None,
            None,
            "Auth API latency".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .expect("beta thread")
        .thread_id;
    let a = mobile
        .mail_post_with_links(
            ALPHA.to_owned(),
            None,
            None,
            "Login is slow".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![NewThreadRef {
                project: BETA.to_owned(),
                thread_id: b.clone(),
            }],
            None,
        )
        .expect("alpha thread linking beta")
        .thread_id;
    let handed = mobile
        .mail_post_with_links(
            ALPHA.to_owned(),
            Some(a.clone()),
            None,
            "Beta, please cache the token".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some(NewHandoff {
                to_project: BETA.to_owned(),
                to_thread: b.clone(),
                max_hops: Some(2),
                in_reply_to: None,
                target_session: None,
            }),
        )
        .expect("handoff")
        .message_id;

    mobile.refresh(2_000).expect("refresh");
    let threads = mobile.mail_threads(None, true).expect("threads");
    let alpha = find(&threads, &a);
    assert!(matches!(
        &alpha.messages[0].artifacts[0],
        MailArtifact::ThreadRef { project, thread_id, title: Some(title) }
            if project == BETA && thread_id == &b && title == "Auth API latency"
    ));
    let MailArtifact::Handoff {
        handoff_id,
        to_project_title,
        hop,
        max_hops,
        status,
        ..
    } = &alpha.messages[1].artifacts[0]
    else {
        panic!("handoff artifact: {:?}", alpha.messages[1].artifacts);
    };
    assert_eq!(handoff_id, &handed);
    assert_eq!(to_project_title, "Beta service");
    assert_eq!((*hop, *max_hops), (1, 2));
    assert_eq!(
        *status,
        HandoffStatus::Waiting,
        "the owner's handoff waits at once"
    );
    assert_eq!(alpha.outgoing_handoffs.len(), 1);
    let beta = find(&threads, &b);
    assert_eq!(beta.referenced_by.len(), 1);
    assert_eq!(beta.referenced_by[0].thread_id, a);
    assert!(beta.referenced_by[0].by_owner);
    assert_eq!(beta.incoming_handoffs[0].id, handed);
    assert!(beta.incoming_handoffs[0].from_owner);
    assert!(beta.needs_peer_handoff);
    assert!(!alpha.has_pending_handoff_approval);

    let answer = mac
        .mail_handoff_send_agent(
            &slug(BETA),
            &beta_agent,
            &agendar_core::model::EventId::parse(&b).expect("b"),
            HandoffSpec {
                in_reply_to: Some(agendar_core::model::EventId::parse(&handed).expect("h")),
                ..HandoffSpec::default()
            },
            "Cached; retest please".to_owned(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .expect("answer");
    let answer_id = answer["handoff_id"].as_str().expect("answer id").to_owned();
    let stopped = mobile
        .mail_handoff_action(
            BETA.to_owned(),
            answer_id.clone(),
            HandoffHumanAction::Stop,
            Some("Enough".to_owned()),
            None,
        )
        .expect("stop");
    assert!(stopped.is_some());
    assert!(
        mobile
            .mail_handoff_action(
                BETA.to_owned(),
                answer_id,
                HandoffHumanAction::Stop,
                None,
                None
            )
            .expect("stop again")
            .is_none(),
        "a stopped chain writes nothing more"
    );
    mobile.refresh(2_000).expect("refresh after stop");
    let threads = mobile.mail_threads(None, true).expect("threads");
    let alpha = find(&threads, &a);
    assert!(
        alpha
            .incoming_handoffs
            .iter()
            .chain(&alpha.outgoing_handoffs)
            .all(|handoff| handoff.status == HandoffStatus::Stopped)
    );
    assert_eq!(alpha.incoming_handoffs[0].note.as_deref(), Some("Enough"));
    assert!(!alpha.needs_peer_handoff);

    let refused = mobile
        .mail_post_with_links(
            ALPHA.to_owned(),
            Some(a.clone()),
            None,
            "Loop".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some(NewHandoff {
                to_project: ALPHA.to_owned(),
                to_thread: a,
                max_hops: None,
                in_reply_to: None,
                target_session: None,
            }),
        )
        .expect_err("self handoff");
    let agendar_ffi::FfiError::Core { code, detail, .. } = refused else {
        panic!("core error: {refused:?}");
    };
    assert_eq!(code, "E_VALIDATION");
    assert_eq!(detail.as_deref(), Some("mail_handoff_self"));
}
