use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair},
};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, ServerConfig, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::verify_tls12_signature,
    crypto::verify_tls13_signature,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

/// Persistent self-signed TLS identity used by both LocalSend v2.1 HTTPS and FM-Link QUIC.
#[derive(Clone)]
pub struct DeviceIdentity {
    pub cert_der: Vec<u8>,
    pub pkcs8_key_der: Vec<u8>,
    pub fingerprint: String,
}

impl DeviceIdentity {
    pub fn load_or_create(identity_dir: &Path, alias: &str) -> Result<Self, String> {
        let cert_path = identity_dir.join("device-cert.der");
        let key_path = identity_dir.join("device-key.pkcs8");
        if cert_path.is_file()
            && key_path.is_file()
            && let (Ok(cert_der), Ok(pkcs8_key_der)) = (fs::read(&cert_path), fs::read(&key_path))
            && Self::validate_pair(&cert_der, &pkcs8_key_der).is_ok()
        {
            let fingerprint = sha256_hex(&cert_der);
            return Ok(Self {
                cert_der,
                pkcs8_key_der,
                fingerprint,
            });
        }
        let generated = Self::generate(alias)?;
        fs::create_dir_all(identity_dir)
            .map_err(|e| format!("Create transfer identity dir failed: {e}"))?;
        let _ = fs::write(&cert_path, &generated.cert_der);
        let _ = fs::write(&key_path, &generated.pkcs8_key_der);
        Ok(generated)
    }

    pub fn generate(alias: &str) -> Result<Self, String> {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|e| format!("ECDSA P-256 keygen failed: {e}"))?;
        let key_pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
                .map_err(|e| format!("ECDSA P-256 load failed: {e}"))?;
        let pub_bytes = key_pair.public_key().as_ref();

        let mut serial = [0u8; 16];
        ring::rand::SecureRandom::fill(&rng, &mut serial)
            .map_err(|e| format!("Serial random failed: {e}"))?;
        serial[0] &= 0x7F;
        serial[0] |= 0x01;

        let cn: String = alias
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'))
            .take(48)
            .collect();
        let cn = if cn.trim().is_empty() {
            "FilesMate".to_owned()
        } else {
            cn
        };

        let tbs = build_tbs_certificate(&serial, &cn, pub_bytes);
        let sig = key_pair
            .sign(&rng, &tbs)
            .map_err(|e| format!("Sign self-signed cert failed: {e}"))?;
        let cert_der = build_x509_certificate(&tbs, sig.as_ref());
        let pkcs8_key_der = pkcs8.as_ref().to_vec();
        Self::validate_pair(&cert_der, &pkcs8_key_der)?;
        let fingerprint = sha256_hex(&cert_der);
        Ok(Self {
            cert_der,
            pkcs8_key_der,
            fingerprint,
        })
    }

    fn validate_pair(cert_der: &[u8], pkcs8_key_der: &[u8]) -> Result<(), String> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS protocol config failed: {e}"))?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8_key_der.to_vec())),
            )
            .map_err(|e| format!("Invalid generated cert/key pair: {e}"))?;
        Ok(())
    }

    pub fn rustls_server_config(&self, alpn: Vec<Vec<u8>>) -> Result<ServerConfig, String> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("Server TLS versions error: {e}"))?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(self.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.pkcs8_key_der.clone())),
            )
            .map_err(|e| format!("Server TLS cert error: {e}"))?;
        cfg.alpn_protocols = alpn;
        Ok(cfg)
    }

    pub fn rustls_client_config_capturing(
        &self,
        alpn: Vec<Vec<u8>>,
        expected_fingerprint: Option<String>,
        captured_fingerprint: Option<Arc<Mutex<Option<String>>>>,
    ) -> Result<ClientConfig, String> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(SelfSignedFingerprintVerifier {
            expected_fingerprint,
            captured_fingerprint,
            provider: provider.clone(),
        });
        let mut cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("Client TLS versions error: {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(
                vec![CertificateDer::from(self.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.pkcs8_key_der.clone())),
            )
            .map_err(|e| format!("Client TLS auth cert error: {e}"))?;
        cfg.alpn_protocols = alpn;
        Ok(cfg)
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

/// Custom TLS verifier for LocalSend/FM-Link self-signed certificates:
/// cryptographically verifies the TLS handshake signature and optionally pins SHA-256 cert fingerprint.
#[derive(Debug)]
struct SelfSignedFingerprintVerifier {
    expected_fingerprint: Option<String>,
    captured_fingerprint: Option<Arc<Mutex<Option<String>>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for SelfSignedFingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual = sha256_hex(end_entity.as_ref());
        if let Some(slot) = &self.captured_fingerprint
            && let Ok(mut guard) = slot.lock()
        {
            *guard = Some(actual.clone());
        }
        if let Some(expected) = &self.expected_fingerprint
            && !expected.is_empty()
            && !expected.eq_ignore_ascii_case(&actual)
        {
            return Err(TlsError::General(format!(
                "Peer certificate fingerprint mismatch: expected {expected}, got {actual}"
            )));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

// --- Minimal ASN.1 DER X.509 v3 Certificate Encoder (ECDSA P-256 + SHA-256) ---

fn der_len(len: usize) -> Vec<u8> {
    if len < 0x80 {
        vec![len as u8]
    } else if len <= 0xFF {
        vec![0x81, len as u8]
    } else if len <= 0xFFFF {
        vec![0x82, (len >> 8) as u8, (len & 0xFF) as u8]
    } else {
        vec![
            0x83,
            ((len >> 16) & 0xFF) as u8,
            ((len >> 8) & 0xFF) as u8,
            (len & 0xFF) as u8,
        ]
    }
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 4 + content.len());
    out.push(tag);
    out.extend_from_slice(&der_len(content.len()));
    out.extend_from_slice(content);
    out
}

fn der_seq(items: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend_from_slice(item);
    }
    der_tlv(0x30, &body)
}

fn der_set(items: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend_from_slice(item);
    }
    der_tlv(0x31, &body)
}

fn der_int_unsigned(bytes: &[u8]) -> Vec<u8> {
    let mut stripped = bytes;
    while stripped.len() > 1 && stripped[0] == 0 {
        stripped = &stripped[1..];
    }
    let mut body = Vec::with_capacity(stripped.len() + 1);
    if stripped[0] & 0x80 != 0 {
        body.push(0);
    }
    body.extend_from_slice(stripped);
    der_tlv(0x02, &body)
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 1);
    body.push(0); // zero unused bits
    body.extend_from_slice(bytes);
    der_tlv(0x03, &body)
}

fn der_oid(encoded_body: &[u8]) -> Vec<u8> {
    der_tlv(0x06, encoded_body)
}

fn der_utf8(text: &str) -> Vec<u8> {
    der_tlv(0x0C, text.as_bytes())
}

fn der_generalized_time(text: &str) -> Vec<u8> {
    der_tlv(0x18, text.as_bytes())
}

fn build_tbs_certificate(serial: &[u8], cn: &str, p256_uncompressed_pub: &[u8]) -> Vec<u8> {
    // [0] EXPLICIT INTEGER 2 (X.509 v3)
    let version = der_tlv(0xA0, &der_int_unsigned(&[2]));
    let serial_num = der_int_unsigned(serial);

    // ecdsa-with-SHA256: 1.2.840.10045.4.3.2
    let sig_alg = der_seq(&[der_oid(&[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02])]);

    // CN=<cn> (OID 2.5.4.3 = 55 04 03)
    let atv = der_seq(&[der_oid(&[0x55, 0x04, 0x03]), der_utf8(cn)]);
    let name = der_seq(&[der_set(&[atv])]);

    // Validity: 2024-01-01 to 2099-12-31
    let validity = der_seq(&[
        der_generalized_time("20240101000000Z"),
        der_generalized_time("20991231235959Z"),
    ]);

    // SubjectPublicKeyInfo: id-ecPublicKey (1.2.840.10045.2.1) + prime256v1 (1.2.840.10045.3.1.7)
    let spki_alg = der_seq(&[
        der_oid(&[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]),
        der_oid(&[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]),
    ]);
    let spki = der_seq(&[spki_alg, der_bit_string(p256_uncompressed_pub)]);

    // Extensions [3]: SubjectAltName (2.5.29.17) with dNSName "localhost" & "filesmate.local" + iPAddress 127.0.0.1
    let san_values = der_seq(&[
        der_tlv(0x82, b"localhost"),
        der_tlv(0x82, b"filesmate.local"),
        der_tlv(0x87, &[127, 0, 0, 1]),
    ]);
    let san_ext = der_seq(&[der_oid(&[0x55, 0x1D, 0x11]), der_tlv(0x04, &san_values)]);
    let extensions = der_tlv(0xA3, &der_seq(&[san_ext]));

    der_seq(&[
        version,
        serial_num,
        sig_alg,
        name.clone(),
        validity,
        name,
        spki,
        extensions,
    ])
}

fn build_x509_certificate(tbs: &[u8], signature_asn1: &[u8]) -> Vec<u8> {
    let sig_alg = der_seq(&[der_oid(&[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02])]);
    der_seq(&[tbs.to_vec(), sig_alg, der_bit_string(signature_asn1)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_self_signed_cert_loads_into_rustls() {
        let id = DeviceIdentity::generate("FilesMate-Test").expect("cert generation failed");
        assert_eq!(id.fingerprint.len(), 64);
        assert!(id.rustls_server_config(vec![b"http/1.1".to_vec()]).is_ok());
        assert!(
            id.rustls_client_config_capturing(
                vec![b"http/1.1".to_vec()],
                Some(id.fingerprint.clone()),
                None
            )
            .is_ok()
        );
    }
}
