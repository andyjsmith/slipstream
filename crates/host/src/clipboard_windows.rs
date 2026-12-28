//! The clipboard on Windows. The host that the service runs has the system's rights, and Windows keeps copied files from
//! such programs. So a small process with the user's rights reads and writes the clipboard for it.

use crate::transfers::user;
use anyhow::{bail, ensure, Context, Result};
use slip_clipboard::{Changed, Copied, Incoming, Look, MAX_IMAGE};
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    os::windows::{ffi::{OsStrExt, OsStringExt}, io::FromRawHandle},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use windows::{
    core::{Owned, PWSTR},
    Win32::{
        Foundation::{CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT},
        Security::SECURITY_ATTRIBUTES,
        System::{Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock}, Pipes::CreatePipe, Threading::*},
    },
};

/// Between the two: what it is, how long, and that.
fn write(to: &mut impl Write, c: &Copied) -> std::io::Result<()> {
    let (kind, data) = match c {
        Copied::Text(t) => (0u8, t.clone().into_bytes()),
        Copied::Image(i) => (1, i.to_vec()),
        Copied::Files(all) => (2, all.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).flat_map(u16::to_le_bytes).collect()),
    };
    to.write_all(&[kind])?;
    to.write_all(&(data.len() as u32).to_le_bytes())?;
    to.write_all(&data)?;
    to.flush()
}

fn read(from: &mut impl Read) -> Result<Copied> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    ensure!(len <= MAX_IMAGE, "too much for the clipboard");
    let mut data = vec![0; len];
    from.read_exact(&mut data)?;
    Ok(match head[0] {
        0 => Copied::Text(String::from_utf8(data)?),
        1 => Copied::Image(data.into()),
        2 => {
            let names: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            Copied::Files(names.split(|c| *c == 0).filter(|n| !n.is_empty()).map(|n| PathBuf::from(OsString::from_wide(n))).collect())
        }
        k => bail!("unknown kind {k}"),
    })
}

/// The process with the user's rights. It ends along with the host.
pub fn helper() -> Result<()> {
    let (to_clipboard, incoming) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut from = std::io::stdin();
        while let Ok(c) = read(&mut from) {
            let _ = to_clipboard.send(c);
        }
        std::process::exit(0);
    });
    let changed = |c| if write(&mut std::io::stdout(), &c).is_err() {
        std::process::exit(0);
    };
    slip_clipboard::run(incoming, Arc::new(changed), Look::always())
}

pub fn share(mut incoming: Incoming, changed: Changed) -> Result<()> {
    if matches!(user::token(), Ok(None)) {
        return slip_clipboard::run(incoming, changed, Look::always());
    }
    let mut told = false;
    loop {
        // Users come and go.
        let started = user::token().and_then(|t| start(*t.context("nobody is logged in")?));
        let (mut to, mut from) = match started {
            Ok(pipes) => pipes,
            Err(e) => {
                if user::token().is_ok() && !std::mem::replace(&mut told, true) {
                    eprintln!("the clipboard is not shared: {e:#}");
                }
                if incoming.is_closed() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        let tell = changed.clone();
        let reading = std::thread::spawn(move || while let Ok(c) = read(&mut from) {
            tell(c);
        });
        while !reading.is_finished() {
            match incoming.try_recv() {
                Ok(c) => drop(write(&mut to, &c)),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return Ok(()),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Starts the helper at the user's screen. Returns ways to and from it.
fn start(user: HANDLE) -> Result<(File, File)> {
    let mut line: Vec<u16> = format!("\"{}\" --clipboard-helper", std::env::current_exe()?.display()).encode_utf16().chain([0]).collect();
    let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
    let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, bInheritHandle: true.into(), ..Default::default() };
    // SAFETY: valid structures and strings that live until the calls return. All handles have one owner that closes them.
    unsafe {
        let pipe = |ours_reads: bool| -> Result<(File, Owned<HANDLE>)> {
            let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
            CreatePipe(&mut r, &mut w, Some(&inherit), 0)?;
            let (ours, theirs) = if ours_reads { (r, w) } else { (w, r) };
            let theirs = Owned::new(theirs);
            let ours = File::from_raw_handle(ours.0);
            SetHandleInformation(HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&ours)), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;
            Ok((ours, theirs))
        };
        let ((to, input), (from, output)) = (pipe(false)?, pipe(true)?);
        // It gets these and nothing else of what this process has open.
        let handles = [*input, *output];
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut room = vec![0u64; size.div_ceil(8)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
        UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, Some(handles.as_ptr().cast()), size_of_val(&handles), None, None)?;
        let info = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: *input,
                hStdOutput: *output,
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let mut env = std::ptr::null_mut();
        let _ = CreateEnvironmentBlock(&mut env, Some(user), false);
        let mut p = PROCESS_INFORMATION::default();
        let r = CreateProcessAsUserW(
            Some(user), None, Some(PWSTR(line.as_mut_ptr())), None, None, true,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT, Some(env), None, &info.StartupInfo, &mut p,
        );
        DeleteProcThreadAttributeList(list);
        if !env.is_null() {
            let _ = DestroyEnvironmentBlock(env);
        }
        r.context("its helper does not start")?;
        let _ = CloseHandle(p.hThread);
        let _ = CloseHandle(p.hProcess);
        Ok((to, from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_gets_through_the_pipe() {
        for c in [Copied::Text("hé\n".into()), Copied::Image(vec![1, 2, 3].into()), Copied::Files(vec!["C:\\a b".into(), "C:\\ü".into()])] {
            let mut b = vec![];
            write(&mut b, &c).unwrap();
            assert!(read(&mut &b[..]).unwrap() == c);
        }
        assert!(read(&mut &[0, 255, 255, 255, 255][..]).is_err());
    }
}
