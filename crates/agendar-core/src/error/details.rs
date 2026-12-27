pub const VAULT_MANIFEST_NOT_ON_DEVICE: &str = "vault_manifest_not_on_device";
pub const VAULT_UNREADABLE: &str = "vault_unreadable";
pub const LOCAL_DATA_UNREADABLE: &str = "local_data_unreadable";
pub const INVALID_EVENT_ID: &str = "invalid_event_id";
pub const INVALID_REVISION: &str = "invalid_revision";
pub const INVALID_OPTION_ID: &str = "invalid_option_id";
pub const INVALID_PROJECT: &str = "invalid_project";
pub const INVALID_TIME: &str = "invalid_time";
pub const NOT_FOUND: &str = "not_found";
pub const OWN_ANSWER_TOO_LONG: &str = "own_answer_too_long";
pub const ECHO_MISMATCH: &str = "echo_mismatch";
pub const ECHO_MISSING: &str = "echo_missing";
pub const HANDOFF_NOT_OFFERED: &str = "handoff_not_offered";

pub const HOST: &[&str] = &[
    VAULT_MANIFEST_NOT_ON_DEVICE,
    VAULT_UNREADABLE,
    LOCAL_DATA_UNREADABLE,
    INVALID_EVENT_ID,
    INVALID_REVISION,
    INVALID_OPTION_ID,
    INVALID_PROJECT,
    INVALID_TIME,
    NOT_FOUND,
    OWN_ANSWER_TOO_LONG,
    ECHO_MISMATCH,
    ECHO_MISSING,
    HANDOFF_NOT_OFFERED,
];

pub const CORE: &[&str] = &[
    "vault_root_missing",
    "vault_missing",
    "vault_symlink",
    "vault_manifest_not_file",
    "vault_manifest_too_large",
    "vault_manifest_malformed",
    "vault_manifest_missing_version",
    "vault_manifest_version",
    "vault_manifest_shape",
    "missing_directory",
    "vault_path",
    "vault_path_not_directory",
    "vault_escape",
    "empty_path",
    "invalid_path",
    "not_a_directory",
    "vault_data_separation",
    "local_state_outside_data_root",
    "local_state_not_directory",
    "local_state_path",
    "local_state_symlink",
    "local_state_not_file",
    "local_state_too_large",
    "local_state_malformed",
    "local_state_alias",
    "local_state_serialize",
    "local_state_unsupported",
    "lock_timeout",
    "missing_identity",
    "identity_missing_version",
    "identity_version",
    "identity_malformed",
    "config_missing_version",
    "config_version",
    "config_malformed",
    "runtime_missing_version",
    "runtime_version",
    "runtime_malformed",
    "index_alias",
    "index_digest",
    "index_id",
    "index_inside_vault",
    "index_leaf_unstable",
    "index_path",
    "index_slug",
    "index_symlink",
    "integrity_check",
    "foreign_key_check",
    "schema_incomplete",
    "schema_version",
    "schema_version_unsupported",
    "vault_id_mismatch",
    "cached_event_missing",
    "projection_decode",
    "policy_projection",
    "source_waiting",
    "source_missing",
    "source_not_file",
    "source_shrunk",
    "invalid_source_path",
    "batch_limit",
    "blob_missing",
    "blob_pending_digest",
    "blob_pending_length",
    "vault_io",
    "pending_bytes_unreadable",
    "writer_journal_malformed",
    "writer_journal_version",
    "writer_journal_mismatch",
    "writer_sealed",
    "event_line_too_long",
    "id_exhausted",
    "seq_exhausted",
    "project_not_found",
    "decision_not_found",
    "decision_withdrawn",
    "answer_not_found",
    "unknown_option",
    "own_answer_missing",
    "own_answer_with_option",
    "done_when_count",
    "not_a_rescue",
    "rescue_without_node",
    "stale_rescue",
    "feature_not_found",
    "delivery_not_found",
    "delivery_superseded",
    "send_back_requires_reason",
    "too_many_comments",
    "snooze_too_long",
    "snooze_default_near",
    "need_not_waiting",
    "blank_string",
    "length",
    "control_character",
    "demo_out_of_range",
    "line_out_of_range",
    "region_out_of_range",
    "annotation_line_out_of_range",
    "annotation_quote_not_found",
    "mail_thread_not_found",
    "mail_thread_ref_self",
    "mail_handoff_self",
    "mail_handoff_target",
    "mail_handoff_target_resolved",
    "mail_handoff_max_hops",
    "mail_handoff_not_found",
    "mail_handoff_not_incoming",
    "mail_handoff_chain_closed",
    "mail_handoff_not_actionable",
    "mail_handoff_project",
];

pub fn listed(detail: &str) -> Option<&'static str> {
    all().find(|code| *code == detail)
}

pub fn all() -> impl Iterator<Item = &'static str> {
    CORE.iter().chain(HOST).copied()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{CORE, HOST, all, listed};

    #[test]
    fn every_code_is_listed_once_in_one_spelling() {
        let mut seen = BTreeSet::new();
        for code in all() {
            assert!(seen.insert(code), "{code} is listed twice");
            assert!(
                code.starts_with(|first: char| first.is_ascii_lowercase())
                    && code
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{code} is not a snake_case code"
            );
            assert_eq!(listed(code), Some(code));
        }
        assert_eq!(seen.len(), CORE.len() + HOST.len());
        assert_eq!(listed("sqlite: disk I/O error"), None);
        assert_eq!(listed(""), None);
    }
}
