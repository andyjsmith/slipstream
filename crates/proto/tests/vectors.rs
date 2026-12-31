//! The messages that the tests in `bridge` and `web` compare theirs with, for those speak the protocol on their own.
//! After a change to the protocol, `UPDATE=1 cargo test -p slip-proto --test vectors` writes them anew.

use slip_proto::{CameraMode, tiles::{self, Move, Tile}, *};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bridge/testdata/vectors.json");

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap()).collect()
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    fn client(m: ClientMsg) -> Vec<u8> {
        encode(&m).unwrap()
    }
    fn server(m: ServerMsg) -> Vec<u8> {
        encode(&m).unwrap()
    }
    let t = |x, y, w, h| Tile { x, y, w, h };
    let settings = |fps, quality, bitrate_mbps| Settings { fps, quality, bitrate_mbps, exact: true, audio: false, mode: Mode::Speed, fit: Fit::Host };
    let hello = ClientHello {
        version: PROTOCOL_VERSION, machine: "231".into(), auth: Auth::Password { user: "ann@pve!quicksand".into(), password: "s3cret".into() },
        codecs: vec![Codec::H264], settings: settings(60, 75, 0), screens: vec![],
    };
    let header = FrameHeader {
        screen: 0, seq: 300, keyframe: false, host_us: 70_000, width: 100, height: 40, moves: vec![Move { to: t(16, 0, 48, 32), x: 10, y: 8 }],
        video_len: 0, changed: vec![0, 2, 4, 3, 11, 1], stills_len: 0, stills: vec![2, 2], tiles: vec![t(0, 0, 16, 16), t(90, 32, 10, 8)],
    };
    // Every value once, and steps that run over in the differences.
    let pixels: Vec<u8> = (0..(16 * 16 + 10 * 8) * 4u32).map(|i| (i * i / 7 + i) as u8).collect();
    let mut rest = &pixels[..];
    let rows = header.tiles.iter().flat_map(|t| {
        let (now, after) = rest.split_at((t.w * t.h * 4) as usize);
        rest = after;
        now.chunks(t.w as usize * 4)
    });
    let exact = tiles::Packer::new().unwrap().pack(rows).unwrap();
    vec![
        ("hello", encode(&hello).unwrap()),
        ("welcome", server(ServerMsg::Welcome(StreamInfo {
            max_fps: 240, codec: Codec::H264, max_screens: 1, host: "violet".into(), desktop: "Virtual machine é".into(),
        }))),
        ("rejected", server(ServerMsg::Rejected { kind: RejectKind::Login, why: "Wrong user name or password.".into() })),
        ("wait", server(ServerMsg::Wait("Opening".into()))),
        ("cursor", server(ServerMsg::Cursor(Some(CursorImage { width: 1, height: 2, hot_x: 0, hot_y: 1, bgra: vec![1, 2, 3, 4, 5, 6, 7, 8] })))),
        ("cursorNone", server(ServerMsg::Cursor(None))),
        ("clipboard", server(ServerMsg::Clipboard("héllo".into()))),
        ("warnings", server(ServerMsg::Warnings(vec![Warning { text: "The display is slow.".into(), fix: "qm set 231 --vga virtio".into() }]))),
        ("accepts", server(ServerMsg::Accepts(Accepts { microphone: true, printer: false, usb: true, images: true, files: false, drops: true, camera: true }))),
        ("offer", client(ClientMsg::Offer(Offer { microphone: false, printer: false, images: true, files: false, camera: vec![] }))),
        ("camera", server(ServerMsg::Camera(Some(CameraMode { width: 1280, height: 720, fps: 30 })))),
        ("openImage", encode(&Opening::Image).unwrap()),
        ("openFiles", encode(&Opening::Files(Files { dropped: true, list: vec![
            File { path: vec!["Fotos é".into()], size: None },
            File { path: vec!["Fotos é".into(), "a.png".into()], size: Some(5_000_000_000) },
        ] })).unwrap()),
        ("answerGood", encode(&Ok::<(), String>(())).unwrap()),
        ("answerBad", encode(&Err::<(), String>("the disk is full".into())).unwrap()),
        ("mouseMove", client(ClientMsg::MouseMove { screen: 0, x: 65535, y: 300 })),
        ("mouseButton", client(ClientMsg::MouseButton { button: MouseButton::Forward, pressed: true })),
        ("wheel", client(ClientMsg::Wheel { dx: -120, dy: 240 })),
        ("touch", client(ClientMsg::Touch { screen: 0, finger: 1, phase: TouchPhase::Up, x: 300, y: 65535 })),
        ("key", client(ClientMsg::Key { code: 125, pressed: true })),
        ("key2", client(ClientMsg::Key { code: 194, pressed: false })),
        ("releaseAll", client(ClientMsg::ReleaseAll)),
        ("ack", client(ClientMsg::Ack { screen: 0, seq: 5_000_000_000 })),
        ("requestKeyframe", client(ClientMsg::RequestKeyframe { screen: 0 })),
        ("settings", client(ClientMsg::Settings(settings(144, 80, 300)))),
        ("clientClipboard", client(ClientMsg::Clipboard("héllo".into()))),
        ("screens", client(ClientMsg::Screens(vec![ScreenMode { x: 0, y: 0, width: 1920, height: 1080, scale: 0 }]))),
        ("pictureHeader", encode(&header).unwrap()),
        ("exact", exact),
        ("exactPixels", pixels),
    ]
}

#[test]
fn the_shared_messages_are_up_to_date() {
    let now = vectors();
    if std::env::var_os("UPDATE").is_some() {
        let lines: Vec<String> = now.iter().map(|(name, b)| format!("  \"{name}\": \"{}\"", hex(b))).collect();
        std::fs::write(FILE, format!("{{\n{}\n}}\n", lines.join(",\n"))).unwrap();
    }
    let file = std::fs::read_to_string(FILE).unwrap();
    for (name, want) in now {
        let line = file.lines().find(|l| l.trim_start().starts_with(&format!("\"{name}\":"))).unwrap_or_else(|| panic!("{name} is missing"));
        let have = line.split('"').nth(3).unwrap();
        if name == "exact" {
            // Another version of zstd may compress it differently.
            assert_eq!(tiles::unpack(&[Tile { x: 0, y: 0, w: 16, h: 16 }, Tile { x: 90, y: 32, w: 10, h: 8 }], 100, 40, &unhex(have)).unwrap().len(), 1344);
        } else {
            assert_eq!(have, hex(&want), "{name}: run this with UPDATE=1, and adapt bridge and web");
        }
    }
}

/// Programs that already speak this version keep working with this one. The list is what the first of them sent. Never
/// change it: a message that does not fit anymore needs another protocol version, and only then a new list.
#[test]
fn the_first_messages_of_this_version_are_still_read() {
    let file = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/first.json")).unwrap();
    let first = |name: &str| {
        let line = file.lines().find(|l| l.trim_start().starts_with(&format!("\"{name}\":"))).unwrap();
        unhex(line.split('"').nth(3).unwrap())
    };
    let version = first("hello")[4];
    assert_eq!(u32::from(version), PROTOCOL_VERSION, "the version is new: replace tests/first.json with bridge/testdata/vectors.json");
    fn same<T: serde::Serialize + serde::de::DeserializeOwned>(name: &str, old: &[u8]) {
        let now = encode(&decode::<T>(&old[4..]).unwrap_or_else(|e| panic!("{name}: {e:#}"))).unwrap();
        let (kept, added) = now[4..].split_at(old.len() - 4);
        assert!(kept == &old[4..] && added.iter().all(|b| *b == 0), "{name} is read differently");
    }
    same::<ClientHello>("hello", &first("hello"));
    same::<FrameHeader>("pictureHeader", &first("pictureHeader"));
    for name in ["welcome", "rejected", "wait", "cursor", "cursorNone", "clipboard", "warnings", "accepts", "camera"] {
        same::<ServerMsg>(name, &first(name));
    }
    for name in ["openImage", "openFiles"] {
        same::<Opening>(name, &first(name));
    }
    for name in ["offer", "mouseMove", "mouseButton", "wheel", "touch", "key", "releaseAll", "ack", "requestKeyframe", "settings", "clientClipboard", "screens"] {
        same::<ClientMsg>(name, &first(name));
    }
}
