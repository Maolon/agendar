use std::sync::{Arc, RwLock};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error as TlsError,
    ServerConfig, SignatureScheme,
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

use crate::Result;
use crate::cert::{extract_ed25519_pubkey, pubkey_fingerprint, self_signed_ed25519_cert};
use crate::config::{PeerIdentity, PeerStore};

fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn build_mtls_server_config(
    identity: &PeerIdentity,
    peers: Arc<RwLock<PeerStore>>,
) -> Result<Arc<ServerConfig>> {
    let provider = ring_provider();
    let (cert, key) = self_signed_ed25519_cert(&identity.pkcs8_bytes()?)?;
    let verifier = Arc::new(PinnedClientVerifier {
        peers,
        provider: Arc::clone(&provider),
    });
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert], key)?;
    Ok(Arc::new(config))
}

pub fn build_mtls_client_config(
    identity: &PeerIdentity,
    expected_server_pubkey: [u8; 32],
) -> Result<Arc<ClientConfig>> {
    let provider = ring_provider();
    let (cert, key) = self_signed_ed25519_cert(&identity.pkcs8_bytes()?)?;
    let verifier = Arc::new(PinnedServerVerifier {
        expected: ServerPin::ExactPubkey(expected_server_pubkey),
        provider: Arc::clone(&provider),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![cert], key)?;
    Ok(Arc::new(config))
}

pub fn build_pairing_server_config(identity: &PeerIdentity) -> Result<Arc<ServerConfig>> {
    let provider = ring_provider();
    let (cert, key) = self_signed_ed25519_cert(&identity.pkcs8_bytes()?)?;
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    Ok(Arc::new(config))
}

pub fn build_pairing_client_config(expected_fingerprint: String) -> Result<Arc<ClientConfig>> {
    let provider = ring_provider();
    let verifier = Arc::new(PinnedServerVerifier {
        expected: ServerPin::Fingerprint(expected_fingerprint.to_ascii_lowercase()),
        provider: Arc::clone(&provider),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

pub fn peer_server_name() -> ServerName<'static> {
    ServerName::try_from("agendar.peer").expect("valid static DNS name")
}

#[derive(Debug)]
struct PinnedClientVerifier {
    peers: Arc<RwLock<PeerStore>>,
    provider: Arc<CryptoProvider>,
}

impl ClientCertVerifier for PinnedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, TlsError> {
        let pubkey = extract_ed25519_pubkey(end_entity)
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        let store = self
            .peers
            .read()
            .map_err(|_| TlsError::General("peer store lock poisoned".into()))?;
        if store.find_by_pubkey(&pubkey).is_some() {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(TlsError::InvalidCertificate(
                CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::InappropriateHandshakeMessage {
            expect_types: vec![],
            got_type: rustls::HandshakeType::CertificateVerify,
        })
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

#[derive(Debug)]
enum ServerPin {
    ExactPubkey([u8; 32]),
    Fingerprint(String),
}

#[derive(Debug)]
struct PinnedServerVerifier {
    expected: ServerPin,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        let pubkey = extract_ed25519_pubkey(end_entity)
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        let matched = match &self.expected {
            ServerPin::ExactPubkey(expected) => pubkey == *expected,
            ServerPin::Fingerprint(expected_fp) => crate::ct_eq(
                pubkey_fingerprint(&pubkey).as_bytes(),
                expected_fp.as_bytes(),
            ),
        };
        if matched {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::InvalidCertificate(
                CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::InappropriateHandshakeMessage {
            expect_types: vec![],
            got_type: rustls::HandshakeType::CertificateVerify,
        })
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}
