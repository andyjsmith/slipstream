use anyhow::{ensure, Context, Result};
use quinn::{ReadExactError, RecvStream, SendStream};
use serde::{de::DeserializeOwned, Serialize};

pub async fn write_msg<T: Serialize>(s: &mut SendStream, msg: &T) -> Result<()> {
    s.write_all(&slip_proto::encode(msg)?).await.context("send message")
}

/// Reads one message. `None` means the peer finished the stream cleanly.
pub async fn read_msg<T: DeserializeOwned>(s: &mut RecvStream) -> Result<Option<T>> {
    read_body(s).await?.map(|b| slip_proto::decode(&b)).transpose()
}

/// Reads the next message that this version knows. A newer peer may send others in between.
pub async fn read_known<T: DeserializeOwned>(s: &mut RecvStream) -> Result<Option<T>> {
    while let Some(b) = read_body(s).await? {
        if let Ok(m) = slip_proto::decode(&b) {
            return Ok(Some(m));
        }
    }
    Ok(None)
}

async fn read_body(s: &mut RecvStream) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match s.read_exact(&mut len).await {
        Ok(()) => {}
        Err(ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(e).context("read message"),
    }
    let len = u32::from_le_bytes(len) as usize;
    ensure!(len <= slip_proto::MAX_MESSAGE, "peer sent an oversized message: {len}");
    let mut body = vec![0; len];
    s.read_exact(&mut body).await.context("read message body")?;
    Ok(Some(body))
}
