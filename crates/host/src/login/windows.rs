//! Accounts on Windows: local, domain and Microsoft accounts, whichever the computer accepts.

use super::Guest;
use windows::{
    core::{HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::*,
        System::RemoteDesktop::*,
    },
};

struct Token(HANDLE);
impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: a token this struct owns.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Token {
    fn read(&self, class: TOKEN_INFORMATION_CLASS) -> Vec<u64> {
        let mut len = 0;
        // SAFETY: the first call only asks for the size. The buffer is aligned for any structure in it.
        unsafe {
            let _ = GetTokenInformation(self.0, class, None, 0, &mut len);
            let mut buf = vec![0u64; len as usize / 8 + 1];
            match GetTokenInformation(self.0, class, Some(buf.as_mut_ptr().cast()), len, &mut len) {
                Ok(()) => buf,
                Err(_) => vec![],
            }
        }
    }

    /// Whether the account belongs to a group, even if the token does not use that membership at the moment.
    fn in_group(&self, group: WELL_KNOWN_SID_TYPE) -> bool {
        let (mut sid, mut len) = ([0u64; 9], 72);
        let buf = self.read(TokenGroups);
        // SAFETY: the identifier's buffer has the largest size there is, and Windows filled in the list of groups.
        unsafe {
            let sid = PSID(sid.as_mut_ptr().cast());
            if buf.is_empty() || CreateWellKnownSid(group, None, Some(sid), &mut len).is_err() {
                return false;
            }
            let groups = &*buf.as_ptr().cast::<TOKEN_GROUPS>();
            std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize).iter().any(|g| EqualSid(g.Sid, sid).is_ok())
        }
    }

    /// The account's name and the domain or computer it belongs to.
    fn name(&self) -> Option<(String, String)> {
        let buf = self.read(TokenUser);
        if buf.is_empty() {
            return None;
        }
        let (mut name, mut domain, mut n, mut d, mut kind) = ([0u16; 256], [0u16; 256], 256, 256, SID_NAME_USE::default());
        // SAFETY: Windows filled in the user, and the buffers are as long as stated.
        unsafe {
            let sid = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            LookupAccountSidW(None, sid, Some(PWSTR(name.as_mut_ptr())), &mut n, Some(PWSTR(domain.as_mut_ptr())), &mut d, &mut kind).ok()?;
        }
        Some((String::from_utf16_lossy(&name[..n as usize]), String::from_utf16_lossy(&domain[..d as usize])))
    }
}

/// Who is logged in at the screen, if anyone.
fn at_screen() -> Option<Guest> {
    let read = |what| {
        let (mut p, mut n) = (PWSTR::null(), 0);
        // SAFETY: Windows allocates the text, which is copied and freed.
        unsafe {
            WTSQuerySessionInformationW(None, WTSGetActiveConsoleSessionId(), what, &mut p, &mut n).ok()?;
            let s = p.to_string().ok();
            WTSFreeMemory(p.0.cast());
            s
        }
    };
    Some((read(WTSUserName)?, read(WTSDomainName)?)).filter(|(u, _)| !u.is_empty())
}

/// Whether someone who is not an administrator may go on watching: not once another user is at the screen.
pub fn may_stay(who: &Guest) -> bool {
    at_screen().is_none_or(|u| same(&u, who))
}

fn same(a: &Guest, b: &Guest) -> bool {
    a.0.eq_ignore_ascii_case(&b.0) && a.1.eq_ignore_ascii_case(&b.1)
}

pub fn verify(user: &str, password: &str) -> Result<Option<Guest>, String> {
    let wrong = "Wrong user name or password.";
    // DOMAIN\user, or user@domain, or just a local user.
    let (domain, name) = user.split_once('\\').map_or((None, user), |(d, u)| (Some(d), u));
    let domain = domain.map(HSTRING::from).or_else(|| (!name.contains('@')).then(|| ".".into()));
    let mut token = HANDLE::default();
    let log_on = |name: &str, domain: Option<&HSTRING>, token: &mut HANDLE| {
        let domain = domain.map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr()));
        // SAFETY: valid strings that end with a zero.
        unsafe { LogonUserW(&HSTRING::from(name), domain, &HSTRING::from(password), LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, token) }
    };
    // Accounts of Microsoft's own look like mail addresses too, but want to be told apart.
    let r = log_on(name, domain.as_ref(), &mut token)
        .or_else(|e| if name.contains('@') { log_on(name, Some(&"MicrosoftAccount".into()), &mut token) } else { Err(e) });
    if let Err(e) = r {
        const RESTRICTED: u32 = 1327;
        const EXPIRED: [u32; 4] = [1330, 1331, 1907, 1909];
        let code = e.code().0 as u32 & 0xffff;
        return Err(match code {
            RESTRICTED => "Windows does not allow this account to log in over the network. It may need a password.".into(),
            c if EXPIRED.contains(&c) => "This account is locked or its password has expired.".into(),
            _ => wrong.into(),
        });
    }
    let token = Token(token);
    let me = token.name().ok_or(wrong)?;
    if token.in_group(WinBuiltinAdministratorsSid) {
        return Ok(None);
    }
    // With nobody at the screen, they still have to log in to Windows itself.
    if may_stay(&me) { Ok(Some(me)) } else { Err(super::TAKEN.into()) }
}
