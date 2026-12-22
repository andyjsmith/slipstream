use crate::{framing::{read_msg, write_msg}, identity::same_secret, Identity};
use anyhow::{bail, Context, Result};
use quinn::{crypto::rustls::QuicServerConfig, Connection, Endpoint, Incoming, SendStream};
use slip_proto::{ClientHello, FrameHeader, ServerMsg, StreamInfo, ALPN, PROTOCOL_VERSION};
use std::{net::SocketAddr, sync::Arc, time::Duration};

pub fn listen(addr: SocketAddr, id: &Identity) -> Result<Endpoint> {
    let (cert, key) = id.tls();
    let mut tls = rustls::ServerConfig::builder_with_provider(crate::crypto())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    cfg.transport_config(crate::transport());
    Endpoint::server(cfg, addr).with_context(|| format!("listen on {addr}"))
}

/// A client that presented the right token.
pub struct Accepted {
    pub conn: Connection,
    pub control: SendStream,
    pub hello: ClientHello,
}

/// Completes the handshake and checks the token before anything else is allowed.
pub async fn accept(incoming: Incoming, id: &Identity, info: &StreamInfo) -> Result<Accepted> {
    let conn = tokio::time::timeout(Duration::from_secs(5), incoming).await.context("handshake timed out")??;
    let hello = async {
        let (mut tx, mut rx) = conn.accept_bi().await?;
        let hello: ClientHello = read_msg(&mut rx).await?.context("client sent no hello")?;
        let problem = if !same_secret(&hello.token, &id.pairing_key().token) {
            Some("wrong pairing key".to_string())
        } else if hello.version != PROTOCOL_VERSION {
            Some(format!("host speaks protocol {PROTOCOL_VERSION}, viewer speaks {}", hello.version))
        } else if !hello.codecs.contains(&info.codec) {
            Some(format!("viewer cannot decode {:?}", info.codec))
        } else {
            None
        };
        if let Some(why) = problem {
            write_msg(&mut tx, &ServerMsg::Rejected(why.clone())).await?;
            tx.finish()?;
            // Give the client a moment to read the reason before the connection goes away.
            let _ = tokio::time::timeout(Duration::from_secs(1), tx.stopped()).await;
            bail!("rejected {}: {why}", conn.remote_address());
        }
        write_msg(&mut tx, &ServerMsg::Welcome(info.clone())).await?;
        Ok((tx, hello))
    };
    match tokio::time::timeout(Duration::from_secs(5), hello).await.context("client sent no hello in time") {
        Ok(Ok((control, hello))) => {
            control.set_priority(10)?;
            Ok(Accepted { conn, control, hello })
        }
        Ok(Err(e)) | Err(e) => {
            conn.close(crate::close::REJECTED.into(), b"rejected");
            Err(e)
        }
    }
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
