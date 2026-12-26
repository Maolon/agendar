use std::collections::BTreeMap;

use serde_json::{Value, json};

use agendar_core::model::{
    DecisionOption, DecisionState, EtaRange, EventId, OptionId, Reversibility, Sha256, UtcTime,
    canonical_json,
};

pub const TOKEN_TTL_S: i64 = 60;

pub use agendar_core::guard::{Guard, effective_risk, guard_for};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedToken {
    pub surface: String,
    pub ask: EventId,
    pub option: OptionId,
    pub revision: Sha256,
    pub receipt: Option<EventId>,
    pub label: String,
    pub risk: Reversibility,
    pub guard: Guard,
    pub explicit_choice: bool,
    pub expires_at: UtcTime,
    pub used: bool,
    pub notice_id: Option<String>,
    pub request_id: Option<String>,
    pub own_answer: Option<String>,
}

impl PreparedToken {
    pub fn is_expired(&self, now: UtcTime) -> bool {
        self.expires_at <= now
    }
}

#[derive(Debug, Default)]
pub struct TokenStore {
    tokens: BTreeMap<String, PreparedToken>,
}

impl TokenStore {
    pub fn insert(&mut self, token: String, value: PreparedToken) {
        self.tokens.retain(|_, candidate| !candidate.used);
        self.tokens.insert(token, value);
    }

    pub fn get(&self, token: &str) -> Option<&PreparedToken> {
        self.tokens.get(token)
    }

    pub fn get_mut(&mut self, token: &str) -> Option<&mut PreparedToken> {
        self.tokens.get_mut(token)
    }

    pub fn clear(&mut self) {
        self.tokens.clear();
    }
}

pub fn new_token() -> String {
    let first = ulid::Ulid::generate();
    let second = ulid::Ulid::generate();
    let digest = Sha256::from_bytes(format!("{first}{second}").as_bytes());
    digest.as_str()[..32].to_owned()
}

pub fn new_request_id() -> String {
    ulid::Ulid::generate().to_string()
}

pub fn new_notice_id() -> String {
    new_token()
}

pub fn receipt_preview(decision: &DecisionState, chosen: &DecisionOption) -> Value {
    let ruled_out: Vec<&DecisionOption> = decision
        .card
        .options
        .iter()
        .filter(|option| option.id != chosen.id)
        .collect();
    let mut value = json!({
        "preview": true,
        "ask": decision.id.as_str(),
        "node": decision.node.as_str(),
        "source": "human",
        "chose": chosen,
        "ruled_out": ruled_out,
        "done_when": decision.card.done_when,
    });
    if let Some(eta) = &chosen.eta
        && let Value::Object(object) = &mut value
    {
        object.insert("expected_eta".to_owned(), json!(eta));
    }
    value
}

pub fn prepare_data(
    token: String,
    expires_at: UtcTime,
    risk: Reversibility,
    label: String,
    receipt: Value,
    guard: Guard,
) -> Value {
    json!({
        "token": token,
        "expires_at": expires_at,
        "risk": risk,
        "label": label,
        "receipt": receipt,
        "guard": guard.as_str(),
    })
}

pub fn payload_digest(value: &Value) -> Sha256 {
    Sha256::from_bytes(canonical_json(value).as_bytes())
}

pub fn parse_eta(value: Option<&Value>) -> Result<Option<EtaRange>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|error| format!("expected_eta is not a valid ETA range: {error}")),
    }
}
