use super::*;
use slip_proto::{Auth, ClientMsg, Codec, FrameHeader, RejectKind, StreamInfo};
use tokio::sync::mpsc;

fn info() -> StreamInfo {
    StreamInfo { max_fps: 60, codec: Codec::H264, max_screens: 1, host: "h".into(), desktop: "d".into() }
}

/// Lets in who has the token, as the host does.
async fn accept(incoming: quinn::Incoming, id: &Identity) -> anyhow::Result<Accepted> {
    let k = greet(incoming, Codec::H264).await?;
    match &k.hello.auth {
        Auth::Token(t) if id.is_token(t) => k.welcome(info()).await,
        _ => Err(k.reject(RejectKind::Login, "wrong pairing key").await),
    }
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
        let a = accept(ep.accept().await.unwrap(), &id).await.unwrap();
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
    let c = Client::connect(addr, &key, Default::default(), &[]).await.unwrap();
    assert_eq!(c.info, info());
    let mut frames = c.frames();
    for seq in 0..20 {
        let f = frames.recv().await.unwrap();
        assert_eq!(f.header.seq, seq);
        assert_eq!(f.data.len(), if seq % 5 == 0 { 3_000_000 } else { 100 });
    }
    let mut s = c.conn.open_uni().await.unwrap();
    write_msg(&mut s, &ClientMsg::Ack { screen: 0, seq: 19 }).await.unwrap();
    s.finish().unwrap();
    assert_eq!(host.await.unwrap(), ClientMsg::Ack { screen: 0, seq: 19 });
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_token_and_wrong_certificate_are_refused() {
    let id = Identity::generate().unwrap();
    let good = id.pairing_key();
    let ep = listen(([127, 0, 0, 1], 0).into(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let host = tokio::spawn(async move {
        let first = accept(ep.accept().await.unwrap(), &id).await.is_err();
        let second = accept(ep.accept().await.unwrap(), &id).await.is_err();
        first && second
    });
    let bad_token = PairingKey { token: [1; 32], ..good.clone() };
    let e = Client::connect(addr, &bad_token, Default::default(), &[]).await.err().unwrap();
    assert!(e.to_string().contains("wrong pairing key"), "{e:#}");
    let bad_cert = PairingKey { fingerprint: [1; 32], ..good };
    let e = Client::connect(addr, &bad_cert, Default::default(), &[]).await.err().unwrap();
    assert!(e.is::<WrongHost>(), "{e:#}");
    assert!(host.await.unwrap());
}

#[tokio::test]
async fn screens_do_not_hold_each_other_up() {
    let (tx, rx) = mpsc::channel(16);
    let on = |screen, mut f: Frame| {
        f.header.screen = screen;
        f
    };
    // Screen 1 lacks its frame 1; screen 0 goes on. Then screen 1 starts over, and its frame 0 is overtaken.
    for f in [on(1, frame(0, true)), on(1, frame(1, false)), on(1, frame(2, false)), on(1, frame(4, false)), on(0, frame(0, true)), on(0, frame(1, false)), on(1, frame(1, false)), on(1, frame(0, true)), on(9, frame(0, true))] {
        tx.send(f).await.unwrap();
    }
    drop(tx);
    let mut r = FrameReceiver::new(rx);
    let mut got = vec![];
    while let Some(f) = r.recv().await {
        got.push((f.header.screen, f.header.seq));
    }
    assert_eq!(got, [(1, 0), (1, 1), (1, 2), (0, 0), (0, 1), (1, 0), (1, 1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handoff_leads_to_the_other_endpoint_from_the_same_port() {
    let (door, desk) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let ep = listen(([127, 0, 0, 1], 0).into(), &door).unwrap();
    let addr = ep.local_addr().unwrap();
    let host = tokio::spawn(async move {
        let mut k = greet(ep.accept().await.unwrap(), Codec::H264).await.unwrap();
        let first = k.conn.remote_address();
        assert_eq!(k.hello.auth, Auth::Password { user: "ann".into(), password: "pw".into() });
        k.wait("starting").await.unwrap();
        ep.set_server_config(Some(server::config(&desk).unwrap()));
        let key = desk.pairing_key();
        tokio::spawn(async move { k.handoff(&key).await });
        let a = accept(ep.accept().await.unwrap(), &desk).await.unwrap();
        assert_eq!(a.conn.remote_address(), first);
        a.conn.closed().await;
    });
    let d = Client::dial(addr, None).await.unwrap();
    let mut waits = vec![];
    let auth = Auth::Password { user: "ann".into(), password: "pw".into() };
    let c = d.login(slip_proto::ClientHello::new(auth), |w| waits.push(w.to_string())).await.unwrap();
    assert_eq!((waits, c.info.clone()), (vec!["starting".to_string()], info()));
    c.conn.close(0u32.into(), b"");
    host.await.unwrap();
}

#[tokio::test]
async fn a_certificate_of_the_computer_can_take_the_place_of_ours() {
    let id = Identity::generate().unwrap();
    let c = rcgen::generate_simple_self_signed(vec!["node".into()]).unwrap();
    let own = id.with_certificate(c.cert.pem().as_bytes(), c.signing_key.serialize_pem().as_bytes()).unwrap();
    assert_eq!(own.pairing_key().fingerprint, identity::fingerprint(c.cert.der()));
    assert!(own.is_token(&id.pairing_key().token));
    let ep = listen(([127, 0, 0, 1], 0).into(), &id).unwrap();
    renew(&ep, &own).unwrap();
    let addr = ep.local_addr().unwrap();
    let host = tokio::spawn(async move { while let Some(i) = ep.accept().await { let _ = i.await; } });
    assert_eq!(Client::dial(addr, None).await.unwrap().fingerprint, own.pairing_key().fingerprint);
    // A key that belongs to another certificate is noticed before anyone sees it.
    let other = rcgen::generate_simple_self_signed(vec!["node".into()]).unwrap();
    let mixed = id.with_certificate(c.cert.pem().as_bytes(), other.signing_key.serialize_pem().as_bytes()).unwrap();
    assert!(server::config(&mixed).is_err());
    assert!(id.with_certificate(b"junk", b"junk").is_err());
    host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn other_versions_are_told_apart() {
    let id = Identity::generate().unwrap();
    let ep = listen(([127, 0, 0, 1], 0).into(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let dial = || async move { Client::dial(addr, None).await.err().unwrap().downcast::<OtherVersion>().unwrap() };
    // A host of the future, which closes with its own version.
    ep.set_server_config(Some(server::config_for(&id, &[b"slip/99", slip_proto::ALPN_VERSION]).unwrap()));
    let e = ep.clone();
    tokio::spawn(async move { e.accept().await.unwrap().await.unwrap().close(close::VERSION.into(), b"99 7.8.9 or so") });
    let v = dial().await;
    assert_eq!(v.host, Some((99, "7.8.9".into())));
    assert!(v.to_string().contains("7.8.9 (protocol 99)") && v.to_string().ends_with("Update this program."), "{v}");
    // One from before hosts could tell.
    ep.set_server_config(Some(server::config_for(&id, &[b"slip/4"]).unwrap()));
    let e = ep.clone();
    tokio::spawn(async move { drop(e.accept().await.unwrap().await) });
    let v = dial().await;
    assert!(v.host.is_none() && v.to_string().ends_with("Update the host."), "{v}");
    // Our host, and a viewer that only shares the way to ask.
    renew(&ep, &id).unwrap();
    let e = ep.clone();
    let host = tokio::spawn(async move { greet(e.accept().await.unwrap(), Codec::H264).await.err().unwrap().to_string() });
    let cfg = client::config_for(None, &[b"slip/99", slip_proto::ALPN_VERSION]).unwrap();
    let conn = quinn::Endpoint::client(([127, 0, 0, 1], 0).into()).unwrap().connect_with(cfg, addr, "slip-host").unwrap().await.unwrap();
    let quinn::ConnectionError::ApplicationClosed(c) = conn.closed().await else { panic!() };
    assert_eq!(slip_proto::read_about(std::str::from_utf8(&c.reason).unwrap()).unwrap().0, slip_proto::PROTOCOL_VERSION);
    assert!(host.await.unwrap().contains("another version"));
}

#[test]
fn fingerprints_are_read_as_programs_show_them() {
    let colons = ["AB"; 32].join(":");
    assert_eq!((unhex(&colons), unhex(&"ab".repeat(32))), (Some([0xab; 32]), Some([0xab; 32])));
    for bad in [&colons[3..], &"+f".repeat(32), &"zz".repeat(32), ""] {
        assert_eq!(unhex(bad), None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn files_arrive_whole_or_not_at_all() {
    use crate::transfer::{self, as_is, Listing};
    use slip_proto::{Files, Opening};
    use std::{path::PathBuf, sync::atomic::{AtomicU64, Ordering::Relaxed}};

    let base = std::env::temp_dir().join(format!("slip-files-{}", std::process::id()));
    let (from, to) = (base.join("from"), base.join("to"));
    std::fs::create_dir_all(from.join("folder/inside")).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 >> 3) as u8).collect();
    std::fs::write(from.join("folder/inside/big"), &big).unwrap();
    std::fs::write(from.join("folder/empty"), b"").unwrap();
    std::fs::write(from.join("a.txt"), b"new").unwrap();
    std::fs::write(to.join("a.txt"), b"old").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/", from.join("folder/link")).unwrap();

    let id = Identity::generate().unwrap();
    let key = id.pairing_key();
    let ep = listen(([127, 0, 0, 1], 0).into(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let there = to.clone();
    let host = tokio::spawn(async move {
        let a = accept(ep.accept().await.unwrap(), &id).await.unwrap();
        let mut all = vec![];
        for _ in 0..4 {
            let (mut tx, mut rx) = a.conn.accept_bi().await.unwrap();
            let Some(Opening::Files(f)) = read_msg(&mut rx).await.unwrap() else { panic!() };
            let into = there.clone();
            let r = transfer::receive(&mut rx, f, move || Ok(into), &AtomicU64::new(0), as_is).await;
            transfer::answer(&mut tx, &r).await;
            all.push(r.map_err(|e| format!("{e:#}")));
        }
        a.conn.closed().await;
        all
    });
    let c = Client::connect(addr, &key, Default::default(), &[]).await.unwrap();
    let list = |names: &[&str]| Listing::look_up(names.iter().map(|n| from.join(n)).collect(), true, u64::MAX, as_is);
    let l = list(&["folder", "a.txt"]).await.unwrap();
    assert_eq!((l.total, l.files.list.len(), transfer::title(&l.files)), (3_000_003, 5, "folder and 1 more".into()));
    let sent = AtomicU64::new(0);
    transfer::send(&c.conn, l, &sent, as_is).await.unwrap();
    assert_eq!(sent.load(Relaxed), 3_000_003);
    // Ended in the middle.
    let (mut tx, mut rx) = c.conn.open_bi().await.unwrap();
    let files = |path: &[&str], size| Files { dropped: true, list: vec![slip_proto::File { path: path.iter().map(ToString::to_string).collect(), size: Some(size) }] };
    write_msg(&mut tx, &Opening::Files(files(&["part"], 100))).await.unwrap();
    tx.write_all(&[1; 50]).await.unwrap();
    tx.finish().unwrap();
    assert!(read_msg::<Result<(), String>>(&mut rx).await.unwrap().unwrap().is_err());
    // A path that leads elsewhere, and more than was announced.
    for f in [files(&["..", "x"], 1), files(&["x"], 1)] {
        let (mut tx, mut rx) = c.conn.open_bi().await.unwrap();
        write_msg(&mut tx, &Opening::Files(f)).await.unwrap();
        let _ = tx.write_all(&[1; 2]).await;
        let _ = tx.finish();
        assert!(read_msg::<Result<(), String>>(&mut rx).await.unwrap().unwrap().is_err());
    }
    c.conn.close(0u32.into(), b"");
    let all = host.await.unwrap();
    assert_eq!(all[0], Ok(vec![to.join("folder"), to.join("a (2).txt")]));
    assert!(all[1..].iter().all(Result::is_err), "{all:?}");
    assert!(std::fs::read(to.join("folder/inside/big")).unwrap() == big && std::fs::read(to.join("a (2).txt")).unwrap() == b"new");
    // Nothing is left of the others, once the thread that wrote them has cleaned up.
    let expected = ["a (2).txt", "a.txt", "folder"].map(PathBuf::from);
    let mut left: Vec<PathBuf> = vec![];
    for _ in 0..100 {
        left = std::fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name().into()).collect();
        left.sort();
        if left == expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(left, expected);
    std::fs::remove_dir_all(&base).unwrap();
}
