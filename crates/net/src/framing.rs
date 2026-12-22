use anyhow::{ensure, Context, Result};
use quinn::{ReadExactError, RecvStream, SendStream};
use serde::{de::DeserializeOwned, Serialize};

pub async fn write_msg<T: Serialize>(s: &mut SendStream, msg: &T) -> Result<()> {
    s.write_all(&slip_proto::encode(msg)?).await.context("send message")
}

/// Reads one message. `None` means the peer finished the stream cleanly.
pub async fn read_msg<T: DeserializeOwned>(s: &mut RecvStream) -> Result<Option<T>> {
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
    slip_proto::decode(&body).map(Some)
}
