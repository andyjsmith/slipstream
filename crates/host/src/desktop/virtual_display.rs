//! Screens without hardware, from Slipstream's own display driver (see `driver/`). They take any size at any moment,
//! and Windows draws them several times faster than the emulated graphics cards of most virtual machines.

use super::ScreenMode;
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    core::{w, GUID, HSTRING, PCWSTR},
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Display::*},
        Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND, LUID, POINTL},
        Graphics::Gdi::DISPLAYCONFIG_PATH_ACTIVE,
        Security::Cryptography::*,
        Storage::FileSystem::*,
        System::IO::DeviceIoControl,
    },
};

const HARDWARE_ID: &str = "Root\\SlipDisplay";
/// These, and [`State`], must match the driver.
const INTERFACE: GUID = GUID::from_u128(0x8e1c5b7c_0c1b_4b36_9c55_7f0d5b1e8a41);
const IOCTL_SET_SCREEN: u32 = 0x22 << 16 | 2 << 14 | 0x800 << 2;
const IOCTL_STATE: u32 = 0x22 << 16 | 2 << 14 | 0x801 << 2;
pub const MAX_SCREENS: usize = 4;

/// How the driver gets along with the pictures of a screen.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct State {
    chains: u32,
    frames: u32,
    refused: u32,
    step: u32,
    error: u32,
    gpu: [u32; 2],
}

impl State {
    /// What happened since `old`, for the log. A few new chains come with every change of the size; many, once a second,
    /// mean that Windows and the driver keep starting over, and the screen gets few pictures.
    fn news(&self, old: &State, all: bool) -> Option<String> {
        let [chains, frames, refused] = [(self.chains, old.chains), (self.frames, old.frames), (self.refused, old.refused)].map(|(new, old)| new.wrapping_sub(old));
        // Windows often refuses once or twice after a change of the size, and then agrees.
        let trouble = chains > 4 || refused > 10;
        if !trouble && !(all && frames + chains > 0) {
            return None;
        }
        let doing = ["", "opening the graphics card", "asking for its interface", "connecting it", "taking a picture", "returning a picture"];
        let why = match doing.get(self.step as usize) {
            Some(&"") => String::new(),
            what => format!(", {} failed with {:#010x}", what.unwrap_or(&"something"), self.error),
        };
        Some(format!("{frames} pictures taken, started over {chains} times, refused {refused} times{why}, graphics card {:x}:{:x}", self.gpu[1], self.gpu[0]))
    }
}

/// Writes to the log how the screens do, to be called once a second: always, or only when something is wrong.
pub fn watch(all: bool) {
    static LAST: std::sync::Mutex<([State; MAX_SCREENS], u32)> = std::sync::Mutex::new(([State { chains: 0, frames: 0, refused: 0, step: 0, error: 0, gpu: [0; 2] }; MAX_SCREENS], 0));
    // Without the driver, or with one of before, there is nothing to say.
    let Ok(now) = Driver::open().and_then(|d| d.states()) else { return };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    for (i, (new, old)) in now.iter().zip(last.0).enumerate() {
        let Some(news) = new.news(&old, all) else { continue };
        // Enough to find the cause, without filling the disk.
        if all || last.1 < 50 {
            last.1 += 1;
            eprintln!("virtual screen {i}: {news}");
        }
    }
    last.0 = now;
}

pub fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

/// The way to the running driver.
struct Driver(HANDLE);

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: opened by `Driver::open` and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The path of the driver's control device, if it is installed and running.
fn interface() -> Option<Vec<u16>> {
    // SAFETY: the buffer is as long as stated, and holds a list that ends with an empty string.
    unsafe {
        let (mut len, flags) = (0, CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
        if CM_Get_Device_Interface_List_SizeW(&mut len, &INTERFACE, PCWSTR::null(), flags) != CR_SUCCESS || len < 2 {
            return None;
        }
        let mut list = vec![0u16; len as usize];
        (CM_Get_Device_Interface_ListW(&INTERFACE, PCWSTR::null(), &mut list, flags) == CR_SUCCESS && list[0] != 0).then_some(list)
    }
}

pub fn installed() -> bool {
    interface().is_some()
}

impl Driver {
    fn open() -> Result<Self> {
        let path = interface().context("the virtual display is not running")?;
        // SAFETY: the path ends with a zero.
        let h = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None,
                OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None,
            )
        };
        Ok(Self(h.context("cannot control the virtual display: administrator rights are needed")?))
    }

    fn states(&self) -> Result<[State; MAX_SCREENS]> {
        let (mut all, mut n) = ([State::default(); MAX_SCREENS], 0);
        let size = size_of_val(&all) as u32;
        // SAFETY: the buffer is as long as stated, and any bytes are valid numbers.
        unsafe { DeviceIoControl(self.0, IOCTL_STATE, None, 0, Some(all.as_mut_ptr().cast()), size, Some(&mut n), None) }?;
        ensure!(n == size, "the virtual display is of another version");
        Ok(all)
    }

    /// Adds or changes a screen, or takes it away if there is no size.
    fn set(&self, index: usize, size: Option<(u32, u32)>, hz: u32) -> Result<()> {
        let (w, h) = size.unwrap_or_default();
        let (request, mut n) = ([index as u32, w, h, hz], 0);
        // SAFETY: the buffer is as long as stated.
        unsafe { DeviceIoControl(self.0, IOCTL_SET_SCREEN, Some(request.as_ptr().cast()), 16, None, 0, Some(&mut n), None) }
            .with_context(|| format!("the virtual display refused {w}x{h}"))
    }
}

/// The nodes of installed virtual display devices.
fn nodes() -> Result<Vec<u32>> {
    let mut found = vec![];
    // SAFETY: every buffer is passed with its size, and names end with a zero.
    unsafe {
        let (filter, flags) = (w!("ROOT\\DISPLAY"), CM_GETIDLIST_FILTER_ENUMERATOR);
        let mut len = 0;
        ensure!(CM_Get_Device_ID_List_SizeW(&mut len, filter, flags) == CR_SUCCESS, "cannot list devices");
        let mut ids = vec![0u16; len as usize + 1];
        ensure!(CM_Get_Device_ID_ListW(filter, &mut ids, flags) == CR_SUCCESS, "cannot list devices");
        for id in ids.split(|c| *c == 0).filter(|i| !i.is_empty()) {
            let id = HSTRING::from_wide(id);
            let (mut node, mut buf, mut size) = (0, [0u16; 256], 512);
            if CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS
                && CM_Get_DevNode_Registry_PropertyW(node, CM_DRP_HARDWAREID, None, Some(buf.as_mut_ptr().cast()), &mut size, 0) == CR_SUCCESS
                && text(&buf).eq_ignore_ascii_case(HARDWARE_ID)
            {
                found.push(node);
            }
        }
    }
    Ok(found)
}

/// Makes Windows trust the driver's certificate, which was made for this one build and cannot sign anything else.
fn trust(cert: &[u8]) -> Result<()> {
    for store in [w!("Root"), w!("TrustedPublisher")] {
        // SAFETY: the store is closed after use, and the certificate is passed with its length.
        unsafe {
            let flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE_ID << CERT_SYSTEM_STORE_LOCATION_SHIFT);
            let s = CertOpenStore(CERT_STORE_PROV_SYSTEM_W, CERT_QUERY_ENCODING_TYPE(0), None, flags, Some(store.as_ptr().cast()))
                .context("administrator rights are needed")?;
            let r = CertAddEncodedCertificateToStore(Some(s), X509_ASN_ENCODING, cert, CERT_STORE_ADD_REPLACE_EXISTING, None);
            let _ = CertCloseStore(Some(s), 0);
            r.context("cannot store the driver's certificate")?;
        }
    }
    Ok(())
}

/// Takes back the trust in the certificates of all builds but `keep`.
fn distrust(keep: Option<&[u8]>) {
    for store in [w!("ROOT"), w!("TrustedPublisher")] {
        // SAFETY: every certificate that is found is freed by the next search or by being deleted, and the store is closed.
        unsafe {
            let flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE_ID << CERT_SYSTEM_STORE_LOCATION_SHIFT);
            let Ok(s) = CertOpenStore(CERT_STORE_PROV_SYSTEM_W, CERT_QUERY_ENCODING_TYPE(0), None, flags, Some(store.as_ptr().cast()))
            else { continue };
            let mut last: Option<*const CERT_CONTEXT> = None;
            loop {
                let name = w!("Slipstream virtual display");
                let found = CertFindCertificateInStore(s, X509_ASN_ENCODING, 0, CERT_FIND_SUBJECT_STR_W, Some(name.as_ptr().cast()), last);
                if found.is_null() {
                    break;
                }
                last = Some(found);
                let der = std::slice::from_raw_parts((*found).pbCertEncoded, (*found).cbCertEncoded as usize);
                let mut subject = [0u16; 128];
                CertGetNameStringW(found, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut subject));
                if keep != Some(der) && text(&subject) == "Slipstream virtual display" {
                    // Deleting frees one reference, and the search needs one to go on.
                    let _ = CertDeleteCertificateFromStore(CertDuplicateCertificateContext(Some(found)));
                }
            }
            let _ = CertCloseStore(Some(s), 0);
        }
    }
}

/// Installs the driver found in `dir` and creates the device.
pub fn install(dir: &Path) -> Result<()> {
    let inf = std::path::absolute(dir.join("slipdisplay.inf"))?;
    ensure!(inf.exists(), "{} is missing", inf.display());
    let cert = std::fs::read(dir.join("slipdisplay.cer")).ok();
    if let Some(cert) = &cert {
        trust(cert)?;
    }
    // SAFETY: valid strings and buffers with their sizes; the device list is freed at the end.
    unsafe {
        let mut created = None;
        if nodes()?.is_empty() {
            let list = SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_DISPLAY), None)?;
            let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            SetupDiCreateDeviceInfoW(list, w!("Display"), &GUID_DEVCLASS_DISPLAY, w!("Slipstream display"), None, DICD_GENERATE_ID, Some(&mut d))?;
            let id: Vec<u8> = HARDWARE_ID.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
            SetupDiSetDeviceRegistryPropertyW(list, &mut d, SPDRP_HARDWAREID, Some(&id))?;
            SetupDiCallClassInstaller(DIF_REGISTERDEVICE, list, Some(&d))?;
            created = Some((list, d));
        }
        let id = HSTRING::from(HARDWARE_ID);
        // Without a place for the answer, Windows would ask about a restart in a window, which nobody sees in a service.
        let mut restart = windows::core::BOOL(0);
        let r = UpdateDriverForPlugAndPlayDevicesW(None::<HWND>, &id, &HSTRING::from(inf.as_os_str()), INSTALLFLAG_FORCE, Some(&mut restart));
        if let Some((list, d)) = created {
            if r.is_err() {
                let _ = SetupDiCallClassInstaller(DIF_REMOVE, list, Some(&d));
            }
            let _ = SetupDiDestroyDeviceInfoList(list);
        }
        r.context("Windows did not install the driver")?;
        distrust(cert.as_deref());
        if restart.as_bool() {
            println!("the driver is installed; Windows wants a restart to finish");
        }
        Ok(())
    }
}

/// Removes the device, the driver and the trust in its certificate.
pub fn remove() -> Result<()> {
    for node in nodes()? {
        // SAFETY: a valid device node.
        let r = unsafe { CM_Uninstall_DevNode(node, 0) };
        ensure!(r == CR_SUCCESS, "cannot remove the virtual display (code {}): administrator rights are needed", r.0);
    }
    // The installer puts it next to the program. Without it, the files stay in Windows' store and do nothing.
    let inf = std::env::current_exe()?.with_file_name("display").join("slipdisplay.inf");
    if inf.exists() {
        let mut restart = windows::core::BOOL(0);
        // SAFETY: the path ends with a zero.
        let r = unsafe { DiUninstallDriverW(None, &HSTRING::from(inf.as_os_str()), DIUNINSTALLDRIVER_FLAGS(0), Some(&mut restart)) };
        if let Err(e) = r {
            eprintln!("the driver's files stay in Windows' store: {e}");
        }
    }
    distrust(None);
    Ok(())
}

/// Takes all virtual screens away.
pub fn off() {
    if let Ok(d) = Driver::open() {
        for i in 0..MAX_SCREENS {
            let _ = d.set(i, None, 0);
        }
    }
}

/// The screens in use and how they are arranged.
pub struct Layout(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>);

impl Layout {
    fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Self> {
        for _ in 0..5 {
            let (mut p, mut m) = (0, 0);
            // SAFETY: the arrays are as long as stated.
            unsafe {
                ensure!(GetDisplayConfigBufferSizes(flags, &mut p, &mut m).is_ok(), "cannot read the screen layout");
                let (mut paths, mut modes) = (vec![Default::default(); p as usize], vec![Default::default(); m as usize]);
                if QueryDisplayConfig(flags, &mut p, paths.as_mut_ptr(), &mut m, modes.as_mut_ptr(), None).is_ok() {
                    paths.truncate(p as usize);
                    modes.truncate(m as usize);
                    return Ok(Self(paths, modes));
                }
            }
            // It changed in between.
        }
        bail!("cannot read the screen layout")
    }

    pub fn current() -> Result<Self> {
        Self::query(QDC_ONLY_ACTIVE_PATHS)
    }

    /// Applies the layout. Windows returns to a saved one whenever the same screens are connected.
    pub fn apply(&self, save: bool) -> Result<()> {
        let mut flags = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
        if save {
            flags |= SDC_SAVE_TO_DATABASE;
        }
        // SAFETY: both arrays belong together.
        let r = unsafe { SetDisplayConfig(Some(&self.0), (!self.1.is_empty()).then_some(&self.1[..]), flags) };
        ensure!(r == 0, "Windows refused the screen layout (code {r})");
        Ok(())
    }

    /// Whether the same screens are in use now, at the same places, sizes and rates.
    pub fn is_shown(&self) -> bool {
        let screens = |l: &Self| {
            let mut all: Vec<_> = l.0.iter().map(|p| {
                let (r, a) = (p.targetInfo.refreshRate, l.area(p));
                let rate = (f64::from(r.Numerator) / f64::from(r.Denominator.max(1))).round() as u32;
                (p.targetInfo.adapterId.LowPart, p.targetInfo.id, rate, a.map(|a| (a.position.x, a.position.y, a.width, a.height)))
            }).collect();
            all.sort_unstable();
            all
        };
        Self::current().is_ok_and(|now| screens(&now) == screens(self))
    }

    /// Position and size of an active path's part of the desktop.
    fn area(&self, p: &DISPLAYCONFIG_PATH_INFO) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
        // SAFETY: an active path's index leads to a source mode, which the type confirms.
        unsafe {
            let m = self.1.get(p.sourceInfo.Anonymous.modeInfoIdx as usize)?;
            (m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE).then_some(m.Anonymous.sourceMode)
        }
    }

    /// The screens that are not ours, the main one first.
    pub fn screens(&self) -> Vec<ScreenMode> {
        let mut all: Vec<_> = self.0.iter().filter(|p| index(p).is_none()).filter_map(|p| {
            let a = self.area(p)?;
            Some(ScreenMode { x: a.position.x, y: a.position.y, width: a.width, height: a.height, scale: scale(p).unwrap_or(0) })
        }).collect();
        all.sort_by_key(|s| ((s.x, s.y) != (0, 0), s.x, s.y));
        // Two monitors with the same picture are one screen.
        all.dedup_by_key(|s| (s.x, s.y));
        all
    }

    /// Whether no screen is in use, as in a machine without any.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether one of our screens is in use.
    pub fn has_ours(&self) -> bool {
        self.0.iter().any(|p| index(p).is_some())
    }

    /// Whether these are exactly our screens, as wanted.
    fn is(&self, want: &[ScreenMode], hz: u32) -> bool {
        self.0.len() == want.len()
            && self.0.iter().all(|p| {
                let r = p.targetInfo.refreshRate;
                let rate = (f64::from(r.Numerator) / f64::from(r.Denominator.max(1))).round() as u32;
                index(p).and_then(|i| want.get(i)).zip(self.area(p)).is_some_and(|(w, a)| {
                    (a.width, a.height, a.position.x, a.position.y) == (w.width, w.height, w.x, w.y) && rate == hz
                })
            })
    }
}

/// Whether a monitor is connected to a real graphics card, used or not.
pub fn real_monitors() -> bool {
    let connected = |p: &&DISPLAYCONFIG_PATH_INFO| p.targetInfo.targetAvailable.as_bool();
    Layout::query(QDC_ALL_PATHS).is_ok_and(|all| all.0.iter().filter(connected).any(|p| {
        let a: Option<DISPLAYCONFIG_ADAPTER_NAME> = info(DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME.0, p.targetInfo.adapterId, p.targetInfo.id);
        a.is_some_and(|a| is_real(&text(&a.adapterDevicePath)))
    }))
}

/// Whether this is the path of a graphics card, rather than one that a virtual machine or a program made up.
fn is_real(adapter: &str) -> bool {
    // Red Hat (two), Bochs, VMware, VirtualBox, and Microsoft
    let virtual_makers = ["1AF4", "1B36", "1234", "15AD", "80EE", "1414"];
    let maker = adapter.to_uppercase().split_once("PCI#VEN_").and_then(|(_, m)| m.get(..4).map(String::from));
    maker.is_some_and(|m| !virtual_makers.contains(&&m[..]))
}

/// Asks Windows for one of its display structures.
fn info<T: Default>(kind: i32, adapter: LUID, id: u32) -> Option<T> {
    let mut t = T::default();
    // SAFETY: every structure used here starts with this header, which states the size.
    unsafe {
        let h = (&raw mut t).cast::<DISPLAYCONFIG_DEVICE_INFO_HEADER>();
        *h = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind), size: size_of::<T>() as u32, adapterId: adapter, id };
        (DisplayConfigGetDeviceInfo(h) == 0).then_some(t)
    }
}

/// Which of our screens a path leads to, if any. The driver puts the number into the product code.
fn index(p: &DISPLAYCONFIG_PATH_INFO) -> Option<usize> {
    let t: DISPLAYCONFIG_TARGET_DEVICE_NAME = info(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME.0, p.targetInfo.adapterId, p.targetInfo.id)?;
    let i = usize::from(t.edidProductCodeId).checked_sub(0x5100)?;
    (i < MAX_SCREENS && text(&t.monitorFriendlyDeviceName) == "Slipstream").then_some(i)
}

/// Shows the desktop on our screens only, straight in the wanted sizes. False while a screen has not appeared.
fn show(want: &[ScreenMode], hz: u32) -> Result<bool> {
    let all = Layout::query(QDC_ALL_PATHS)?;
    let (mut paths, mut modes) = (vec![], vec![]);
    for (i, w) in want.iter().enumerate() {
        let fits = |p: &&DISPLAYCONFIG_PATH_INFO| {
            p.targetInfo.targetAvailable.as_bool() && p.sourceInfo.id == i as u32 && index(p) == Some(i)
        };
        let Some(mut p) = all.0.iter().find(fits).copied() else { return Ok(false) };
        let rate = |per: u32| DISPLAYCONFIG_RATIONAL { Numerator: hz * per, Denominator: 1 };
        let size = DISPLAYCONFIG_2DREGION { cx: w.width, cy: w.height };
        p.flags = DISPLAYCONFIG_PATH_ACTIVE;
        p.sourceInfo.Anonymous.modeInfoIdx = modes.len() as u32;
        p.targetInfo.Anonymous.modeInfoIdx = modes.len() as u32 + 1;
        p.targetInfo.refreshRate = rate(1);
        p.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
        p.targetInfo.scaling = DISPLAYCONFIG_SCALING_IDENTITY;
        p.targetInfo.rotation = DISPLAYCONFIG_ROTATION_IDENTITY;
        modes.push(DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id: p.sourceInfo.id,
            adapterId: p.sourceInfo.adapterId,
            Anonymous: DISPLAYCONFIG_MODE_INFO_0 {
                sourceMode: DISPLAYCONFIG_SOURCE_MODE {
                    width: w.width,
                    height: w.height,
                    pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
                    position: POINTL { x: w.x, y: w.y },
                },
            },
        });
        // The exact signal, because Windows does not list the driver's newest size until the next time.
        let signal = DISPLAYCONFIG_VIDEO_SIGNAL_INFO {
            pixelRate: u64::from(hz) * u64::from(w.width) * u64::from(w.height),
            hSyncFreq: rate(w.height),
            vSyncFreq: rate(1),
            activeSize: size,
            totalSize: size,
            Anonymous: DISPLAYCONFIG_VIDEO_SIGNAL_INFO_0 { videoStandard: 255 | 1 << 16 },
            scanLineOrdering: DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE,
        };
        modes.push(DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
            id: p.targetInfo.id,
            adapterId: p.targetInfo.adapterId,
            Anonymous: DISPLAYCONFIG_MODE_INFO_0 { targetMode: DISPLAYCONFIG_TARGET_MODE { targetVideoSignalInfo: signal } },
        });
        paths.push(p);
    }
    // Saving this is safe: without the host our screens are gone, and Windows goes by what it knows about the others.
    Layout(paths, modes).apply(true)?;
    Ok(true)
}

/// What Windows calls scaling, in percent.
const SCALES: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// Windows states scaling as steps from what it recommends, and recommends something else for every size. Reading and
/// setting these is how its own Settings app does it.
#[repr(C)]
#[derive(Default)]
struct Scaling {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    min: i32,
    now: i32,
    max: i32,
}

fn scale(p: &DISPLAYCONFIG_PATH_INFO) -> Option<u32> {
    let s: Scaling = info(-3, p.sourceInfo.adapterId, p.sourceInfo.id)?;
    SCALES.get(usize::try_from(s.now - s.min).ok()?).copied()
}

fn set_scale(p: &DISPLAYCONFIG_PATH_INFO, percent: u32) {
    #[repr(C)]
    struct Set {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        steps: i32,
    }
    let Some(s) = info::<Scaling>(-3, p.sourceInfo.adapterId, p.sourceInfo.id) else { return };
    let near = (0..SCALES.len()).min_by_key(|i| SCALES[*i].abs_diff(percent)).unwrap_or(0);
    let steps = (near as i32 + s.min).clamp(s.min, s.max);
    if steps != s.now {
        let header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(-4), size: size_of::<Set>() as u32, ..s.header };
        // SAFETY: the structure states its size. Failure leaves the scaling as it is.
        unsafe { DisplayConfigSetDeviceInfo(&Set { header, steps }.header) };
    }
}

/// Keeps each screen's scaling as it was last wanted, by the viewer or in Windows' settings.
#[derive(Default)]
pub struct Scales([Option<Kept>; MAX_SCREENS]);

#[derive(Clone, Copy)]
struct Kept {
    wanted: u32,
    /// What Windows made of it. A small screen does not get a large scale, but must not lose it for later either.
    got: u32,
    /// What the viewer asked for last.
    asked: u32,
}

/// Whether the screens are as wanted and stay so for a moment.
fn settled(want: &[ScreenMode], hz: u32) -> bool {
    (0..8).all(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(25));
        }
        Layout::current().is_ok_and(|l| l.is(want, hz))
    })
}

/// Arranges the desktop on virtual screens and turns all others off.
pub fn set(want: &[ScreenMode], hz: u32, scales: &mut Scales) -> Result<()> {
    // Windows takes orders about the screens only from the desktop that is showing, such as the login screen.
    super::windows::follow_desktop();
    ensure!((1..=MAX_SCREENS).contains(&want.len()), "up to {MAX_SCREENS} screens are possible");
    let now = Layout::current()?;
    // Whoever changed the scaling in Windows' settings wants to keep it.
    for p in &now.0 {
        if let (Some(i), Some(s)) = (index(p), scale(p)) {
            if let Some(k) = scales.0[i].as_mut().filter(|k| k.got != s) {
                (k.wanted, k.got) = (s, s);
            }
        }
    }
    if !now.is(want, hz) {
        let driver = Driver::open()?;
        // All screens are connected from the start, used or not: whenever one comes or goes, Windows arranges them anew
        // by its own ideas.
        for i in 0..MAX_SCREENS {
            driver.set(i, want.get(i).map(|w| (w.width, w.height)).or(Some((1920, 1080))), hz)?;
        }
        let start = Instant::now();
        loop {
            let shown = show(want, hz);
            // The new sizes take a moment to get around, and may make Windows arrange the screens anew.
            if matches!(shown, Ok(true)) && settled(want, hz) {
                break;
            }
            if start.elapsed() > Duration::from_secs(8) {
                shown?;
                bail!("the virtual display did not take the new size");
            }
            std::thread::sleep(Duration::from_millis(15));
            // It can change meanwhile, such as from the lock screen to the login.
            super::windows::follow_desktop();
        }
    }
    for p in &Layout::current()?.0 {
        let Some(i) = index(p).filter(|i| *i < want.len()) else { continue };
        let asked = want[i].scale;
        let wanted = match scales.0[i] {
            Some(k) if k.asked == asked || asked == 0 => Some(k.wanted),
            _ if asked != 0 => Some(asked),
            _ => scale(p),
        };
        if let Some(wanted) = wanted {
            set_scale(p, wanted);
            scales.0[i] = Some(Kept { wanted, got: scale(p).unwrap_or(wanted), asked });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trouble_is_news() {
        let old = State { chains: 7, frames: 100, ..Default::default() };
        let good = State { chains: 8, frames: 160, ..old };
        assert_eq!(good.news(&old, false), None);
        assert!(good.news(&old, true).unwrap().starts_with("60 pictures taken, started over 1 times"));
        assert_eq!(old.news(&old, true), None);
        let bad = State { chains: 17, refused: 1, step: 3, error: 0x887a0026, ..old };
        assert!(bad.news(&old, false).unwrap().contains("connecting it failed with 0x887a0026"));
    }
}
