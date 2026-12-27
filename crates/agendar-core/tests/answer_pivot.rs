use agendar_core::model::{
    DecisionLifecycle, DecisionState, Event, EventId, ProjectSlug, SourcePath, UtcTime, parse_event,
};
use agendar_core::reduce::{ReduceContext, reduce};
use serde_json::{Value, json};

const ASK: &str = "00000000000000000000000004";
const A1: &str = "00000000000000000000000005";
const ACK: &str = "00000000000000000000000006";
const HOST1_OPERATOR: &str = "h-00000000000000000000000001/operator";
const HOST2_OPERATOR: &str = "h-00000000000000000000000002/operator";
const AGENT: &str = "h-00000000000000000000000001/s-00000000000000000000000101";

fn base() -> Vec<Value> {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/one-question/events.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture");
    text.lines()
        .take(6)
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect()
}

fn answer(
    id: &str,
    writer: &str,
    seq: u64,
    minute: u32,
    option: &str,
    own: Option<&str>,
    causes: &[&str],
) -> Value {
    let mut body = json!({
        "done_when": [{"id": "continues", "text": "The addressed agent reads the saved receipt and acknowledges the chosen answer."}],
        "option": option,
    });
    if let Some(text) = own {
        body["own_answer"] = json!(text);
    }
    let mut refs = json!({"ask": ASK, "node": "x"});
    if !causes.is_empty() {
        refs["causes"] = json!(causes);
    }
    json!({
        "body": body, "id": id, "kind": "decision.answer", "project": "example",
        "refs": refs, "seq": seq, "ts": format!("2026-01-01T00:{minute:02}:00.000Z"),
        "v": 1, "writer": writer,
    })
}

fn ack(id: &str, seq: u64, minute: u32, answer: &str, option: &str) -> Value {
    json!({
        "body": {"agent": {"harness": "generic", "session": "00000000000000000000000101"}, "applied_option": option, "restarted": []},
        "id": id, "kind": "decision.ack", "project": "example",
        "refs": {"answer": answer, "ask": ASK, "node": "x"},
        "seq": seq, "ts": format!("2026-01-01T00:{minute:02}:00.000Z"), "v": 1, "writer": AGENT,
    })
}

fn decision(lines: &[Value]) -> DecisionState {
    let events: Vec<Event> = lines
        .iter()
        .map(|line| {
            let source = SourcePath::from_relative_path(&format!(
                "projects/example/{}.jsonl",
                line["writer"].as_str().expect("writer")
            ))
            .expect("source");
            let mut bytes = serde_json::to_vec(line).expect("json");
            bytes.push(b'\n');
            parse_event(&bytes, &source).expect("event")
        })
        .collect();
    let state = reduce(
        &events,
        &ReduceContext {
            as_of: UtcTime::parse("2026-01-01T12:00:00.000Z").expect("time"),
        },
    );
    let project = &state.projects[&ProjectSlug::parse("example").expect("slug")];
    project.decisions[&EventId::parse(ASK).expect("ask")].clone()
}

fn id(value: &str) -> EventId {
    EventId::parse(value).expect("id")
}

#[test]
fn back_to_the_acked_option_after_the_ack_is_a_pivot() {
    let mut lines = base();
    lines.push(answer(
        "00000000000000000000000010",
        HOST1_OPERATOR,
        4,
        10,
        "inbox",
        None,
        &[ACK, A1],
    ));
    let amended = decision(&lines);
    assert_eq!(amended.lifecycle, DecisionLifecycle::Amended);
    assert!(amended.pending_pivot);
    lines.push(answer(
        "00000000000000000000000011",
        HOST1_OPERATOR,
        5,
        11,
        "adapters",
        None,
        &[ACK, "00000000000000000000000010"],
    ));
    let back = decision(&lines);
    assert_eq!(
        back.effective_receipt,
        Some(id("00000000000000000000000011"))
    );
    assert_eq!(back.applied_answer, Some(id(A1)));
    assert_eq!(
        back.lifecycle,
        DecisionLifecycle::Amended,
        "A2 is not the acked A1"
    );
    assert!(back.pending_pivot);
    lines.push(ack(
        "00000000000000000000000012",
        4,
        12,
        "00000000000000000000000011",
        "adapters",
    ));
    let settled = decision(&lines);
    assert_eq!(settled.lifecycle, DecisionLifecycle::Acked);
    assert!(!settled.pending_pivot);
}

#[test]
fn other_own_words_after_the_ack_are_a_pivot() {
    let mut lines = base();
    lines[4]["body"]["option"] = json!("own");
    lines[4]["body"]["own_answer"] = json!("Ship X");
    lines[5]["body"]["applied_option"] = json!("own");
    assert_eq!(decision(&lines).lifecycle, DecisionLifecycle::Acked);
    lines.push(answer(
        "00000000000000000000000010",
        HOST1_OPERATOR,
        4,
        10,
        "own",
        Some("Ship Y"),
        &[ACK, A1],
    ));
    let changed = decision(&lines);
    assert_eq!(changed.lifecycle, DecisionLifecycle::Amended);
    assert!(changed.pending_pivot);
}

#[test]
fn the_same_option_answered_concurrently_before_the_ack_stays_acked() {
    let mut lines = base();
    lines.push(answer(
        "00000000000000000000000010",
        HOST2_OPERATOR,
        1,
        3,
        "adapters",
        None,
        &[],
    ));
    let state = decision(&lines);
    assert_eq!(state.answer_history.len(), 2);
    assert_eq!(
        state.effective_receipt,
        Some(id("00000000000000000000000010"))
    );
    assert_eq!(state.applied_answer, Some(id(A1)));
    assert_eq!(state.lifecycle, DecisionLifecycle::Acked, "{state:?}");
    assert!(!state.pending_pivot);
    let mut other = base();
    other.push(answer(
        "00000000000000000000000010",
        HOST2_OPERATOR,
        1,
        3,
        "inbox",
        None,
        &[],
    ));
    let state = decision(&other);
    assert_eq!(
        state.effective_receipt,
        Some(id("00000000000000000000000010"))
    );
    assert_eq!(state.lifecycle, DecisionLifecycle::Amended);
    assert!(state.pending_pivot);
}

const HOST3_OPERATOR: &str = "h-00000000000000000000000003/operator";
const B: &str = "00000000000000000000000020";
const A2: &str = "00000000000000000000000021";

fn permutations(items: Vec<Value>) -> Vec<Vec<Value>> {
    fn heap(k: usize, items: &mut Vec<Value>, out: &mut Vec<Vec<Value>>) {
        if k <= 1 {
            out.push(items.clone());
            return;
        }
        for i in 0..k {
            heap(k - 1, items, out);
            let j = if k.is_multiple_of(2) { i } else { 0 };
            items.swap(j, k - 1);
        }
    }
    let mut items = items;
    let mut out = Vec::new();
    let k = items.len();
    heap(k, &mut items, &mut out);
    out
}

#[test]
fn an_offline_change_away_and_back_is_a_pivot_in_every_arrival_order() {
    let head: Vec<Value> = base().into_iter().take(5).collect();
    let tail = vec![
        base()[5].clone(),
        answer(B, HOST2_OPERATOR, 1, 10, "inbox", None, &[A1]),
        answer(A2, HOST2_OPERATOR, 2, 11, "adapters", None, &[B]),
    ];
    let mut seen: Option<DecisionState> = None;
    let orders = permutations(tail);
    assert_eq!(orders.len(), 6);
    for order in orders {
        let mut lines = head.clone();
        lines.extend(order);
        let state = decision(&lines);
        assert_eq!(state.effective_receipt, Some(id(A2)));
        assert_eq!(state.applied_answer, Some(id(A1)));
        assert_eq!(state.lifecycle, DecisionLifecycle::Amended);
        assert!(state.pending_pivot);
        if let Some(first) = &seen {
            assert_eq!(&state, first, "the same state in every arrival order");
        }
        seen = Some(state);
    }
}

#[test]
fn an_offline_change_away_is_a_pivot() {
    let mut lines = base();
    lines.push(answer(B, HOST2_OPERATOR, 1, 10, "inbox", None, &[A1]));
    let state = decision(&lines);
    assert_eq!(state.effective_receipt, Some(id(B)));
    assert_eq!(state.lifecycle, DecisionLifecycle::Amended);
    assert!(state.pending_pivot);
}

#[test]
fn a_change_the_ack_already_superseded_stays_acked() {
    let a0 = "00000000000000000000000022";
    let mut lines: Vec<Value> = base().into_iter().take(4).collect();
    lines.push(answer(a0, HOST2_OPERATOR, 1, 2, "adapters", None, &[]));
    lines.push(answer(B, HOST2_OPERATOR, 2, 2, "inbox", None, &[a0]));
    let mut a1 = base()[4].clone();
    a1["refs"]["causes"] = json!([B]);
    lines.push(a1);
    lines.push(base()[5].clone());
    lines.push(answer(A2, HOST3_OPERATOR, 1, 3, "adapters", None, &[]));
    let state = decision(&lines);
    assert_eq!(state.effective_receipt, Some(id(A2)));
    assert_eq!(state.applied_answer, Some(id(A1)));
    assert_eq!(state.lifecycle, DecisionLifecycle::Acked, "{state:?}");
    assert!(!state.pending_pivot);
}
