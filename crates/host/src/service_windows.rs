//! The system service on Windows. It starts with the computer and keeps a host running on whichever session is at the
//! screen. That host has the system's rights, which lets it show the login screen and admin prompts too.

use anyhow::{ensure, Context, Result};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};
use windows::{
    core::{w, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Security::*,
        Storage::FileSystem::*,
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            RemoteDesktop::WTSGetActiveConsoleSessionId,
            Services::*,
            Threading::*,
        },
    },
};

const NAME: PCWSTR = w!("Slipstream");
/// Set to make the host at the screen end in an orderly way.
const STOP: PCWSTR = w!("Global\\SlipstreamHostStop");

/// Set by the host at the screen to have the service press Ctrl+Alt+Del.
const ATTENTION: PCWSTR = w!("Global\\SlipstreamAttention");

/// Has the service press Ctrl+Alt+Del.
pub fn ask_for_attention() -> windows::core::Result<()> {
    // SAFETY: plain calls on an event that is closed at the end.
    unsafe {
        let e = Handle(OpenEventW(EVENT_MODIFY_STATE, false, ATTENTION)?);
        SetEvent(e.0)
    }
}

/// Presses Ctrl+Alt+Del. Only a service may, and only while a policy allows it.
fn secure_attention() -> Result<()> {
    use windows::Win32::System::{LibraryLoader::*, Registry::*};
    let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\System");
    let name = w!("SoftwareSASGeneration");
    // SAFETY: valid names and buffers of the stated sizes; the function's type is the documented one.
    unsafe {
        let dll = LoadLibraryExW(w!("sas.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).context("this Windows cannot do it")?;
        let send = GetProcAddress(dll, windows::core::s!("SendSAS")).context("this Windows cannot do it")?;
        let send: unsafe extern "system" fn(i32) = std::mem::transmute(send);
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, path, None, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut key).ok().context("only possible with the service")?;
        let (mut was, mut len) = (0u32, 4u32);
        let known = RegQueryValueExW(key, name, None, None, Some((&raw mut was).cast()), Some(&mut len)).is_ok();
        // 1 is for services, 3 for them and other programs.
        let allowed = known && matches!(was, 1 | 3);
        if !allowed {
            RegSetValueExW(key, name, None, REG_DWORD, Some(&1u32.to_le_bytes())).ok()?;
        }
        send(0);
        if !allowed {
            // Windows looks at the policy a moment later.
            std::thread::sleep(Duration::from_millis(200));
            let _ = if known { RegSetValueExW(key, name, None, REG_DWORD, Some(&was.to_le_bytes())) } else { RegDeleteValueW(key, name) };
        }
        let _ = RegCloseKey(key);
    }
    Ok(())
}

/// Where the service keeps its identity and log. Only administrators can look inside.
pub fn data_dir() -> PathBuf {
    Path::new(&std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("Slipstream")
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: an open handle this struct owns.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
// SAFETY: handles of processes and events can be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

struct Control(SC_HANDLE);
impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: as above.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// Waits until the service wants this host to end.
pub async fn told_to_stop() {
    // SAFETY: plain calls on an event that is closed at the end.
    let wait = || unsafe {
        let Ok(e) = OpenEventW(SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE.0), false, STOP) else {
            std::thread::sleep(Duration::from_secs(1));
            return false;
        };
        let e = Handle(e);
        WaitForSingleObject(e.0, 1000) == WAIT_OBJECT_0
    };
    while !tokio::task::spawn_blocking(wait).await.unwrap_or(false) {}
}

/// Turns the installed program into a service, or updates it, and starts it with these options for the host.
pub fn install(options: &[String]) -> Result<()> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    // Anyone may create folders there, so whatever was there before must not keep any rights.
    for args in [&["/setowner", "*S-1-5-32-544", "/T"][..], &["/reset", "/T"], &["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"]] {
        let ok = Command::new("icacls").arg(&dir).args(args).args(["/Q"]).output()?.status.success();
        ensure!(ok, "cannot protect {}: administrator rights are needed", dir.display());
    }
    let exe = std::env::current_exe()?;
    let line = std::iter::once(format!("\"{}\" --service", exe.display())).chain(options.iter().map(|o| format!("\"{o}\"")));
    let line = HSTRING::from(line.collect::<Vec<_>>().join(" "));
    // SAFETY: valid strings and structures of the right kind for each call.
    unsafe {
        let m = Control(OpenSCManagerW(None, None, SC_MANAGER_CREATE_SERVICE).context("administrator rights are needed")?);
        let title = w!("Slipstream host");
        let s = match CreateServiceW(
            m.0, NAME, title, SERVICE_ALL_ACCESS, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, &line,
            None, None, None, None, None,
        ) {
            Ok(s) => Control(s),
            Err(e) if e.code() == ERROR_SERVICE_EXISTS.to_hresult() => {
                let s = Control(OpenServiceW(m.0, NAME, SERVICE_ALL_ACCESS)?);
                ChangeServiceConfigW(
                    s.0, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, &line, None, None, None, None, None, title,
                )?;
                s
            }
            Err(e) => return Err(e).context("cannot create the service"),
        };
        let mut text = HSTRING::from("Lets the Slipstream viewer connect to this computer.").to_vec();
        text.push(0);
        let about = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(text.as_mut_ptr()) };
        ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, Some((&raw const about).cast()))?;
        let mut again = [SC_ACTION { Type: SC_ACTION_RESTART, Delay: 2000 }; 3];
        let failure = SERVICE_FAILURE_ACTIONSW { dwResetPeriod: 3600, cActions: 3, lpsaActions: again.as_mut_ptr(), ..Default::default() };
        ChangeServiceConfig2W(s.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some((&raw const failure).cast()))?;
        stop(&s);
        StartServiceW(s.0, None).context("the service does not start")?;
    }
    Ok(())
}

/// Stops the service and waits for it to be gone.
fn stop(s: &Control) {
    let mut now = SERVICE_STATUS::default();
    // SAFETY: a valid service handle and result.
    unsafe {
        let _ = ControlService(s.0, SERVICE_CONTROL_STOP, &mut now);
        for _ in 0..100 {
            if QueryServiceStatus(s.0, &mut now).is_err() || now.dwCurrentState == SERVICE_STOPPED {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn remove() -> Result<()> {
    // SAFETY: valid strings and handles.
    unsafe {
        let m = Control(OpenSCManagerW(None, None, SC_MANAGER_CONNECT).context("administrator rights are needed")?);
        let s = match OpenServiceW(m.0, NAME, SERVICE_ALL_ACCESS) {
            Ok(s) => Control(s),
            Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => return Ok(()),
            Err(e) => return Err(e).context("administrator rights are needed"),
        };
        stop(&s);
        DeleteService(s.0).context("cannot remove the service")
    }
}

/// Set when the service is to end.
static ENDING: OnceLock<Handle> = OnceLock::new();

/// Runs as the service. Windows starts it this way; anywhere else it fails.
pub fn run() -> Result<()> {
    let mut name = HSTRING::from("Slipstream").to_vec();
    name.push(0);
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) }, Default::default()];
    // SAFETY: the table ends with an empty entry and lives until the call returns, when the service has ended.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.context("only Windows itself can start the service; see --install-service")
}

extern "system" fn on_control(code: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    if matches!(code, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        if let Some(e) = ENDING.get() {
            // SAFETY: the event is never closed.
            let _ = unsafe { SetEvent(e.0) };
        }
    }
    NO_ERROR.0
}

extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    // SAFETY: plain calls with valid arguments.
    unsafe {
        let Ok(ending) = CreateEventW(None, true, false, None) else { return };
        let _ = ENDING.set(Handle(ending));
        let Ok(me) = RegisterServiceCtrlHandlerExW(NAME, Some(on_control), None) else { return };
        let say = |state, accepted| {
            let s = SERVICE_STATUS { dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: state, dwControlsAccepted: accepted, dwWaitHint: 15000, ..Default::default() };
            let _ = SetServiceStatus(me, &s);
        };
        say(SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN);
        watch(ending);
        say(SERVICE_STOPPED, 0);
    }
}

/// Keeps one host running on the session at the screen until the service ends.
fn watch(ending: HANDLE) {
    // SAFETY: plain calls with valid arguments; the event lives until the end of the process.
    let Ok(stop) = (unsafe { CreateEventW(None, true, false, STOP) }) else { return };
    let stop = Handle(stop);
    // SAFETY: as above.
    let Ok(attention) = (unsafe { CreateEventW(None, false, false, ATTENTION) }) else { return };
    let attention = Handle(attention);
    let mut pause = 500;
    loop {
        // SAFETY: cannot fail.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        // SAFETY: valid events.
        let over = |ms| unsafe { WaitForSingleObject(ending, ms) } == WAIT_OBJECT_0;
        // No session is at the screen for a moment while users change.
        if session == u32::MAX {
            if over(300) {
                return;
            }
            continue;
        }
        let begun = std::time::Instant::now();
        // SAFETY: a valid event.
        let _ = unsafe { ResetEvent(stop.0) };
        let host = match start_on(session) {
            Ok(h) => h,
            Err(e) => {
                note(&format!("cannot start the host in session {session}: {e:#}"));
                if over(2000) {
                    return;
                }
                continue;
            }
        };
        let mut done = false;
        // SAFETY: valid handles throughout.
        unsafe {
            loop {
                match WaitForMultipleObjects(&[host.0, ending, attention.0], false, 500) {
                    WAIT_OBJECT_0 => break,
                    e if e.0 == WAIT_OBJECT_0.0 + 1 => done = true,
                    e if e.0 == WAIT_OBJECT_0.0 + 2 => {
                        if let Err(e) = secure_attention() {
                            note(&format!("Ctrl+Alt+Del: {e:#}"));
                        }
                        continue;
                    }
                    _ if WTSGetActiveConsoleSessionId() == session => continue,
                    _ => {}
                }
                let _ = SetEvent(stop.0);
                if WaitForSingleObject(host.0, 6000) != WAIT_OBJECT_0 {
                    let _ = TerminateProcess(host.0, 1);
                }
                break;
            }
        }
        if done {
            return;
        }
        // One that keeps failing gets more and more time.
        pause = if begun.elapsed() > Duration::from_secs(30) { 500 } else { (pause * 2).min(15000) };
        if over(pause) {
            return;
        }
    }
}

fn log_path() -> PathBuf {
    data_dir().join("host.log")
}

fn note(text: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::File::options().append(true).create(true).open(log_path()) {
        let _ = writeln!(f, "service: {text}");
    }
}

/// Starts the host with the system's rights, but at the screen instead of where services live.
fn start_on(session: u32) -> Result<Handle> {
    if std::fs::metadata(log_path()).is_ok_and(|m| m.len() > 4 << 20) {
        let _ = std::fs::rename(log_path(), data_dir().join("host.old.log"));
    }
    let exe = std::env::current_exe()?;
    // Everything after --service was meant for the host.
    let options: Vec<String> = std::env::args().skip_while(|a| a != "--service").skip(1).map(|a| format!("\"{a}\"")).collect();
    let line = format!("\"{}\" --at-screen --config-dir \"{}\" {}", exe.display(), data_dir().display(), options.join(" "));
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    // SAFETY: valid structures and strings. Handles are closed by their owners; the log is meant to be inherited.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut token)?;
        let own = Handle(token);
        let mut token = HANDLE::default();
        DuplicateTokenEx(own.0, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut token)?;
        let token = Handle(token);
        SetTokenInformation(token.0, TokenSessionId, (&raw const session).cast(), 4)?;
        let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, bInheritHandle: true.into(), ..Default::default() };
        let log = Handle(CreateFileW(
            &HSTRING::from(log_path().as_os_str()), FILE_APPEND_DATA.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            Some(&inherit), OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, None,
        )?);
        let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
        let start = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdOutput: log.0,
            hStdError: log.0,
            ..Default::default()
        };
        let mut env = std::ptr::null_mut();
        let _ = CreateEnvironmentBlock(&mut env, Some(token.0), false);
        let mut p = PROCESS_INFORMATION::default();
        let r = CreateProcessAsUserW(
            Some(token.0), None, Some(PWSTR(line.as_mut_ptr())), None, None, true,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | ABOVE_NORMAL_PRIORITY_CLASS, Some(env), None, &start, &mut p,
        );
        if !env.is_null() {
            let _ = DestroyEnvironmentBlock(env);
        }
        r.context("Windows refused")?;
        let _ = CloseHandle(p.hThread);
        Ok(Handle(p.hProcess))
    }
}
