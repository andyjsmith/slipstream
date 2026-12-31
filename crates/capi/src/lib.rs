//! The C library. What everything means is in `include/slipstream.h`; the types here mirror it.

use anyhow::{ensure, Context, Result};
use slip_client::{canvas::Canvas, hosts, link::{self, Answer, Event, Link, Target, Transfer}, screen, sound, transfers::Give};
use slip_proto::{tiles::Tile, ClientMsg, Fit, Mode, MouseButton, ScreenMode, Settings, MAX_SCREENS};
use std::{
    cell::RefCell,
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::PathBuf,
    ptr::null,
    sync::{atomic::Ordering::Relaxed, Arc},
    time::Duration,
};

const ABI: c_int = 4;
/// The longest text that hosts take.
const MAX_TEXT: usize = 1 << 20;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SlipSettings {
    fps: u32,
    quality: u32,
    bitrate_mbps: u32,
    exact: bool,
    sound: bool,
    mode: c_int,
    size: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SlipScreen {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: u32,
}

#[repr(C)]
pub struct SlipRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
pub struct SlipPicture {
    screen: u32,
    width: u32,
    height: u32,
    stride: usize,
    pixels: *const u8,
    changed: *const SlipRect,
    changed_count: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub enum Kind {
    Status = 1,
    Trust,
    Login,
    Connected,
    Lost,
    Ask,
    Ended,
    Cursor,
    Clipboard,
    Accepts,
    Recording,
    Notice,
    CopiedImage,
    CopiedFiles,
    Transfer,
    TransferEnded,
}

const IMAGES: u32 = 1;
const FILES: u32 = 2;
const DROPS: u32 = 4;

#[repr(C)]
pub struct SlipTransfer {
    id: u64,
    name: *const c_char,
    sending: bool,
    dropped: bool,
    done: u64,
    total: u64,
}

#[repr(C)]
pub struct SlipCursor {
    width: u32,
    height: u32,
    hot_x: u32,
    hot_y: u32,
    pixels: *const u8,
}

#[repr(C)]
pub struct SlipEvent {
    kind: Kind,
    flag: bool,
    number: u32,
    text: *const c_char,
    detail: *const c_char,
    cursor: *const SlipCursor,
    data: *const u8,
    size: usize,
    files: *const *const c_char,
    file_count: usize,
    transfer: *const SlipTransfer,
}

#[repr(C)]
pub struct SlipOptions {
    abi: c_int,
    address: *const c_char,
    user: *const c_char,
    password: *const c_char,
    key: *const c_char,
    fingerprint: *const c_char,
    accept_new: bool,
    remember: bool,
    clipboard: bool,
    no_gpu: bool,
    settings: SlipSettings,
    screens: *const SlipScreen,
    screen_count: usize,
    user_data: *mut c_void,
    on_event: Option<extern "C" fn(*mut c_void, *const SlipEvent)>,
    on_picture: Option<extern "C" fn(*mut c_void, *const SlipPicture)>,
}

#[repr(C)]
pub struct SlipStats {
    fps: f32,
    mbps: f32,
    network_ms: f32,
    width: u32,
    height: u32,
    decoder: *const c_char,
}

/// The program's callbacks.
#[derive(Clone, Copy)]
struct Program {
    data: *mut c_void,
    event: extern "C" fn(*mut c_void, *const SlipEvent),
    picture: extern "C" fn(*mut c_void, *const SlipPicture),
}
// SAFETY: the header tells programs that the callbacks come from other threads.
unsafe impl Send for Program {}
// SAFETY: as above.
unsafe impl Sync for Program {}

/// A text for C. A zero inside would end it early, so those are left out.
fn c_text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl Program {
    fn show(&self, screen: u32, canvas: &Canvas, changed: &[Tile]) {
        let (width, height) = canvas.size();
        let rects: Vec<_> = changed.iter().map(|t| SlipRect { x: t.x, y: t.y, width: t.w, height: t.h }).collect();
        let p = SlipPicture { screen, width, height, stride: width as usize * 4, pixels: canvas.pixels().as_ptr(), changed: rects.as_ptr(), changed_count: rects.len() };
        (self.picture)(self.data, &p);
    }
    fn tell(&self, e: Event) {
        // Programs with this library share no devices but the microphone, and are not told of warnings.
        if matches!(e, Event::Warnings(_) | Event::Usb(..) | Event::Filming(_)) {
            return;
        }
        let mut out = SlipEvent { kind: Kind::Status, flag: false, number: 0, text: null(), detail: null(), cursor: null(), data: null(), size: 0, files: null(), file_count: 0, transfer: null() };
        let (mut text, mut detail, mut cursor, mut moving) = (None, None, None, None);
        let mut files: Vec<CString> = vec![];
        out.kind = match &e {
            Event::Status(s) => {
                text = Some(c_text(s));
                Kind::Status
            }
            Event::Trust { fingerprint, changed } => {
                (text, out.flag) = (Some(c_text(&hosts::hex(fingerprint))), *changed);
                Kind::Trust
            }
            Event::Login { wrong } => {
                text = wrong.as_deref().map(c_text);
                Kind::Login
            }
            Event::Connected(info) => {
                (text, detail, out.number) = (Some(c_text(&info.host)), Some(c_text(&info.desktop)), info.max_screens);
                Kind::Connected
            }
            Event::Lost => Kind::Lost,
            Event::Ask(s, taken) => {
                out.flag = *taken;
                text = Some(c_text(s));
                Kind::Ask
            }
            Event::Ended(s) => {
                text = Some(c_text(s));
                Kind::Ended
            }
            Event::Cursor(c) => {
                // The host's numbers are not trusted to fit its picture.
                let c = c.as_ref().filter(|c| c.bgra.len() as u64 == u64::from(c.width) * u64::from(c.height) * 4 && !c.bgra.is_empty());
                cursor = c.map(|c| SlipCursor { width: c.width, height: c.height, hot_x: c.hot_x, hot_y: c.hot_y, pixels: c.bgra.as_ptr() });
                Kind::Cursor
            }
            Event::Clipboard(s) => {
                text = Some(c_text(s));
                Kind::Clipboard
            }
            Event::Accepts(a) => {
                out.flag = a.microphone;
                out.number = [(a.images, IMAGES), (a.files, FILES), (a.drops, DROPS)].iter().filter(|(can, _)| *can).map(|(_, bit)| bit).sum();
                Kind::Accepts
            }
            Event::Recording(on) => {
                out.flag = *on;
                Kind::Recording
            }
            Event::Notice(s) => {
                text = Some(c_text(s));
                Kind::Notice
            }
            Event::CopiedImage(png) => {
                (out.data, out.size) = (png.as_ptr(), png.len());
                Kind::CopiedImage
            }
            Event::CopiedFiles(all) => {
                files = all.iter().map(|f| c_text(&f.to_string_lossy())).collect();
                Kind::CopiedFiles
            }
            Event::Transfer(t) => {
                moving = Some(t);
                Kind::Transfer
            }
            Event::TransferEnded { transfer, error } => {
                (moving, text) = (Some(transfer), error.as_deref().map(c_text));
                Kind::TransferEnded
            }
            Event::Warnings(_) | Event::Usb(..) | Event::Filming(_) => unreachable!("left out above"),
        };
        out.text = text.as_ref().map_or(null(), |t| t.as_ptr());
        out.detail = detail.as_ref().map_or(null(), |t| t.as_ptr());
        out.cursor = cursor.as_ref().map_or(null(), |c| c as *const _);
        let files: Vec<_> = files.iter().map(|f| f.as_ptr()).collect();
        if !files.is_empty() {
            (out.files, out.file_count) = (files.as_ptr(), files.len());
        }
        let name = moving.map(|t| c_text(&t.name));
        let moving = moving.zip(name.as_ref()).map(|(t, name)| {
            let Transfer { id, sending, dropped, done, total, .. } = *t;
            SlipTransfer { id, name: name.as_ptr(), sending, dropped, done, total }
        });
        out.transfer = moving.as_ref().map_or(null(), |t| t as *const _);
        (self.event)(self.data, &out);
    }
}

pub struct SlipClient {
    runtime: tokio::runtime::Runtime,
    link: Link,
    shared: Arc<link::Shared>,
    screens: Vec<Arc<screen::State>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl SlipClient {
    fn send(&self, m: ClientMsg) {
        let _ = self.link.input.send(m);
    }
}

/// # Safety
/// `p` is NULL or a C string that outlives the result.
unsafe fn text<'a>(p: *const c_char) -> Result<Option<&'a str>> {
    if p.is_null() {
        return Ok(None);
    }
    CStr::from_ptr(p).to_str().map(Some).context("a text is not UTF-8")
}

/// # Safety
/// `p` is NULL or points to `n` screens.
unsafe fn modes(p: *const SlipScreen, n: usize) -> Vec<ScreenMode> {
    if p.is_null() {
        return vec![];
    }
    let all = std::slice::from_raw_parts(p, n.min(MAX_SCREENS));
    all.iter().map(|s| ScreenMode { x: s.x, y: s.y, width: s.width, height: s.height, scale: s.scale }).collect()
}

fn settings(s: SlipSettings) -> Settings {
    fn pick<T: Copy + Default>(all: &[T], n: c_int) -> T {
        usize::try_from(n).ok().and_then(|n| all.get(n)).copied().unwrap_or_default()
    }
    Settings {
        fps: s.fps, quality: s.quality.clamp(1, 100) as u8, bitrate_mbps: s.bitrate_mbps, exact: s.exact, audio: s.sound,
        mode: pick(&Mode::ALL, s.mode), fit: pick(&Fit::ALL, s.size),
    }
}

/// # Safety
/// All pointers are as the header asks for.
unsafe fn connect(o: *const SlipOptions) -> Result<SlipClient> {
    ensure!(!o.is_null(), "no options given");
    let abi = (*o).abi;
    ensure!(abi == ABI, "this program was made for another version of the library ({abi} instead of {ABI})");
    let o = &*o;
    let (event, picture) = (o.on_event.context("on_event is missing")?, o.on_picture.context("on_picture is missing")?);
    let program = Program { data: o.user_data, event, picture };
    let filled = |p| anyhow::Ok(text(p)?.filter(|t| !t.is_empty()));
    let target = Target {
        address: filled(o.address)?.context("no address given")?.into(),
        user: text(o.user)?.unwrap_or_default().into(),
        password: text(o.password)?.unwrap_or_default().into(),
        key: filled(o.key)?.map(|k| k.parse()).transpose()?,
        fingerprint: filled(o.fingerprint)?.map(|f| hosts::unhex(f).context("an identity is 64 hex characters")).transpose()?,
        accept_new: o.accept_new,
        remember: o.remember,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("slipstream").enable_all().build()?;
    let shared = Arc::<link::Shared>::default();
    shared.clipboard.store(o.clipboard, Relaxed);
    shared.offers.copies.store(o.clipboard, Relaxed);
    shared.want(settings(o.settings), modes(o.screens, o.screen_count));
    let (mut screens, mut threads) = (vec![], vec![]);
    for i in 0..MAX_SCREENS {
        let (state, thread) = screen::start(i, &shared, !o.no_gpu, move |canvas, changed| program.show(i as u32, canvas, changed))?;
        screens.push(state);
        threads.push(thread);
    }
    let _inside = runtime.enter();
    let link = link::start(target, shared.clone(), Arc::new(sound::start()), move |e| program.tell(e));
    drop(_inside);
    Ok(SlipClient { runtime, link, shared, screens, threads })
}

thread_local!(static ERROR: RefCell<CString> = RefCell::default());

#[no_mangle]
pub extern "C" fn slip_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

#[no_mangle]
pub extern "C" fn slip_default_settings() -> SlipSettings {
    let s = Settings::default();
    SlipSettings { fps: s.fps, quality: s.quality.into(), bitrate_mbps: s.bitrate_mbps, exact: s.exact, sound: s.audio, mode: s.mode as c_int, size: s.fit as c_int }
}

/// # Safety
/// `options` and `error` are as the header asks for.
#[no_mangle]
pub unsafe extern "C" fn slip_connect(options: *const SlipOptions, error: *mut *const c_char) -> *mut SlipClient {
    match connect(options) {
        Ok(c) => Box::into_raw(Box::new(c)),
        Err(e) => {
            if !error.is_null() {
                *error = ERROR.with(|t| {
                    *t.borrow_mut() = c_text(&format!("{e:#}"));
                    t.borrow().as_ptr()
                });
            }
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `client` came from [`slip_connect`] and is not used again.
#[no_mangle]
pub unsafe extern "C" fn slip_close(client: *mut SlipClient) {
    if client.is_null() {
        return;
    }
    let SlipClient { runtime, link, shared, threads, .. } = *Box::from_raw(client);
    runtime.block_on(link.close());
    (0..MAX_SCREENS).for_each(|i| shared.show_on(i, None));
    threads.into_iter().for_each(|t| drop(t.join()));
    // Only a name that is still being looked up could be left.
    runtime.shutdown_timeout(Duration::from_millis(100));
}

/// Runs `f` with the client, unless there is none.
///
/// # Safety
/// `client` is NULL or came from [`slip_connect`] and is still open.
unsafe fn with<T: Default>(client: *mut SlipClient, f: impl FnOnce(&SlipClient) -> T) -> T {
    client.as_ref().map(f).unwrap_or_default()
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_trust(client: *mut SlipClient) {
    with(client, |c| c.link.answer(Answer::Trust));
}

/// # Safety
/// `client` is open or NULL, and the texts are C strings or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_login(client: *mut SlipClient, user: *const c_char, password: *const c_char) {
    let own = |t: *const c_char| text(t).ok().flatten().unwrap_or_default().to_string();
    let (user, password) = (own(user), own(password));
    with(client, |c| c.link.answer(Answer::Login { user, password }));
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_again(client: *mut SlipClient) {
    with(client, |c| c.link.answer(Answer::Again));
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_mouse_move(client: *mut SlipClient, screen: u32, x: f64, y: f64) {
    with(client, |c| {
        let Some(s) = c.screens.get(screen as usize) else { return };
        let (w, h) = s.size();
        if w > 0 {
            let part = |v: f64, len: u32| (v / f64::from(len.max(2) - 1) * 65535.0).round().clamp(0.0, 65535.0) as u16;
            c.send(ClientMsg::MouseMove { screen: screen as u8, x: part(x, w), y: part(y, h) });
        }
    });
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_mouse_motion(client: *mut SlipClient, dx: i32, dy: i32) {
    with(client, |c| c.send(ClientMsg::MouseMotion { dx, dy }));
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_takes_motion(client: *mut SlipClient) -> bool {
    client.as_ref().is_some_and(|c| c.shared.motion.load(Relaxed))
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_mouse_button(client: *mut SlipClient, button: c_int, pressed: bool) {
    let button = match button {
        0 => MouseButton::Left,
        1 => MouseButton::Right,
        2 => MouseButton::Middle,
        3 => MouseButton::Back,
        4 => MouseButton::Forward,
        _ => return,
    };
    with(client, |c| c.send(ClientMsg::MouseButton { button, pressed }));
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_wheel(client: *mut SlipClient, dx: i32, dy: i32) {
    with(client, |c| c.send(ClientMsg::Wheel { dx, dy }));
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_key(client: *mut SlipClient, evdev: u32, pressed: bool) {
    if let Ok(code) = evdev.try_into() {
        with(client, |c| c.send(ClientMsg::Key { code, pressed }));
    }
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_key_scancode(client: *mut SlipClient, scancode: u32, pressed: bool) -> bool {
    // Pause has no code of its own in this set; this is how SPICE and X11 write it.
    let pause = (scancode == 0x146).then_some(119);
    let code = pause.or_else(|| (scancode < 0x200).then(|| slip_proto::keys::evdev(scancode as u8, scancode & 0x100 != 0)).flatten());
    code.is_some_and(|code| {
        with(client, |c| c.send(ClientMsg::Key { code, pressed }));
        true
    })
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_release_all(client: *mut SlipClient) {
    with(client, |c| c.send(ClientMsg::ReleaseAll));
}

/// # Safety
/// `client` is open or NULL, and the text is a C string or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_clipboard(client: *mut SlipClient, t: *const c_char) {
    if let Some(t) = text(t).ok().flatten().filter(|t| !t.is_empty() && t.len() <= MAX_TEXT) {
        with(client, |c| {
            c.shared.give(Give::Outdated);
            c.send(ClientMsg::Clipboard(t.into()));
        });
    }
}

/// # Safety
/// `client` is open or NULL, and `png` points to `size` bytes.
#[no_mangle]
pub unsafe extern "C" fn slip_copy_image(client: *mut SlipClient, png: *const u8, size: usize) {
    if !png.is_null() && size > 0 {
        let png = std::slice::from_raw_parts(png, size);
        with(client, |c| c.shared.give(Give::Image(png.into())));
    }
}

/// # Safety
/// `p` is NULL or points to `n` C strings.
unsafe fn paths(p: *const *const c_char, n: usize) -> Vec<PathBuf> {
    if p.is_null() {
        return vec![];
    }
    std::slice::from_raw_parts(p, n).iter().filter_map(|p| Some(PathBuf::from(text(*p).ok()??))).collect()
}

/// # Safety
/// `client` is open or NULL, and `files` points to `count` C strings.
#[no_mangle]
pub unsafe extern "C" fn slip_copy_files(client: *mut SlipClient, files: *const *const c_char, count: usize) {
    let files = paths(files, count);
    if !files.is_empty() {
        with(client, |c| c.shared.give(Give::Copied(files)));
    }
}

/// # Safety
/// `client` is open or NULL, and `files` points to `count` C strings.
#[no_mangle]
pub unsafe extern "C" fn slip_send_files(client: *mut SlipClient, files: *const *const c_char, count: usize) {
    let files = paths(files, count);
    if !files.is_empty() {
        with(client, |c| c.shared.give(Give::Dropped(files)));
    }
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_cancel_transfer(client: *mut SlipClient, id: u64) {
    with(client, |c| c.shared.give(Give::Cancel(id)));
}

/// # Safety
/// `client` is open or NULL.
#[no_mangle]
pub unsafe extern "C" fn slip_microphone(client: *mut SlipClient, on: bool) {
    with(client, |c| c.shared.offers.set(on, c.shared.offers.printing(), c.shared.offers.copies.load(Relaxed)));
}

/// # Safety
/// `client` is open or NULL, and `new` is NULL or valid.
#[no_mangle]
pub unsafe extern "C" fn slip_change_settings(client: *mut SlipClient, new: *const SlipSettings) {
    if let Some(s) = new.as_ref().map(|s| settings(*s)) {
        with(client, |c| {
            c.shared.want_settings(s);
            c.send(ClientMsg::Settings(s));
        });
    }
}

/// # Safety
/// `client` is open or NULL, and `screens` points to `count` of them.
#[no_mangle]
pub unsafe extern "C" fn slip_change_screens(client: *mut SlipClient, screens: *const SlipScreen, count: usize) {
    let new = modes(screens, count);
    if !new.is_empty() {
        with(client, |c| {
            c.shared.want_screens(new.clone());
            c.send(ClientMsg::Screens(new));
        });
    }
}

/// # Safety
/// `client` is open or NULL, and `stats` can be written.
#[no_mangle]
pub unsafe extern "C" fn slip_get_stats(client: *mut SlipClient, stats: *mut SlipStats) -> bool {
    with(client, |c| {
        let (width, height) = c.screens[0].size();
        if width == 0 || stats.is_null() {
            return false;
        }
        let (mut fps, mut mbps) = (0f32, 0.0);
        for s in &c.screens {
            let (f, m) = s.speed();
            (fps, mbps) = (fps.max(f), mbps + m);
        }
        let decoder = if c.screens[0].on_gpu.load(Relaxed) { c"GPU" } else { c"CPU" }.as_ptr();
        *stats = SlipStats { fps, mbps, network_ms: c.shared.rtt_us.load(Relaxed) as f32 / 1e3, width, height, decoder };
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_header() {
        // Git may give text files other line ends on Windows.
        let h = include_str!("../include/slipstream.h").replace("\r\n", "\n");
        assert!(h.contains(&format!("#define SLIP_ABI {ABI}\n")));
        for (name, bit) in [("IMAGES", IMAGES), ("FILES", FILES), ("DROPS", DROPS)] {
            assert!(h.contains(&format!("SLIP_TAKES_{name} = {bit}")));
        }
        assert!(h.contains(&format!("#define SLIP_MAX_SCREENS {MAX_SCREENS}\n")));
        for f in include_str!("lib.rs").split("extern \"C\" fn slip_").skip(1).filter_map(|r| r.split('(').next()) {
            assert!(h.contains(&format!("slip_{f}(")), "slip_{f} is not in the header");
        }
    }

    #[test]
    fn bad_options_are_refused_with_a_reason() {
        extern "C" fn event(_: *mut c_void, _: *const SlipEvent) {}
        extern "C" fn picture(_: *mut c_void, _: *const SlipPicture) {}
        let mut o = SlipOptions {
            abi: ABI + 1, address: null(), user: null(), password: null(), key: null(), fingerprint: null(), accept_new: false, remember: false,
            clipboard: false, no_gpu: true, settings: slip_default_settings(), screens: null(), screen_count: 0, user_data: std::ptr::null_mut(),
            on_event: Some(event), on_picture: Some(picture),
        };
        let why = |o: &SlipOptions| unsafe {
            let mut e = null();
            assert!(slip_connect(o, &mut e).is_null());
            CStr::from_ptr(e).to_str().unwrap().to_string()
        };
        assert!(why(&o).contains("another version"));
        o.abi = ABI;
        assert_eq!(why(&o), "no address given");
        o.address = c"box".as_ptr();
        o.fingerprint = c"abc".as_ptr();
        assert!(why(&o).contains("64 hex"));
        unsafe { slip_close(std::ptr::null_mut()) };
    }

    #[test]
    fn a_host_that_is_not_there_ends_with_an_event_and_closes() {
        static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(vec![]);
        extern "C" fn event(_: *mut c_void, e: *const SlipEvent) {
            SEEN.lock().unwrap().push(unsafe { (*e).kind } as u32);
        }
        extern "C" fn picture(_: *mut c_void, _: *const SlipPicture) {}
        let o = SlipOptions {
            abi: ABI, address: c"no-such-host.invalid".as_ptr(), user: null(), password: null(), key: null(), fingerprint: null(),
            accept_new: false, remember: false, clipboard: false, no_gpu: true, settings: slip_default_settings(), screens: null(),
            screen_count: 0, user_data: std::ptr::null_mut(), on_event: Some(event), on_picture: Some(picture),
        };
        unsafe {
            let c = slip_connect(&o, std::ptr::null_mut());
            assert!(!c.is_null());
            slip_mouse_move(c, 0, 1.0, 1.0);
            slip_mouse_move(c, 99, 1.0, 1.0);
            assert!(slip_key_scancode(c, 0x15b, true));
            assert!(slip_key_scancode(c, 0x146, true));
            assert!(!slip_key_scancode(c, 0x7f, true));
            slip_microphone(c, true);
            assert!((&*c).shared.offers.microphone.load(Relaxed));
            // Some networks take half a minute to say that there is no such name.
            for _ in 0..1200 {
                if SEEN.lock().unwrap().contains(&(Kind::Ended as u32)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            slip_close(c);
        }
        let seen = SEEN.lock().unwrap();
        assert_eq!((seen.first(), seen.last()), (Some(&(Kind::Status as u32)), Some(&(Kind::Ended as u32))));
    }
}
