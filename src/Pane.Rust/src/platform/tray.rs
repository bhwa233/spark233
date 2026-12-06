use crate::power_timer::{LauncherAction, Schedule};
use gpui_kit::Window;
use std::{cell::RefCell, io, ptr, rc::Rc};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO,
    NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass, SetWindowSubclass,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CALLBACK: u32 = WM_APP + 1;
const UNINSTALL: u32 = WM_APP + 2;
const TRAY_ICON_ID: u32 = 1;
// shellapi.h defines NIN_KEYSELECT as NIN_SELECT | NINF_KEY.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub enum Command {
    Launcher,
    Clipboard,
    Notes,
    NoteCapsules,
    DesktopCards,
    CardDesktop,
    ToggleDesktopCards,
    Words,
    Timer,
    Traffic,
    Screenshots,
    FolderJump,
    Dictionary,
    Ai,
    Translate,
    Gestures,
    SuperSettings,
    Settings,
    CancelTimer,
    PluginPanel { plugin_id: String, panel: String },
    Quit,
}

struct State {
    icon: HICON,
    taskbar: u32,
    actions: async_channel::Sender<Command>,
    timer: Rc<RefCell<Option<Schedule>>>,
    plugin_entries: Box<dyn Fn() -> Vec<(Command, String)>>,
}

impl State {
    fn data(&self, hwnd: HWND) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: CALLBACK,
            hIcon: self.icon,
            ..Default::default()
        };
        for (slot, unit) in data.szTip.iter_mut().zip("spark233".encode_utf16()) {
            *slot = unit;
        }
        data
    }

    fn register(&self, hwnd: HWND) -> bool {
        let mut data = self.data(hwnd);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                return false;
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        true
    }

    fn menu(&self, hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let timer = *self.timer.borrow();
            let timer_label = timer.map_or_else(|| LauncherAction::Open.name(), Schedule::label);
            let cancel_timer_label = LauncherAction::Cancel.name();
            let mut commands: Vec<_> = [
                (Command::Launcher, "Launcher"),
                (Command::Clipboard, "Clipboard"),
                (Command::Notes, "Notes"),
                (Command::NoteCapsules, "Toggle note capsules"),
                (Command::DesktopCards, "Desktop cards overview"),
                (Command::CardDesktop, "Card desktop"),
                (Command::ToggleDesktopCards, "Toggle desktop cards"),
                (Command::Words, "Words"),
                (Command::Timer, timer_label.as_str()),
                (Command::Traffic, "Network traffic"),
                (Command::Screenshots, "Screenshots"),
                (Command::FolderJump, "Folder jump"),
                (Command::Dictionary, "Offline dictionary"),
                (Command::Ai, "AI chat"),
                (Command::Translate, "Translate"),
                (Command::Gestures, "Gesture editor"),
                (Command::SuperSettings, "Super panel settings"),
                (Command::Settings, "Settings center"),
                (Command::CancelTimer, cancel_timer_label.as_str()),
            ]
            .into_iter()
            .filter(|(command, _)| !matches!(command, Command::CancelTimer) || timer.is_some())
            .map(|(command, label)| (command, label.to_owned()))
            .collect();
            commands.extend((self.plugin_entries)());
            commands.push((Command::Quit, "Quit spark233".to_owned()));
            let actions = self.actions.clone();
            for (index, (command, label)) in commands.iter().enumerate() {
                if matches!(command, Command::Quit) {
                    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
                }
                let label: Vec<_> = label.encode_utf16().chain([0]).collect();
                AppendMenuW(menu, MF_STRING, index + 1, label.as_ptr());
            }
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor);
            SetForegroundWindow(hwnd);
            let clicked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                cursor.x,
                cursor.y,
                0,
                hwnd,
                ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            if clicked > 0
                && let Some((command, _)) = commands.into_iter().nth(clicked as usize - 1)
            {
                let _ = actions.try_send(command);
            }
        }
    }
}

unsafe extern "system" fn window_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let state = data as *mut State;
    unsafe {
        if message == WM_NCDESTROY || message == UNINSTALL {
            RemoveWindowSubclass(hwnd, Some(window_message), id);
            let state = Box::from_raw(state);
            Shell_NotifyIconW(NIM_DELETE, &state.data(hwnd));
            DestroyIcon(state.icon);
        } else if (*state).taskbar != 0 && message == (*state).taskbar {
            (*state).register(hwnd);
            return 0;
        } else if message == CALLBACK {
            match (lparam as u32) & 0xffff {
                WM_CONTEXTMENU | WM_RBUTTONUP => (*state).menu(hwnd),
                NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP => {
                    let _ = (*state).actions.try_send(Command::Launcher);
                }
                _ => {}
            }
            return 0;
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

pub fn install(
    window: &Window,
    timer: Rc<RefCell<Option<Schedule>>>,
    plugin_entries: impl Fn() -> Vec<(Command, String)> + 'static,
) -> io::Result<async_channel::Receiver<Command>> {
    let artwork = include_bytes!("../../../../assets/pane.ico");
    let len = u32::from_le_bytes(artwork[14..18].try_into().expect("ICO entry size"));
    let offset = u32::from_le_bytes(artwork[18..22].try_into().expect("ICO entry offset")) as usize;
    let icon = unsafe {
        CreateIconFromResourceEx(
            artwork[offset..].as_ptr(),
            len,
            1,
            0x00030000,
            0,
            0,
            LR_DEFAULTCOLOR,
        )
    };
    if icon.is_null() {
        return Err(io::Error::last_os_error());
    }
    let (actions, events) = async_channel::unbounded();
    let hwnd = super::hwnd(window);
    let state = Box::new(State {
        icon,
        taskbar: unsafe { RegisterWindowMessageW(windows_sys::core::w!("TaskbarCreated")) },
        actions,
        timer,
        plugin_entries: Box::new(plugin_entries),
    });
    let state = Box::into_raw(state);
    unsafe {
        if SetWindowSubclass(hwnd, Some(window_message), 1, state as usize) == 0 {
            DestroyIcon(icon);
            drop(Box::from_raw(state));
            return Err(io::Error::other(
                "Could not install the notification area handler",
            ));
        }
        // Explorer can still be starting when Pane launches at sign-in.
        // The TaskbarCreated broadcast registers the icon when it is ready.
        (*state).register(hwnd);
    }
    Ok(events)
}

pub fn remove(window: &Window) {
    unsafe { SendMessageW(super::hwnd(window), UNINSTALL, 0, 0) };
}

pub fn notify(window: &Window, title: &str, text: &str) -> io::Result<()> {
    if title.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The plugin name contains a null character",
        ));
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: super::hwnd(window),
        uID: TRAY_ICON_ID,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    // Windows uses fixed-size, null-terminated UTF-16 fields for tray notifications.
    let title: Vec<_> = title.encode_utf16().collect();
    let text: Vec<_> = text.encode_utf16().collect();
    if title.len() >= data.szInfoTitle.len() || text.len() >= data.szInfo.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The notification title or message exceeds the Windows tray capacity",
        ));
    }
    data.szInfoTitle[..title.len()].copy_from_slice(&title);
    data.szInfo[..text.len()].copy_from_slice(&text);
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
        return Err(io::Error::other(
            "Windows could not submit the tray notification",
        ));
    }
    Ok(())
}
