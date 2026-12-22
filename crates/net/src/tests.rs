use super::*;
use slip_proto::{ClientMsg, Codec, FrameHeader, StreamInfo};
use tokio::sync::mpsc;

fn info() -> StreamInfo {
    StreamInfo { width: 1920, height: 1080, max_fps: 60, codec: Codec::H264 }
}

fn frame(seq: u64, keyframe: bool) -> Frame {
    Frame { header: FrameHeader { seq, keyframe, ..Default::default() }, data: vec![seq as u8] }
}

#[test]
fn pairing_key_round_trips_and_rejects_junk() {
    let key = Identity::generate().unwrap().pairing_key();
    assert_eq!(key.to_string().parse::<PairingKey>().unwrap(), key);
    assert!("abc".parse::<PairingKey>().is_err());
    assert!("zz".repeat(64).parse::<PairingKey>().is_err());
    assert!("é".repeat(64).parse::<PairingKey>().is_err());
    assert!(!format!("{key:?}").contains(&key.to_string()[..8]));
}

#[test]
fn identity_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("slip-id-{}", std::process::id()));
    let a = Identity::load_or_create(&dir).unwrap().pairing_key();
    let b = Identity::load_or_create(&dir).unwrap().pairing_key();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("host.key")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(a == b);
}

#[tokio::test]
async fn frames_come_out_in_order_starting_at_a_keyframe() {
    let (tx, rx) = mpsc::channel(8);
    for f in [frame(4, false), frame(6, false), frame(5, true), frame(8, false), frame(7, false)] {
        tx.send(f).await.unwrap();
    }
    drop(tx);
    let mut r = FrameReceiver::new(rx);
    let mut got = vec![];
    while let Some(f) = r.recv().await {
        got.push(f.header.seq);
    }
    assert_eq!(got, [5, 6, 7, 8]);
}

#[tokio::test(flavor = "multi_thread")]
async fn full_exchange_over_loopback() {
    let id = Identity::generate().unwrap();
    let key = id.pairing_key();
    let ep = listen(([127, 0, 0, 1], 0).into(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let host = tokio::spawn(async move {
        let a = accept(ep.accept().await.unwrap(), &id, &info()).await.unwrap();
        let big = vec![7u8; 3_000_000];
        for seq in 0..20 {
            let h = FrameHeader { seq, keyframe: seq == 0, ..Default::default() };
            send_frame(&a.conn, &h, if seq % 5 == 0 { &big } else { &big[..100] }).await.unwrap();
        }
        let mut s = a.conn.accept_uni().await.unwrap();
        let msg: ClientMsg = read_msg(&mut s).await.unwrap().unwrap();
        assert!(read_msg::<ClientMsg>(&mut s).await.unwrap().is_none());
        msg
    });
    let c = Client::connect(addr, &key, Default::default(), None).await.unwrap();
    assert_eq!(c.info, info());
    let mut frames = c.frames();
    for seq in 0..20 {
        let f = frames.recv().await.unwrap();
        assert_eq!(f.header.seq, seq);
        assert_eq!(f.data.len(), if seq % 5 == 0 { 3_000_000 } else { 100 });
    }
    let mut s = c.conn.open_uni().await.unwrap();
    write_msg(&mut s, &ClientMsg::Ack { seq: 19 }).await.unwrap();
    s.finish().unwrap();
    assert_eq!(host.await.unwrap(), ClientMsg::Ack { seq: 19 });
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_token_and_wrong_certificate_are_refused() {
    let id = Identity::generate().unwrap();
    let good = id.pairing_key();
    let ep = listen(([127, 0, 0, 1], 0).into(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let host = tokio::spawn(async move {
        let first = accept(ep.accept().await.unwrap(), &id, &info()).await.is_err();
        let second = accept(ep.accept().await.unwrap(), &id, &info()).await.is_err();
        first && second
    });
    let bad_token = PairingKey { token: [1; 32], ..good.clone() };
    let e = Client::connect(addr, &bad_token, Default::default(), None).await.err().unwrap();
    assert!(e.to_string().contains("wrong pairing key"), "{e:#}");
    let bad_cert = PairingKey { fingerprint: [1; 32], ..good };
    let e = Client::connect(addr, &bad_cert, Default::default(), None).await.err().unwrap();
    assert!(format!("{e:#}").contains("does not match"), "{e:#}");
    assert!(host.await.unwrap());
}
