use crate::{framing::{read_msg, write_msg}, identity::fingerprint, Frame, PairingKey};
use anyhow::{bail, ensure, Context, Result};
use quinn::{crypto::rustls::QuicClientConfig, Connection, ConnectionError, Endpoint, RecvStream};
use slip_proto::{
    Auth, ClientHello, FrameHeader, RejectKind, ScreenMode, ServerMsg, Settings, StreamInfo, ALPN, ALPN_DEVICES, ALPN_MOTION, ALPN_VERSION, MAX_FRAME, MAX_SCREENS,
    PROTOCOL_VERSION, RELEASE,
};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use std::{collections::BTreeMap, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::mpsc;

/// Accepts exactly one certificate if it is known already. Otherwise the caller must look at it before going on.
#[derive(Debug)]
struct Pinned {
    fingerprint: Option<[u8; 32]>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self, cert: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.fingerprint.is_none_or(|f| f == fingerprint(cert)) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
        }
    }
    fn verify_tls12_signature(
        &self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not used".into()))
    }
    fn verify_tls13_signature(
        &self, msg: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(msg, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// The host answered, but does not want this viewer. Trying the same again would not help.
#[derive(Debug)]
pub struct Refused {
    pub kind: RejectKind,
    pub why: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "host refused the connection: {}", self.why)
    }
}
impl std::error::Error for Refused {}

/// Something answered with another certificate than the known one: the host was set up anew, or it is an impostor.
#[derive(Debug)]
pub struct WrongHost;

impl std::fmt::Display for WrongHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the host's identity is not the expected one")
    }
}
impl std::error::Error for WrongHost {}

/// The host has another version of the protocol. Only an update helps.
#[derive(Debug, PartialEq)]
pub struct OtherVersion {
    /// Its protocol and release. Hosts from before they could tell do not say.
    pub host: Option<(u32, String)>,
    /// The desktop that was already running has it, not the service that let us in.
    pub desktop: bool,
}

impl std::fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let who = if self.desktop { "The desktop running on the host" } else { "The host" };
        match &self.host {
            Some((protocol, release)) => write!(f, "{who} has version {release} (protocol {protocol})")?,
            None => write!(f, "{who} has an older version")?,
        }
        write!(f, ", and this program has {RELEASE} (protocol {PROTOCOL_VERSION}). ")?;
        f.write_str(match &self.host {
            Some((protocol, _)) if *protocol > PROTOCOL_VERSION => "Update this program.",
            _ if self.desktop => "Log out of that desktop or restart the host, so that it starts with the new version.",
            _ => "Update the host.",
        })
    }
}
impl std::error::Error for OtherVersion {}

const MOMENT: Duration = Duration::from_millis(30);

/// A host that has answered. Nothing was sent to it yet.
pub struct Dialed {
    conn: Connection,
    endpoint: Endpoint,
    addr: SocketAddr,
    /// Identifies the host. Unless it was known, compare it before logging in.
    pub fingerprint: [u8; 32],
}

pub struct Client {
    pub conn: Connection,
    pub info: StreamInfo,
    /// The host understands [`slip_proto::ClientMsg::MouseMotion`].
    pub motion: bool,
    /// The host understands [`slip_proto::ClientMsg::Offer`] and takes streams for devices.
    pub devices: bool,
    /// Cursor changes and other messages from the host.
    pub control: RecvStream,
    _endpoint: Endpoint,
    // Kept open for the life of the connection: closing it would end the control stream.
    _control_tx: quinn::SendStream,
}

fn config(known: Option<[u8; 32]>) -> Result<quinn::ClientConfig> {
    config_for(known, &[ALPN_DEVICES, ALPN_MOTION, ALPN, ALPN_VERSION])
}

pub(crate) fn config_for(known: Option<[u8; 32]>, protocols: &[&[u8]]) -> Result<quinn::ClientConfig> {
    let provider = crate::crypto();
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { fingerprint: known, provider }))
        .with_no_client_auth();
    tls.alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
    let mut cfg = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    cfg.transport_config(crate::transport());
    Ok(cfg)
}

/// TLS alerts arrive as QUIC errors from 0x100 up.
fn tls_alert(e: &ConnectionError) -> Option<u8> {
    let code = match e {
        ConnectionError::TransportError(e) => u64::from(e.code),
        ConnectionError::ConnectionClosed(e) => u64::from(e.error_code),
        _ => return None,
    };
    (0x100..0x200).contains(&code).then_some(code as u8)
}

async fn dial(endpoint: Endpoint, addr: SocketAddr, known: Option<[u8; 32]>) -> Result<Dialed> {
    let connecting = endpoint.connect_with(config(known)?, addr, "slip-host")?;
    let conn = tokio::time::timeout(Duration::from_secs(8), connecting).await.with_context(|| format!("no answer from {addr}"))?;
    let conn = match conn {
        Ok(c) => c,
        Err(e) => match tls_alert(&e) {
            // access_denied is what a failed verification above becomes.
            Some(42..=49) if known.is_some() => return Err(WrongHost.into()),
            // Every host since version 5 tells its version, so this one is from before.
            Some(120) => return Err(OtherVersion { host: None, desktop: false }.into()),
            _ if matches!(e, ConnectionError::TimedOut) => bail!("no answer from {addr}"),
            _ => return Err(e).with_context(|| format!("connect to {addr}")),
        },
    };
    if crate::only_versions(&conn) {
        let host = match tokio::time::timeout(Duration::from_secs(3), conn.closed()).await {
            Ok(ConnectionError::ApplicationClosed(c)) => slip_proto::read_about(&String::from_utf8_lossy(&c.reason)),
            _ => None,
        };
        ensure!(host.is_some(), "the host has another version than this program, {RELEASE}, but did not say which");
        return Err(OtherVersion { host, desktop: false }.into());
    }
    let certs = conn.peer_identity().and_then(|i| i.downcast::<Vec<CertificateDer<'static>>>().ok());
    let fingerprint = fingerprint(certs.as_ref().and_then(|c| c.first()).context("the host showed no certificate")?);
    Ok(Dialed { conn, endpoint, addr, fingerprint })
}

impl Dialed {
    /// Logs in. `wait` is told what the host is busy with if it takes longer.
    pub async fn login(
        mut self, mut hello: ClientHello, mut wait: impl FnMut(&str),
    ) -> Result<Client> {
        for _ in 0..2 {
            let (mut tx, mut control) = self.conn.open_bi().await?;
            write_msg(&mut tx, &hello).await?;
            let next = loop {
                match read_msg(&mut control).await?.context("host closed the connection")? {
                    ServerMsg::Welcome(info) => return Ok(Client { motion: crate::has_devices(&self.conn) || crate::settled_on(&self.conn, ALPN_MOTION), devices: crate::has_devices(&self.conn), conn: self.conn, info, control, _endpoint: self.endpoint, _control_tx: tx }),
                    ServerMsg::Rejected { kind, why } => return Err(Refused { kind, why }.into()),
                    ServerMsg::Wait(what) => wait(&what),
                    ServerMsg::Handoff { token, fingerprint } => break (token, fingerprint),
                    other => bail!("unexpected first message: {other:?}"),
                }
            };
            self.conn.close(crate::close::DONE.into(), b"going on");
            // The same endpoint keeps the local port, by which the host tells where this belongs.
            let (endpoint, addr, pause) = (self.endpoint, self.addr, self.conn.rtt().clamp(MOMENT, 5 * MOMENT));
            let mut tries = 0;
            self = loop {
                // The host needs a moment to make the change. Until then, the wrong side answers.
                tokio::time::sleep(pause).await;
                match dial(endpoint.clone(), addr, Some(next.1)).await {
                    Err(e) if e.is::<WrongHost>() && tries < 30 => tries += 1,
                    Err(e) => match e.downcast::<OtherVersion>() {
                        Ok(v) => return Err(OtherVersion { desktop: true, ..v }.into()),
                        Err(e) => return Err(e.context("the desktop did not answer")),
                    },
                    Ok(d) => break d,
                }
            };
            hello.auth = Auth::Token(next.0);
        }
        bail!("the host keeps sending us on")
    }
}

impl Client {
    /// Reaches a host. With `known`, only the host with that certificate is accepted.
    pub async fn dial(addr: SocketAddr, known: Option<[u8; 32]>) -> Result<Dialed> {
        let bind: SocketAddr = if addr.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
        dial(Endpoint::client(bind)?, addr, known).await
    }

    /// Connects with a pairing key, which both identifies the host and lets the viewer in.
    pub async fn connect(addr: SocketAddr, key: &PairingKey, settings: Settings, screens: &[ScreenMode]) -> Result<Self> {
        let hello = ClientHello { settings, screens: screens.to_vec(), ..ClientHello::new(Auth::Token(key.token)) };
        Self::dial(addr, Some(key.fingerprint)).await?.login(hello, |_| {}).await
    }

    /// Starts receiving frames, delivered in decode order.
    pub fn frames(&self) -> FrameReceiver {
        let (tx, rx) = mpsc::channel(64);
        let conn = self.conn.clone();
        tokio::spawn(async move {
            while let Ok(stream) = conn.accept_uni().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Ok(frame) = read_frame(stream).await {
                        let _ = tx.send(frame).await;
                    }
                });
            }
        });
        FrameReceiver::new(rx)
    }
}

async fn read_frame(mut s: RecvStream) -> Result<Frame> {
    let header: FrameHeader = read_msg(&mut s).await?.context("empty frame stream")?;
    let data = s.read_to_end(MAX_FRAME).await?;
    ensure!(header.video_len as usize <= data.len(), "frame {} is cut short", header.seq);
    Ok(Frame { header, data })
}

/// Puts each screen's frames back in order. Streams finish independently, so a small frame can overtake a big one.
pub struct FrameReceiver {
    rx: mpsc::Receiver<Frame>,
    screens: Vec<Order>,
}

#[derive(Default)]
struct Order {
    waiting: BTreeMap<u64, Frame>,
    next: Option<u64>,
}

impl FrameReceiver {
    pub(crate) fn new(rx: mpsc::Receiver<Frame>) -> Self {
        Self { rx, screens: (0..MAX_SCREENS).map(|_| Order::default()).collect() }
    }

    /// The next frame that is its screen's turn, or `None` once the connection has ended.
    pub async fn recv(&mut self) -> Option<Frame> {
        loop {
            if let Some(f) = self.screens.iter_mut().find_map(Order::take_ready) {
                return Some(f);
            }
            let f = self.rx.recv().await?;
            if let Some(o) = self.screens.get_mut(usize::from(f.header.screen)) {
                // Older hosts count from the start again when a screen comes back. Its next frames may be here already,
                // as they are smaller than the first; higher numbers are left over from before.
                if f.header.seq == 0 {
                    if let Some(next) = o.next.take() {
                        o.waiting.retain(|seq, _| *seq < next);
                    }
                }
                o.waiting.insert(f.header.seq, f);
            }
        }
    }
}

impl Order {
    fn take_ready(&mut self) -> Option<Frame> {
        let seq = match self.next {
            Some(n) => n,
            // Nothing can be decoded before the first keyframe.
            None => self.waiting.values().find(|f| f.header.keyframe)?.header.seq,
        };
        let f = self.waiting.remove(&seq)?;
        self.next = Some(seq + 1);
        self.waiting = self.waiting.split_off(&seq);
        Some(f)
    }
}
