//! Accounts on Linux, through PAM. The library is loaded when needed, so the host also runs where there is none.

use std::{
    ffi::{c_char, c_int, c_uint, c_void, CStr, CString},
    path::Path,
    ptr::null_mut,
};

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}
#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}
type Ask = extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int;
#[repr(C)]
struct Conversation {
    ask: Ask,
    data: *mut c_void,
}

const SUCCESS: c_int = 0;
const CONV_ERR: c_int = 19;
const ESTABLISH_CRED: c_int = 2;
const DELETE_CRED: c_int = 4;

struct Lib {
    start: unsafe extern "C" fn(*const c_char, *const c_char, *const Conversation, *mut *mut c_void) -> c_int,
    end: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    authenticate: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    account: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    set_cred: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    open_session: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    close_session: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    put_env: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    env_list: unsafe extern "C" fn(*mut c_void) -> *mut *mut c_char,
    get_item: unsafe extern "C" fn(*const c_void, c_int, *mut *const c_void) -> c_int,
    set_item: unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> c_int,
}

fn lib() -> Option<&'static Lib> {
    static LIB: std::sync::OnceLock<Option<Lib>> = std::sync::OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: the names and signatures are those of the PAM library's stable interface.
        unsafe {
            let so = libc::dlopen(c"libpam.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
            if so.is_null() {
                return None;
            }
            macro_rules! f {
                ($n:literal) => {{
                    let p = libc::dlsym(so, $n.as_ptr());
                    if p.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, _>(p)
                }};
            }
            Some(Lib {
                start: f!(c"pam_start"),
                end: f!(c"pam_end"),
                authenticate: f!(c"pam_authenticate"),
                account: f!(c"pam_acct_mgmt"),
                set_cred: f!(c"pam_setcred"),
                open_session: f!(c"pam_open_session"),
                close_session: f!(c"pam_close_session"),
                put_env: f!(c"pam_putenv"),
                env_list: f!(c"pam_getenvlist"),
                get_item: f!(c"pam_get_item"),
                set_item: f!(c"pam_set_item"),
            })
        }
    }).as_ref()
}

/// Which of the system's rules apply: our own if installed, otherwise those of a similar service.
fn service() -> Option<CString> {
    let exists = |n: &&&str| ["/etc/pam.d", "/usr/lib/pam.d", "/usr/etc/pam.d"].iter().any(|d| Path::new(d).join(**n).exists());
    ["slipstream", "remote", "sshd", "login", "system-auth"].iter().find(exists).and_then(|n| CString::new(*n).ok())
}

/// Answers every question with the password: PAM asks for nothing else once it has the name.
extern "C" fn answer(n: c_int, messages: *mut *const Message, out: *mut *mut Response, password: *mut c_void) -> c_int {
    // SAFETY: PAM passes `n` messages and frees the answers, which therefore come from malloc.
    unsafe {
        let Ok(count) = usize::try_from(n) else { return CONV_ERR };
        let answers = libc::calloc(count, size_of::<Response>()).cast::<Response>();
        if answers.is_null() {
            return CONV_ERR;
        }
        for i in 0..count {
            const ECHO_OFF: c_int = 1;
            if (**messages.add(i)).style == ECHO_OFF {
                (*answers.add(i)).text = libc::strdup(password.cast::<c_char>());
            }
        }
        *out = answers;
    }
    SUCCESS
}

/// PAM would wait here after a wrong password, and everyone else with it. `check_with` does that better.
extern "C" fn no_delay(_: c_int, _: c_uint, _: *mut c_void) {}

/// PAM's modules are not all made for several threads.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A login that PAM has accepted. With root's rights a session can be opened for it.
pub struct Login {
    lib: &'static Lib,
    handle: *mut c_void,
    /// PAM keeps pointers to these.
    _keep: (CString, Box<Conversation>),
    session: bool,
    /// The account's name as the system writes it.
    pub user: String,
}

// SAFETY: PAM handles may move between threads as long as one uses them at a time.
unsafe impl Send for Login {}

impl Login {
    pub fn new(user: &str, password: &str) -> Result<Self, String> {
        let lib = lib().ok_or("This host cannot check passwords: PAM is not installed.")?;
        let service = service().ok_or("This host cannot check passwords: PAM is not set up.")?;
        let wrong = || "Wrong user name or password.".to_string();
        let user = CString::new(user).map_err(|_| wrong())?;
        let password = CString::new(password).map_err(|_| wrong())?;
        let conv = Box::new(Conversation { ask: answer, data: password.as_ptr() as *mut c_void });
        let mut handle = null_mut();
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: every pointer lives until `pam_end`, which Drop calls.
        unsafe {
            if (lib.start)(service.as_ptr(), user.as_ptr(), &*conv, &mut handle) != SUCCESS {
                return Err("This host cannot check passwords: PAM does not start.".into());
            }
            let mut me = Self { lib, handle, _keep: (password, conv), session: false, user: String::new() };
            const FAIL_DELAY: c_int = 10;
            (lib.set_item)(handle, FAIL_DELAY, no_delay as extern "C" fn(c_int, c_uint, *mut c_void) as *const c_void);
            if (lib.authenticate)(handle, 0) != SUCCESS {
                return Err(wrong());
            }
            let r = (lib.account)(handle, 0);
            if r != SUCCESS {
                eprintln!("account {user:?} may not log in (PAM code {r})");
                return Err("This account is locked or its password has expired.".into());
            }
            const USER: c_int = 2;
            let mut name = std::ptr::null();
            if (lib.get_item)(handle, USER, &mut name) == SUCCESS && !name.is_null() {
                me.user = CStr::from_ptr(name.cast()).to_string_lossy().into_owned();
            }
            Ok(me)
        }
    }

    /// Opens a session, as a login at the screen would, and returns the environment it comes with. Needs root.
    pub fn open_session(&mut self, env: &[(&str, &str)]) -> Result<Vec<(String, String)>, String> {
        // SAFETY: a valid handle; the environment list is copied and then freed.
        unsafe {
            for (k, v) in env {
                if let Ok(kv) = CString::new(format!("{k}={v}")) {
                    (self.lib.put_env)(self.handle, kv.as_ptr());
                }
            }
            let failed = |what: &str, r: c_int| (r != SUCCESS).then(|| Err(format!("Cannot open a session: {what} (PAM code {r}).")));
            if let Some(e) = failed("credentials", (self.lib.set_cred)(self.handle, ESTABLISH_CRED)) {
                return e;
            }
            if let Some(e) = failed("session", (self.lib.open_session)(self.handle, 0)) {
                return e;
            }
            self.session = true;
            let list = (self.lib.env_list)(self.handle);
            let mut out = vec![];
            for i in 0.. {
                if list.is_null() || (*list.add(i)).is_null() {
                    break;
                }
                let s = CStr::from_ptr(*list.add(i)).to_string_lossy().into_owned();
                libc::free((*list.add(i)).cast());
                out.extend(s.split_once('=').map(|(k, v)| (k.into(), v.into())));
            }
            libc::free(list.cast());
            Ok(out)
        }
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        // SAFETY: ends what `new` and `open_session` started, once.
        unsafe {
            if self.session {
                (self.lib.close_session)(self.handle, 0);
                (self.lib.set_cred)(self.handle, DELETE_CRED);
            }
            (self.lib.end)(self.handle, SUCCESS);
        }
    }
}

pub fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as c_char; 4096];
    let (mut p, mut found) = (std::mem::MaybeUninit::uninit(), null_mut());
    // SAFETY: the buffer is as long as stated, and the result is read only if the call says it is valid.
    unsafe {
        let r = libc::getpwuid_r(uid, p.as_mut_ptr(), buf.as_mut_ptr(), buf.len(), &mut found);
        (r == 0 && !found.is_null()).then(|| CStr::from_ptr((*found).pw_name).to_string_lossy().into_owned())
    }
}

/// The desktop belongs to whoever runs this program, so only that account may use it. Checking one's own password
/// needs no special rights.
pub fn verify(user: &str, password: &str) -> Result<Option<super::Guest>, String> {
    // SAFETY: cannot fail.
    let me = user_name(unsafe { libc::getuid() }).unwrap_or_default();
    let login = Login::new(user, password)?;
    if login.user == me { Ok(None) } else { Err(format!("This desktop belongs to another user, {me}.")) }
}
