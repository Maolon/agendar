#![forbid(unsafe_code)]

pub mod cert;
pub mod client;
pub mod config;
pub mod daemon;
mod duplex;
pub mod gc;
pub mod mdns;
pub mod pairing;
pub mod protocol;
pub mod sync;
pub mod tls;

use std::time::Duration;

use thiserror::Error;

pub const MAX_FRAME_BYTES: usize = 12 * 1024 * 1024;

pub const MAX_UNAUTH_HANDSHAKES: usize = 4;

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

pub const PROTOCOL_VERSION: u8 = 2;

#[derive(Debug, Error)]
pub enum PeerError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("core error: {0}")]
    Core(#[from] agendar_core::error::AgendarError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("TLS error: {0}")]
    Tls(#[from] rustls::Error),

    #[error("certificate error: {0}")]
    Cert(String),

    #[error("crypto error: {0}")]
    Crypto(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("pairing error: {0}")]
    Pairing(String),

    #[error("validation error: {0}")]
    Validation(String),
}

pub type Result<T> = std::result::Result<T, PeerError>;

pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
