use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::{AgendarError, ErrorCode, Result};

pub const MAX_LINE_BYTES: usize = 65_536;

pub const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRecord {
    pub start: u64,
    pub end: u64,
    pub bytes: Vec<u8>,
    pub oversized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailBatch {
    pub lines: Vec<LineRecord>,
    pub next_offset: u64,
    pub observed_size: u64,
    pub trailing_partial: bool,
}

pub fn read_complete_lines(path: &Path, offset: u64, max_bytes: usize) -> Result<TailBatch> {
    if max_bytes == 0 {
        return Err(AgendarError::validation_at(
            "/max_bytes",
            "batch_limit",
            "The read batch limit must be greater than zero.",
        ));
    }
    let budget = max_bytes.min(MAX_BATCH_BYTES);

    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(source_error(
                "source_missing",
                "Cannot read Vault source: the file was not found.",
                true,
            ));
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        return Err(AgendarError::validation_at(
            "/source",
            "vault_symlink",
            "Vault source files must not be symbolic links.",
        ));
    }
    if !metadata.is_file() {
        return Err(source_error(
            "source_not_file",
            "Cannot read Vault source: it is not a regular file.",
            false,
        ));
    }

    let mut file = File::open(path)?;
    let observed_size = file.metadata()?.len();
    if offset > observed_size {
        return Err(source_error(
            "source_shrunk",
            "Cannot read Vault source: it is shorter than the recorded offset.",
            false,
        ));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file.take(observed_size - offset));

    let mut lines = Vec::new();
    let mut cursor = offset;
    let mut batch_bytes = 0_usize;
    let mut trailing_partial = false;
    loop {
        if !lines.is_empty() && batch_bytes >= budget {
            break;
        }
        match read_line_bounded(&mut reader)? {
            LineRead::Eof => break,
            LineRead::Partial => {
                trailing_partial = true;
                break;
            }
            LineRead::Complete {
                bytes,
                full_len,
                oversized,
            } => {
                let length = usize::try_from(full_len).unwrap_or(usize::MAX);
                if !lines.is_empty() && !oversized && batch_bytes.saturating_add(length) > budget {
                    break;
                }
                let start = cursor;
                cursor = cursor.saturating_add(full_len);
                batch_bytes = batch_bytes.saturating_add(length);
                lines.push(LineRecord {
                    start,
                    end: cursor,
                    bytes,
                    oversized,
                });
            }
        }
    }

    Ok(TailBatch {
        lines,
        next_offset: cursor,
        observed_size,
        trailing_partial,
    })
}

enum LineRead {
    Eof,
    Partial,
    Complete {
        bytes: Vec<u8>,
        full_len: u64,
        oversized: bool,
    },
}

fn read_line_bounded<R: BufRead>(reader: &mut R) -> Result<LineRead> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut full_len = 0_u64;
    let mut oversized = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if full_len == 0 {
                Ok(LineRead::Eof)
            } else {
                Ok(LineRead::Partial)
            };
        }
        let found = available.iter().position(|byte| *byte == b'\n');
        let take = found.map_or(available.len(), |index| index + 1);
        let remaining = MAX_LINE_BYTES.saturating_sub(buffer.len());
        let keep = take.min(remaining);
        buffer.extend_from_slice(&available[..keep]);
        if keep < take {
            oversized = true;
        }
        full_len = full_len.saturating_add(take as u64);
        reader.consume(take);
        if found.is_some() {
            return Ok(LineRead::Complete {
                bytes: buffer,
                full_len,
                oversized,
            });
        }
    }
}

fn source_error(detail: &str, message: &str, retryable: bool) -> AgendarError {
    AgendarError::new(ErrorCode::Io, message)
        .with_detail(detail)
        .with_retryable(retryable)
        .with_hint("Keep the Vault in place and retry; do not delete source files.")
}
