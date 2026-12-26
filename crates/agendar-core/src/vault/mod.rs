pub mod blobs;
pub mod listing;
pub mod paths;
pub mod reader;
pub mod writer;

pub use crate::error::Result;
pub use crate::model::{SourcePath, parse_event};
pub use crate::runtime::LocalPaths;

pub use blobs::{blob_journal_path, blob_lock_path, put_blob, read_blob, read_blob_with_overlay};
pub use paths::{
    Vault, VaultManifest, blob_relative_path, contained_path, contains_vault_manifest,
    ensure_directory, ensure_host_directory, host_relative_path, validate_overlay_root,
    writer_file_name, writer_relative_path,
};
pub use reader::{LineRecord, MAX_BATCH_BYTES, MAX_LINE_BYTES, TailBatch, read_complete_lines};
pub use writer::{
    AppendResult, Clock, EventDraft, Following, IdSource, SEGMENT_SEAL_THRESHOLD, SealReason,
    SystemClock, UlidIdSource, WriterKey, append_event, append_event_reserved,
    append_events_reserved, recover_writer, seal_writer, segment_would_seal, segment_write_calls,
    writer_journal_path, writer_lock_path,
};
