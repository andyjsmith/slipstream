use crate::{framing::{read_msg, write_msg}, Identity};
use anyhow::{anyhow, Context, Result};
use quinn::{crypto::rustls::QuicServerConfig, Connection, Endpoint, Incoming, SendStream};
use slip_proto::{ClientHello, Codec, FrameHeader, RejectKind, ServerMsg, StreamInfo, ALPN, ALPN_DEVICES, ALPN_MOTION, ALPN_VERSION, PROTOCOL_VERSION};
use std::{net::SocketAddr, sync::Arc, time::Duration};

pub(crate) fn config(id: &Identity) -> Result<quinn::ServerConfig> {
    config_for(id, &[ALPN_DEVICES, ALPN_MOTION, ALPN, ALPN_VERSION])
}

/// The first of these protocols that the client offers too is taken.
pub(crate) fn config_for(id: &Identity, protocols: &[&[u8]]) -> Result<quinn::ServerConfig> {
    let (cert, key) = id.tls();
    let mut tls = rustls::ServerConfig::builder_with_provider(crate::crypto())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    tls.alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    cfg.transport_config(crate::transport());
    Ok(cfg)
}

pub fn listen(addr: SocketAddr, id: &Identity) -> Result<Endpoint> {
    Endpoint::server(config(id)?, addr).with_context(|| format!("listen on {addr}"))
}

/// Listens on a socket that is already open. Needs a tokio runtime.
pub fn listen_on(socket: std::net::UdpSocket, id: &Identity) -> Result<Endpoint> {
    let rt = quinn::default_runtime().context("not in a runtime")?;
    Ok(Endpoint::new(Default::default(), Some(config(id)?), socket, rt)?)
}

/// Shows clients that come from now on another identity.
pub fn renew(endpoint: &Endpoint, id: &Identity) -> Result<()> {
    endpoint.set_server_config(Some(config(id)?));
    Ok(())
}

/// A client that has said who it is, but is not let in yet.
pub struct Knock {
    pub conn: Connection,
    control: SendStream,
    pub hello: ClientHello,
}

/// A client that was let in.
pub struct Accepted {
    pub conn: Connection,
    pub control: SendStream,
    pub hello: ClientHello,
}

/// Completes the handshake and reads the greeting. The caller must check [`ClientHello::auth`] before anything else.
pub async fn greet(incoming: Incoming, codec: Codec) -> Result<Knock> {
    let conn = tokio::time::timeout(Duration::from_secs(5), incoming).await.context("handshake timed out")??;
    if crate::only_versions(&conn) {
        conn.close(crate::close::VERSION.into(), slip_proto::about().as_bytes());
        // The endpoint may be dropped next, but this still has to go out.
        tokio::time::sleep(Duration::from_millis(50)).await;
        return Err(anyhow!("a viewer of another version; this host has {}, protocol {PROTOCOL_VERSION}", slip_proto::RELEASE));
    }
    let hello = async {
        let (control, mut rx) = conn.accept_bi().await?;
        let hello: ClientHello = read_msg(&mut rx).await?.context("client sent no hello")?;
        anyhow::Ok((control, hello))
    };
    let (control, hello) = match tokio::time::timeout(Duration::from_secs(5), hello).await.context("client sent no hello in time") {
        Ok(Ok(r)) => r,
        Ok(Err(e)) | Err(e) => {
            conn.close(crate::close::REJECTED.into(), b"no greeting");
            return Err(e);
        }
    };
    let problem = if hello.version != PROTOCOL_VERSION {
        Some(format!("host speaks protocol {PROTOCOL_VERSION}, viewer speaks {}", hello.version))
    } else if !hello.codecs.contains(&codec) {
        Some(format!("viewer cannot decode {codec:?}"))
    } else {
        None
    };
    let knock = Knock { conn, control, hello };
    match problem {
        Some(why) => Err(knock.reject(RejectKind::Other, &why).await),
        None => Ok(knock),
    }
}

impl Knock {
    /// Tells the client that the login was right but takes a moment.
    pub async fn wait(&mut self, what: &str) -> Result<()> {
        write_msg(&mut self.control, &ServerMsg::Wait(what.into())).await
    }

    pub async fn welcome(mut self, info: StreamInfo) -> Result<Accepted> {
        write_msg(&mut self.control, &ServerMsg::Welcome(info)).await?;
        self.control.set_priority(10)?;
        Ok(Accepted { conn: self.conn, control: self.control, hello: self.hello })
    }

    /// Sends the client away, and returns an error that says so.
    pub async fn reject(self, kind: RejectKind, why: &str) -> anyhow::Error {
        let from = self.conn.remote_address();
        self.last(ServerMsg::Rejected { kind, why: why.into() }).await;
        anyhow!("rejected {from}: {why}")
    }

    /// Sends the client on to another endpoint, which must be ready on the same address.
    pub async fn handoff(self, to: &crate::PairingKey) {
        self.last(ServerMsg::Handoff { token: to.token, fingerprint: to.fingerprint }).await;
    }

    async fn last(mut self, msg: ServerMsg) {
        if write_msg(&mut self.control, &msg).await.is_ok() && self.control.finish().is_ok() {
            // Give the client a moment to read it before the connection goes away.
            let _ = tokio::time::timeout(Duration::from_secs(1), self.control.stopped()).await;
        }
        self.conn.close(crate::close::REJECTED.into(), b"not here");
    }
}

/// Opens a stream for a device or a document. It waits behind everything on the screen.
pub async fn open_stream(conn: &Connection) -> Result<(SendStream, quinn::RecvStream)> {
    let (tx, rx) = conn.open_bi().await?;
    tx.set_priority(i32::MIN)?;
    Ok((tx, rx))
}

/// Sends one frame on its own stream, so a lost packet cannot delay input or cursor updates.
pub async fn send_frame(conn: &Connection, header: &FrameHeader, data: &[u8]) -> Result<()> {
    let mut s = conn.open_uni().await?;
    // Older frames first: later ones cannot be decoded without them. Control messages stay above all.
    s.set_priority(-((header.seq & 0x3fff_ffff) as i32))?;
    write_msg(&mut s, header).await?;
    s.write_all(data).await?;
    s.finish()?;
    Ok(())
}
