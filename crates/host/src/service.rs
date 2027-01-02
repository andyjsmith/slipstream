//! The system service on Linux. It runs as root, checks logins, and gives every user a desktop session: the one
//! they have open at the computer, or else one of their own.
//!
//! The service itself never touches a desktop. It starts `slip-session` as the user, the way a login screen would, and
//! once someone is let in it passes that user's host an open socket. From then on the viewer talks to the user's own
//! process directly: the kernel prefers a socket that is connected to the sender over the one that listens to all.

use crate::{
    login::Login,
    share::{Host, host_name},
    seat, Args, LocalDesktop,
};
use anyhow::{bail, ensure, Context, Result};
use slip_net::{Accepted, Identity, Knock, PairingKey};
use slip_proto::{Auth, Codec, RejectKind};
use std::{
    collections::HashMap,
    ffi::{CStr, CString},
    io::{Read, Write},
    mem::MaybeUninit,
    net::{SocketAddr, UdpSocket},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{fs::{DirBuilderExt, MetadataExt}, net::{UnixListener, UnixStream}, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// One folder per user, which only root and that user can enter.
const RUN: &str = "/run/slipstream";

struct User {
    name: String,
    uid: u32,
    gid: u32,
    home: PathBuf,
    shell: PathBuf,
}

fn user(name: &str) -> Option<User> {
    let mut buf = vec![0 as libc::c_char; 16384];
    let (mut p, mut found) = (MaybeUninit::<libc::passwd>::uninit(), std::ptr::null_mut());
    let c = CString::new(name).ok()?;
    // SAFETY: the buffer is as long as stated, and the result is read only if the call says it is valid.
    unsafe {
        if libc::getpwnam_r(c.as_ptr(), p.as_mut_ptr(), buf.as_mut_ptr(), buf.len(), &mut found) != 0 || found.is_null() {
            return None;
        }
        let p = p.assume_init();
        let text = |s| CStr::from_ptr(s).to_string_lossy().into_owned();
        let shell = Some(text(p.pw_shell)).filter(|s| !s.is_empty()).unwrap_or("/bin/sh".into());
        Some(User { name: text(p.pw_name), uid: p.pw_uid, gid: p.pw_gid, home: text(p.pw_dir).into(), shell: shell.into() })
    }
}

/// The number of the account with this name.
pub fn uid(name: &str) -> Option<u32> {
    user(name).map(|u| u.uid)
}

/// Where the host of the user with this number can be reached.
pub fn folder(uid: u32) -> PathBuf {
    Path::new(RUN).join(uid.to_string())
}

/// Opens a UDP socket that shares its address with others of this service. With `to`, it only hears that one sender.
fn socket(at: SocketAddr, to: Option<SocketAddr>) -> Result<UdpSocket> {
    let family = if at.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 };
    // SAFETY: a fresh socket, owned from here on; options are plain integers.
    let s = unsafe {
        let fd = libc::socket(family, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        ensure!(fd >= 0, "cannot open a socket");
        let on: libc::c_int = 1;
        for option in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
            libc::setsockopt(fd, libc::SOL_SOCKET, option, (&raw const on).cast(), 4);
        }
        UdpSocket::from_raw_fd(fd)
    };
    let mut raw = MaybeUninit::<libc::sockaddr_storage>::zeroed();
    // SAFETY: the storage has room for either kind of address.
    let bound = unsafe {
        let len = match at {
            SocketAddr::V4(a) => {
                let r = raw.as_mut_ptr().cast::<libc::sockaddr_in>();
                (*r).sin_family = libc::AF_INET as _;
                (*r).sin_port = a.port().to_be();
                (*r).sin_addr.s_addr = u32::from_ne_bytes(a.ip().octets());
                size_of::<libc::sockaddr_in>()
            }
            SocketAddr::V6(a) => {
                let r = raw.as_mut_ptr().cast::<libc::sockaddr_in6>();
                (*r).sin6_family = libc::AF_INET6 as _;
                (*r).sin6_port = a.port().to_be();
                (*r).sin6_addr.s6_addr = a.ip().octets();
                size_of::<libc::sockaddr_in6>()
            }
        };
        libc::bind(s.as_raw_fd(), raw.as_ptr().cast(), len as u32)
    };
    ensure!(bound == 0, "listen on {at}: {}", std::io::Error::last_os_error());
    if let Some(to) = to {
        s.connect(to)?;
    }
    Ok(s)
}

/// Sends an open file along with some bytes.
pub fn send_with_fd(s: &UnixStream, data: &[u8], fd: i32) -> Result<()> {
    let mut control = [0u64; 4];
    let mut part = libc::iovec { iov_base: data.as_ptr() as *mut _, iov_len: data.len() };
    // SAFETY: the message points at live buffers of the stated sizes, and the control buffer has room for one file.
    unsafe {
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen) = (&mut part, 1);
        (m.msg_control, m.msg_controllen) = (control.as_mut_ptr().cast(), libc::CMSG_SPACE(4) as _);
        let c = libc::CMSG_FIRSTHDR(&m);
        ((*c).cmsg_level, (*c).cmsg_type, (*c).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(4) as _);
        libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        ensure!(libc::sendmsg(s.as_raw_fd(), &m, libc::MSG_NOSIGNAL) == data.len() as isize, "cannot pass on the connection");
    }
    Ok(())
}

pub fn receive_with_fd(s: &UnixStream, data: &mut [u8]) -> Result<OwnedFd> {
    let mut control = [0u64; 4];
    let mut part = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
    // SAFETY: as above. The received file is owned right away.
    unsafe {
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen) = (&mut part, 1);
        (m.msg_control, m.msg_controllen) = (control.as_mut_ptr().cast(), 32);
        let n = libc::recvmsg(s.as_raw_fd(), &mut m, libc::MSG_CMSG_CLOEXEC);
        let c = libc::CMSG_FIRSTHDR(&m);
        ensure!(!c.is_null() && (*c).cmsg_type == libc::SCM_RIGHTS, "no socket came along");
        let fd = OwnedFd::from_raw_fd(libc::CMSG_DATA(c).cast::<i32>().read_unaligned());
        ensure!(n == data.len() as isize, "the message is cut short");
        Ok(fd)
    }
}

/// Which user is at the other end.
pub fn peer(s: &UnixStream) -> Option<u32> {
    let (mut c, mut len) = (libc::ucred { pid: 0, uid: 0, gid: 0 }, size_of::<libc::ucred>() as u32);
    // SAFETY: the structure is as large as stated.
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &mut len) };
    (r == 0).then_some(c.uid)
}

/// Whether the system service is at the other end. In sandboxes with their own users, which some desktops need, root has the
/// number of those from outside. The folder of the sockets belongs to root, so nobody else can put one there.
pub fn is_service(s: &UnixStream) -> bool {
    matches!(peer(s), Some(0 | 65534))
}

/// The side of the user's host: takes the sockets that the service passes on.
pub fn inner(listener: UnixListener, host: Arc<Host>, viewers: mpsc::Sender<Accepted>) -> Result<()> {
    let rt = tokio::runtime::Handle::current();
    std::thread::Builder::new().name("service".into()).spawn(move || {
        for s in listener.incoming().flatten() {
            let (host, viewers, _rt) = (host.clone(), viewers.clone(), rt.enter());
            let take = || -> Result<()> {
                // In a sandbox root has no number and shows up as nobody. Only root and this user can enter the folder.
                ensure!(is_service(&s), "only the system service may ask");
                s.set_read_timeout(Some(Duration::from_secs(10)))?;
                // A key for this one connection.
                let id = Identity::generate()?;
                let key = id.pairing_key();
                (&s).write_all(&[key.token, key.fingerprint].concat())?;
                let mut go = [0u8; 1];
                let socket = UdpSocket::from(receive_with_fd(&s, &mut go)?);
                socket.set_nonblocking(true)?;
                let endpoint = slip_net::listen_on(socket, &id)?;
                rt.spawn(async move {
                    let accept = async {
                        let knock = slip_net::greet(endpoint.accept().await.context("the socket closed")?, Codec::H264).await?;
                        match &knock.hello.auth {
                            Auth::Token(t) if id.is_token(t) => knock.welcome(host.info()).await,
                            _ => Err(knock.reject(RejectKind::Login, "Wrong key.").await),
                        }
                    };
                    match tokio::time::timeout(Duration::from_secs(10), accept).await.context("the viewer did not come") {
                        Ok(Ok(a)) => {
                            let conn = a.conn.clone();
                            let _ = viewers.send(a).await;
                            conn.closed().await;
                        }
                        Ok(Err(e)) | Err(e) => eprintln!("viewer: {e:#}"),
                    }
                    endpoint.wait_idle().await;
                });
                Ok(())
            };
            if let Err(e) = take() {
                eprintln!("service: {e:#}");
            }
        }
    })?;
    Ok(())
}

/// Listens for the service on a socket that belongs to this user.
pub fn inner_listener(path: &Path) -> Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    UnixListener::bind(path).with_context(|| format!("listen on {}", path.display()))
}

/// What a viewer can be let in to.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Place {
    /// The desktop of the user with this number.
    Desktop(u32),
    Machine(String),
}

type Sessions = Arc<Mutex<HashMap<Place, Arc<tokio::sync::Mutex<Option<Child>>>>>>;

/// The service itself.
pub async fn run(args: Args, id: Identity) -> Result<()> {
    // SAFETY: cannot fail.
    ensure!(unsafe { libc::geteuid() } == 0, "the service has to run as root");
    let addr: SocketAddr = (args.bind, args.port).into();
    let listening = socket(addr, None)?;
    listening.set_nonblocking(true)?;
    let endpoint = slip_net::listen_on(listening, &id)?;
    let mut shown = None;
    show_certificate(&endpoint, &id, &mut shown);
    eprintln!("slip-host service on {addr}: waiting for logins to {}", host_name());
    let sessions = Sessions::default();
    let all = sessions.clone();
    let may = move |uid| {
        let slot = all.lock().unwrap_or_else(|e| e.into_inner()).get(&Place::Desktop(uid)).cloned();
        // One that is just being started has no viewer yet.
        slot.is_some_and(|s| s.try_lock().is_ok_and(|mut c| c.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))))
    };
    // Virtual machines get theirs from QEMU, and Proxmox nodes seldom have a desktop of their own.
    if !args.no_camera && !std::path::Path::new("/etc/pve").exists() {
        if let Err(e) = crate::usb::listen_for_cameras(may.clone()) {
            eprintln!("no cameras: {e:#}");
        }
    }
    if args.usb {
        if let Err(e) = crate::usb::listen(may) {
            eprintln!("no USB devices: {e:#}");
        }
    }
    let printer = !args.no_printer;
    std::thread::spawn(move || crate::printer::set_up(printer));
    let args = Arc::new(args);
    let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut look = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            // Certificates run out and are replaced.
            _ = look.tick() => show_certificate(&endpoint, &id, &mut shown),
            incoming = endpoint.accept() => {
                let incoming = incoming.context("network endpoint closed")?;
                let (sessions, args, from) = (sessions.clone(), args.clone(), incoming.remote_address());
                tokio::spawn(async move {
                    if let Err(e) = welcome(incoming, addr, &sessions, &args).await {
                        eprintln!("{from}: {e:#}");
                    }
                });
            }
            _ = stop.recv() => break,
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    // Ends the desktops too; each session tidies up after itself.
    let all: Vec<_> = sessions.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
    for s in &all {
        if let Some(c) = s.lock().await.as_ref() {
            // SAFETY: a child of ours that was not waited for yet, so the number still belongs to it.
            unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
        }
    }
    for s in all {
        if let Some(mut c) = s.lock().await.take() {
            let _ = tokio::task::spawn_blocking(move || c.wait()).await;
        }
    }
    Ok(())
}

/// On a Proxmox node viewers see the node's own certificate, which its other clients know already.
fn show_certificate(endpoint: &slip_net::quinn::Endpoint, id: &Identity, shown: &mut Option<(Vec<u8>, Vec<u8>)>) {
    let Some(now) = crate::machines::certificate() else { return };
    if shown.as_ref() == Some(&now) {
        return;
    }
    // Halfway through a renewal the two files may not fit together. The next look finds them complete.
    match id.with_certificate(&now.0, &now.1).and_then(|id| slip_net::renew(endpoint, &id)) {
        Ok(()) => *shown = Some(now),
        Err(e) => eprintln!("the node's certificate cannot be used: {e:#}"),
    }
}

async fn welcome(incoming: slip_net::quinn::Incoming, addr: SocketAddr, sessions: &Sessions, args: &Args) -> Result<()> {
    let knock = slip_net::greet(incoming, Codec::H264).await?;
    let from = knock.conn.remote_address();
    let Auth::Password { user: name, password } = knock.hello.auth.clone() else {
        return Err(knock.reject(RejectKind::Login, "Log in with an account of this computer.").await);
    };
    let machine = knock.hello.machine.clone();
    if !machine.is_empty() {
        let (n, m) = (name.clone(), machine.clone());
        let socket = match tokio::task::spawn_blocking(move || crate::machines::open(from.ip(), &n, &password, &m)).await? {
            Ok(s) => s,
            Err(why) => return Err(knock.reject(RejectKind::Login, &why).await),
        };
        eprintln!("{from}: {name} opened the virtual machine {machine}");
        // It is root who runs these, so there is just one for all users of a machine.
        let dir = Path::new(RUN).join(format!("machine-{machine}"));
        let begin = {
            let (dir, more) = (dir.clone(), args.passed_on());
            move || -> Result<Child> {
                prepare(&dir, 0, 0)?;
                let log = std::fs::File::create(dir.join("log"))?;
                let mut c = Command::new(std::env::current_exe()?);
                // It will have no folder to keep them in.
                c.env("MESA_SHADER_CACHE_DISABLE", "true");
                c.arg("--qemu").arg(&socket).arg("--inner").arg(dir.join("host")).args(more);
                Ok(c.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn()?)
            }
        };
        return bring(knock, addr, sessions, Place::Machine(machine), &dir, 0, "Opening the virtual machine...", begin).await;
    }
    let (n, p) = (name.clone(), password.clone());
    let checked = tokio::task::spawn_blocking(move || crate::login::check_with(from.ip(), &n, &p, |n, p| Login::new(n, p).map(|l| l.user.clone()))).await?;
    let user = match checked.map(|n| user(&n)) {
        Ok(Some(u)) if u.uid != 0 => u,
        Ok(_) => return Err(knock.reject(RejectKind::Login, "This account cannot have a desktop.").await),
        Err(why) => return Err(knock.reject(RejectKind::Login, &why).await),
    };
    eprintln!("{from}: {} logged in", user.name);
    let dir = folder(user.uid);
    let (uid, path) = (user.uid, dir.clone());
    let local = match args.local_desktop {
        LocalDesktop::Ignore => None,
        _ => tokio::task::spawn_blocking(move || seat::find(uid)).await?,
    };
    if local.is_none() && args.local_desktop == LocalDesktop::Only {
        let why = "You have no desktop open at the computer that can be shared, and it is set not to start another.";
        return Err(knock.reject(RejectKind::Other, why).await);
    }
    let busy = if local.is_some() { "Opening your desktop..." } else { "Starting your desktop..." };
    let more = args.passed_on();
    let begin = move || {
        prepare(&path, user.uid, user.gid)?;
        start(&user, &password, local.map(|l| l.id), &path.join("host"), &more)
    };
    bring(knock, addr, sessions, Place::Desktop(uid), &dir, uid, busy, begin).await
}

/// Brings a viewer to the process that shares what it wants to see, which is started with `begin` if there is none.
#[allow(clippy::too_many_arguments)]
async fn bring(
    mut knock: Knock, addr: SocketAddr, sessions: &Sessions, place: Place, dir: &Path, uid: u32, busy: &str, begin: impl FnOnce() -> Result<Child>,
) -> Result<()> {
    let from = knock.conn.remote_address();
    let slot = sessions.lock().unwrap_or_else(|e| e.into_inner()).entry(place).or_default().clone();
    // One start at a time for each. Whoever comes second finds it running.
    let mut session = slot.lock().await;
    match reach(dir, uid, busy, begin, &mut session, &mut knock).await {
        Ok((s, key)) => {
            let conn = knock.conn.clone();
            knock.handoff(&key).await;
            // Until here the client's packets belong to the old connection.
            let _ = tokio::time::timeout(Duration::from_millis(500), conn.closed()).await;
            send_with_fd(&s, &[1], socket(addr, Some(from))?.as_raw_fd())
        }
        Err(e) => {
            eprintln!("{from}: {e:#}");
            Err(knock.reject(RejectKind::Other, &format!("It did not start: {e:#}")).await)
        }
    }
}

/// Finds the host that runs as user `uid` in `dir`, starting it if there is none, and gets a key for one connection.
async fn reach(
    dir: &Path, uid: u32, busy: &str, begin: impl FnOnce() -> Result<Child>, session: &mut Option<Child>, knock: &mut Knock,
) -> Result<(UnixStream, PairingKey)> {
    let path = dir.join("host");
    let ask = || -> Result<(UnixStream, PairingKey)> {
        let mut s = UnixStream::connect(&path)?;
        ensure!(peer(&s) == Some(uid), "someone else answers");
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        let (mut token, mut fingerprint) = ([0u8; 32], [0u8; 32]);
        s.read_exact(&mut token)?;
        s.read_exact(&mut fingerprint)?;
        Ok((s, PairingKey { token, fingerprint }))
    };
    if let Ok(found) = ask() {
        return Ok(found);
    }
    let running = |c: &mut Option<Child>| c.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
    // A session that is just closing still runs, but no longer answers. A new one starts when it is gone.
    let mut begin = Some(begin);
    let mut begun = Instant::now();
    loop {
        if let Ok(found) = ask() {
            return Ok(found);
        }
        if !running(session) {
            if let Some(begin) = begin.take() {
                knock.wait(busy).await?;
                *session = Some(begin()?);
                begun = Instant::now();
                continue;
            }
            let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
            bail!("{}", log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("the session ended at once"));
        }
        ensure!(begun.elapsed() < Duration::from_secs(60), "it takes too long");
        ensure!(knock.conn.close_reason().is_none(), "the viewer left");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn prepare(dir: &Path, uid: u32, gid: u32) -> Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o755).create(RUN)?;
    if !dir.exists() {
        std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        std::os::unix::fs::chown(dir, Some(uid), Some(gid))?;
    }
    let m = std::fs::symlink_metadata(dir)?;
    ensure!(m.is_dir() && m.uid() == uid, "{} belongs to someone else", dir.display());
    Ok(())
}

/// Starts the helper that opens the session. It gets the password on its input, never on its command line.
fn start(user: &User, password: &str, borrow: Option<String>, path: &Path, more: &[String]) -> Result<Child> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--open-session", &user.name, "--inner"])
        .arg(path)
        .args(borrow.map(|id| format!("--borrow={id}")))
        .args(more)
        .stdin(Stdio::piped())
        .spawn()?;
    // One that does not need it may be gone already.
    let _ = child.stdin.take().context("no input")?.write_all(password.as_bytes());
    Ok(child)
}

/// Whether an account may use all virtual machines.
pub fn is_in_charge(name: &str) -> bool {
    let Some(u) = user(name) else { return false };
    // SAFETY: the name is a valid string, and the result is read right away; only this looks up groups by name.
    let libvirt = unsafe { libc::getgrnam(c"libvirt".as_ptr()).as_ref() }.map(|g| g.gr_gid);
    let mut n = 1024;
    let mut all = vec![0; n as usize];
    let Ok(cname) = CString::new(name) else { return false };
    // SAFETY: the list has room for as many as stated.
    let many = unsafe { libc::getgrouplist(cname.as_ptr(), u.gid, all.as_mut_ptr(), &mut n) };
    u.uid == 0 || many > 0 && libvirt.is_some_and(|g| all[..many as usize].contains(&g))
}

/// Gives up root's rights for good. What reads a virtual machine's picture needs none, only the right to compute on graphics
/// cards, which encode it.
pub fn become_nobody() -> Result<()> {
    let groups = graphics("renderD");
    // SAFETY: plain system calls, which apply to all threads, and a list that is as long as stated.
    let ok = unsafe { libc::geteuid() != 0 || libc::setgroups(groups.len(), groups.as_ptr()) == 0 && libc::setgid(65534) == 0 && libc::setuid(65534) == 0 };
    ensure!(ok, "cannot give up root's rights: {}", std::io::Error::last_os_error());
    Ok(())
}

/// The groups that may use graphics devices whose names start like this.
fn graphics(name: &str) -> Vec<libc::gid_t> {
    let devices = std::fs::read_dir("/dev/dri").into_iter().flatten().flatten().filter(|d| d.file_name().to_string_lossy().starts_with(name));
    let devices = devices.filter_map(|d| std::fs::metadata(d.path()).ok());
    devices.filter(|m| !m.is_dir() && m.mode() & 0o060 == 0o060 && m.gid() != 0).map(|m| m.gid()).collect()
}

/// The user's groups, and those that may use the graphics devices. Whoever sits at the computer gets that right too.
fn groups(user: &CStr, gid: u32) -> Vec<libc::gid_t> {
    let mut n = 1024;
    let mut all = vec![0; n as usize];
    // SAFETY: the list has room for as many as stated.
    if unsafe { libc::getgrouplist(user.as_ptr(), gid, all.as_mut_ptr(), &mut n) } < 0 {
        n = 1;
        all[0] = gid;
    }
    all.truncate(n as usize);
    all.extend(graphics(""));
    all.sort_unstable();
    all.dedup();
    all
}

/// What the desktop's programs and the host have to say goes here.
fn log_file(path: &Path, user: &User) -> Result<std::fs::File> {
    let p = path.with_file_name("log");
    let _ = std::fs::remove_file(&p);
    let f = std::fs::File::options().write(true).create_new(true).open(&p)?;
    std::os::unix::fs::fchown(&f, Some(user.uid), Some(user.gid))?;
    Ok(f)
}

/// Makes a command run with the user's rights.
fn run_as(c: &mut Command, user: &User) -> Result<()> {
    let (gid, uid) = (user.gid, user.uid);
    let groups = groups(&CString::new(user.name.clone())?, gid);
    // SAFETY: only system calls that are allowed between fork and exec, on data made before.
    unsafe {
        c.pre_exec(move || {
            let ok = libc::setgroups(groups.len(), groups.as_ptr()) == 0 && libc::setgid(gid) == 0 && libc::setuid(uid) == 0;
            if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        });
    }
    Ok(())
}

/// The other helper: shares the desktop that the user has open at the computer. Nobody there can see or use it meanwhile,
/// and it is locked afterward.
pub fn borrow_session(name: &str, id: &str, path: &Path, more: &[String]) -> Result<()> {
    let user = user(name).context("no such user")?;
    let local = seat::find(user.uid).filter(|l| l.id == id).context("the desktop at the computer was closed")?;
    let log = log_file(path, &user)?;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
    let told = stop.clone();
    let _in = rt.enter();
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    rt.spawn(async move {
        term.recv().await;
        told.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let command = |log: std::fs::File| -> Result<Command> {
        let mut c = Command::new(std::env::current_exe()?);
        c.env_clear().envs(&local.env).current_dir("/").stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        run_as(&mut c, &user)?;
        Ok(c)
    };
    let ended = seat::lend(id, &stop, || Ok(command(log.try_clone()?)?.arg(format!("--borrow={id}")).arg("--inner").arg(path).args(more).spawn()?));
    if local.env.get("XDG_SESSION_TYPE").is_some_and(|t| t == "x11") {
        // The host does this itself, unless something went wrong with it.
        let _ = command(log)?.arg("--show-screen").status();
    }
    ended
}

/// The helper: opens a login session, runs the desktop in it as the user, and closes it afterward. A process of its
/// own, because the system books a session on whoever opens it.
pub fn open_session(name: &str, path: &Path, more: &[String]) -> Result<()> {
    let mut password = String::new();
    std::io::stdin().read_to_string(&mut password)?;
    let user = user(name).context("no such user")?;
    let mut login = Login::new(name, &password).map_err(anyhow::Error::msg)?;
    drop(password);
    // SAFETY: cannot fail in a way that matters.
    unsafe { libc::setsid() };
    // Some desktops go by what the system knows about the session, which has to be told before it begins.
    let mut ask = Command::new("slip-session");
    ask.arg("--type").env("HOME", &user.home).env_remove("XDG_CONFIG_HOME").current_dir("/").stdin(Stdio::null()).stderr(Stdio::null());
    std::os::unix::process::CommandExt::uid(&mut ask, user.uid);
    std::os::unix::process::CommandExt::gid(&mut ask, user.gid);
    let kind = if ask.output().is_ok_and(|o| o.stdout.starts_with(b"x11")) { "x11" } else { "wayland" };
    let env = login.open_session(&[("XDG_SESSION_CLASS", "user"), ("XDG_SESSION_TYPE", kind)]).map_err(anyhow::Error::msg)?;
    let log = log_file(path, &user)?;
    let locale = ["/etc/locale.conf", "/etc/default/locale"].iter().find_map(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let locale = locale.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()));
    let script = format!("exec slip-session --inner '{}' {}", path.display(), more.join(" "));
    let mut c = Command::new(&user.shell);
    c.args(["-l", "-c", &script])
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin")
        .envs(locale.filter(|(k, _)| k == "LANG" || k == "LANGUAGE" || k.starts_with("LC_")))
        .envs(env)
        .envs([("USER", &user.name), ("LOGNAME", &user.name)])
        .env("HOME", &user.home)
        .env("SHELL", &user.shell)
        .current_dir(if user.home.is_dir() { &user.home } else { Path::new("/") })
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    run_as(&mut c, &user)?;
    let mut child = c.spawn().with_context(|| format!("run {}", user.shell.display()))?;
    let pid = child.id() as i32;
    let over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = over.clone();
    // Passes the wish to stop on to the desktop, and waits for it to end.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let guard = std::thread::spawn(move || {
        rt.block_on(async {
            use tokio::signal::unix::{signal, SignalKind};
            let Ok(mut s) = signal(SignalKind::terminate()) else { return };
            loop {
                tokio::select! {
                    // SAFETY: the child is waited for only below, after which `over` is set.
                    _ = s.recv() => if !seen.load(std::sync::atomic::Ordering::SeqCst) { unsafe { libc::kill(pid, libc::SIGTERM); } },
                    () = tokio::time::sleep(Duration::from_millis(300)) => if seen.load(std::sync::atomic::Ordering::SeqCst) { return },
                }
            }
        });
    });
    let status = child.wait()?;
    over.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = guard.join();
    drop(login);
    ensure!(status.success(), "the session ended with {status}");
    Ok(())
}
