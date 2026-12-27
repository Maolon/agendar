mod support;

use std::fs;

use serde_json::{Value, json};

use agendar_core::model::{
    BlobExt, BlobRef, EventId, MailArtifact, ProjectSlug, ReportAnnotation, TextQuoteAnchor,
};
use agendar_core::service::MailWrite;
use agendar_core::vault::blobs::put_blob;
use support::{CliEnv, expect_error, expect_success};

const REPORT: &str =
    "# 结论\n\n**Siri 新架构**需 `A17 Pro` 及以上芯片。\n\n标准版与 Pro 共用一套方案。\n";

fn write_json(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("json")).expect("write");
    path.to_string_lossy().into_owned()
}

fn setup(name: &str) -> CliEnv {
    let mut env = CliEnv::new(name);
    env.init();
    let project = write_json(
        &env,
        "project.json",
        &json!({"title": "Annotations", "brief": "Scratch.", "goal": "Align.", "glyph": "radar"}),
    );
    let session = env.session.clone();
    expect_success(
        &env.run_as(&session, &["project", "declare", "--json", &project]),
        "project declare",
    );
    env
}

fn report_blob(env: &CliEnv) -> BlobRef {
    let service = env.service();
    let project = ProjectSlug::parse(&env.project).expect("project");
    put_blob(
        service.vault(),
        service.local(),
        &project,
        service.host(),
        BlobExt::Md,
        &mut REPORT.as_bytes(),
    )
    .expect("blob")
}

fn note(line: u32, quote: &str, text: &str) -> ReportAnnotation {
    ReportAnnotation {
        anchor: TextQuoteAnchor {
            block: "1".to_owned(),
            line,
            quote: quote.to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            section: vec!["结论".to_owned()],
        },
        text: text.to_owned(),
    }
}

fn annotate(env: &CliEnv, thread: Option<&EventId>, doc: &BlobRef) -> MailWrite {
    let service = env.service();
    let project = ProjectSlug::parse(&env.project).expect("project");
    service
        .mail_post_human(
            &project,
            thread,
            thread.is_none().then(|| "批注 · Siri".to_owned()),
            None,
            None,
            String::new(),
            Vec::new(),
            vec![MailArtifact::Annotations {
                doc: doc.clone(),
                report_id: None,
                items: vec![
                    note(3, "Siri 新架构需 A17 Pro", "Only Pro?"),
                    note(5, "共用一套方案", "Really one plan?"),
                ],
            }],
        )
        .expect("annotate")
}

#[test]
fn an_agent_reads_annotations_and_answers_each_item() {
    let env = setup("annotate");
    let doc = report_blob(&env);
    let first = annotate(&env, None, &doc);
    let thread = first.thread_id.as_str();

    let read = expect_success(&env.run(&["mail", "read", "--thread", thread]), "mail read");
    let batch = &read["data"]["annotations"][0];
    assert_eq!(batch["message_id"], first.message_id.as_str());
    assert_eq!(batch["doc_sha256"], doc.sha256.as_str());
    assert_eq!(batch["open"], 2);
    let path = batch["path"].as_str().expect("report path");
    assert!(std::path::Path::new(path).is_file(), "{path}");
    let item = &batch["items"][0];
    assert_eq!(item["n"], 1);
    assert_eq!(item["line"], 3);
    assert_eq!(item["block"], "1");
    assert_eq!(item["section"], json!(["结论"]));
    assert_eq!(item["quote"], "Siri 新架构需 A17 Pro");
    assert_eq!(item["text"], "Only Pro?");
    assert_eq!(item["status"], "open");
    let files = read["data"]["artifact_files"].as_array().expect("files");
    assert!(
        files
            .iter()
            .any(|file| file["kind"] == "annotations" && file["path"] == path),
        "the annotated report is an artifact file"
    );

    expect_error(
        &env.run(&["mail", "reply", "--thread", thread, "--declined", "2"]),
        "E_USAGE",
        2,
    );
    assert_eq!(env.count_kind("mail.posted"), 1);

    expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread,
            "--addressed",
            "1=已拆分标准版与 Pro",
            "--question",
            "2=Do you mean the plan or the pricing?",
        ]),
        "mail reply",
    );
    let read = expect_success(&env.run(&["mail", "read", "--thread", thread]), "mail read");
    let batch = &read["data"]["annotations"][0];
    assert_eq!(batch["open"], 0);
    assert_eq!(batch["items"][0]["status"], "addressed");
    assert_eq!(batch["items"][0]["reply"]["text"], "已拆分标准版与 Pro");
    assert_eq!(batch["items"][1]["status"], "question");
    let replies = &read["data"]["annotation_replies"][0];
    assert_eq!(replies["to"], first.message_id.as_str());
    assert_eq!(replies["items"][1]["state"], "question");

    let second = annotate(&env, Some(&first.thread_id), &doc);
    let answers = write_json(
        &env,
        "answers.json",
        &json!([{"n": 2, "state": "declined", "text": "One plan keeps support simple."}]),
    );
    expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread,
            "--addressed",
            "1",
            "--annotation-replies-json",
            &answers,
        ]),
        "mail reply",
    );
    let read = expect_success(&env.run(&["mail", "read", "--thread", thread]), "mail read");
    let batch = &read["data"]["annotations"][1];
    assert_eq!(batch["message_id"], second.message_id.as_str());
    assert_eq!(batch["items"][0]["status"], "addressed");
    assert_eq!(batch["items"][0]["reply"]["text"], "Addressed");
    assert_eq!(batch["items"][1]["status"], "declined");

    let third = annotate(&env, Some(&first.thread_id), &doc);
    let fourth = annotate(&env, Some(&first.thread_id), &doc);
    let ambiguous = expect_error(
        &env.run(&["mail", "reply", "--thread", thread, "--addressed", "1"]),
        "E_USAGE",
        2,
    );
    assert_eq!(ambiguous["error"]["field"], "/annotation_replies");
    let hint = ambiguous["error"]["hint"].as_str().expect("hint");
    assert!(
        hint.contains(third.message_id.as_str()) && hint.contains(fourth.message_id.as_str()),
        "{hint}"
    );
    let refused = expect_error(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread,
            "--annotation-to",
            second.message_id.as_str(),
            "--addressed",
            "3",
        ]),
        "E_VALIDATION",
        2,
    );
    assert_eq!(refused["error"]["field"], "/artifacts/0/items/0/n");
}
