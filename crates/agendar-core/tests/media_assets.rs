use agendar_core::model::{
    BlobExt, BlobRef, CardMedia, DecisionCard, DecisionOption, Domain, HostId, MAX_GIF_BYTES,
    MAX_VIDEO_BYTES, OnTimeout, OptionId, Reach, Recommendation, Reversibility, Sha256, SourcePath,
    parse_event, validate_card_input,
};
use agendar_core::reduce::usage::visit_event_blobs;
use serde_json::{Value, json};

const SESSION: &str = "01HZY8J8M4G1Q2W3E4R5T6Y7A8";
const EVENT_ID: &str = "01HZY8J8M4G1Q2W3E4R5T6Y7A9";
const HOST: &str = "h-01hzy8j8m4g1q2w3e4r5t6y7a0";

fn source() -> SourcePath {
    SourcePath::from_relative_path(&format!("projects/demo/{HOST}/s-{SESSION}.jsonl"))
        .expect("source")
}

fn blob_json(ext: &str, bytes: u64) -> Value {
    let sha = Sha256::from_bytes(&[ext.as_bytes(), &bytes.to_le_bytes()].concat());
    json!({
        "host": HOST,
        "sha256": sha.as_str(),
        "ext": ext,
        "bytes": bytes
    })
}

fn blob(ext: BlobExt, bytes: u64) -> BlobRef {
    BlobRef {
        host: HostId::parse(HOST).expect("host"),
        sha256: Sha256::from_bytes(&[ext.as_str().as_bytes(), &bytes.to_le_bytes()].concat()),
        ext,
        bytes,
    }
}

fn parse_wire(kind: &str, body: Value) -> agendar_core::error::Result<agendar_core::model::Event> {
    let line = format!(
        "{}\n",
        json!({
            "v": 1,
            "id": EVENT_ID,
            "ts": "2026-11-28T12:00:00.000Z",
            "project": "demo",
            "writer": format!("{HOST}/s-{SESSION}"),
            "seq": 1,
            "kind": kind,
            "refs": {},
            "body": body
        })
    );
    parse_event(line.as_bytes(), &source())
}

#[test]
fn gif_and_mp4_size_caps_enforced_on_mail_posted() {
    let agent = json!({"session": SESSION, "harness": "codex"});

    let parsed = parse_wire(
        "mail.posted",
        json!({
            "author": {"role": "agent", "agent": {"session": SESSION, "harness": "codex"}},
            "subject": "Animation & recording",
            "body": "See attached",
            "attachments": [{"blob": blob_json("gif", 2 * 1024 * 1024), "caption": "Hover loop"}],
            "artifacts": [{
                "kind": "video",
                "blob": blob_json("mp4", 5 * 1024 * 1024),
                "poster": blob_json("png", 40_000),
                "caption": "Repro clip",
                "duration_ms": 9000
            }]
        }),
    )
    .expect("valid gif + mp4 mail");
    let mut visited = 0usize;
    visit_event_blobs(&parsed, &mut |_, _| visited += 1);
    assert_eq!(visited, 3, "gif + mp4 + poster must all be referenced");

    let err = parse_wire(
        "mail.posted",
        json!({
            "author": {"role": "agent", "agent": {"session": SESSION, "harness": "codex"}},
            "subject": "Too big gif",
            "body": "Oops",
            "attachments": [{"blob": blob_json("gif", MAX_GIF_BYTES + 1)}]
        }),
    )
    .expect_err("oversized gif rejected");
    assert_eq!(err.detail(), Some("gif_size"));

    let err = parse_wire(
        "mail.posted",
        json!({
            "author": {"role": "agent", "agent": {"session": SESSION, "harness": "codex"}},
            "subject": "Too big mp4",
            "body": "Oops",
            "artifacts": [{"kind": "video", "blob": blob_json("mp4", MAX_VIDEO_BYTES + 1)}]
        }),
    )
    .expect_err("oversized mp4 rejected");
    assert_eq!(err.detail(), Some("video_size"));

    assert!(
        parse_wire(
            "mail.posted",
            json!({
                "author": {"role": "agent", "agent": {"session": SESSION, "harness": "codex"}},
                "subject": "WebM",
                "body": "No webm",
                "artifacts": [{"kind": "video", "blob": blob_json("webm", 1024)}]
            }),
        )
        .is_err()
    );

    let err = parse_wire(
        "mail.posted",
        json!({
            "author": {"role": "agent", "agent": {"session": SESSION, "harness": "codex"}},
            "subject": "Three clips",
            "body": "Too many",
            "artifacts": [
                {"kind": "video", "blob": blob_json("mp4", 1024)},
                {"kind": "video", "blob": blob_json("mp4", 2048)},
                {"kind": "video", "blob": blob_json("mp4", 3072)}
            ]
        }),
    )
    .expect_err("more than 2 videos rejected");
    assert_eq!(err.detail(), Some("mail_video_artifact_count"));

    let _ = agent;
}

#[test]
fn report_assets_validate_names_and_reference_blobs() {
    let parsed = parse_wire(
        "report.published",
        json!({
            "agent": {"session": SESSION, "harness": "codex"},
            "title": "Animation walkthrough",
            "summary": "Shows GIF and MP4 assets.",
            "report": blob_json("md", 2048),
            "kind": "finding",
            "domain": "ux",
            "assets": [
                {
                    "name": "demo.gif",
                    "blob": blob_json("gif", 1_500_000),
                    "caption": "Motion loop",
                    "duration_ms": 4000
                },
                {
                    "name": "flow.mp4",
                    "blob": blob_json("mp4", 4_000_000),
                    "poster": blob_json("png", 30_000),
                    "caption": "Full flow",
                    "duration_ms": 12000
                }
            ]
        }),
    )
    .expect("valid report assets");
    let mut visited = 0usize;
    visit_event_blobs(&parsed, &mut |_, _| visited += 1);
    assert_eq!(visited, 4, "report md + gif + mp4 + poster");

    let err = parse_wire(
        "report.published",
        json!({
            "agent": {"session": SESSION, "harness": "codex"},
            "title": "Bad asset",
            "summary": "Bad name.",
            "report": blob_json("md", 1024),
            "kind": "finding",
            "assets": [{"name": "../secret.gif", "blob": blob_json("gif", 1024)}]
        }),
    )
    .expect_err("path traversal rejected");
    assert_eq!(err.detail(), Some("report_asset_name"));
}

#[test]
fn decision_card_media_accepts_gif_and_mp4_and_caps_at_four() {
    let make_card = |media: Vec<CardMedia>| DecisionCard {
        why_now: "Choose transition curve".to_owned(),
        question: "Which animation feels better?".to_owned(),
        reversibility: Reversibility::Easy,
        reach: Reach::Local,
        external: false,
        domain: Domain::Ux,
        options: vec![
            DecisionOption {
                id: OptionId::parse("a").expect("a"),
                label: "Spring".to_owned(),
                consequence: "Snappier settle.".to_owned(),
                reversibility: Reversibility::Easy,
                external: false,
                eta: None,
                cost: None,
                icon: None,
                image: Some(blob(BlobExt::Gif, 500_000)),
            },
            DecisionOption {
                id: OptionId::parse("b").expect("b"),
                label: "Ease".to_owned(),
                consequence: "Softer fade.".to_owned(),
                reversibility: Reversibility::Easy,
                external: false,
                eta: None,
                cost: None,
                icon: None,
                image: None,
            },
        ],
        recommended: Recommendation {
            option: OptionId::parse("a").expect("a"),
            confidence: agendar_core::model::Confidence::Med,
            because: "Matches rest of app.".to_owned(),
        },
        already_checked: Vec::new(),
        done_when: vec![agendar_core::model::Criterion {
            id: agendar_core::model::CriterionId::parse("c1").expect("c1"),
            text: "Motion matches".to_owned(),
        }],
        evidence: None,
        on_timeout: OnTimeout::Hold,
        report: None,
        media,
    };

    let valid = make_card(vec![CardMedia {
        blob: blob(BlobExt::Mp4, 2_000_000),
        poster: None,
        caption: Some("Side-by-side recording".to_owned()),
        duration_ms: Some(8_000),
    }]);
    validate_card_input(&valid).expect("valid card media");

    let too_many = make_card(
        (1..=5)
            .map(|i| CardMedia {
                blob: blob(BlobExt::Gif, 1024 * i),
                poster: None,
                caption: None,
                duration_ms: None,
            })
            .collect(),
    );
    let err = validate_card_input(&too_many).expect_err("5 card media items rejected");
    assert_eq!(err.detail(), Some("card_media_count"));
}
