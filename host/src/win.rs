//! Bagian khusus Windows: monitor virtual (VDD), resolusi, indeks DXGI, pemasangan driver.
use crate::modes::Mode;
use std::mem::size_of;
use std::path::Path;
use windows::core::{BOOL, GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN};

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn from_w(a: &[u16]) -> String {
    let n = a.iter().position(|&c| c == 0).unwrap_or(a.len());
    String::from_utf16_lossy(&a[..n])
}

struct Disp {
    name: String,
    desc: String, // huruf kecil: adapter + monitor, untuk pencocokan
    raw: String,  // asli, untuk laporan
    attached: bool,
    primary: bool,
}

/// Info monitor (anak) dari sebuah adapter GDI, mis. "MONITOR\\MTT1337\\...".
fn monitor_of(adapter: &str) -> String {
    let a = w(adapter);
    let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    if unsafe { EnumDisplayDevicesW(PCWSTR(a.as_ptr()), 0, &mut d, 0) }.as_bool() {
        format!("{} {}", from_w(&d.DeviceString), from_w(&d.DeviceID))
    } else {
        String::new()
    }
}

fn displays() -> Vec<Disp> {
    let mut v = Vec::new();
    let mut i = 0;
    loop {
        let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0) }.as_bool() {
            break;
        }
        i += 1;
        let name = from_w(&d.DeviceName);
        let raw = format!("{} | {} | monitor: {}", from_w(&d.DeviceString), from_w(&d.DeviceID), monitor_of(&name));
        v.push(Disp {
            desc: raw.to_lowercase(),
            raw,
            name,
            attached: d.StateFlags.0 & 1 != 0, // ATTACHED_TO_DESKTOP
            primary: d.StateFlags.0 & 4 != 0,  // PRIMARY_DEVICE
        });
    }
    v
}

/// Nama GDI (\\.\DISPLAYn) monitor virtual VDD, bila ada.
pub fn find_virtual() -> Option<String> {
    displays().into_iter().find(|d| d.desc.contains("virtual display") || d.desc.contains("mttvdd") || d.desc.contains("mtt1337")).map(|d| d.name)
}

pub fn primary() -> Option<String> {
    displays().into_iter().find(|d| d.primary).map(|d| d.name)
}

fn to_mode(dm: &DEVMODEW) -> Mode {
    Mode { w: dm.dmPelsWidth, h: dm.dmPelsHeight, hz: dm.dmDisplayFrequency }
}

pub fn modes(name: &str) -> Vec<Mode> {
    let n = w(name);
    let (mut out, mut i) = (Vec::new(), 0u32);
    loop {
        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        if !unsafe { EnumDisplaySettingsW(PCWSTR(n.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm) }.as_bool() {
            break;
        }
        i += 1;
        if dm.dmBitsPerPel == 32 {
            out.push(to_mode(&dm));
        }
    }
    out
}

pub fn current(name: &str) -> Option<Mode> {
    let n = w(name);
    let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(PCWSTR(n.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool().then(|| to_mode(&dm))
}

/// Mengatur resolusi/refresh; bila monitor belum terpasang ke desktop, dipasang di sisi kanan.
pub fn set_mode(name: &str, m: Mode) -> bool {
    let attached = displays().iter().any(|d| d.name == name && d.attached);
    let n = w(name);
    let mut dm = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmPelsWidth: m.w,
        dmPelsHeight: m.h,
        dmDisplayFrequency: m.hz,
        dmBitsPerPel: 32,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_BITSPERPEL,
        ..Default::default()
    };
    if !attached {
        let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        dm.Anonymous1.Anonymous2.dmPosition = POINTL { x, y: 0 };
        dm.dmFields |= DM_POSITION;
    }
    unsafe {
        let r = ChangeDisplaySettingsExW(PCWSTR(n.as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None);
        if r != DISP_CHANGE_SUCCESSFUL {
            return false;
        }
        ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) == DISP_CHANGE_SUCCESSFUL
    }
}

/// (indeks adapter, indeks output) DXGI untuk monitor GDI bernama `name`; dipakai ddagrab.
pub fn dxgi_index(name: &str) -> Option<(u32, u32)> {
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut ai = 0;
        while let Ok(a) = f.EnumAdapters1(ai) {
            let mut oi = 0;
            while let Ok(o) = a.EnumOutputs(oi) {
                if let Ok(d) = o.GetDesc() {
                    if from_w(&d.DeviceName).eq_ignore_ascii_case(name) {
                        return Some((ai, oi));
                    }
                }
                oi += 1;
            }
            ai += 1;
        }
    }
    None
}

/// Seperti `devcon install MttVDD.inf Root\MttVDD`. Harus dijalankan sebagai Administrator.
pub fn install_driver(inf: &Path) -> Result<(), String> {
    fn e(s: &'static str) -> impl Fn(windows::core::Error) -> String {
        move |er| format!("{s}: {er}")
    }
    unsafe {
        let inf_w = w(&inf.to_string_lossy());
        let mut guid = GUID::zeroed();
        let mut class = [0u16; 32];
        SetupDiGetINFClassW(PCWSTR(inf_w.as_ptr()), &mut guid, &mut class, None).map_err(e("baca INF"))?;
        let set = SetupDiCreateDeviceInfoList(Some(&guid), None).map_err(e("daftar perangkat"))?;
        let mut did = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        SetupDiCreateDeviceInfoW(set, PCWSTR(class.as_ptr()), &guid, PCWSTR::null(), None, DICD_GENERATE_ID, Some(&mut did))
            .map_err(e("buat perangkat"))?;
        let hw: Vec<u16> = "Root\\MttVDD\0\0".encode_utf16().collect();
        let bytes = std::slice::from_raw_parts(hw.as_ptr() as *const u8, hw.len() * 2);
        SetupDiSetDeviceRegistryPropertyW(set, &mut did, SPDRP_HARDWAREID, Some(bytes)).map_err(e("hardware id"))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, Some(&did)).map_err(e("daftarkan perangkat"))?;
        let mut reboot = BOOL(0);
        UpdateDriverForPlugAndPlayDevicesW(None, PCWSTR(hw.as_ptr()), PCWSTR(inf_w.as_ptr()), INSTALLFLAG_FORCE, Some(&mut reboot))
            .map_err(e("pasang driver (perlu Administrator)"))?;
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    Ok(())
}

pub fn is_attached(name: &str) -> bool {
    displays().iter().any(|d| d.name == name && d.attached)
}

/// Laporan layar yang dilihat Windows + output DXGI (untuk diagnosa).
pub fn describe() -> String {
    let mut s = String::from("Layar yang dilihat Windows:\n");
    for d in displays() {
        let st = if d.attached { "aktif" } else { "TIDAK aktif" };
        let pr = if d.primary { ", utama" } else { "" };
        s += &format!("  {} [{st}{pr}] {}\n", d.name, d.raw);
    }
    s += "Output DXGI:\n";
    unsafe {
        if let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut ai = 0;
            while let Ok(a) = f.EnumAdapters1(ai) {
                let gpu = a.GetDesc1().map(|d| from_w(&d.Description)).unwrap_or_default();
                let mut oi = 0;
                while let Ok(o) = a.EnumOutputs(oi) {
                    let n = o.GetDesc().map(|d| from_w(&d.DeviceName)).unwrap_or_default();
                    s += &format!("  adapter {ai} ({gpu}) output {oi}: {n}\n");
                    oi += 1;
                }
                ai += 1;
            }
        }
    }
    s
}
