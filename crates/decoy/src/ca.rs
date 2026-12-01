//! The Decoy CA: generated once, persisted in the state directory, and used to mint a leaf
//! certificate on demand for every Intercepted Host a client asks for by SNI.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType, date_time_ymd,
};
use rustls::crypto::ring::sign::any_supported_type;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

use crate::state::SharedState;

const CA_CERT_FILE: &str = "ca.pem";
const CA_KEY_FILE: &str = "ca-key.pem";

/// The CA plus a cache of the leaf certificates minted from it.
pub struct DecoyCa {
    cert_pem: String,
    issuer: Issuer<'static, KeyPair>,
    leaves: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl DecoyCa {
    /// Load the CA from `state_dir`, generating and persisting it on first use.
    pub fn load_or_create(state_dir: &Path) -> Result<Self> {
        fs::create_dir_all(state_dir)
            .with_context(|| format!("creating state dir {}", state_dir.display()))?;
        let cert_path = state_dir.join(CA_CERT_FILE);
        let key_path = state_dir.join(CA_KEY_FILE);
        if cert_path.exists() && key_path.exists() {
            let cert_pem = fs::read_to_string(&cert_path)?;
            let key = KeyPair::from_pem(&fs::read_to_string(&key_path)?)
                .with_context(|| format!("parsing {}", key_path.display()))?;
            let issuer = Issuer::from_ca_cert_pem(&cert_pem, key)
                .with_context(|| format!("parsing {}", cert_path.display()))?;
            return Ok(Self::new(cert_pem, issuer));
        }
        let (cert_pem, key_pem, issuer) = Self::generate()?;
        write_private(&key_path, key_pem.as_bytes())?;
        fs::write(&cert_path, &cert_pem)?;
        Ok(Self::new(cert_pem, issuer))
    }

    /// A throwaway in-memory CA, for tests.
    pub fn ephemeral() -> Result<Self> {
        let (cert_pem, _, issuer) = Self::generate()?;
        Ok(Self::new(cert_pem, issuer))
    }

    fn new(cert_pem: String, issuer: Issuer<'static, KeyPair>) -> Self {
        Self {
            cert_pem,
            issuer,
            leaves: Mutex::new(HashMap::new()),
        }
    }

    fn generate() -> Result<(String, String, Issuer<'static, KeyPair>)> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::OrganizationName, "SlopKit Decoy");
        dn.push(DnType::CommonName, "SlopKit Decoy CA");
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        // Long validity on purpose, see the leaf-validity ADR.
        params.not_before = date_time_ymd(2020, 1, 1);
        params.not_after = date_time_ymd(2100, 1, 1);
        let cert = params.self_signed(&key)?;
        let key_pem = key.serialize_pem();
        Ok((cert.pem(), key_pem, Issuer::new(params, key)))
    }

    /// The CA certificate, PEM encoded. This is what clients must trust.
    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// The certified key (leaf + key) for `host`, minted on first use and cached.
    pub fn leaf_for(&self, host: &str) -> Result<Arc<CertifiedKey>> {
        let host = host.to_ascii_lowercase();
        if let Some(found) = self.leaves.lock().unwrap().get(&host) {
            return Ok(found.clone());
        }
        let minted = Arc::new(self.mint(&host)?);
        let mut leaves = self.leaves.lock().unwrap();
        Ok(leaves.entry(host).or_insert(minted).clone())
    }

    fn mint(&self, host: &str) -> Result<CertifiedKey> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, host);
        params.distinguished_name = dn;
        params.subject_alt_names = vec![match host.parse::<std::net::IpAddr>() {
            Ok(ip) => SanType::IpAddress(ip),
            Err(_) => SanType::DnsName(host.try_into().context("host is not a valid DNS name")?),
        }];
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        // Validity spans a wide window so that clients whose clock Jetlag has shifted still
        // accept it.
        params.not_before = date_time_ymd(2020, 1, 1);
        params.not_after = date_time_ymd(2099, 1, 1);
        let cert = params.signed_by(&key, &self.issuer)?;
        let der = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let signing_key = any_supported_type(&der)?;
        Ok(CertifiedKey::new(
            vec![CertificateDer::from(cert.der().to_vec())],
            signing_key,
        ))
    }
}

/// Resolves the server certificate by SNI, and only for Intercepted Hosts.
pub struct SniResolver {
    pub ca: Arc<DecoyCa>,
    pub state: SharedState,
}

impl std::fmt::Debug for SniResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SniResolver")
    }
}

impl ResolvesServerCert for SniResolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?;
        if !self.state.is_intercepted(name) {
            tracing::warn!(
                sni = name,
                "TLS handshake for a host that is not intercepted"
            );
            return None;
        }
        match self.ca.leaf_for(name) {
            Ok(leaf) => Some(leaf),
            Err(error) => {
                tracing::error!(sni = name, %error, "minting leaf certificate failed");
                None
            }
        }
    }
}

#[cfg(unix)]
fn write_private(path: &PathBuf, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &PathBuf, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes)?;
    Ok(())
}
