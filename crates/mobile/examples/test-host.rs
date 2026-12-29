//! A host for trying the apps where no real one runs, such as on a Mac: it shows a short film over and over, lets in the
//! user "test" with the password "test", and prints what the viewer sends.
//! Usage: test-host [ADDRESS]

use anyhow::Result;
use slip_net::{greet, listen, read_msg, send_frame, write_msg, Identity};
use slip_proto::{tiles, Accepts, Auth, ClientMsg, Codec, CursorImage, FrameHeader, RejectKind, ServerMsg, StreamInfo};
use std::time::Duration;

const SIZE: (u32, u32) = (1280, 720);
const FILM: &[u8] = include_bytes!("moving.h264");

/// The pictures in the film. Each one starts with a delimiter.
fn pictures() -> Vec<&'static [u8]> {
    let starts: Vec<usize> = FILM.windows(5).enumerate().filter(|(_, w)| *w == [0, 0, 0, 1, 9]).map(|(i, _)| i).collect();
    starts.iter().zip(starts.iter().skip(1).chain([&FILM.len()])).map(|(a, b)| &FILM[*a..*b]).collect()
}

async fn serve(incoming: slip_net::quinn::Incoming) -> Result<()> {
    let knock = greet(incoming, Codec::H264).await?;
    if !matches!(&knock.hello.auth, Auth::Password { user, password } if user == "test" && password == "test") {
        return Err(knock.reject(RejectKind::Login, "wrong user name or password").await);
    }
    let mut a = knock.welcome(StreamInfo { max_fps: 60, codec: Codec::H264, max_screens: 1, host: "test".into(), desktop: "Film".into() }).await?;
    println!("connected {:?}", a.hello.screens);
    write_msg(&mut a.control, &ServerMsg::Accepts(Accepts { microphone: true, drops: true, images: true, files: true, ..Default::default() })).await?;
    // A white square with a blue middle.
    let bgra = (0..24 * 24).flat_map(|i| if (6..18).contains(&(i / 24)) && (6..18).contains(&(i % 24)) { [255, 64, 0, 255] } else { [255; 4] }).collect();
    write_msg(&mut a.control, &ServerMsg::Cursor(Some(CursorImage { width: 24, height: 24, hot_x: 0, hot_y: 0, bgra }))).await?;
    let conn = a.conn.clone();
    tokio::spawn(async move {
        while let Ok(mut s) = conn.accept_uni().await {
            tokio::spawn(async move {
                while let Ok(Some(m)) = read_msg::<ClientMsg>(&mut s).await {
                    if !matches!(m, ClientMsg::Ack { .. }) {
                        println!("{m:?}");
                    }
                }
            });
        }
    });
    let film = pictures();
    let blocks = SIZE.0.div_ceil(16) * SIZE.1.div_ceil(16);
    let mut tick = tokio::time::interval(Duration::from_millis(33));
    for seq in 0u64.. {
        tick.tick().await;
        let i = seq as usize % film.len();
        let header = FrameHeader {
            screen: 0, seq, keyframe: i == 0, host_us: 0, width: SIZE.0, height: SIZE.1, moves: vec![], video_len: film[i].len() as u32,
            changed: tiles::pack_blocks((0..blocks).map(|_| true)), stills_len: 0, stills: vec![], tiles: vec![],
        };
        if send_frame(&a.conn, &header, film[i]).await.is_err() {
            println!("closed: {:?}", a.conn.close_reason());
            return Ok(());
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let address = std::env::args().nth(1).unwrap_or("0.0.0.0:47800".into());
    let endpoint = listen(address.parse()?, &Identity::generate()?)?;
    println!("ready on {address}, {} pictures", pictures().len());
    while let Some(i) = endpoint.accept().await {
        tokio::spawn(async move {
            if let Err(e) = serve(i).await {
                println!("{e:#}");
            }
        });
    }
    Ok(())
}
