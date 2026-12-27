use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

use crate::{PeerError, Result};

const ED25519_ALG_ID: &[u8] = &[0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70];

const SUBJECT_NAME: &[u8] = &[
    0x30, 0x17, 0x31, 0x15, 0x30, 0x13, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x0c, b'a', b'g', b'e',
    b'n', b'd', b'a', b'r', b'-', b'p', b'e', b'e', b'r',
];

const VALIDITY: &[u8] = &[
    0x30, 0x22, 0x18, 0x0f, b'2', b'0', b'2', b'0', b'0', b'1', b'0', b'1', b'0', b'0', b'0', b'0',
    b'0', b'0', b'Z', 0x18, 0x0f, b'2', b'0', b'9', b'9', b'1', b'2', b'3', b'1', b'2', b'3', b'5',
    b'9', b'5', b'9', b'Z',
];

pub fn self_signed_ed25519_cert(
    pkcs8_bytes: &[u8],
) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
    let key_pair = Ed25519KeyPair::from_pkcs8(pkcs8_bytes)
        .map_err(|e| PeerError::Crypto(format!("invalid Ed25519 PKCS#8 key: {e}")))?;
    let pubkey = key_pair.public_key().as_ref();
    if pubkey.len() != 32 {
        return Err(PeerError::Crypto(
            "Ed25519 public key must be 32 bytes".into(),
        ));
    }

    let mut serial = [0u8; 8];
    serial.copy_from_slice(&pubkey[..8]);
    serial[0] &= 0x7f;
    if serial == [0u8; 8] {
        serial[7] = 1;
    }

    let mut tbs_body = Vec::with_capacity(256);
    tbs_body.extend_from_slice(&[0xa0, 0x03, 0x02, 0x01, 0x02]);
    write_der_integer(&mut tbs_body, &serial);
    tbs_body.extend_from_slice(ED25519_ALG_ID);
    tbs_body.extend_from_slice(SUBJECT_NAME);
    tbs_body.extend_from_slice(VALIDITY);
    tbs_body.extend_from_slice(SUBJECT_NAME);
    let mut spki_body = Vec::with_capacity(ED25519_ALG_ID.len() + 35);
    spki_body.extend_from_slice(ED25519_ALG_ID);
    spki_body.push(0x03);
    spki_body.push(33);
    spki_body.push(0x00);
    spki_body.extend_from_slice(pubkey);
    write_der_tlv(&mut tbs_body, 0x30, &spki_body);

    let mut tbs_cert = Vec::with_capacity(tbs_body.len() + 4);
    write_der_tlv(&mut tbs_cert, 0x30, &tbs_body);

    let sig = key_pair.sign(&tbs_cert);
    let sig_bytes = sig.as_ref();

    let mut cert_body = Vec::with_capacity(tbs_cert.len() + ED25519_ALG_ID.len() + 68);
    cert_body.extend_from_slice(&tbs_cert);
    cert_body.extend_from_slice(ED25519_ALG_ID);
    cert_body.push(0x03);
    cert_body.push(65);
    cert_body.push(0x00);
    cert_body.extend_from_slice(sig_bytes);

    let mut cert_der = Vec::with_capacity(cert_body.len() + 4);
    write_der_tlv(&mut cert_der, 0x30, &cert_body);

    let cert = CertificateDer::from(cert_der);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8_bytes.to_vec()));
    Ok((cert, key))
}

pub fn extract_ed25519_pubkey(cert: &CertificateDer<'_>) -> Result<[u8; 32]> {
    let der = cert.as_ref();
    let (cert_body, rest) = read_der_tlv(der, 0x30)?;
    if !rest.is_empty() {
        return Err(PeerError::Cert("trailing bytes after certificate".into()));
    }

    let (tbs_raw, tbs_body, after_tbs) = read_der_tlv_with_raw(cert_body, 0x30)?;

    if !after_tbs.starts_with(ED25519_ALG_ID) {
        return Err(PeerError::Cert(
            "certificate signature algorithm is not Ed25519".into(),
        ));
    }
    let after_alg = &after_tbs[ED25519_ALG_ID.len()..];

    let (sig_bits, after_sig) = read_der_tlv(after_alg, 0x03)?;
    if !after_sig.is_empty() || sig_bits.len() != 65 || sig_bits[0] != 0x00 {
        return Err(PeerError::Cert(
            "malformed Ed25519 certificate signature".into(),
        ));
    }
    let sig = &sig_bits[1..];

    let mut cursor = tbs_body;
    if cursor.first() == Some(&0xa0) {
        let (_, next) = read_der_tlv(cursor, 0xa0)?;
        cursor = next;
    }
    let (_, next) = read_der_tlv(cursor, 0x02)?;
    cursor = next;
    let (_, next) = read_der_tlv(cursor, 0x30)?;
    cursor = next;
    let (_, next) = read_der_tlv(cursor, 0x30)?;
    cursor = next;
    let (_, next) = read_der_tlv(cursor, 0x30)?;
    cursor = next;
    let (_, next) = read_der_tlv(cursor, 0x30)?;
    cursor = next;
    let (spki_body, _) = read_der_tlv(cursor, 0x30)?;

    if !spki_body.starts_with(ED25519_ALG_ID) {
        return Err(PeerError::Cert(
            "certificate SPKI algorithm is not Ed25519".into(),
        ));
    }
    let after_spki_alg = &spki_body[ED25519_ALG_ID.len()..];
    let (key_bits, after_key) = read_der_tlv(after_spki_alg, 0x03)?;
    if !after_key.is_empty() || key_bits.len() != 33 || key_bits[0] != 0x00 {
        return Err(PeerError::Cert("malformed Ed25519 SPKI bit string".into()));
    }

    let mut pubkey = [0u8; 32];
    pubkey.copy_from_slice(&key_bits[1..]);

    UnparsedPublicKey::new(&ED25519, &pubkey)
        .verify(tbs_raw, sig)
        .map_err(|_| {
            PeerError::Cert("Ed25519 certificate self-signature verification failed".into())
        })?;

    Ok(pubkey)
}

pub fn pubkey_fingerprint(pubkey: &[u8; 32]) -> String {
    let digest = Sha256::digest(pubkey);
    hex::encode(digest)
}

fn write_der_tlv(out: &mut Vec<u8>, tag: u8, value: &[u8]) {
    out.push(tag);
    write_der_len(out, value.len());
    out.extend_from_slice(value);
}

fn write_der_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
}

fn write_der_integer(out: &mut Vec<u8>, positive_be: &[u8]) {
    let mut start = 0;
    while start + 1 < positive_be.len() && positive_be[start] == 0 {
        start += 1;
    }
    let slice = &positive_be[start..];
    out.push(0x02);
    if slice[0] & 0x80 != 0 {
        write_der_len(out, slice.len() + 1);
        out.push(0x00);
    } else {
        write_der_len(out, slice.len());
    }
    out.extend_from_slice(slice);
}

fn read_der_tlv(input: &[u8], expected_tag: u8) -> Result<(&[u8], &[u8])> {
    let (_, value, rest) = read_der_tlv_with_raw(input, expected_tag)?;
    Ok((value, rest))
}

fn read_der_tlv_with_raw(input: &[u8], expected_tag: u8) -> Result<(&[u8], &[u8], &[u8])> {
    if input.len() < 2 {
        return Err(PeerError::Cert("unexpected EOF in DER".into()));
    }
    if input[0] != expected_tag {
        return Err(PeerError::Cert(format!(
            "unexpected DER tag 0x{:02x}, expected 0x{:02x}",
            input[0], expected_tag
        )));
    }
    let (len, header_len) = if input[1] & 0x80 == 0 {
        (input[1] as usize, 2)
    } else {
        let count = (input[1] & 0x7f) as usize;
        if count == 0 || count > 2 || input.len() < 2 + count {
            return Err(PeerError::Cert("unsupported DER length encoding".into()));
        }
        let mut len = 0usize;
        for &b in &input[2..2 + count] {
            len = (len << 8) | (b as usize);
        }
        (len, 2 + count)
    };
    let end = header_len
        .checked_add(len)
        .ok_or_else(|| PeerError::Cert("DER length overflow".into()))?;
    if end > input.len() {
        return Err(PeerError::Cert("DER element truncated".into()));
    }
    Ok((&input[..end], &input[header_len..end], &input[end..]))
}

#[cfg(test)]
mod tests {
    use ring::rand::SystemRandom;

    use super::*;

    #[test]
    fn round_trip_self_signed_ed25519_cert() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("keygen");
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse");
        let (cert, _key) = self_signed_ed25519_cert(pkcs8.as_ref()).expect("cert");
        let extracted = extract_ed25519_pubkey(&cert).expect("extract");
        assert_eq!(extracted.as_slice(), kp.public_key().as_ref());
    }

    #[test]
    fn tampered_cert_fails_self_signature() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("keygen");
        let (cert, _) = self_signed_ed25519_cert(pkcs8.as_ref()).expect("cert");
        let mut mutated = cert.as_ref().to_vec();
        let last = mutated.len() - 1;
        mutated[last] ^= 0xff;
        assert!(extract_ed25519_pubkey(&CertificateDer::from(mutated)).is_err());
    }
}
