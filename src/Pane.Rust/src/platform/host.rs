use gpui_kit::Window;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_INVALID_PARAMETER, GetLastError, LPARAM, RECT,
        WAIT_OBJECT_0,
    },
    Graphics::{
        Dwm::{
            DWM_WINDOW_CORNER_PREFERENCE, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmGetColorizationColor,
            DwmSetWindowAttribute,
        },
        Gdi::{
            DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, GetMonitorInfoW, LOGFONTW, MONITORINFO,
            ReleaseDC, TEXTMETRICW,
        },
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
            RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
        Threading::{
            CreateMutexW, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
            WaitForSingleObject,
        },
    },
    UI::{
        Shell::{
            SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
            SHParseDisplayName, ShellExecuteExW, ShellExecuteW,
        },
        WindowsAndMessaging::*,
    },
};

const AUTOSTART_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_VALUE: &str = "PaneRust";

// DWM_SYSTEMBACKDROP_TYPE values from Windows 11 22H2+ SDK (dwmapi.h).
const DWMSBT_DISABLE: u32 = 1;
const DWMSBT_MAINWINDOW: u32 = 2; // Mica
const DWMSBT_TRANSIENTWINDOW: u32 = 3; // Acrylic

pub struct SingleInstance {
    _mutex: OwnedHandle,
}

impl SingleInstance {
    pub fn acquire(data_dir: &Path) -> io::Result<Option<Self>> {
        let mut hasher = Sha256::new();
        hasher.update(data_dir.to_string_lossy().to_ascii_lowercase().as_bytes());
        let hash = hasher.finalize();
        let name = format!(
            "Local\\PaneRustSingleInstance_{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7]
        );
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let handle = unsafe { CreateMutexW(null(), 0, wide.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        if already {
            Ok(None)
        } else {
            Ok(Some(Self { _mutex: owned }))
        }
    }
}

pub fn wait_for_exit(pid: u32) -> io::Result<()> {
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let _process = unsafe { OwnedHandle::from_raw_handle(process) };
    if unsafe { WaitForSingleObject(process, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn install_crash_hook(data_dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_dir = data_dir.join("logs");
        if fs::create_dir_all(&log_dir).is_ok() {
            let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "unknown".to_owned());
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("panic");
            let entry = format!("[{timestamp}] PANIC at {location}: {payload}\n");
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_dir.join("crash.log"))
                .and_then(|mut file| io::Write::write_all(&mut file, entry.as_bytes()));
        }
        previous(info);
    }));
}

pub fn crash_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("crash.log")
}

pub fn system_accent() -> u32 {
    let mut color = 0;
    let mut opaque = 0;
    // When DWM cannot provide a color, use the existing mist-blue accent for system swatches.
    if unsafe { DwmGetColorizationColor(&mut color, &mut opaque) } < 0 {
        return 0x5874c9ff;
    }
    (color << 8) | 0xff
}

pub fn apply_glass(
    window: &Window,
    dark: bool,
    material: gpui_kit::WindowBackgroundAppearance,
) -> bool {
    use gpui_kit::WindowBackgroundAppearance as Background;
    let hwnd = super::hwnd(window);
    let dark_flag: u32 = u32::from(dark);
    let corner = DWMWCP_ROUND;
    let backdrop_val = match material {
        Background::MicaBackdrop => DWMSBT_MAINWINDOW,
        Background::Blurred => DWMSBT_TRANSIENTWINDOW,
        _ => DWMSBT_DISABLE,
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark_flag as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            (&backdrop_val as *const u32).cast(),
            size_of::<u32>() as u32,
        ) >= 0
    }
}

pub fn set_topmost(window: &Window, topmost: bool) -> io::Result<()> {
    let insert_after = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    let ok = unsafe {
        SetWindowPos(
            super::hwnd(window),
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn set_window_region(
    window: &Window,
    bounds: &[gpui_kit::Bounds<gpui_kit::ScaledPixels>],
) -> io::Result<()> {
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn,
    };
    let hwnd = super::hwnd(window);
    unsafe {
        let mut origin = windows_sys::Win32::Foundation::POINT::default();
        let mut outer = windows_sys::Win32::Foundation::RECT::default();
        if windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut origin) == 0
            || GetWindowRect(hwnd, &mut outer) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let x = origin.x - outer.left;
        let y = origin.y - outer.top;
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_null() {
            return Err(io::Error::last_os_error());
        }
        for rect in bounds {
            let part = CreateRectRgn(
                x + rect.left().0.floor() as i32,
                y + rect.top().0.floor() as i32,
                x + rect.right().0.ceil() as i32,
                y + rect.bottom().0.ceil() as i32,
            );
            let combined = if part.is_null() {
                0
            } else {
                CombineRgn(region, region, part, RGN_OR)
            };
            let error = (combined == 0).then(io::Error::last_os_error);
            if !part.is_null() {
                DeleteObject(part);
            }
            if let Some(error) = error {
                DeleteObject(region);
                return Err(error);
            }
        }
        if SetWindowRgn(hwnd, region, 1) == 0 {
            let error = io::Error::last_os_error();
            DeleteObject(region);
            return Err(error);
        }
    }
    Ok(())
}

pub fn process_path_for_pid(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 512];
    let mut len = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(handle) };
    if ok == 0 || len == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
}

pub fn can_terminate_pid(pid: u32) -> bool {
    pid > 4 && pid != std::process::id()
}

pub fn terminate_process(pid: u32) -> io::Result<()> {
    if !can_terminate_pid(pid) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Cannot terminate system or current process",
        ));
    }
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let ok = unsafe { TerminateProcess(handle, 1) };
    let err = if ok == 0 {
        Some(io::Error::last_os_error())
    } else {
        None
    };
    unsafe { CloseHandle(handle) };
    match err {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

pub fn terminate_app_processes(
    image_path: Option<&Path>,
    name: &str,
    fallback_pid: u32,
) -> io::Result<usize> {
    let target_path = image_path.map(|p| p.to_string_lossy().to_ascii_lowercase());
    let target_name = name.to_ascii_lowercase();
    let mut pids = Vec::new();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
            loop {
                let pid = entry.th32ProcessID;
                if can_terminate_pid(pid) {
                    let matched = if let Some(ref want) = target_path {
                        process_path_for_pid(pid)
                            .is_some_and(|p| p.to_string_lossy().to_ascii_lowercase() == *want)
                    } else {
                        let len = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        OsString::from_wide(&entry.szExeFile[..len])
                            .to_string_lossy()
                            .to_ascii_lowercase()
                            == target_name
                    };
                    if matched {
                        pids.push(pid);
                    }
                }
                if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snapshot) };
    }
    if pids.is_empty() && can_terminate_pid(fallback_pid) {
        pids.push(fallback_pid);
    }
    let mut ended = 0usize;
    let mut last_err = None;
    for pid in pids {
        match terminate_process(pid) {
            Ok(()) => ended += 1,
            Err(err) => last_err = Some(err),
        }
    }
    if ended > 0 {
        Ok(ended)
    } else {
        Err(last_err
            .unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Process not found")))
    }
}

pub fn open_target(target: &str, args: Option<&str>, run_as_admin: bool) -> io::Result<()> {
    let verb = run_as_admin.then(|| "runas".encode_utf16().chain([0]).collect::<Vec<u16>>());
    let file: Vec<u16> = target.encode_utf16().chain([0]).collect();
    let params = args.map(|a| a.encode_utf16().chain([0]).collect::<Vec<u16>>());
    let status = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ref().map_or(null(), |v| v.as_ptr()),
            file.as_ptr(),
            params.as_ref().map_or(null(), |p| p.as_ptr()),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if status <= 32 {
        return Err(io::Error::other(format!(
            "ShellExecuteW failed with {status}"
        )));
    }
    Ok(())
}

pub fn reveal_in_explorer(path: &Path) -> io::Result<()> {
    use windows::core::HRESULT;

    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut item = null_mut();
    // Pass the absolute shell item with no children, as Pane does for a single selection.
    unsafe {
        HRESULT(CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32))
            .ok()
            .map_err(io::Error::other)?;
        let result = HRESULT(SHParseDisplayName(
            name.as_ptr(),
            null_mut(),
            &mut item,
            0,
            null_mut(),
        ))
        .ok()
        .and_then(|()| HRESULT(SHOpenFolderAndSelectItems(item, 0, null(), 0)).ok());
        CoTaskMemFree(item.cast());
        CoUninitialize();
        result.map_err(io::Error::other)
    }
}

pub fn show_file_properties(path: &Path) -> io::Result<()> {
    let verb: Vec<u16> = "properties".encode_utf16().chain([0]).collect();
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        nShow: SW_SHOW,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn autostart_enabled() -> io::Result<bool> {
    let subkey: Vec<u16> = AUTOSTART_RUN_KEY.encode_utf16().chain([0]).collect();
    let value_name: Vec<u16> = AUTOSTART_VALUE.encode_utf16().chain([0]).collect();
    let mut key: HKEY = null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if status != 0 {
        return Ok(false);
    }
    let mut ty = 0u32;
    let mut len = 0u32;
    let query = unsafe {
        RegQueryValueExW(
            key,
            value_name.as_ptr(),
            null_mut(),
            &mut ty,
            null_mut(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(key) };
    Ok(query == 0 && len > 0)
}

pub fn set_autostart(enabled: bool) -> io::Result<()> {
    let subkey: Vec<u16> = AUTOSTART_RUN_KEY.encode_utf16().chain([0]).collect();
    let value_name: Vec<u16> = AUTOSTART_VALUE.encode_utf16().chain([0]).collect();
    let mut key: HKEY = null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let result = if enabled {
        let exe = std::env::current_exe()?;
        let cmd = format!("\"{}\" --autostart", exe.display());
        let wide: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
        unsafe {
            RegSetValueExW(
                key,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr().cast(),
                (wide.len() * 2) as u32,
            )
        }
    } else {
        let code = unsafe { RegDeleteValueW(key, value_name.as_ptr()) };
        if code == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND {
            0
        } else {
            code
        }
    };
    unsafe { RegCloseKey(key) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct MonitorRect {
    pub display: gpui_kit::DisplayId,
    pub work: RECT,
}

pub fn cursor_monitor() -> Option<MonitorRect> {
    let mut pt = windows_sys::Win32::Foundation::POINT::default();
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    monitor_at(pt)
}

pub fn monitor_at(pt: windows_sys::Win32::Foundation::POINT) -> Option<MonitorRect> {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    let m = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(m, &mut info) } == 0 {
        return None;
    }
    Some(MonitorRect {
        display: gpui_kit::DisplayId::new(m as u64),
        work: info.rcWork,
    })
}

pub fn installed_fonts() -> Vec<String> {
    unsafe extern "system" fn collect(
        font: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        lparam: LPARAM,
    ) -> i32 {
        let set = unsafe { &mut *(lparam as *mut BTreeSet<String>) };
        let face = unsafe { &(*font).lfFaceName };
        let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
        let name = String::from_utf16_lossy(&face[..len]);
        if !name.is_empty() && !name.starts_with('@') {
            set.insert(name);
        }
        1
    }
    let mut set = BTreeSet::new();
    unsafe {
        let dc = GetDC(null_mut());
        if !dc.is_null() {
            let query = LOGFONTW {
                lfCharSet: DEFAULT_CHARSET,
                ..Default::default()
            };
            EnumFontFamiliesExW(
                dc,
                &query,
                Some(collect),
                (&mut set as *mut BTreeSet<String>) as LPARAM,
                0,
            );
            ReleaseDC(null_mut(), dc);
        }
    }
    set.into_iter().collect()
}
