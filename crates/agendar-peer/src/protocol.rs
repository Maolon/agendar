use std::collections::BTreeMap;
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::{MAX_FRAME_BYTES, PROTOCOL_VERSION, PeerError, Result};

const TAG_HELLO: u8 = 0x01;
const TAG_DELTA: u8 = 0x02;
const TAG_BLOB_GET: u8 = 0x03;
const TAG_BLOB_DATA: u8 = 0x04;

const MAX_HEADER_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelloMsg {
    pub v: u8,
    pub vault_id: String,
    pub host_id: String,
    pub watermarks: BTreeMap<String, (u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaMsg {
    pub rel_path: String,
    pub byte_start: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobGetMsg {
    pub rel_path: String,
    pub expected_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobDataMsg {
    pub rel_path: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Hello(HelloMsg),
    Delta(DeltaMsg),
    BlobGet(BlobGetMsg),
    BlobData(BlobDataMsg),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeltaHeader {
    rel_path: String,
    byte_start: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BlobDataHeader {
    rel_path: String,
    sha256: String,
}

pub fn write_frame<W: Write>(writer: &mut W, frame: &Frame) -> Result<()> {
    let payload = encode_frame(frame)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(PeerError::Protocol(format!(
            "outbound frame exceeds MAX_FRAME_BYTES ({} > {MAX_FRAME_BYTES})",
            payload.len()
        )));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| PeerError::Protocol("frame length overflow".into()))?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(reader: &mut R) -> Result<Option<Frame>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(PeerError::Io(e)),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(PeerError::Protocol(format!(
            "invalid frame length {len} (max {MAX_FRAME_BYTES})"
        )));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    decode_frame(&payload).map(Some)
}

pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>> {
    match frame {
        Frame::Hello(msg) => {
            let body = serde_json::to_vec(msg)?;
            let mut out = Vec::with_capacity(1 + body.len());
            out.push(TAG_HELLO);
            out.extend_from_slice(&body);
            Ok(out)
        }
        Frame::Delta(msg) => {
            let header = serde_json::to_vec(&DeltaHeader {
                rel_path: msg.rel_path.clone(),
                byte_start: msg.byte_start,
            })?;
            encode_tagged_binary(TAG_DELTA, &header, &msg.bytes)
        }
        Frame::BlobGet(msg) => {
            let body = serde_json::to_vec(msg)?;
            let mut out = Vec::with_capacity(1 + body.len());
            out.push(TAG_BLOB_GET);
            out.extend_from_slice(&body);
            Ok(out)
        }
        Frame::BlobData(msg) => {
            let header = serde_json::to_vec(&BlobDataHeader {
                rel_path: msg.rel_path.clone(),
                sha256: msg.sha256.clone(),
            })?;
            encode_tagged_binary(TAG_BLOB_DATA, &header, &msg.bytes)
        }
    }
}

pub fn decode_frame(payload: &[u8]) -> Result<Frame> {
    let (&tag, rest) = payload
        .split_first()
        .ok_or_else(|| PeerError::Protocol("empty frame payload".into()))?;
    match tag {
        TAG_HELLO => {
            let msg: HelloMsg = serde_json::from_slice(rest)?;
            if msg.v != PROTOCOL_VERSION {
                return Err(PeerError::Protocol(format!(
                    "unsupported protocol version {}",
                    msg.v
                )));
            }
            Ok(Frame::Hello(msg))
        }
        TAG_DELTA => {
            let (header_bytes, bytes) = decode_tagged_binary(rest)?;
            let header: DeltaHeader = serde_json::from_slice(header_bytes)?;
            Ok(Frame::Delta(DeltaMsg {
                rel_path: header.rel_path,
                byte_start: header.byte_start,
                bytes: bytes.to_vec(),
            }))
        }
        TAG_BLOB_GET => {
            let msg: BlobGetMsg = serde_json::from_slice(rest)?;
            Ok(Frame::BlobGet(msg))
        }
        TAG_BLOB_DATA => {
            let (header_bytes, bytes) = decode_tagged_binary(rest)?;
            let header: BlobDataHeader = serde_json::from_slice(header_bytes)?;
            Ok(Frame::BlobData(BlobDataMsg {
                rel_path: header.rel_path,
                sha256: header.sha256,
                bytes: bytes.to_vec(),
            }))
        }
        other => Err(PeerError::Protocol(format!(
            "unknown frame tag 0x{other:02x}"
        ))),
    }
}

fn encode_tagged_binary(tag: u8, header: &[u8], body: &[u8]) -> Result<Vec<u8>> {
    if header.len() > MAX_HEADER_BYTES {
        return Err(PeerError::Protocol("frame header exceeds limit".into()));
    }
    let hlen = u32::try_from(header.len())
        .map_err(|_| PeerError::Protocol("header length overflow".into()))?;
    let mut out = Vec::with_capacity(1 + 4 + header.len() + body.len());
    out.push(tag);
    out.extend_from_slice(&hlen.to_be_bytes());
    out.extend_from_slice(header);
    out.extend_from_slice(body);
    Ok(out)
}

fn decode_tagged_binary(input: &[u8]) -> Result<(&[u8], &[u8])> {
    if input.len() < 4 {
        return Err(PeerError::Protocol(
            "truncated binary frame header length".into(),
        ));
    }
    let hlen = u32::from_be_bytes([input[0], input[1], input[2], input[3]]) as usize;
    if hlen > MAX_HEADER_BYTES || 4 + hlen > input.len() {
        return Err(PeerError::Protocol(
            "invalid binary frame header length".into(),
        ));
    }
    Ok((&input[4..4 + hlen], &input[4 + hlen..]))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn round_trip_all_frames() {
        let frames = vec![
            Frame::Hello(HelloMsg {
                v: PROTOCOL_VERSION,
                vault_id: "01JABCDEF".into(),
                host_id: "h-alpha".into(),
                watermarks: BTreeMap::from([(
                    "projects/p/h-beta/operator.jsonl".into(),
                    (42, "aa".into()),
                )]),
            }),
            Frame::Delta(DeltaMsg {
                rel_path: "projects/p/h-alpha/operator.jsonl".into(),
                byte_start: 0,
                bytes: b"{\"id\":1}\n".to_vec(),
            }),
            Frame::BlobGet(BlobGetMsg {
                rel_path: "projects/p/h-alpha/blobs/deadbeef.png".into(),
                expected_sha256: "deadbeef".into(),
            }),
            Frame::BlobData(BlobDataMsg {
                rel_path: "projects/p/h-alpha/blobs/deadbeef.png".into(),
                sha256: "deadbeef".into(),
                bytes: vec![1, 2, 3, 4],
            }),
        ];

        let mut buf = Vec::new();
        for f in &frames {
            write_frame(&mut buf, f).expect("write");
        }
        let mut cur = Cursor::new(buf);
        for expected in &frames {
            let got = read_frame(&mut cur).expect("read").expect("some");
            assert_eq!(&got, expected);
        }
        assert!(read_frame(&mut cur).expect("eof").is_none());
    }

    #[test]
    fn rejects_oversized_frame_length() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes());
        let mut cur = Cursor::new(buf);
        assert!(read_frame(&mut cur).is_err());
    }
}
