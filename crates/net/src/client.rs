use crate::{framing::{read_msg, write_msg}, identity::fingerprint, Frame, PairingKey};
use anyhow::{bail, ensure, Context, Result};
use quinn::{crypto::rustls::QuicClientConfig, Connection, Endpoint, RecvStream};
use slip_proto::{ClientHello, Codec, FrameHeader, ServerMsg, Settings, StreamInfo, ALPN, MAX_FRAME, PROTOCOL_VERSION};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use std::{collections::BTreeMap, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::mpsc;

/// Accepts exactly one certificate: the one named in the pairing key.
#[derive(Debug)]
struct Pinned {
    fingerprint: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self, cert: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint(cert) == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("host certificate does not match the pairing key".into()))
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

/// The host answered, but does not want this viewer. Trying again would not help.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "host refused the connection: {}", self.0)
    }
}
impl std::error::Error for Refused {}

pub struct Client {
    pub conn: Connection,
    pub info: StreamInfo,
    /// Cursor changes and other messages from the host.
    pub control: RecvStream,
    _endpoint: Endpoint,
    // Kept open for the life of the connection: closing it would end the control stream.
    _control_tx: quinn::SendStream,
}

impl Client {
    pub async fn connect(addr: SocketAddr, key: &PairingKey, settings: Settings, size: Option<(u32, u32)>) -> Result<Self> {
        let provider = crate::crypto();
        let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned { fingerprint: key.fingerprint, provider }))
            .with_no_client_auth();
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let mut cfg = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
        cfg.transport_config(crate::transport());
        let bind: SocketAddr = if addr.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
        let mut endpoint = Endpoint::client(bind)?;
        endpoint.set_default_client_config(cfg);

        let conn = tokio::time::timeout(Duration::from_secs(8), endpoint.connect(addr, "slip-host")?)
            .await
            .with_context(|| format!("no answer from {addr}"))?
            .with_context(|| format!("connect to {addr}"))?;
        let (mut tx, mut control) = conn.open_bi().await?;
        let hello = ClientHello { version: PROTOCOL_VERSION, token: key.token, codecs: vec![Codec::H264], settings, size };
        write_msg(&mut tx, &hello).await?;
        match read_msg(&mut control).await?.context("host closed the connection")? {
            ServerMsg::Welcome(info) => Ok(Self { conn, info, control, _endpoint: endpoint, _control_tx: tx }),
            ServerMsg::Rejected(why) => Err(Refused(why).into()),
            other => bail!("unexpected first message: {other:?}"),
        }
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

/// Puts frames back in order. Streams finish independently, so a small frame can overtake a big one.
pub struct FrameReceiver {
    rx: mpsc::Receiver<Frame>,
    waiting: BTreeMap<u64, Frame>,
    next: Option<u64>,
}

impl FrameReceiver {
    pub(crate) fn new(rx: mpsc::Receiver<Frame>) -> Self {
        Self { rx, waiting: BTreeMap::new(), next: None }
    }

    /// The next frame in decode order, or `None` once the connection has ended.
    pub async fn recv(&mut self) -> Option<Frame> {
        loop {
            if let Some(f) = self.take_ready() {
                return Some(f);
            }
            let f = self.rx.recv().await?;
            self.waiting.insert(f.header.seq, f);
        }
    }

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
