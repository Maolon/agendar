use serde_json::{Value, json};

use crate::model::ids::MAX_SECONDS;
use crate::model::resource::{RESOURCE_METER, RESOURCE_TEXT, RESOURCE_UNIT};
use crate::model::validate::{ICON_NAMES, PROJECT_GLYPHS, limits};

pub const KINDS: [&str; 7] = [
    "point", "card", "feature", "project", "eta", "delivery", "resource",
];

pub fn schema(kind: Option<&str>) -> Option<Value> {
    match kind {
        None => Some(json!({
            "point": point(),
            "card": card(),
            "feature": feature(),
            "project": project(),
            "eta": eta(),
            "delivery": delivery(),
            "resource": resource(),
        })),
        Some("point") => Some(point()),
        Some("card") => Some(card()),
        Some("feature") => Some(feature()),
        Some("project") => Some(project()),
        Some("eta") => Some(eta()),
        Some("delivery") => Some(delivery()),
        Some("resource") => Some(resource()),
        Some(_) => None,
    }
}

pub fn resource() -> Value {
    json!({
        "example": {"meter":"claude-week","reason":"First report","action":{"kind":"declare","label":"Claude subscription","unit":"%","window":"week","access":"CLI","capability":"Claude models"}},
        "actions": [
            {"kind":"declare","label":"Claude Max","unit":"%","window":"week","access":"CLI","capability":"Claude models"},
            {"kind":"remove"},
            {"kind":"observe","remaining":77500,"at":"2026-12-20T10:00:00.000Z","reset":"2026-12-24T00:00:00.000Z","source":"provider","confidence":"measured"},
            {"kind":"allocate","planned":35000},
            {"kind":"release"},
            {"kind":"consume","total":2500,"at":"2026-12-20T10:10:00.000Z","source":"invoice"},
            {"kind":"receipt","status":"received"},
        ],
        "limits": {
            "meter": format!("1..={RESOURCE_METER} of a-z, 0-9 and -"),
            "action.unit": RESOURCE_UNIT,
            "reason, action.label, action.access, action.capability, action.source": RESOURCE_TEXT,
        },
        "enums": {
            "action.window": ["five_hours", "week", "lifetime"],
            "action.confidence": ["measured", "estimated", "partial"],
            "action.status": ["received", "applied", "unable"],
        },
        "notes": [
            "Send base, the latest revision from `resource`, with every change except the first declare.",
            "Declare again on that base to edit any field. A new unit or window clears the reading, grant and plan.",
            "Remove takes the meter out of this project only and keeps its history. Declare on the returned revision restores it.",
            "You edit and remove a meter assigned to your session until the owner sets a grant or plan on it; then ask the owner.",
            "Amounts are thousandths of the unit: 77.5% is 77500.",
            "Omit reset for lifetime, and for an unused percentage window at 100000 that has not started.",
            "Texts are plain words and punctuation in any language. No path, URL, command or credential.",
        ],
    })
}

pub fn point() -> Value {
    json!({
        "example":{"kind":"report","report":{"choice":"Hide archived projects","reason":"Reduce duplicate names","consequence":"Past projects require a filter","next":"Write search tests","alternative":"Label archived results","costly":false,"scope_change":false,"user_visible":true}},
        "result":{"kind":"result","id":"<point id>","revision":"<latest revision>","outcome":"applied","detail":"Describe effects, checks and remaining work."},
        "limits":{"choice":160,"reason":600,"consequence":600,"next":400,"alternative":400,"detail":1200},
        "outcomes":["applied","paused","resumed","aborted","reverted","changed","incomplete"],
        "notes":["Ask first for required permission. Costly includes downstream rework. If held, continue independent steps only.","Read inbox before acting. Only confirm the requested action. A late abort or pause needs changed, never an implicit revert."]
    })
}

pub fn card() -> Value {
    json!({
        "example": example_card(),
        "limits": {
            "why_now": limits::CARD_WHY_NOW,
            "question": limits::CARD_QUESTION,
            "options": "2..=4, unique ids",
            "options[].label": limits::OPTION_LABEL,
            "options[].consequence": limits::OPTION_CONSEQUENCE,
            "options[].cost": limits::OPTION_COST,
            "recommended.option": "one of the option ids",
            "recommended.because": limits::RECOMMENDED_BECAUSE,
            "already_checked": "0..=3 facts",
            "already_checked[].text": limits::FACT_TEXT,
            "done_when": "1..=3 criteria, unique ids",
            "done_when[].text": limits::CRITERION_TEXT,
        },
        "enums": {
            "reversibility": ["easy", "costly", "irreversible"],
            "reach": ["local", "wide"],
            "domain": ["arch", "code", "ux"],
            "recommended.confidence": ["low", "med", "high"],
            "already_checked[].claim": ["agent_says"],
            "on_timeout": [
                {"kind": "hold"},
                {"kind": "proceed_as_assumption", "after_s": "seconds, 1..=2592000"},
            ],
            "options[].icon": ICON_NAMES.to_vec(),
        },
        "notes": [
            "Lengths are Unicode characters after trimming; one line each. Aim for the limit; up to a quarter more is accepted.",
            "Optional per option: cost, eta {min_s,max_s} in seconds, icon, image.",
            "Optional \"report\": the {\"report\": ...} blob `agendar report` returned; the human opens it in a browser.",
            "options[].image is {\"file\": \"<path>\", \"ext\": \"png|jpg|webp\"} or the {\"blob\": ...} from `agendar blob put`; the app shows option images side by side at full colour. Use one image size for every option.",
            "Irreversible or external options must use on_timeout hold.",
            "Option id `own` is reserved: the human may answer in their own words instead; the receipt then has chose.id `own` and own_answer.",
        ],
    })
}

fn example_card() -> Value {
    json!({
        "why_now": "Two storage formats both work; the choice decides how old exports stay readable.",
        "question": "Which format should exports use?",
        "reversibility": "costly",
        "reach": "local",
        "external": false,
        "domain": "arch",
        "options": [
            {
                "id": "jsonl",
                "label": "JSON lines",
                "consequence": "Streams well and diffs line by line; larger files.",
                "reversibility": "costly",
                "external": false,
                "eta": {"min_s": 1800, "max_s": 3600},
                "icon": "file-text",
            },
            {
                "id": "sqlite",
                "label": "SQLite file",
                "consequence": "Small and queryable; needs a reader to inspect.",
                "reversibility": "costly",
                "external": false,
                "eta": {"min_s": 3600, "max_s": 7200},
                "icon": "server",
            },
        ],
        "recommended": {
            "option": "jsonl",
            "confidence": "med",
            "because": "Readable without tools, and the files stay small enough here.",
        },
        "already_checked": [
            {"text": "Both formats round-trip the sample export.", "claim": "agent_says"},
        ],
        "done_when": [
            {"id": "export", "text": "Exports use the chosen format and the import reads them back."},
        ],
        "on_timeout": {"kind": "hold"},
    })
}

pub fn feature() -> Value {
    json!({
        "example": {
            "title": "Exports in the chosen format",
            "slice": "export-1",
            "demo_kind": "cli_transcript",
            "milestone": "Beta",
            "depends_on": ["core/storage"],
        },
        "limits": {
            "title": limits::FEATURE_TITLE,
            "slice": limits::FEATURE_SLICE,
            "milestone": limits::FEATURE_MILESTONE,
            "watch_for": limits::FEATURE_WATCH_FOR,
            "heartbeat_s": format!("1..={MAX_SECONDS}"),
            "depends_on": format!("0..={} node paths", limits::FEATURE_DEPENDS_ON),
            "priority": "0..=3",
        },
        "enums": {
            "kind": ["task", "watch"],
            "demo_kind": ["screenshot", "cli_transcript", "preview_url", "recording", "diff"],
        },
        "notes": [
            "The first declaration needs title, slice and demo_kind (standing kind \"watch\" steps only need title); later ones patch single fields.",
            "Set kind \"watch\" for long-running monitoring/waiting tasks with no finish time; optional watch_for names the trigger condition and heartbeat_s sets a check-in cadence (silent past 2x heartbeat_s alerts). Watch steps omit --eta on progress started and are excluded from forecast and calibration.",
            "Node paths: 1..=16 slash-separated lowercase segments, such as core/storage.",
            "paused and handoff are human-only.",
            "A value a human set wins over yours.",
        ],
    })
}

pub fn project() -> Value {
    json!({
        "example": {
            "title": "Export service",
            "brief": "Nightly exports of the order book for finance.",
            "goal": "Finance reads a complete export every morning.",
            "glyph": "server",
        },
        "limits": {
            "title": limits::PROJECT_TITLE,
            "brief": limits::PROJECT_BRIEF,
            "goal": limits::PROJECT_GOAL,
        },
        "enums": {
            "glyph": PROJECT_GLYPHS.to_vec(),
        },
        "notes": [
            "Declare only when `board` says the project is not declared.",
            "Set {\"archived\": true} once the goal is met and nothing is open; a human's value wins.",
            "Optional \"icon\": a png, jpg, webp or svg file shown in full colour on Desktop, iPhone and Watch; square works best. Give a path string (\"icon\": \"/abs/path/logo.svg\", type from the extension) or {\"file\": \"<absolute path>\", \"ext\": \"png|jpg|webp|svg\"}. An svg is drawn without fonts on iPhone and Watch: use shapes, not <text>.",
            "CLI shorthand: `agendar project declare --icon <file> --glyph <name>` (also --title, --brief, --goal, --archived; flags override matching --json keys).",
            "When `board` shows project.has_icon false, set an icon: the repo's own logo, app icon or favicon if it has one.",
        ],
    })
}

pub fn delivery() -> Value {
    json!({
        "example": {
            "name": "Exports in JSON lines",
            "demos": [
                {"kind": "cli_transcript", "body": {"file": "/abs/path/brief.html", "ext": "html"}},
                {"kind": "screenshot", "body": {"file": "/abs/path/export.png", "ext": "png", "alt": "The export dialog listing JSON lines."}},
            ],
            "criteria": [
                {"criterion": "export", "status": "passed", "evidence": {"file": "/abs/path/roundtrip.txt", "ext": "txt"}},
            ],
            "disclosure": {
                "proven": ["Exports round-trip the sample book."],
                "not_proven_yet": ["Exports over 1 GB."],
                "faked_for_now": [],
            },
        },
        "limits": {
            "name": "1..=80",
            "demos": "1..=3",
            "demos[].body.alt": "1..=160 (screenshot only, required)",
            "criteria": "0..=8; exactly the receipt's done_when ids, or none without --receipt",
            "disclosure.*": "0..=10 statements of 1..=240 characters each",
        },
        "enums": {
            "demos[].kind": ["screenshot", "cli_transcript", "diff"],
            "criteria[].status": ["passed", "failed", "not_proven"],
            "criteria[].claim": ["agent_says"],
            "screenshot ext": ["png", "jpg", "webp"],
            "cli_transcript ext": ["txt", "md", "html"],
        },
        "notes": [
            "Each demo body is {\"file\": \"<absolute path>\", \"ext\": \"...\"} or {\"blob\": ...} from `agendar blob put`; a diff demo's body is {\"commit\", \"repo\"?, \"hunks\": [{\"file\", \"hunk\", \"why\"}]}.",
            "For cli_transcript, prefer a well-formatted, user-oriented executive brief in self-contained .html (or .md): lead with Outcome -> Impact -> Boundary in plain stakeholder language and fold raw CLI output, test counts, hashes or JSON logs into <details> technical appendices; reserve .txt for pure terminal playback.",
            "Files are published to the Vault first; the delivery event carries only their digests.",
            "With --receipt, list one criterion per done_when id of that answer; without it (finished work no decision asked for), list none.",
            "disclosure is required: say plainly what is proven, not proven yet, and faked for now.",
            "After deliver, `agendar wait --delivery <event_id>` blocks until the owner accepts or sends it back.",
        ],
    })
}

pub fn eta() -> Value {
    json!({
        "grammar": "MIN..MAX; each a duration of one or more parts <n>d, <n>h, <n>m, <n>s in that order, e.g. 45m, 1h30m, 2d4h",
        "examples": ["20m..40m", "45m..1h30m", "1h..2h"],
        "max_s": MAX_SECONDS,
        "limits": {
            "progress --note": limits::NOTE,
            "pulse --message": limits::PULSE_MESSAGE,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cards::DecisionCard;
    use crate::model::event::{PlanFeature, ProjectDeclared};

    #[test]
    fn the_example_card_is_one_the_cli_accepts() {
        let card: DecisionCard =
            serde_json::from_value(example_card()).expect("the example decodes");
        crate::model::validate::validate_card_input(&card).expect("the example validates");
    }

    #[test]
    fn every_listed_enum_value_decodes() {
        let base = example_card();
        let schema = card();
        for (field, values) in [
            ("reversibility", &schema["enums"]["reversibility"]),
            ("reach", &schema["enums"]["reach"]),
            ("domain", &schema["enums"]["domain"]),
        ] {
            for value in values.as_array().expect("values") {
                let mut card = base.clone();
                card[field] = value.clone();
                serde_json::from_value::<DecisionCard>(card)
                    .unwrap_or_else(|error| panic!("{field}={value}: {error}"));
            }
        }
        for icon in ICON_NAMES {
            let mut card = base.clone();
            card["options"][0]["icon"] = json!(icon);
            let card: DecisionCard = serde_json::from_value(card).expect("decodes");
            crate::model::validate::validate_card_input(&card)
                .unwrap_or_else(|error| panic!("icon {icon}: {error}"));
        }
        for kind in feature()["enums"]["demo_kind"].as_array().expect("kinds") {
            let mut body = feature()["example"].clone();
            body["demo_kind"] = kind.clone();
            serde_json::from_value::<PlanFeature>(body).expect("demo kind decodes");
        }
    }

    #[test]
    fn the_feature_and_project_examples_decode() {
        let update: crate::model::PointUpdate =
            serde_json::from_value(point()["example"].clone()).expect("point");
        update.validate(false).expect("valid point");
        serde_json::from_value::<PlanFeature>(feature()["example"].clone()).expect("feature");
        serde_json::from_value::<ProjectDeclared>(project()["example"].clone()).expect("project");
    }

    #[test]
    fn every_resource_action_is_one_an_agent_may_send() {
        use crate::model::ResourceChange;
        let schema = resource();
        let first: ResourceChange =
            serde_json::from_value(schema["example"].clone()).expect("example");
        first.validate(false).expect("valid example");
        for action in schema["actions"].as_array().expect("actions") {
            let mut change = schema["example"].clone();
            change["base"] = json!("01J00000000000000000000001");
            change["action"] = action.clone();
            let change: ResourceChange = serde_json::from_value(change).expect("decodes");
            change
                .validate(false)
                .unwrap_or_else(|error| panic!("{action}: {error}"));
        }
    }

    #[test]
    fn the_example_texts_fit_their_limits() {
        let card = example_card();
        assert!(card["why_now"].as_str().expect("why").chars().count() <= limits::CARD_WHY_NOW);
        assert!(schema(Some("nope")).is_none());
        for kind in KINDS {
            assert!(schema(Some(kind)).is_some(), "{kind}");
        }
    }
}
