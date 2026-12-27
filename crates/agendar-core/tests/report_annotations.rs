mod support;

use std::fs;
use std::path::Path;

use agendar_core::index::decode::{DECODER_VERSION, OlderReader, simulate_older_reader};
use agendar_core::index::open_index;
use agendar_core::model::{
    AnnotationReplyItem, AnnotationState, AnnotationStatus, BlobExt, BlobRef, Domain, Event,
    EventId, Harness, MailArtifact, ProjectDeclared, ProjectSlug, ReportAnnotation, ReportKind,
    SessionId, TextQuoteAnchor,
};
use agendar_core::runtime::HostIdentity;
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::{ReportDraft, Service};
use agendar_core::vault::blobs::put_blob;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

use support::{AGENT, OPERATOR, PROJECT, REF_ID};

const REPORT: &str = "# 结论\n\n## 硬件\n\n**Siri 新架构**需 `A17 Pro` 及以上芯片。\n\n- 标准版与 Pro 共用一套 [方案](https://example.com/plan)。\n";

fn slug() -> ProjectSlug {
    ProjectSlug::parse(PROJECT).expect("slug")
}

fn human() -> Value {
    json!({"role": "human"})
}

fn agent() -> Value {
    json!({"role": "agent", "agent": support::agent()})
}

fn decode(kind: &str, writer: &str, refs: Value, body: Value) -> agendar_core::Result<Event> {
    support::parse_value(&support::event(kind, body, refs, writer))
}

fn detail(result: agendar_core::Result<Event>) -> String {
    result
        .expect_err("refused")
        .detail()
        .unwrap_or_default()
        .to_owned()
}

fn wire_item(quote: &str) -> Value {
    json!({"anchor": {"block": "5.2", "line": 5, "quote": quote}, "text": "Why A17?"})
}

fn annotations_body(artifact: Value) -> Value {
    json!({"author": human(), "body": "", "artifacts": [artifact]})
}

fn annotations(items: Value) -> Value {
    json!({"kind": "annotations", "doc": support::blob(), "items": items})
}

fn replies(items: Value) -> Value {
    json!({"kind": "annotation_replies", "to": REF_ID, "items": items})
}

fn reply_body(artifact: Value) -> Value {
    json!({"thread_id": REF_ID, "author": agent(), "body": "", "artifacts": [artifact]})
}

fn causes() -> Value {
    json!({"causes": [REF_ID]})
}

#[test]
fn annotations_are_the_humans_and_answers_an_agents() {
    let posted = annotations_body(annotations(json!([wire_item("Siri 新架构需 A17 Pro")])));
    decode("mail.posted", OPERATOR, json!({}), posted).expect("the human annotates");
    let by_agent = json!({
        "thread_id": REF_ID, "author": agent(), "body": "",
        "artifacts": [annotations(json!([wire_item("Siri")]))],
    });
    assert_eq!(
        detail(decode("mail.posted", AGENT, causes(), by_agent)),
        "mail_annotation_author"
    );

    let answer = replies(json!([{"n": 1, "state": "addressed", "text": "Split the tiers."}]));
    decode("mail.posted", AGENT, causes(), reply_body(answer.clone())).expect("an agent answers");
    let by_human =
        json!({"thread_id": REF_ID, "author": human(), "body": "", "artifacts": [answer]});
    assert_eq!(
        detail(decode("mail.posted", OPERATOR, causes(), by_human)),
        "mail_annotation_author"
    );
}

#[test]
fn annotations_are_bounded_on_the_wire() {
    let refused = |artifact: Value| {
        detail(decode(
            "mail.posted",
            OPERATOR,
            json!({}),
            annotations_body(artifact),
        ))
    };
    assert_eq!(refused(annotations(json!([]))), "annotation_count");
    let many: Vec<Value> = (0..21).map(|_| wire_item("Siri")).collect();
    assert_eq!(refused(annotations(json!(many))), "annotation_count");
    assert_eq!(
        refused(annotations(json!([wire_item(&"长".repeat(201))]))),
        "length"
    );
    decode(
        "mail.posted",
        OPERATOR,
        json!({}),
        annotations_body(annotations(json!([wire_item(&"长".repeat(200))]))),
    )
    .expect("200 scalars, not bytes");
    assert_eq!(
        refused(annotations(json!([wire_item("  ")]))),
        "blank_string"
    );
    assert_eq!(
        refused(annotations(
            json!([{"anchor": {"block": "5/2", "line": 5, "quote": "x"}, "text": "t"}])
        )),
        "annotation_block"
    );
    assert_eq!(
        refused(annotations(
            json!([{"anchor": {"block": "5", "line": 0, "quote": "x"}, "text": "t"}])
        )),
        "line_out_of_range"
    );
    assert_eq!(
        refused(annotations(
            json!([{"anchor": {"block": "5", "line": 1, "quote": "x", "prefix": "p".repeat(33)}, "text": "t"}])
        )),
        "length"
    );
    assert_eq!(
        refused(annotations(
            json!([{"anchor": {"block": "5", "line": 1, "quote": "x", "section": ["a", "b", "c", "d", "e", "f", "g"]}, "text": "t"}])
        )),
        "annotation_section_depth"
    );
    assert_eq!(
        refused(annotations(
            json!([{"anchor": {"block": "5", "line": 1, "quote": "x"}, "text": "t".repeat(301)}])
        )),
        "length"
    );
    let image_doc = json!({"kind": "annotations",
        "doc": {"host": support::HOST, "sha256": support::DIGEST, "ext": "png", "bytes": 10},
        "items": [wire_item("x")]});
    assert_eq!(refused(image_doc), "demo_extension_mismatch");
    let two = json!({"author": human(), "body": "", "artifacts": [
        annotations(json!([wire_item("a")])), annotations(json!([wire_item("b")])),
    ]});
    assert_eq!(
        detail(decode("mail.posted", OPERATOR, json!({}), two)),
        "mail_annotation_artifact_count"
    );
    let unknown = annotations_body(json!({"kind": "annotations", "doc": support::blob(),
        "items": [{"anchor": {"block": "5", "line": 1, "quote": "x", "color": "red"}, "text": "t"}]}));
    assert!(decode("mail.posted", OPERATOR, json!({}), unknown).is_err());
}

#[test]
fn answers_are_bounded_and_number_each_item_once() {
    let refused = |items: Value| {
        detail(decode(
            "mail.posted",
            AGENT,
            causes(),
            reply_body(replies(items)),
        ))
    };
    assert_eq!(refused(json!([])), "annotation_reply_count");
    assert_eq!(
        refused(json!([{"n": 0, "state": "addressed", "text": "x"}])),
        "annotation_n_out_of_range"
    );
    assert_eq!(
        refused(json!([{"n": 21, "state": "addressed", "text": "x"}])),
        "annotation_n_out_of_range"
    );
    assert_eq!(
        refused(json!([
            {"n": 1, "state": "addressed", "text": "x"},
            {"n": 1, "state": "declined", "text": "y"},
        ])),
        "annotation_n_duplicate"
    );
    assert_eq!(
        refused(json!([{"n": 1, "state": "addressed", "text": " "}])),
        "blank_string"
    );
    assert!(
        decode(
            "mail.posted",
            AGENT,
            causes(),
            reply_body(replies(json!([{"n": 1, "state": "done", "text": "x"}])))
        )
        .is_err(),
        "an unknown state is refused"
    );
}

fn register(service: &Service, repo: &Path, name: &str) -> SessionId {
    let pid = std::process::id();
    register_session(
        service,
        SessionRegistration {
            project: slug(),
            harness: Harness::Generic,
            harness_session_id: name.to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo.to_path_buf(),
            terminal_id: None,
        },
    )
    .expect("register")
}

fn declare(service: &Service, repo: &Path) -> SessionId {
    fs::create_dir_all(repo).expect("repo");
    let session = register(service, repo, "agent-one");
    let patch: ProjectDeclared = serde_json::from_value(json!({
        "title": "Annotations", "brief": "Reports with comments.", "goal": "Align on reports."
    }))
    .expect("project");
    service
        .declare_project(&slug(), &session, patch, None)
        .expect("declare");
    session
}

fn report_blob(service: &Service, text: &str) -> BlobRef {
    put_blob(
        service.vault(),
        service.local(),
        &slug(),
        service.host(),
        BlobExt::Md,
        &mut text.as_bytes(),
    )
    .expect("report blob")
}

fn publish(service: &Service, session: &SessionId, blob: &BlobRef) -> EventId {
    let published = service
        .publish_report(
            &slug(),
            session,
            None,
            ReportDraft {
                title: "Siri 硬件门槛".to_owned(),
                summary: "Which iPhones get the new Siri.".to_owned(),
                report: blob.clone(),
                kind: Some(ReportKind::Finding),
                domain: Some(Domain::Arch),
                assets: Vec::new(),
            },
            None,
        )
        .expect("publish report");
    EventId::parse(published["event_id"].as_str().expect("report id")).expect("id")
}

fn note(line: u32, quote: &str, text: &str) -> ReportAnnotation {
    ReportAnnotation {
        anchor: TextQuoteAnchor {
            block: "2".to_owned(),
            line,
            quote: quote.to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            section: vec!["结论".to_owned(), "硬件".to_owned()],
        },
        text: text.to_owned(),
    }
}

fn annotate(
    service: &Service,
    thread: Option<&EventId>,
    doc: &BlobRef,
    report_id: Option<&EventId>,
    items: Vec<ReportAnnotation>,
) -> agendar_core::Result<agendar_core::service::MailWrite> {
    service.mail_post_human(
        &slug(),
        thread,
        thread.is_none().then(|| "批注 · Siri 硬件门槛".to_owned()),
        None,
        None,
        String::new(),
        Vec::new(),
        vec![MailArtifact::Annotations {
            doc: doc.clone(),
            report_id: report_id.cloned(),
            items,
        }],
    )
}

fn answer(
    service: &Service,
    session: &SessionId,
    thread: &EventId,
    to: &EventId,
    items: &[(u8, AnnotationState, &str)],
) -> agendar_core::Result<Value> {
    service.mail_reply_agent(
        &slug(),
        session,
        thread,
        String::new(),
        Vec::new(),
        vec![MailArtifact::AnnotationReplies {
            to: to.clone(),
            items: items
                .iter()
                .map(|(n, state, text)| AnnotationReplyItem {
                    n: *n,
                    state: *state,
                    text: (*text).to_owned(),
                })
                .collect(),
        }],
        false,
        None,
    )
}

fn refused_detail<T: std::fmt::Debug>(result: agendar_core::Result<T>) -> String {
    result
        .expect_err("refused")
        .detail()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn quotes_must_be_text_of_the_report() {
    let temp = tempfile::tempdir().expect("temp");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let session = declare(&service, &temp.path().join("repo"));
    let doc = report_blob(&service, REPORT);
    let report = publish(&service, &session, &doc);

    let write = annotate(
        &service,
        None,
        &doc,
        Some(&report),
        vec![
            note(5, "Siri 新架构需 A17 Pro", "Only Pro?"),
            note(7, "标准版与 Pro 共用一套 方案", "Really one plan?"),
            note(5, "`A17 Pro` 及以上", "Source view quote"),
        ],
    )
    .expect("grounded quotes are written");
    let thread = service
        .mail_read(&slug(), &write.thread_id, false)
        .expect("read")
        .thread;
    assert_eq!(
        thread.target_session.as_ref(),
        Some(&session),
        "a new thread goes to the report's session"
    );
    assert_eq!(thread.subject.as_deref(), Some("批注 · Siri 硬件门槛"));

    assert_eq!(
        refused_detail(annotate(
            &service,
            Some(&write.thread_id),
            &doc,
            None,
            vec![note(5, "Siri 新架构需 A16 Bionic", "Fabricated")],
        )),
        "annotation_quote_not_found"
    );
    assert_eq!(
        refused_detail(annotate(
            &service,
            Some(&write.thread_id),
            &doc,
            None,
            vec![note(40, "Siri 新架构需 A17 Pro", "Past the end")],
        )),
        "annotation_line_out_of_range"
    );
    let missing = BlobRef {
        sha256: agendar_core::model::Sha256::from_bytes(b"not in the vault"),
        ..doc.clone()
    };
    assert!(
        annotate(
            &service,
            Some(&write.thread_id),
            &missing,
            None,
            vec![note(1, "结论", "x")]
        )
        .is_err(),
        "the document must be in the Vault"
    );
}

#[test]
fn answers_join_their_annotations_across_threads() {
    let temp = tempfile::tempdir().expect("temp");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let session = declare(&service, &temp.path().join("repo"));
    let doc = report_blob(&service, REPORT);
    let other = report_blob(&service, "# Other\n\nUnrelated text.\n");
    let report = publish(&service, &session, &doc);

    let shared = service
        .mail_post_human(
            &slug(),
            None,
            Some("Siri".to_owned()),
            None,
            None,
            "Please look".to_owned(),
            Vec::new(),
            vec![
                service
                    .resolve_report_artifact(&slug(), &report)
                    .expect("report artifact"),
            ],
        )
        .expect("share");
    let first = annotate(
        &service,
        Some(&shared.thread_id),
        &doc,
        Some(&report),
        vec![
            note(5, "Siri 新架构需 A17 Pro", "Only Pro?"),
            note(7, "共用一套", "One plan?"),
        ],
    )
    .expect("annotate in thread A");
    let second = annotate(
        &service,
        None,
        &doc,
        Some(&report),
        vec![note(1, "结论", "Title too vague")],
    )
    .expect("annotate from Reports");
    annotate(
        &service,
        None,
        &other,
        None,
        vec![note(3, "Unrelated", "x")],
    )
    .expect("annotate another doc");

    assert_eq!(
        refused_detail(answer(
            &service,
            &session,
            &shared.thread_id,
            &first.message_id,
            &[(3, AnnotationState::Addressed, "No third")],
        )),
        "annotation_n_out_of_range"
    );
    assert_eq!(
        refused_detail(answer(
            &service,
            &session,
            &shared.thread_id,
            &shared.message_id,
            &[(1, AnnotationState::Addressed, "Not annotations")],
        )),
        "annotation_target_not_found"
    );
    assert_eq!(
        refused_detail(answer(
            &service,
            &session,
            &shared.thread_id,
            &second.message_id,
            &[(1, AnnotationState::Addressed, "Other thread")],
        )),
        "annotation_target_not_found",
        "an answer stays in the annotation's thread"
    );

    answer(
        &service,
        &session,
        &shared.thread_id,
        &first.message_id,
        &[
            (1, AnnotationState::Question, "Do you mean the 15 Pro only?"),
            (2, AnnotationState::Declined, "Two plans double the work."),
        ],
    )
    .expect("first answers");
    answer(
        &service,
        &session,
        &shared.thread_id,
        &first.message_id,
        &[(1, AnnotationState::Addressed, "Split standard and Pro.")],
    )
    .expect("a later answer");

    let view = service
        .report_annotations(&slug(), &doc.sha256, false)
        .expect("view");
    assert_eq!(view.doc_sha256, doc.sha256);
    assert_eq!(view.batches.len(), 2, "both threads, not the other doc");
    let (a, b) = (&view.batches[0], &view.batches[1]);
    assert_eq!(a.message_id, first.message_id);
    assert_eq!(a.thread_id, shared.thread_id);
    assert_eq!(a.author_role, "human");
    assert_eq!(a.report_id.as_ref(), Some(&report));
    assert_eq!(a.items[0].n, 1);
    assert_eq!(
        a.items[0].status,
        AnnotationStatus::Addressed,
        "latest wins"
    );
    assert_eq!(a.items[0].history.len(), 2);
    assert_eq!(
        a.items[0].reply.as_ref().expect("reply").text,
        "Split standard and Pro."
    );
    assert_eq!(
        a.items[0].reply.as_ref().expect("reply").agent.session,
        session
    );
    assert_eq!(a.items[1].status, AnnotationStatus::Declined);
    assert_eq!(b.thread_id, second.thread_id);
    assert_eq!(b.items[0].status, AnnotationStatus::Open);
    assert_eq!(view.open_count(), 1);

    let read = service
        .mail_read(&slug(), &shared.thread_id, false)
        .expect("read");
    assert_eq!(read.annotations.len(), 1);
    let batch = &read.annotations[0];
    assert_eq!(batch.message_id, first.message_id);
    assert_eq!(batch.doc_sha256, doc.sha256);
    assert!(
        batch
            .path
            .as_deref()
            .is_some_and(|path| path.ends_with(".md"))
    );
    assert_eq!(batch.open, 0);
    assert_eq!(batch.items[0].line, 5);
    assert_eq!(batch.items[0].section, ["结论", "硬件"]);
    assert_eq!(batch.items[1].status, AnnotationStatus::Declined);
    assert_eq!(read.annotation_replies.len(), 2);
    assert!(
        read.artifact_files
            .iter()
            .any(|file| file.kind == "annotations" && file.message_id == first.message_id),
        "the annotated document is an artifact file"
    );
    let json = serde_json::to_value(&read).expect("json");
    assert_eq!(json["annotations"][0]["items"][0]["status"], "addressed");
    assert_eq!(
        json["annotation_replies"][0]["items"][0]["state"],
        "question"
    );
}

#[test]
fn an_edit_keeps_the_annotations() {
    let temp = tempfile::tempdir().expect("temp");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let session = declare(&service, &temp.path().join("repo"));
    let doc = report_blob(&service, REPORT);
    let report = publish(&service, &session, &doc);
    let write = annotate(
        &service,
        None,
        &doc,
        None,
        vec![note(5, "Siri 新架构需 A17 Pro", "Only Pro?")],
    )
    .expect("annotate");
    let report_artifact = service
        .resolve_report_artifact(&slug(), &report)
        .expect("artifact");
    service
        .mail_edit_human(
            &slug(),
            &write.thread_id,
            &write.message_id,
            "With the report".to_owned(),
            None,
            Some(vec![report_artifact]),
        )
        .expect("edit");
    let thread = service
        .mail_read(&slug(), &write.thread_id, false)
        .expect("read")
        .thread;
    let artifacts = &thread.messages[0].artifacts;
    assert_eq!(artifacts.len(), 2);
    assert!(matches!(artifacts[0], MailArtifact::Annotations { .. }));

    let changed = MailArtifact::Annotations {
        doc: doc.clone(),
        report_id: None,
        items: vec![note(1, "结论", "Changed")],
    };
    assert_eq!(
        refused_detail(service.mail_edit_human(
            &slug(),
            &write.thread_id,
            &write.message_id,
            "x".to_owned(),
            None,
            Some(vec![changed]),
        )),
        "mail_annotations_fixed"
    );
}

#[test]
fn an_older_reader_keeps_annotation_messages_for_its_upgrade() {
    let temp = tempfile::tempdir().expect("temp");
    let vault = temp.path().join("vault");
    let (writer, _) = Service::init(&vault, &temp.path().join("writer")).expect("init");
    let session = declare(&writer, &temp.path().join("repo"));
    let doc = report_blob(&writer, REPORT);
    let write = annotate(
        &writer,
        None,
        &doc,
        None,
        vec![note(5, "Siri 新架构需 A17 Pro", "Only Pro?")],
    )
    .expect("annotate");
    answer(
        &writer,
        &session,
        &write.thread_id,
        &write.message_id,
        &[(1, AnnotationState::Addressed, "Split the tiers.")],
    )
    .expect("answer");

    let now = SystemClock.now();
    let data = temp.path().join("device");
    HostIdentity::load_or_create(&data, now).expect("host identity");
    let device = Service::open(&vault, &data).expect("open device");
    let placeholders = |service: &Service| -> i64 {
        open_index(service.local(), service.vault())
            .expect("index")
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM raw_events WHERE reason = 'undecodable'",
                [],
                |row| row.get(0),
            )
            .expect("count")
    };
    let old = {
        let _older = simulate_older_reader(OlderReader {
            version: "0.2.0+w4".to_owned(),
            unknown_kinds: Vec::new(),
            unknown_body_fields: Vec::new(),
            rejected_kinds: Vec::new(),
            unknown_artifact_kinds: vec!["annotations".to_owned(), "annotation_replies".to_owned()],
        });
        let read = device.refresh(now, false).expect("older refresh");
        assert_eq!(placeholders(&device), 2, "both messages are kept");
        read
    };
    assert!(
        !old.state.projects[&slug()]
            .mail
            .contains_key(&write.thread_id),
        "the older reader does not show the annotation thread"
    );

    assert!(
        DECODER_VERSION
            .rsplit_once("+w")
            .and_then(|(_, revision)| revision.parse::<u32>().ok())
            .is_some_and(|revision| revision >= 10)
    );
    let upgraded = device.refresh(now, false).expect("upgraded refresh");
    assert_eq!(placeholders(&device), 0, "the upgrade decodes them again");
    let project = &upgraded.state.projects[&slug()];
    let thread = &project.mail[&write.thread_id];
    assert_eq!(thread.messages.len(), 2);
    let view = agendar_core::model::report_annotations(project.mail.values(), &doc.sha256);
    assert_eq!(view.batches[0].items[0].status, AnnotationStatus::Addressed);
}
