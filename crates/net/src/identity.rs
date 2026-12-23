use anyhow::{ensure, Context, Result};
use ring::{digest, rand::SecureRandom};
use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::{fmt, fs, io::Write, path::Path, str::FromStr};

/// What a client needs to reach a host: a shared secret, and the host certificate's SHA-256 so
/// nobody in between can pose as the host.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingKey {
    pub token: [u8; 32],
    pub fingerprint: [u8; 32],
}

impl fmt::Display for PairingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.token.iter().chain(&self.fingerprint).try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for PairingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingKey(..)")
    }
}

impl FromStr for PairingKey {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        ensure!(s.len() == 128 && s.is_ascii(), "a pairing key is 128 hex characters");
        let mut raw = [0u8; 64];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).context("pairing key is not hex")?;
        }
        Ok(Self { token: raw[..32].try_into()?, fingerprint: raw[32..].try_into()? })
    }
}

/// Reads a fingerprint as programs show it: 64 hex digits, with or without colons, dashes or spaces.
pub fn unhex(s: &str) -> Option<[u8; 32]> {
    let s: Vec<u8> = s.bytes().filter(|b| !matches!(b, b':' | b'-' | b' ')).collect();
    let mut out = [0; 32];
    if s.len() != 64 || !s.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    for (o, two) in out.iter_mut().zip(s.chunks(2)) {
        *o = u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()?;
    }
    Some(out)
}

pub(crate) fn fingerprint(cert: &[u8]) -> [u8; 32] {
    digest::digest(&digest::SHA256, cert).as_ref().try_into().expect("SHA-256 is 32 bytes")
}

/// Compares without revealing how many leading bytes matched.
fn same_secret(a: &[u8; 32], b: &[u8; 32]) -> bool {
    std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

/// The host's long-lived certificate, private key and pairing token.
pub struct Identity {
    cert: Vec<u8>,
    key: PrivateKeyDer<'static>,
    token: [u8; 32],
}

impl Identity {
    pub fn generate() -> Result<Self> {
        let c = rcgen::generate_simple_self_signed(vec!["slip-host".into()])?;
        let mut token = [0u8; 32];
        ring::rand::SystemRandom::new().fill(&mut token).ok().context("no system randomness")?;
        Ok(Self { cert: c.cert.der().to_vec(), key: PrivatePkcs8KeyDer::from(c.signing_key.serialize_der()).into(), token })
    }

    /// Loads the identity from `dir`, creating it on first use.
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let path = |n: &str| dir.join(n);
        if path("host.key").exists() {
            let read = |n: &str| fs::read(path(n)).with_context(|| format!("read {}", path(n).display()));
            let token = read("token")?.try_into().ok().context("token file is damaged")?;
            return Ok(Self { cert: read("host.crt")?, key: PrivatePkcs8KeyDer::from(read("host.key")?).into(), token });
        }
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let id = Self::generate()?;
        write_private(&path("host.crt"), &id.cert)?;
        write_private(&path("token"), &id.token)?;
        // Written last: its presence marks a complete identity.
        write_private(&path("host.key"), id.key.secret_der())?;
        Ok(id)
    }

    /// The same with a certificate that this computer already has, given as PEM texts. Clients that know that one
    /// recognize this host by it.
    pub fn with_certificate(&self, cert: &[u8], key: &[u8]) -> Result<Self> {
        let cert = CertificateDer::from_pem_slice(cert).context("the certificate cannot be read")?.to_vec();
        let key = PrivateKeyDer::from_pem_slice(key).context("the certificate's key cannot be read")?;
        Ok(Self { cert, key, token: self.token })
    }

    pub fn pairing_key(&self) -> PairingKey {
        PairingKey { token: self.token, fingerprint: fingerprint(&self.cert) }
    }

    /// Whether this is the secret part of the pairing key.
    pub fn is_token(&self, token: &[u8; 32]) -> bool {
        same_secret(token, &self.token)
    }

    pub(crate) fn tls(&self) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        (self.cert.clone().into(), self.key.clone_key())
    }
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path).and_then(|mut f| f.write_all(data)).with_context(|| format!("write {}", path.display()))
}
