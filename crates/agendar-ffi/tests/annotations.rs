#![forbid(unsafe_code)]

use std::fs;

use agendar_core::model::{
    AnnotationReplyItem as CoreReplyItem, AnnotationState as CoreState, BlobExt, Domain, EventId,
    Harness, MailArtifact as CoreArtifact, ProjectDeclared, ProjectSlug, ReportKind, SessionId,
};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::{ReportDraft, Service};
use agendar_core::vault::blobs::put_blob;
use agendar_ffi::{
    AnnotationState, AnnotationStatus, FfiError, MailArtifact, ReportAnnotation, Session,
    TextQuoteAnchor,
};

const PROJECT: &str = "mobile";
const REPORT: &str = "# 结论\n\n**Siri 新架构**需 `A17 Pro` 及以上芯片。\n";

fn open_pair() -> (tempfile::TempDir, Service, Session, SessionId) {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let ios_data = temp.path().join("ios-data");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&ios_data).expect("ios-data");
    fs::create_dir_all(&repo).expect("repo");
    let (mac, _) = Service::init(&vault, &temp.path().join("mac-data")).expect("init mac");
    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    let pid = std::process::id();
    let session = register_session(
        &mac,
        SessionRegistration {
            project: slug.clone(),
            harness: Harness::Generic,
            harness_session_id: "ffi-annotations-test".to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo,
            terminal_id: None,
        },
    )
    .expect("register session");
    let patch: ProjectDeclared = serde_json::from_value(serde_json::json!({
        "title": "Mobile", "brief": "Annotations test", "goal": "Highlights on iPhone"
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

fn note(quote: &str, text: &str) -> ReportAnnotation {
    ReportAnnotation {
        anchor: TextQuoteAnchor {
            block: "1".to_owned(),
            line: 3,
            quote: quote.to_owned(),
            prefix: String::new(),
            suffix: "及以上".to_owned(),
            section: vec!["结论".to_owned()],
        },
        text: text.to_owned(),
    }
}

#[test]
fn mobile_posts_annotations_and_reads_their_status() {
    let (_temp, mac, mobile, session) = open_pair();
    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    let blob = put_blob(
        mac.vault(),
        mac.local(),
        &slug,
        mac.host(),
        BlobExt::Md,
        &mut REPORT.as_bytes(),
    )
    .expect("report blob");
    let published = mac
        .publish_report(
            &slug,
            &session,
            None,
            ReportDraft {
                title: "Siri".to_owned(),
                summary: "Hardware floor".to_owned(),
                report: blob.clone(),
                kind: Some(ReportKind::Finding),
                domain: Some(Domain::Arch),
                assets: Vec::new(),
            },
            None,
        )
        .expect("publish report");
    let report_id = published["event_id"].as_str().expect("id").to_owned();

    mobile.refresh(2_000).expect("refresh");
    let doc = mobile
        .project_reports(PROJECT.to_owned())
        .expect("reports")
        .into_iter()
        .find(|report| report.id == report_id)
        .map(|_| agendar_core::vault::blob_relative_path(&slug, &blob.host, &blob.sha256, blob.ext))
        .expect("report listed");
    let doc = agendar_ffi::Attachment {
        path: doc,
        sha256: blob.sha256.as_str().to_owned(),
        bytes: blob.bytes,
        ext: "md".to_owned(),
    };

    let refused = mobile
        .mail_post_annotations(
            PROJECT.to_owned(),
            None,
            Some("批注 · Siri".to_owned()),
            String::new(),
            doc.clone(),
            Some(report_id.clone()),
            None,
            vec![report_id.clone()],
            vec![note("Siri 新架构需 A16", "Fabricated")],
        )
        .expect_err("fabricated quote");
    let FfiError::Core { code, detail, .. } = refused else {
        panic!("expected a validation failure, got {refused:?}");
    };
    assert_eq!(code, "E_VALIDATION");
    assert_eq!(detail.as_deref(), Some("annotation_quote_not_found"));

    let write = mobile
        .mail_post_annotations(
            PROJECT.to_owned(),
            None,
            Some("批注 · Siri".to_owned()),
            String::new(),
            doc.clone(),
            Some(report_id.clone()),
            None,
            vec![report_id.clone()],
            vec![
                note("Siri 新架构需 A17 Pro", "Only Pro?"),
                note("结论", "Vague heading"),
            ],
        )
        .expect("post annotations");

    let thread_id = EventId::parse(&write.thread_id).expect("thread id");
    let message_id = EventId::parse(&write.message_id).expect("message id");
    mac.mail_reply_agent(
        &slug,
        &session,
        &thread_id,
        String::new(),
        Vec::new(),
        vec![CoreArtifact::AnnotationReplies {
            to: message_id,
            items: vec![CoreReplyItem {
                n: 1,
                state: CoreState::Addressed,
                text: "Split standard and Pro.".to_owned(),
            }],
        }],
        false,
        None,
    )
    .expect("agent answers");

    mobile.refresh(2_000).expect("refresh after reply");
    let threads = mobile
        .mail_threads(Some(PROJECT.to_owned()), false)
        .expect("threads");
    let thread = threads
        .iter()
        .find(|thread| thread.id == write.thread_id)
        .expect("thread");
    assert_eq!(thread.subject.as_deref(), Some("批注 · Siri"));
    let posted = &thread.messages[0];
    assert!(matches!(posted.artifacts[0], MailArtifact::Report { .. }));
    let MailArtifact::Annotations {
        ref doc,
        ref report_id,
        ref items,
    } = posted.artifacts[1]
    else {
        panic!("expected annotations");
    };
    assert_eq!(doc.sha256, blob.sha256.as_str());
    assert_eq!(
        report_id.as_deref(),
        Some(published["event_id"].as_str().expect("id"))
    );
    assert_eq!(items[0].anchor.suffix, "及以上");
    let MailArtifact::AnnotationReplies { ref to, ref items } = thread.messages[1].artifacts[0]
    else {
        panic!("expected annotation replies");
    };
    assert_eq!(to, &write.message_id);
    assert_eq!(items[0].state, AnnotationState::Addressed);

    let view = mobile
        .report_annotations(PROJECT.to_owned(), blob.sha256.as_str().to_owned())
        .expect("report annotations");
    assert_eq!(view.doc_sha256, blob.sha256.as_str());
    assert_eq!(view.open_count, 1);
    assert_eq!(view.batches.len(), 1);
    let batch = &view.batches[0];
    assert_eq!(batch.thread_id, write.thread_id);
    assert_eq!(batch.author_role, "human");
    assert_eq!(batch.doc.path, doc.path);
    assert_eq!(batch.items[0].status, AnnotationStatus::Addressed);
    let reply = batch.items[0].reply.as_ref().expect("reply");
    assert_eq!(reply.text, "Split standard and Pro.");
    assert_eq!(reply.session, session.as_str());
    assert_eq!(batch.items[1].status, AnnotationStatus::Open);
    assert!(batch.items[1].reply.is_none());

    assert!(
        mobile
            .report_annotations(PROJECT.to_owned(), "not-a-sha".to_owned())
            .is_err()
    );
}
