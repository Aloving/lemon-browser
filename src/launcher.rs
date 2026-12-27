use crate::config::{LaunchMacro, SystemApp};
use serde::Serialize;
use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Default)]
pub struct HappStatus {
    pub app_running: bool,
    pub core_running: bool,
    pub connected: bool,
    pub server_name: String,
    pub socks5_port: u16,
    pub http_port: u16,
    pub socks5_online: bool,
    pub http_online: bool,
    pub system_proxy: bool,
    pub tun_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppRuntimeStatus {
    pub id: String,
    pub running: bool,
    pub port_online: bool,
    pub process_count: usize,
    pub exists: bool,
    pub has_icon: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SystemSnapshot {
    pub happ: HappStatus,
    pub apps: Vec<AppRuntimeStatus>,
    pub proxy_20808_online: bool,
}

#[derive(Clone, Default)]
pub struct IconCache {
    inner: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn get(&self, id: &str) -> Option<Vec<u8>> {
        self.inner.lock().ok()?.get(id).cloned()
    }

    pub fn has(&self, id: &str) -> bool {
        self.inner
            .lock()
            .map(|m| m.contains_key(id))
            .unwrap_or(false)
    }

    pub fn ensure_all(&self, apps: &[SystemApp]) {
        for app in apps {
            if self.has(&app.id) {
                continue;
            }
            let icon_src = app
                .icon_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&app.path);
            if let Some(png) = extract_icon_png(icon_src) {
                if let Ok(mut guard) = self.inner.lock() {
                    guard.insert(app.id.clone(), png);
                }
            }
        }
    }

    pub fn refresh_one(&self, app: &SystemApp) {
        let icon_src = app
            .icon_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&app.path);
        if let Some(png) = extract_icon_png(icon_src) {
            if let Ok(mut guard) = self.inner.lock() {
                guard.insert(app.id.clone(), png);
            }
        } else if let Ok(mut guard) = self.inner.lock() {
            guard.remove(&app.id);
        }
    }
}

fn check_local_port(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let timeout = Duration::from_millis(120);
    let v4 = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&v4, timeout).is_ok() {
        return true;
    }
    let v6 = SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port));
    TcpStream::connect_timeout(&v6, timeout).is_ok()
}

#[derive(Debug, Clone)]
struct RunningProc {
    name_lower: String,
    path_lower: String,
}

#[cfg(windows)]
fn list_running_processes() -> Vec<RunningProc> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    #[repr(C)]
    struct SystemProcessInformation {
        next_entry_offset: u32,
        number_of_threads: u32,
        working_set_private_size: i64,
        hard_fault_count: u32,
        number_of_threads_high_watermark: u32,
        cycle_time: u64,
        create_time: i64,
        user_time: i64,
        kernel_time: i64,
        image_name: UnicodeString,
        base_priority: i32,
        unique_process_id: usize,
        inherited_from_unique_process_id: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(
            system_information_class: u32,
            system_information: *mut std::ffi::c_void,
            system_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    const SYSTEM_PROCESS_INFORMATION: u32 = 5;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

    let mut buf_size: usize = 512 * 1024;
    let mut buf: Vec<u8> = vec![0u8; buf_size];
    let mut ret_len: u32 = 0;

    loop {
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                &mut ret_len,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            buf_size = (ret_len as usize).max(buf_size * 2) + 65536;
            buf.resize(buf_size, 0);
            continue;
        }
        if status < 0 {
            return Vec::new();
        }
        break;
    }

    let mut out = Vec::with_capacity(256);
    let mut offset: usize = 0;
    while offset + std::mem::size_of::<SystemProcessInformation>() <= buf.len() {
        let spi = unsafe { &*(buf.as_ptr().add(offset) as *const SystemProcessInformation) };
        let pid = spi.unique_process_id as u32;

        let name_lower = if !spi.image_name.buffer.is_null() && spi.image_name.length > 0 {
            let len_u16 = (spi.image_name.length as usize) / 2;
            let slice = unsafe { std::slice::from_raw_parts(spi.image_name.buffer, len_u16) };
            String::from_utf16_lossy(slice).to_lowercase()
        } else {
            String::new()
        };

        if !name_lower.is_empty() {
            let mut path_lower = String::new();
            if pid != 0 {
                unsafe {
                    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    if !handle.is_null() {
                        let mut pbuf = [0u16; 520];
                        let mut plen = pbuf.len() as u32;
                        if QueryFullProcessImageNameW(handle, 0, pbuf.as_mut_ptr(), &mut plen) != 0
                            && plen > 0
                        {
                            path_lower =
                                String::from_utf16_lossy(&pbuf[..plen as usize]).to_lowercase();
                        }
                        CloseHandle(handle);
                    }
                }
            }
            out.push(RunningProc {
                name_lower,
                path_lower,
            });
        }

        if spi.next_entry_offset == 0 {
            break;
        }
        offset = offset.saturating_add(spi.next_entry_offset as usize);
    }

    out
}

#[cfg(not(windows))]
fn list_running_processes() -> Vec<RunningProc> {
    Vec::new()
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn reg_read_string(subkey: &str, value_name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let sk = to_wide_null(subkey);
    let vn = to_wide_null(value_name);
    let mut size: u32 = 0;
    unsafe {
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            sk.as_ptr(),
            vn.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        );
        if status != 0 || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize / 2) + 2];
        let mut out_size = (buf.len() * 2) as u32;
        let status2 = RegGetValueW(
            HKEY_CURRENT_USER,
            sk.as_ptr(),
            vn.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut out_size,
        );
        if status2 != 0 {
            return None;
        }
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..nul]).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

#[cfg(windows)]
fn reg_read_u32(subkey: &str, value_name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    let sk = to_wide_null(subkey);
    let vn = to_wide_null(value_name);
    let mut val: u32 = 0;
    let mut size: u32 = 4;
    unsafe {
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            sk.as_ptr(),
            vn.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut val as *mut u32 as *mut _,
            &mut size,
        );
        if status == 0 {
            return Some(val);
        }
        // Qt QSettings sometimes stores numbers as REG_SZ
        let mut s_size: u32 = 0;
        let st = RegGetValueW(
            HKEY_CURRENT_USER,
            sk.as_ptr(),
            vn.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut s_size,
        );
        if st == 0 && s_size > 0 {
            let mut buf = vec![0u16; (s_size as usize / 2) + 2];
            let mut out_sz = (buf.len() * 2) as u32;
            if RegGetValueW(
                HKEY_CURRENT_USER,
                sk.as_ptr(),
                vn.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut _,
                &mut out_sz,
            ) == 0
            {
                let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let txt = String::from_utf16_lossy(&buf[..nul]);
                if let Ok(parsed) = txt.trim().parse::<u32>() {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn reg_read_bool(subkey: &str, value_name: &str) -> bool {
    if let Some(s) = reg_read_string(subkey, value_name) {
        return s.eq_ignore_ascii_case("true") || s == "1";
    }
    reg_read_u32(subkey, value_name).map(|v| v != 0).unwrap_or(false)
}

#[cfg(not(windows))]
fn reg_read_string(_subkey: &str, _value_name: &str) -> Option<String> {
    None
}
#[cfg(not(windows))]
fn reg_read_u32(_subkey: &str, _value_name: &str) -> Option<u32> {
    None
}
#[cfg(not(windows))]
fn reg_read_bool(_subkey: &str, _value_name: &str) -> bool {
    false
}

fn probe_happ(procs: &[RunningProc]) -> HappStatus {
    let app_running = procs.iter().any(|p| p.name_lower == "happ.exe");

    let prefs = r"Software\Happ\OrganizationDefaults\Preferences";
    let lan = r"Software\Happ\OrganizationDefaults\Preferences\allowConnectionFromLAN";
    let adv = r"Software\Happ\OrganizationDefaults\Preferences\AdvancedSettings";

    let server_name = reg_read_string(prefs, "lastServerName").unwrap_or_default();
    let socks5_port = reg_read_u32(lan, "Socks5Port")
        .filter(|&p| p > 0 && p <= 65535)
        .map(|p| p as u16)
        .unwrap_or(10808);
    let http_port = reg_read_u32(lan, "HTTPPort")
        .filter(|&p| p > 0 && p <= 65535)
        .map(|p| p as u16)
        .unwrap_or(10809);
    let system_proxy = reg_read_bool(adv, "systemProxy");
    let tun_enabled = reg_read_bool(adv, "tun");

    let socks5_online = check_local_port(socks5_port);
    let http_online = check_local_port(http_port);

    let any_happ_xray = procs
        .iter()
        .any(|p| p.name_lower == "xray.exe" && p.path_lower.contains("happ"));
    let any_xray = procs.iter().any(|p| p.name_lower == "xray.exe");
    let ports_active = socks5_online || http_online;
    let core_running = any_happ_xray || (any_xray && ports_active) || (socks5_online && http_online);
    let connected = ports_active && (app_running || core_running || !server_name.is_empty());

    HappStatus {
        app_running: app_running || connected,
        core_running,
        connected,
        server_name,
        socks5_port,
        http_port,
        socks5_online,
        http_online,
        system_proxy,
        tun_enabled,
    }
}

pub fn probe_system(apps: &[SystemApp], icons: &IconCache) -> SystemSnapshot {
    icons.ensure_all(apps);
    let procs = list_running_processes();
    let happ = probe_happ(&procs);
    let proxy_20808_online = check_local_port(20808);

    let mut statuses = Vec::with_capacity(apps.len());
    for app in apps {
        let mut count = 0usize;
        if let Some(pname) = app
            .process_name
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
        {
            let filter_path = app
                .process_path_contains
                .as_deref()
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty());

            for p in &procs {
                if p.name_lower == pname {
                    if let Some(ref needle) = filter_path {
                        if !p.path_lower.contains(needle) {
                            continue;
                        }
                    }
                    count += 1;
                }
            }
        }

        let port_online = app.port.map(check_local_port).unwrap_or(false);
        let running = if app.id == "xray-20808" {
            port_online || count > 0
        } else if app.id == "happ" {
            happ.app_running || happ.connected
        } else {
            count > 0 || port_online
        };

        statuses.push(AppRuntimeStatus {
            id: app.id.clone(),
            running,
            port_online,
            process_count: count,
            exists: Path::new(&app.path).exists(),
            has_icon: icons.has(&app.id),
        });
    }

    SystemSnapshot {
        happ,
        apps: statuses,
        proxy_20808_online,
    }
}

pub fn launch_app(app: &SystemApp, extra_args: &[&str]) -> Result<String, String> {
    let target = Path::new(&app.path);
    if !target.exists() {
        return Err(format!("Файл не найден: {}", app.path));
    }

    let work_dir = app
        .working_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(Path::new)
        .or_else(|| target.parent())
        .unwrap_or_else(|| Path::new("."));

    let lower = app.path.to_ascii_lowercase();
    let is_batch = lower.ends_with(".bat") || lower.ends_with(".cmd");

    let mut cmd = if is_batch {
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(&app.path);
        for a in &app.args {
            c.arg(a);
        }
        for a in extra_args {
            c.arg(a);
        }
        #[cfg(windows)]
        c.creation_flags(CREATE_NO_WINDOW);
        c
    } else if lower.ends_with(".vbs") {
        let mut c = Command::new("wscript.exe");
        c.arg(&app.path);
        for a in &app.args {
            c.arg(a);
        }
        for a in extra_args {
            c.arg(a);
        }
        c
    } else if lower.ends_with(".ps1") {
        let mut c = Command::new("powershell.exe");
        c.arg("-NoProfile")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-WindowStyle")
            .arg("Hidden")
            .arg("-File")
            .arg(&app.path);
        for a in &app.args {
            c.arg(a);
        }
        for a in extra_args {
            c.arg(a);
        }
        #[cfg(windows)]
        c.creation_flags(CREATE_NO_WINDOW);
        c
    } else {
        let mut c = Command::new(&app.path);
        for a in &app.args {
            c.arg(a);
        }
        for a in extra_args {
            c.arg(a);
        }
        c
    };

    cmd.current_dir(work_dir);
    cmd.spawn()
        .map_err(|e| format!("Не удалось запустить {}: {}", app.name, e))?;
    Ok(format!("Запущено: {}", app.name))
}

pub fn run_macro(mac: &LaunchMacro, apps: &[SystemApp], icons: &IconCache) -> String {
    let snapshot = probe_system(apps, icons);
    let mut started: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();

    for (idx, app_id) in mac.app_ids.iter().enumerate() {
        let Some(app) = apps.iter().find(|a| &a.id == app_id) else {
            continue;
        };
        let is_running = snapshot
            .apps
            .iter()
            .find(|s| &s.id == app_id)
            .map(|s| s.running)
            .unwrap_or(false);

        if mac.skip_running && is_running {
            skipped.push(app.name.clone());
            continue;
        }

        match launch_app(app, &[]) {
            Ok(_) => {
                started.push(app.name.clone());
                let has_more = idx + 1 < mac.app_ids.len();
                if has_more {
                    if let Some(port) = app.port {
                        // Wait briefly for proxy port to come online before dependent scripts
                        let steps = (mac.delay_ms.max(400) / 150).clamp(2, 16);
                        for _ in 0..steps {
                            if check_local_port(port) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(150));
                        }
                    } else if mac.delay_ms > 0 {
                        std::thread::sleep(Duration::from_millis(mac.delay_ms.min(1500)));
                    }
                }
            }
            Err(err) => failed.push(err),
        }
    }

    let mut parts = Vec::new();
    if !started.is_empty() {
        parts.push(format!("запущено: {}", started.join(", ")));
    }
    if !skipped.is_empty() {
        parts.push(format!("уже работает: {}", skipped.join(", ")));
    }
    if !failed.is_empty() {
        parts.push(format!("ошибки: {}", failed.join("; ")));
    }
    if parts.is_empty() {
        format!("⚡ Макрос «{}»: нечего запускать", mac.name)
    } else {
        format!("⚡ {}: {}", mac.name, parts.join(" · "))
    }
}

// ============================================================================
// Native Windows EXE/ICO -> RGBA PNG Icon Extractor (zero extra crates)
// ============================================================================

#[cfg(windows)]
pub fn extract_icon_png(path: &str) -> Option<Vec<u8>> {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GetDIBits, GetObjectW,
    };
    use windows_sys::Win32::UI::Shell::ExtractIconExW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, HICON, ICONINFO, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW,
    };

    if !Path::new(path).exists() {
        return None;
    }

    let wide = to_wide_null(path);
    let mut hicon: HICON = std::ptr::null_mut();

    unsafe {
        if path.to_ascii_lowercase().ends_with(".ico") {
            let h = LoadImageW(
                std::ptr::null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                32,
                32,
                LR_LOADFROMFILE,
            );
            if !h.is_null() {
                hicon = h as HICON;
            }
        }
        if hicon.is_null() {
            let count = ExtractIconExW(wide.as_ptr(), 0, &mut hicon, std::ptr::null_mut(), 1);
            if count == 0 {
                hicon = std::ptr::null_mut();
            }
        }
        // Fallback: check sibling <stem>.ico next to an .exe (e.g. Proxy302Client.ico)
        if hicon.is_null() {
            let ico_sibling = Path::new(path).with_extension("ico");
            if ico_sibling.exists() {
                if let Some(s) = ico_sibling.to_str() {
                    let w2 = to_wide_null(s);
                    let h = LoadImageW(
                        std::ptr::null_mut(),
                        w2.as_ptr(),
                        IMAGE_ICON,
                        32,
                        32,
                        LR_LOADFROMFILE,
                    );
                    if !h.is_null() {
                        hicon = h as HICON;
                    }
                }
            }
        }
        if hicon.is_null() {
            return None;
        }

        let mut info: ICONINFO = zeroed();
        let ok = GetIconInfo(hicon, &mut info);
        if ok == 0 {
            DestroyIcon(hicon);
            return None;
        }

        let result = (|| -> Option<Vec<u8>> {
            let color_bmp = info.hbmColor;
            let mask_bmp = info.hbmMask;
            if color_bmp.is_null() {
                return None;
            }

            let mut bm: BITMAP = zeroed();
            if GetObjectW(color_bmp, size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut _) == 0 {
                return None;
            }
            let w = bm.bmWidth.max(1) as u32;
            let h = bm.bmHeight.max(1) as u32;
            if w > 256 || h > 256 {
                return None;
            }

            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            if hdc.is_null() {
                return None;
            }

            let mut bmi: BITMAPINFO = zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            };

            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let got = GetDIBits(
                hdc,
                color_bmp,
                0,
                h,
                bgra.as_mut_ptr() as *mut _,
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if got == 0 {
                DeleteDC(hdc);
                return None;
            }

            // Check if icon actually has alpha channel; if all A == 0, derive alpha from hbmMask
            let has_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
            if !has_alpha && !mask_bmp.is_null() {
                let mut mask_bgra = vec![0u8; (w * h * 4) as usize];
                let got_mask = GetDIBits(
                    hdc,
                    mask_bmp,
                    0,
                    h,
                    mask_bgra.as_mut_ptr() as *mut _,
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if got_mask != 0 {
                    for (px, m) in bgra.chunks_exact_mut(4).zip(mask_bgra.chunks_exact(4)) {
                        // Mask white (0xFF) = transparent, black (0x00) = opaque
                        px[3] = if m[0] > 127 { 0 } else { 255 };
                    }
                } else {
                    for px in bgra.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
            }

            DeleteDC(hdc);

            // Convert BGRA -> RGBA
            let mut rgba = Vec::with_capacity(bgra.len());
            for px in bgra.chunks_exact(4) {
                rgba.push(px[2]);
                rgba.push(px[1]);
                rgba.push(px[0]);
                rgba.push(px[3]);
            }

            Some(encode_rgba_png(w, h, &rgba))
        })();

        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_null() {
            DeleteObject(info.hbmMask);
        }
        DestroyIcon(hicon);
        result
    }
}

#[cfg(not(windows))]
pub fn extract_icon_png(_path: &str) -> Option<Vec<u8>> {
    None
}

/// Minimal, standards-compliant uncompressed RGBA PNG encoder (zero dependencies).
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in data {
            s1 = (s1 + b as u32) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        (s2 << 16) | s1
    }

    fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0); // filter type 0 (None)
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    // Zlib wrapper with stored (uncompressed) DEFLATE blocks (max 65535 bytes each)
    let mut zlib = Vec::with_capacity(raw.len() + 32);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0;
    while offset < raw.len() {
        let remaining = raw.len() - offset;
        let chunk_len = remaining.min(65535);
        let is_final = offset + chunk_len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len16 = chunk_len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", &zlib);
    write_chunk(&mut png, b"IEND", &[]);
    png
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_system_apps;

    #[test]
    fn probe_and_extract_icons_smoke() {
        let apps = default_system_apps();
        let cache = IconCache::new();
        let snap = probe_system(&apps, &cache);
        println!("Happ: {:?}", snap.happ);
        println!("20808 online: {}", snap.proxy_20808_online);
        for st in &snap.apps {
            let png_len = cache.get(&st.id).map(|b| b.len()).unwrap_or(0);
            if let Some(bytes) = cache.get(&st.id) {
                assert_eq!(&bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
            }
            println!(
                "App {}: running={}, port_online={}, count={}, exists={}, has_icon={}, png_bytes={}",
                st.id, st.running, st.port_online, st.process_count, st.exists, st.has_icon, png_len
            );
        }
        assert_eq!(snap.apps.len(), apps.len());
    }
}
