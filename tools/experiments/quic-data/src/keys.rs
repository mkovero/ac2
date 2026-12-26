//! Throwaway keys for a run, generated into a folder of their own. Nothing of ac2's is read.

use std::path::Path;
use std::sync::Arc;

use ac2_proto::PROTO_VERSION;
use ac2_zmq::{CurveClient, KeyPair, PublicKey, SecretKey};
use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};

type R<T> = Result<T, String>;

fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

pub fn generate(dir: &Path) -> R<()> {
    std::fs::create_dir_all(dir).map_err(e)?;
    for who in ["server", "client"] {
        let k = KeyPair::generate().map_err(e)?;
        let c = rcgen::generate_simple_self_signed(vec!["quic-data".into()]).map_err(e)?;
        let put =
            |ext: &str, b: &[u8]| std::fs::write(dir.join(format!("{who}.{ext}")), b).map_err(e);
        put("curve.pub", k.public.to_z85().as_bytes())?;
        put("curve.key", k.secret.to_z85().as_bytes())?;
        put("cert", c.cert.der())?;
        put("cert.key", &c.signing_key.serialize_der())?;
    }
    Ok(())
}

fn text(dir: &Path, name: &str) -> R<String> {
    std::fs::read_to_string(dir.join(name)).map_err(|x| format!("{name}: {x}"))
}

pub fn curve(dir: &Path, who: &str) -> R<KeyPair> {
    Ok(KeyPair {
        public: PublicKey::from_z85(&text(dir, &format!("{who}.curve.pub"))?).map_err(e)?,
        secret: SecretKey::from_z85(&text(dir, &format!("{who}.curve.key"))?).map_err(e)?,
    })
}

pub fn curve_public(dir: &Path, who: &str) -> R<PublicKey> {
    PublicKey::from_z85(&text(dir, &format!("{who}.curve.pub"))?).map_err(e)
}

pub fn curve_client(dir: &Path) -> R<CurveClient> {
    Ok(CurveClient {
        keys: curve(dir, "client")?,
        server_key: curve_public(dir, "server")?,
    })
}

/// Accepts exactly one certificate, byte for byte: the pinned key of the other end, as CURVE
/// pins it. TLS still proves that the peer holds its secret key.
#[derive(Debug)]
struct Pinned {
    cert: Vec<u8>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl Pinned {
    fn check(&self, c: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        if c.as_ref() == self.cert {
            Ok(())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
    }
    fn signed(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            m,
            c,
            d,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn no_12() -> rustls::Error {
    rustls::Error::General("TLS 1.3 only".into())
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        c: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check(c).map(|()| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_12())
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Pinned {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        c: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check(c).map(|()| ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_12())
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.schemes()
    }
}

/// The protocol version is negotiated here: another one does not connect at all.
fn alpn() -> Vec<Vec<u8>> {
    vec![format!("ac2-data/{PROTO_VERSION}").into_bytes()]
}

fn own(dir: &Path, who: &str) -> R<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
    let get = |n: String| std::fs::read(dir.join(&n)).map_err(|x| format!("{n}: {x}"));
    Ok((
        CertificateDer::from(get(format!("{who}.cert"))?),
        PrivatePkcs8KeyDer::from(get(format!("{who}.cert.key"))?).into(),
    ))
}

/// Classic X25519 key agreement, as CURVE has: the deprecation asks for a post-quantum one,
/// whose larger handshake would be a second difference between the paths.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn pinned(dir: &Path, who: &str) -> R<Arc<Pinned>> {
    Ok(Arc::new(Pinned {
        cert: own(dir, who)?.0.as_ref().to_vec(),
        provider: Arc::new(provider()),
    }))
}

pub fn quic_server(dir: &Path) -> R<quinn::ServerConfig> {
    let v = pinned(dir, "client")?;
    let (cert, key) = own(dir, "server")?;
    let mut c = rustls::ServerConfig::builder_with_provider(Arc::clone(&v.provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(e)?
        .with_client_cert_verifier(v)
        .with_single_cert(vec![cert], key)
        .map_err(e)?;
    c.alpn_protocols = alpn();
    Ok(quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(c).map_err(e)?,
    )))
}

pub fn quic_client(dir: &Path) -> R<quinn::ClientConfig> {
    let v = pinned(dir, "server")?;
    let (cert, key) = own(dir, "client")?;
    let mut c = rustls::ClientConfig::builder_with_provider(Arc::clone(&v.provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(e)?
        .dangerous()
        .with_custom_certificate_verifier(v)
        .with_client_auth_cert(vec![cert], key)
        .map_err(e)?;
    c.alpn_protocols = alpn();
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(c).map_err(e)?,
    )))
}
