//! The printer "Slipstream" on Linux. CUPS turns whatever a program prints into a PDF file and gives it to this program,
//! which runs as root for that. It passes the file on to the host of the user who printed, and that one to the viewer.

use crate::{devices::NotPrinted, service, share::Host};
use anyhow::{bail, ensure, Context, Result};
use slip_proto::MAX_DOCUMENT;
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::Arc,
    time::Duration,
};

const QUEUE: &str = "Slipstream";
const PPD: &str = "/usr/share/slip-host/slipstream.ppd";

/// Whether this system can print and has what is needed for this printer.
pub fn possible() -> bool {
    Path::new(PPD).exists() && Path::new("/run/cups/cups.sock").exists()
}

/// Beside the socket for viewers, in the folder that only root and the user can enter.
pub fn path(host: &Path) -> PathBuf {
    host.with_file_name("print")
}

/// Takes documents of this user. Nobody else can reach the socket.
pub fn listen(path: &Path, host: Arc<Host>) -> Result<()> {
    let listener: UnixListener = service::inner_listener(path)?;
    let rt = tokio::runtime::Handle::current();
    std::thread::Builder::new().name("printer".into()).spawn(move || {
        for s in listener.incoming().flatten() {
            let (host, rt) = (host.clone(), rt.clone());
            // Of its own, so that a slow document does not hold up the next.
            std::thread::spawn(move || {
                if let Err(e) = take(s, &host, &rt) {
                    eprintln!("printer: {e:#}");
                }
            });
        }
    })?;
    Ok(())
}

/// The title's length, the title, and the document up to the end. The answer is one letter and an explanation.
fn take(mut s: UnixStream, host: &Host, rt: &tokio::runtime::Handle) -> Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(60)))?;
    let mut len = [0u8; 2];
    s.read_exact(&mut len)?;
    let mut title = vec![0; u16::from_le_bytes(len).into()];
    s.read_exact(&mut title)?;
    let mut document = vec![];
    (&s).take(MAX_DOCUMENT as u64 + 1).read_to_end(&mut document)?;
    let title = String::from_utf8_lossy(&title);
    let answer = match rt.block_on(crate::devices::print(host.printer(), &title, &document)) {
        Ok(()) => {
            eprintln!("printed at the viewer: {} KB", document.len() / 1024);
            "+".into()
        }
        Err(NotPrinted::NoPrinter) => "0No viewer with a printer is connected.".into(),
        Err(NotPrinted::Failed(e)) => format!("-{e:#}"),
    };
    s.write_all(answer.as_bytes())?;
    Ok(())
}

/// Called by CUPS, by way of a small script. The exit codes are its own.
pub fn job(user: &str, title: &str, document: &Path) -> ExitCode {
    const FAILED: u8 = 1;
    const HOLD: u8 = 3;
    let send = || -> Result<String> {
        let uid = service::uid(user).with_context(|| format!("{user} has no account here"))?;
        let mut from: Box<dyn Read> = if document == Path::new("-") { Box::new(std::io::stdin()) } else { Box::new(std::fs::File::open(document)?) };
        let path = path(&service::folder(uid).join("host"));
        let mut s = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => return Ok("0This user has no Slipstream session.".into()),
            Err(e) => return Err(e).context("cannot reach the user's Slipstream session"),
        };
        ensure!(service::peer(&s) == Some(uid), "someone else answers");
        let mut title = title.to_string();
        while title.len() > 1000 {
            title.pop();
        }
        s.write_all(&(title.len() as u16).to_le_bytes())?;
        s.write_all(title.as_bytes())?;
        std::io::copy(&mut from, &mut s)?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        Ok(answer)
    };
    let answer = send().unwrap_or_else(|e| format!("-{e:#}"));
    match answer.split_at_checked(1) {
        Some(("+", _)) => ExitCode::SUCCESS,
        // It stays in the queue, and can be released once a viewer is there.
        Some(("0", why)) => {
            eprintln!("ERROR: {why}");
            ExitCode::from(HOLD)
        }
        Some((_, why)) => {
            eprintln!("ERROR: {why}");
            ExitCode::from(FAILED)
        }
        None => ExitCode::from(FAILED),
    }
}

/// Adds the printer, or removes it. Quietly does nothing on a system that cannot print.
pub fn set_up(on: bool) {
    let run = |program: &str, args: &[&str]| -> Result<()> {
        let o = Command::new(program).args(args).env("LC_ALL", "C").stdin(Stdio::null()).output()?;
        if !o.status.success() {
            bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(())
    };
    let there = match Command::new("lpstat").args(["-v", QUEUE]).env("LC_ALL", "C").stdin(Stdio::null()).output() {
        Ok(o) => o.status.success() && String::from_utf8_lossy(&o.stdout).contains("slipstream:"),
        Err(_) => return,
    };
    let done = match (on && Path::new(PPD).exists(), there) {
        (true, false) => run("lpadmin", &["-p", QUEUE, "-E", "-v", "slipstream:/", "-P", PPD, "-D", "Printer of the Slipstream viewer", "-o", "printer-is-shared=false", "-o", "printer-error-policy=abort-job"]),
        (false, true) => run("lpadmin", &["-x", QUEUE]),
        _ => Ok(()),
    };
    if let Err(e) = done {
        eprintln!("the printer was not set up: {e:#}");
    }
}
