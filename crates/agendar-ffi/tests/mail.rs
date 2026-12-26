#![forbid(unsafe_code)]

use std::fs;

use agendar_core::model::{
    BlobExt, Domain, EventId, Harness, MailArtifact as CoreArtifact, ProjectDeclared, ProjectSlug,
    PulseEvidence, ReportKind, SessionId,
};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::{ReportDraft, Service};
use agendar_core::vault::Clock as _;
use agendar_core::vault::blob_relative_path;
use agendar_core::vault::blobs::put_blob;
use agendar_ffi::{
    Attachment, DemoText, HTML_REPORT_MAX_BYTES, MailArtifact, MailImageUpload, MailThreadStatus,
    REPORT_TEXT_MAX_BYTES, Session, TEXT_MAX_BYTES,
};

const PROJECT: &str = "mobile";

fn open_pair() -> (tempfile::TempDir, Service, Session, SessionId) {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let mac_data = temp.path().join("mac-data");
    let ios_data = temp.path().join("ios-data");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&vault).expect("vault");
    fs::create_dir_all(&mac_data).expect("mac-data");
    fs::create_dir_all(&ios_data).expect("ios-data");
    fs::create_dir_all(&repo).expect("repo");
    let (mac, _) = Service::init(&vault, &mac_data).expect("init mac");
    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    let pid = std::process::id();
    let session = register_session(
        &mac,
        SessionRegistration {
            project: slug.clone(),
            harness: Harness::Generic,
            harness_session_id: "ffi-mail-test".to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo,
            terminal_id: None,
        },
    )
    .expect("register session");
    let patch: ProjectDeclared = serde_json::from_value(serde_json::json!({
        "title": "Mobile",
        "brief": "iOS threads test",
        "goal": "Threads on iPhone"
    }))
    .expect("project patch");
    mac.declare_project(&slug, &session, patch, None)
        .expect("declare project");
    let mobile = Session::open(
        vault.to_string_lossy().into_owned(),
        ios_data.to_string_lossy().into_owned(),
    )
    .expect("open mobile session");
    (temp, mac, mobile, session)
}

#[test]
fn mobile_reads_and_writes_threads_with_images_reports_diffs_and_decisions() {
    let (_temp, mac, mobile, session) = open_pair();
    let slug = ProjectSlug::parse(PROJECT).expect("slug");

    let report_bytes = b"# iOS Plan\n\nLooks great.\n";
    let report_blob = put_blob(
        mac.vault(),
        mac.local(),
        &slug,
        mac.host(),
        BlobExt::Md,
        &mut &report_bytes[..],
    )
    .expect("report blob");
    let published = mac
        .publish_report(
            &slug,
            &session,
            None,
            ReportDraft {
                title: "iOS Plan".to_owned(),
                summary: "Architecture overview".to_owned(),
                report: report_blob,
                kind: Some(ReportKind::Proposal),
                domain: Some(Domain::Arch),
                assets: Vec::new(),
            },
            None,
        )
        .expect("publish report");
    let report_id = published["event_id"]
        .as_str()
        .expect("report id")
        .to_owned();

    let node = agendar_core::model::NodePath::parse("ios/threads").expect("node");
    let feature: agendar_core::model::PlanFeature = serde_json::from_value(serde_json::json!({
        "title": "iOS Threads",
        "slice": "s0",
        "demo_kind": "screenshot",
        "depends_on": []
    }))
    .expect("feature");
    mac.declare_feature(&slug, &session, node.clone(), feature, None)
        .expect("declare feature");
    let asked = mac
        .ask(
            &slug,
            &session,
            &node,
            serde_json::from_value(serde_json::json!({
                "already_checked": [],
                "domain": "ux",
                "done_when": [{"id": "ui", "text": "Threads ship on iOS."}],
                "external": false,
                "on_timeout": {"kind": "hold"},
                "options": [
                    {"consequence": "Full feature set.", "external": false, "icon": "check", "id": "full", "label": "Full parity", "reversibility": "easy"},
                    {"consequence": "Smaller scope.", "external": false, "icon": "flag", "id": "mvp", "label": "MVP", "reversibility": "easy"}
                ],
                "question": "Full parity or MVP?",
                "reach": "local",
                "recommended": {"because": "Cleanest.", "confidence": "high", "option": "full"},
                "reversibility": "easy",
                "why_now": "Ready to build."
            }))
            .expect("card"),
            agendar_core::model::Mode::Ask,
            None,
        )
        .expect("ask");
    let ask_id = asked.ask_id.as_str().to_owned();

    mobile.refresh(2_000).expect("refresh");
    let reports = mobile.project_reports(PROJECT.to_owned()).expect("reports");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].id, report_id);
    assert_eq!(reports[0].kind.as_deref(), Some("proposal"));

    let write = mobile
        .mail_post(
            PROJECT.to_owned(),
            None,
            Some("ios/threads".to_owned()),
            "Please build this on iPhone".to_owned(),
            vec![MailImageUpload {
                data: b"\x89PNG\r\n\x1a\nfake-png".to_vec(),
                ext: "png".to_owned(),
                caption: Some("mockup".to_owned()),
            }],
            vec![report_id.clone()],
            vec![],
        )
        .expect("mobile mail_post");
    assert_eq!(write.thread_id, write.message_id);

    let thread_eid = EventId::parse(&write.thread_id).expect("thread id");
    let diff_art = mac
        .upload_diff_artifact(
            &slug,
            "FFI patch".to_owned(),
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2 @@\n-old\n+new\n+more\n",
        )
        .expect("diff art");
    let dec_art = mac
        .resolve_decision_artifact(&slug, &EventId::parse(&ask_id).expect("ask eid"))
        .expect("dec art");
    let check_art = CoreArtifact::Evidence {
        item: PulseEvidence::Check {
            label: "cargo test".to_owned(),
            passed: true,
            summary: Some("green".to_owned()),
        },
    };
    mac.mail_reply_agent(
        &slug,
        &session,
        &thread_eid,
        "On it — see diff and decision.".to_owned(),
        Vec::new(),
        vec![diff_art, dec_art, check_art],
        false,
        None,
    )
    .expect("agent reply");

    mobile.refresh(2_000).expect("refresh after agent reply");
    let threads = mobile.mail_threads(None, false).expect("mail_threads");
    assert_eq!(threads.len(), 1);
    let thread = &threads[0];
    assert_eq!(thread.project, PROJECT);
    assert_eq!(thread.step_title.as_deref(), Some("iOS Threads"));
    assert!(thread.needs_human_read);
    assert_eq!(thread.messages.len(), 2);
    assert_eq!(thread.messages[0].attachments.len(), 1);
    assert_eq!(thread.messages[0].artifacts.len(), 1);

    let MailArtifact::Report { ref file, .. } = thread.messages[0].artifacts[0] else {
        panic!("expected report artifact");
    };
    let report_text = mobile
        .mail_text_blob(PROJECT.to_owned(), file.clone())
        .expect("read report blob");
    assert_eq!(report_text.state, DemoText::Loaded);
    assert!(report_text.text.contains("# iOS Plan"));

    let reply_msg = &thread.messages[1];
    assert_eq!(reply_msg.artifacts.len(), 3);
    let MailArtifact::Diff {
        ref file,
        files,
        added,
        removed,
        ..
    } = reply_msg.artifacts[0]
    else {
        panic!("expected diff artifact");
    };
    assert_eq!((files, added, removed), (Some(1), Some(2), Some(1)));
    let diff_text = mobile
        .mail_text_blob(PROJECT.to_owned(), file.clone())
        .expect("read diff blob");
    assert_eq!(diff_text.state, DemoText::Loaded);
    assert!(diff_text.text.contains("+more"));

    let MailArtifact::Decision {
        ask_id: ref art_ask,
        is_open,
        ref need_id,
        ..
    } = reply_msg.artifacts[1]
    else {
        panic!("expected decision artifact");
    };
    assert_eq!(art_ask, &ask_id);
    assert!(is_open);
    assert_eq!(
        need_id.as_deref(),
        Some(format!("decide:{ask_id}").as_str())
    );

    mobile
        .mail_react(
            PROJECT.to_owned(),
            write.thread_id.clone(),
            reply_msg.id.clone(),
            "🔥".to_owned(),
            false,
        )
        .expect("react");
    mobile
        .mail_set_status(
            PROJECT.to_owned(),
            write.thread_id.clone(),
            MailThreadStatus::Resolved,
        )
        .expect("resolve");
    mobile.refresh(2_000).expect("refresh resolved");
    assert!(
        mobile
            .mail_threads(None, false)
            .expect("open only")
            .is_empty()
    );
    let all = mobile.mail_threads(None, true).expect("all threads");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].status, MailThreadStatus::Resolved);
    assert_eq!(all[0].messages[1].reactions[0].emoji, "🔥");
}

#[test]
fn mobile_marks_a_thread_read_for_every_device_once() {
    let (_temp, mac, mobile, session) = open_pair();
    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    let write = mobile
        .mail_post(
            PROJECT.to_owned(),
            None,
            None,
            "Is the build green?".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post");
    let thread_eid = EventId::parse(&write.thread_id).expect("thread id");
    mac.mail_ack_agent(&slug, &session, &thread_eid, None, None, None)
        .expect("ack");
    let reply = mac
        .mail_reply_agent(
            &slug,
            &session,
            &thread_eid,
            "Green on main.".to_owned(),
            Vec::new(),
            Vec::new(),
            false,
            None,
        )
        .expect("agent reply");
    let reply_id = reply["message_id"].as_str().expect("reply id").to_owned();

    mobile.refresh(2_000).expect("refresh");
    let thread = &mobile.mail_threads(None, false).expect("threads")[0];
    assert!(thread.needs_human_read);
    assert_eq!(
        thread.first_unread_message_id.as_deref(),
        Some(reply_id.as_str())
    );
    assert_eq!(thread.human_read_up_to, None);
    assert_eq!(thread.acked_by.len(), 1);
    assert_eq!(thread.acked_by[0].emoji, "👍");
    assert_eq!(thread.acked_by[0].session, session.as_str());
    let updated_at = thread.updated_at.clone();

    let marked = mobile
        .mail_mark_read(PROJECT.to_owned(), write.thread_id.clone(), None)
        .expect("mark read");
    assert!(marked.is_some(), "the first mark writes one line");
    assert_eq!(
        mobile
            .mail_mark_read(PROJECT.to_owned(), write.thread_id.clone(), None)
            .expect("again"),
        None,
        "already read: no write"
    );
    assert_eq!(
        mobile
            .mail_mark_read(
                PROJECT.to_owned(),
                write.thread_id.clone(),
                Some(write.message_id.clone()),
            )
            .expect("an earlier message"),
        None
    );

    mobile.refresh(2_000).expect("refresh after read");
    let thread = &mobile.mail_threads(None, false).expect("threads")[0];
    assert!(!thread.needs_human_read);
    assert_eq!(thread.first_unread_message_id, None);
    assert_eq!(thread.human_read_up_to.as_deref(), Some(reply_id.as_str()));
    assert_eq!(thread.status, MailThreadStatus::Open);
    assert_eq!(thread.updated_at, updated_at, "reading does not reorder");

    let state = mac
        .export_state(agendar_core::vault::SystemClock.now())
        .expect("mac state");
    let seen = &state.projects[&slug].mail[&thread_eid];
    assert!(!seen.needs_human_read);
    assert_eq!(state.projects[&slug].summary.mail_unread_replies, 0);

    let bad = mobile
        .mail_mark_read(
            PROJECT.to_owned(),
            write.thread_id.clone(),
            Some("nope".to_owned()),
        )
        .expect_err("an invalid id");
    let agendar_ffi::FfiError::Core { detail, field, .. } = bad else {
        panic!("expected a core error, got {bad:?}");
    };
    assert_eq!(detail.as_deref(), Some("invalid_event_id"));
    assert_eq!(field.as_deref(), Some("/read_up_to"));
}

#[test]
fn mobile_tags_threads_and_reads_the_vocabulary() {
    let (_temp, mac, mobile, _session) = open_pair();
    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    let post = |body: &str| {
        mobile
            .mail_post(
                PROJECT.to_owned(),
                None,
                None,
                body.to_owned(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
            .expect("post")
            .thread_id
    };
    let first = post("Ship the build.");
    let second = post("Fix the iOS layout.");
    assert!(
        mobile
            .mail_tags(PROJECT.to_owned())
            .expect("empty vocab")
            .is_empty()
    );

    let written = mobile
        .mail_set_tags(
            PROJECT.to_owned(),
            first.clone(),
            vec!["#Build".to_owned(), "iOS".to_owned()],
        )
        .expect("tag first");
    let written = written.expect("the first set writes one line");
    EventId::parse(&written).expect("an event id");
    assert_eq!(
        mobile
            .mail_set_tags(
                PROJECT.to_owned(),
                first.clone(),
                vec!["build".to_owned(), "ios".to_owned()],
            )
            .expect("same set"),
        None,
        "the same set writes nothing"
    );
    assert!(
        mobile
            .mail_set_tags(PROJECT.to_owned(), second.clone(), vec!["ios".to_owned()])
            .expect("tag second")
            .is_some()
    );
    mobile
        .mail_set_status(
            PROJECT.to_owned(),
            second.clone(),
            MailThreadStatus::Resolved,
        )
        .expect("resolve second");

    mobile.refresh(2_000).expect("refresh");
    let threads = mobile.mail_threads(None, true).expect("threads");
    let tagged = threads
        .iter()
        .find(|thread| thread.id == first)
        .expect("first thread");
    assert_eq!(tagged.tags, vec!["build".to_owned(), "ios".to_owned()]);
    assert_eq!(tagged.tags_by.as_deref(), Some("human"));

    let state = mac
        .export_state(agendar_core::vault::SystemClock.now())
        .expect("mac state");
    let project = &state.projects[&slug];
    let tagged_at = |id: &str| {
        project.mail[&EventId::parse(id).expect("id")]
            .tagged_at
            .expect("tagged")
            .to_string()
    };
    let vocab = mobile.mail_tags(PROJECT.to_owned()).expect("vocab");
    let names: Vec<&str> = vocab.iter().map(|tag| tag.tag.as_str()).collect();
    assert_eq!(names, ["ios", "build"], "most used first");
    assert_eq!(vocab[0].threads, 2);
    assert_eq!(vocab[0].open_threads, 1, "the resolved thread is not open");
    assert_eq!(vocab[0].last_used_at, tagged_at(&second));
    assert_eq!(vocab[1].threads, 1);
    assert_eq!(vocab[1].open_threads, 1);
    assert_eq!(vocab[1].last_used_at, tagged_at(&first));

    assert!(
        mobile
            .mail_set_tags(PROJECT.to_owned(), first.clone(), Vec::new())
            .expect("clear")
            .is_some()
    );
    mobile.refresh(2_000).expect("refresh after clear");
    let cleared = mobile.mail_threads(None, true).expect("threads");
    let cleared = cleared
        .iter()
        .find(|thread| thread.id == first)
        .expect("first thread");
    assert!(cleared.tags.is_empty());
    assert_eq!(cleared.tags_by.as_deref(), Some("human"));

    let untagged = mobile
        .mail_post(
            PROJECT.to_owned(),
            None,
            None,
            "Untagged.".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post untagged");
    mobile.refresh(2_000).expect("refresh untagged");
    let threads = mobile.mail_threads(None, true).expect("threads");
    let plain = threads
        .iter()
        .find(|thread| thread.id == untagged.thread_id)
        .expect("untagged thread");
    assert!(plain.tags.is_empty());
    assert_eq!(plain.tags_by, None);

    let bad = mobile
        .mail_set_tags(PROJECT.to_owned(), "nope".to_owned(), vec!["x".to_owned()])
        .expect_err("an invalid thread id");
    let agendar_ffi::FfiError::Core { field, .. } = bad else {
        panic!("expected a core error, got {bad:?}");
    };
    assert_eq!(field.as_deref(), Some("/thread_id"));
}

fn report_attachment(mac: &Service, ext: BlobExt, bytes: &[u8]) -> Attachment {
    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    let blob = put_blob(
        mac.vault(),
        mac.local(),
        &slug,
        mac.host(),
        ext,
        &mut &bytes[..],
    )
    .expect("report blob");
    Attachment {
        path: blob_relative_path(&slug, &blob.host, &blob.sha256, blob.ext),
        sha256: blob.sha256.as_str().to_owned(),
        bytes: blob.bytes,
        ext: blob.ext.as_str().to_owned(),
    }
}

fn big_report(head: &str, tail: &str) -> String {
    let filler = "A".repeat(1_310_720);
    let text = format!("{head}{filler}{tail}");
    assert!(text.len() as u64 > TEXT_MAX_BYTES);
    text
}

#[test]
fn self_contained_html_reports_over_one_mib_load_up_to_their_cap() {
    let (_temp, mac, mobile, _session) = open_pair();
    let html = big_report(
        "<!doctype html><html><body><h1>Report</h1><img src=\"data:image/png;base64,",
        "\"></body></html>\n",
    );
    let file = report_attachment(&mac, BlobExt::Html, html.as_bytes());

    let read = mobile
        .mail_text_blob(PROJECT.to_owned(), file.clone())
        .expect("read html report");
    assert_eq!(read.state, DemoText::Loaded);
    assert_eq!(read.text, html);

    let over = Attachment {
        bytes: HTML_REPORT_MAX_BYTES + 1,
        ..file
    };
    let read = mobile
        .mail_text_blob(PROJECT.to_owned(), over)
        .expect("read oversized html report");
    assert_eq!(read.state, DemoText::TooLarge);
    assert_eq!(read.text, "");
}

#[test]
fn markdown_reports_over_one_mib_load_up_to_their_cap() {
    let (_temp, mac, mobile, _session) = open_pair();
    let md = big_report("# Long report\n\n", "\n\nThe end.\n");
    let file = report_attachment(&mac, BlobExt::Md, md.as_bytes());

    let read = mobile
        .mail_text_blob(PROJECT.to_owned(), file.clone())
        .expect("read md report");
    assert_eq!(read.state, DemoText::Loaded);
    assert_eq!(read.text, md);

    let over = Attachment {
        bytes: REPORT_TEXT_MAX_BYTES + 1,
        ..file
    };
    let read = mobile
        .mail_text_blob(PROJECT.to_owned(), over)
        .expect("read oversized md report");
    assert_eq!(read.state, DemoText::TooLarge);
    assert_eq!(read.text, "");
}
