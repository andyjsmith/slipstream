//! A screen without hardware, from the open-source Virtual Display Driver. It has any size the viewer wants, and
//! Windows draws it several times faster than the emulated graphics cards of most virtual machines.

use super::Mode;
use anyhow::{bail, ensure, Context, Result};
use std::{fmt::Write, path::Path, time::{Duration, Instant}};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Display::*},
        Foundation::{ERROR_SUCCESS, HWND},
        Graphics::Gdi::*,
        System::Registry::*,
    },
};

const HARDWARE_ID: &str = "Root\\MttVDD";
const NAME: &str = "Virtual Display Driver";
/// Sizes always on offer, so that common ones need no restart of the device. The driver multiplies them by the rates,
/// and its monitor never appears with about a hundred modes or more.
const SIZES: [(u32, u32); 6] = [(1280, 720), (1920, 1080), (1920, 1200), (2560, 1440), (2560, 1600), (3840, 2160)];
const RATES: [u32; 5] = [60, 120, 144, 165, 240];

fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

/// Windows' name for the virtual screen's adapter, such as `\\.\DISPLAY2`, if the driver is there.
pub fn find() -> Option<HSTRING> {
    (0..).map_while(|i| {
        let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: the structure states its size.
        unsafe { EnumDisplayDevicesW(None, i, &mut d, 0) }.as_bool().then_some(d)
    }).find(|d| text(&d.DeviceString) == NAME).map(|d| text(&d.DeviceName).into())
}

pub fn dev_mode() -> DEVMODEW {
    DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() }
}

fn settings_dir() -> std::path::PathBuf {
    Path::new(&std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("Slipstream\\display")
}

/// Tells the driver which sizes to offer. It reads this when the device starts.
fn write_settings(extra: Option<(u32, u32)>, rate: u32) -> Result<()> {
    let mut s = String::from("<?xml version='1.0' encoding='utf-8'?>\n<vdd_settings>\n<monitors><count>1</count></monitors>\n");
    s += "<gpu><friendlyname>default</friendlyname></gpu>\n<global>\n";
    let mut rates = RATES.to_vec();
    if !rates.contains(&rate) {
        rates.push(rate);
    }
    for r in rates {
        writeln!(s, "<g_refresh_rate>{r}</g_refresh_rate>")?;
    }
    s += "</global>\n<resolutions>\n";
    for (w, h) in extra.into_iter().filter(|e| !SIZES.contains(e)).chain(SIZES) {
        writeln!(s, "<resolution><width>{w}</width><height>{h}</height><refresh_rate>60</refresh_rate></resolution>")?;
    }
    s += "</resolutions>\n<logging><SendLogsThroughPipe>false</SendLogsThroughPipe><logging>false</logging>\
          <debuglogging>false</debuglogging></logging>\n\
          <colour><SDR10bit>false</SDR10bit><HDRPlus>false</HDRPlus><ColourFormat>RGB</ColourFormat></colour>\n\
          <cursor><HardwareCursor>true</HardwareCursor><CursorMaxX>256</CursorMaxX><CursorMaxY>256</CursorMaxY>\
          <AlphaCursorSupport>true</AlphaCursorSupport><XorCursorSupportLevel>2</XorCursorSupportLevel></cursor>\n</vdd_settings>\n";
    let dir = settings_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("vdd_settings.xml"), s).with_context(|| format!("write to {}", dir.display()))
}

/// The device node of the virtual screen.
fn device() -> Result<u32> {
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
                return Ok(node);
            }
        }
    }
    bail!("the virtual display is not installed")
}

fn restart() -> Result<()> {
    let node = device()?;
    // SAFETY: a valid device node; the device is enabled again whatever happens in between.
    unsafe {
        let off = CM_Disable_DevNode(node, CM_DISABLE_UI_NOT_OK);
        let on = CM_Enable_DevNode(node, 0);
        ensure!(off == CR_SUCCESS && on == CR_SUCCESS, "cannot restart the virtual display (codes {}, {}): administrator rights are needed", off.0, on.0);
    }
    Ok(())
}

/// Installs the driver found in `dir` and creates the device. Windows asks whether to trust the driver's publisher.
pub fn install(dir: &Path) -> Result<()> {
    let inf = std::path::absolute(dir.join("MttVDD.inf"))?;
    ensure!(inf.exists(), "{} is missing", inf.display());
    let path = HSTRING::from(settings_dir().as_os_str());
    write_settings(None, 60)?;
    // SAFETY: valid strings and buffers with their sizes; the device list is freed at the end.
    unsafe {
        let r = RegSetKeyValueW(
            HKEY_LOCAL_MACHINE, w!("SOFTWARE\\MikeTheTech\\VirtualDisplayDriver"), w!("VDDPATH"), REG_SZ.0,
            Some(path.as_ptr().cast()), (path.len() as u32 + 1) * 2,
        );
        ensure!(r == ERROR_SUCCESS, "administrator rights are needed (code {})", r.0);
        let mut created = None;
        if device().is_err() {
            let list = SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_DISPLAY), None)?;
            let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            SetupDiCreateDeviceInfoW(list, w!("Display"), &GUID_DEVCLASS_DISPLAY, w!("Slipstream display"), None, DICD_GENERATE_ID, Some(&mut d))?;
            let id: Vec<u8> = HARDWARE_ID.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
            SetupDiSetDeviceRegistryPropertyW(list, &mut d, SPDRP_HARDWAREID, Some(&id))?;
            SetupDiCallClassInstaller(DIF_REGISTERDEVICE, list, Some(&d))?;
            created = Some((list, d));
        }
        let id = HSTRING::from(HARDWARE_ID);
        let r = UpdateDriverForPlugAndPlayDevicesW(None::<HWND>, &id, &HSTRING::from(inf.as_os_str()), INSTALLFLAG_FORCE, None);
        if let Some((list, d)) = created {
            if r.is_err() {
                let _ = SetupDiCallClassInstaller(DIF_REMOVE, list, Some(&d));
            }
            let _ = SetupDiDestroyDeviceInfoList(list);
        }
        r.context("Windows did not install the driver")
    }
}

/// Removes the device. The driver files stay in Windows' store and do nothing.
pub fn remove() -> Result<()> {
    // SAFETY: a valid device node.
    let r = unsafe { CM_Uninstall_DevNode(device()?, 0) };
    ensure!(r == CR_SUCCESS, "cannot remove the virtual display (code {}): administrator rights are needed", r.0);
    Ok(())
}

/// The screens in use and how they are arranged.
pub struct Layout(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>);

impl Layout {
    fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Self> {
        for _ in 0..5 {
            let (mut p, mut m) = (0, 0);
            // SAFETY: the arrays are as long as stated.
            unsafe {
                ensure!(GetDisplayConfigBufferSizes(flags, &mut p, &mut m) == ERROR_SUCCESS, "cannot read the screen layout");
                let (mut paths, mut modes) = (vec![Default::default(); p as usize], vec![Default::default(); m as usize]);
                if QueryDisplayConfig(flags, &mut p, paths.as_mut_ptr(), &mut m, modes.as_mut_ptr(), None) == ERROR_SUCCESS {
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

    /// Applies the layout without saving it, so that a restart of Windows brings the real screens back.
    pub fn apply(&self) -> Result<()> {
        let flags = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
        // SAFETY: both arrays belong together.
        let r = unsafe { SetDisplayConfig(Some(&self.0), (!self.1.is_empty()).then_some(&self.1[..]), flags) };
        ensure!(r == 0, "Windows refused the screen layout (code {r})");
        Ok(())
    }
}

/// Makes the virtual screen the only one.
fn only(name: &HSTRING) -> Result<()> {
    let is_ours = |p: &DISPLAYCONFIG_PATH_INFO| {
        let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        s.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        s.header.size = size_of_val(&s) as u32;
        (s.header.adapterId, s.header.id) = (p.sourceInfo.adapterId, p.sourceInfo.id);
        // SAFETY: the structure states its type and size.
        unsafe { DisplayConfigGetDeviceInfo(&mut s.header) == 0 && text(&s.viewGdiDeviceName) == name.to_string() }
    };
    let now = Layout::current()?;
    if now.0.len() == 1 && is_ours(&now.0[0]) {
        return Ok(());
    }
    let all = Layout::query(QDC_ALL_PATHS)?;
    let mut path = *all.0.iter().find(|p| p.targetInfo.targetAvailable.as_bool() && is_ours(p)).context("the virtual display is not ready")?;
    path.flags = DISPLAYCONFIG_PATH_ACTIVE;
    // Windows then picks a mode, which the caller replaces.
    path.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    Layout(vec![path], vec![]).apply()
}

/// The offered mode of exactly this size with the lowest rate that is enough.
fn matching(name: &HSTRING, want: Mode) -> Option<DEVMODEW> {
    let all = (0..).map_while(|i| {
        let mut m = dev_mode();
        // SAFETY: a valid name, and the structure states its size.
        unsafe { EnumDisplaySettingsW(name, ENUM_DISPLAY_SETTINGS_MODE(i), &mut m) }.as_bool().then_some(m)
    });
    all.filter(|m| (m.dmPelsWidth, m.dmPelsHeight, m.dmBitsPerPel) == (want.width, want.height, 32))
        // Enough first, then as little as possible; otherwise as much as possible.
        .max_by_key(|m| if m.dmDisplayFrequency >= want.fps { (1, -(m.dmDisplayFrequency as i64)) } else { (0, m.dmDisplayFrequency.into()) })
}

/// Gives the virtual screen a mode and turns the others off.
pub fn set_mode(want: Mode) -> Result<()> {
    let start = Instant::now();
    let mut name = find().context("the virtual display is gone")?;
    if matching(&name, want).is_none() {
        write_settings(Some((want.width, want.height)), want.fps)?;
        restart()?;
    }
    // A restarted device takes a moment to come back, possibly under another name.
    let mode = loop {
        let ready = find().map(|n| (only(&n), n));
        match ready {
            Some((Ok(()), n)) => {
                name = n;
                if let Some(m) = matching(&name, want) {
                    break m;
                }
            }
            Some((Err(e), _)) if start.elapsed() > Duration::from_secs(8) => return Err(e),
            _ => {}
        }
        ensure!(start.elapsed() < Duration::from_secs(8), "the virtual display does not offer {}x{}", want.width, want.height);
        std::thread::sleep(Duration::from_millis(50));
    };
    super::windows::apply_mode(&name, mode)
}
