use crate::{platform, settings::HotkeySpec, storage};
use std::{
    cell::RefCell,
    ffi::{OsString, c_void},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::core::PCWSTR;
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, RECT},
    UI::Input::KeyboardAndMouse::{MOD_CONTROL, MOD_SHIFT},
};

type Trigger = extern "system" fn(HWND, i32, i32, i32);
type EntryCallback = unsafe extern "system" fn(*const u16, *const u16, i32);
type DialogCallback = unsafe extern "system" fn(HWND, RECT, i32, *const u16, *const u16);
type Stop = unsafe extern "C" fn(*mut c_void);
type Apply =
    unsafe extern "C" fn(*mut c_void, i32, u32, u32, u32, u32, i32, Option<DialogCallback>, i32);
type Entries = unsafe extern "C" fn(*mut c_void, EntryCallback, i32);
type Jump = unsafe extern "C" fn(HWND, *const u16) -> i32;
type Auto = unsafe extern "C" fn(*mut c_void, HWND, *const u16) -> i32;
type Navigate = unsafe extern "C" fn(HWND, *const u16, *const u16, i32, HANDLE) -> i32;

#[derive(Clone)]
pub enum Event {
    Trigger {
        dialog: usize,
        menu: bool,
        automatic: bool,
        x: i32,
        y: i32,
    },
    Occupied(i32),
    Dialog(Option<Dialog>),
}

#[derive(Clone)]
pub struct Dialog {
    pub window: usize,
    pub bounds: RECT,
    pub foreground: bool,
    pub minimized: bool,
    pub save: bool,
    pub folders_only: bool,
    pub extensions: Option<Vec<String>>,
    pub app_name: String,
}

pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub recent: bool,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub automatic: bool,
    pub show_recent: bool,
    pub search: bool,
    pub filter_by_type: bool,
    pub open_on_enter: bool,
    pub menu_when_many: bool,
    pub jump_hotkey: HotkeySpec,
    pub menu_hotkey: HotkeySpec,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            automatic: false,
            show_recent: true,
            search: true,
            filter_by_type: true,
            open_on_enter: true,
            menu_when_many: false,
            jump_hotkey: HotkeySpec::new(MOD_CONTROL, u32::from(b'G')),
            menu_hotkey: HotkeySpec::new(MOD_CONTROL | MOD_SHIFT, u32::from(b'G')),
        }
    }
}

impl Settings {
    pub fn read(data: &Path) -> crate::storage::Result<Self> {
        match fs::read(data.join("folder-jump.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn write(self, data: &Path) -> crate::storage::Result<()> {
        fs::create_dir_all(data)?;
        storage::write_atomic(&data.join("folder-jump.json"), &serde_json::to_vec(&self)?)?;
        Ok(())
    }
}

pub struct Native {
    handle: usize,
    stop: Stop,
    apply: Apply,
    entries: Entries,
    jump: Jump,
    auto: Auto,
    navigate: Navigate,
    _library: libloading::Library,
}

static EVENTS: Mutex<Option<async_channel::Sender<Event>>> = Mutex::new(None);

impl Native {
    pub fn start() -> crate::storage::Result<(Self, async_channel::Receiver<Event>)> {
        let program = std::env::current_exe()?;
        let root = program
            .parent()
            .ok_or_else(|| io::Error::other("The Pane executable has no parent directory"))?;
        Self::start_from(&root.join("Pane.Native.dll"))
    }

    fn start_from(path: &Path) -> crate::storage::Result<(Self, async_channel::Receiver<Event>)> {
        type Start = unsafe extern "C" fn(Trigger) -> *mut c_void;
        let lib = unsafe { libloading::Library::new(path) }?;
        let (start, stop, apply, entries, jump, auto, navigate) = unsafe {
            (
                *lib.get::<Start>(b"PaneFolderJumpStart\0")?,
                *lib.get(b"PaneFolderJumpStop\0")?,
                *lib.get(b"PaneFolderJumpApplySearch\0")?,
                *lib.get(b"PaneFolderJumpEntriesFiltered\0")?,
                *lib.get(b"PaneFolderJumpTo\0")?,
                *lib.get(b"PaneFolderJumpAutoTo\0")?,
                *lib.get(b"PaneDialogNavigate\0")?,
            )
        };
        let (sender, receiver) = async_channel::unbounded();
        {
            let mut events = EVENTS
                .lock()
                .map_err(|_| io::Error::other("Folder jump callback is unavailable"))?;
            if events.is_some() {
                return Err(io::Error::other("Folder jump is already running").into());
            }
            *events = Some(sender);
        }
        let handle = unsafe { start(trigger) } as usize;
        if handle == 0 {
            EVENTS
                .lock()
                .map_err(|_| io::Error::other("Folder jump callback is unavailable"))?
                .take();
            return Err(io::Error::other("The native folder jump watcher could not start").into());
        }
        Ok((
            Self {
                handle,
                stop,
                apply,
                entries,
                jump,
                auto,
                navigate,
                _library: lib,
            },
            receiver,
        ))
    }

    pub fn configure(&self, settings: Settings) {
        unsafe {
            (self.apply)(
                self.handle as *mut _,
                i32::from(settings.enabled),
                settings.jump_hotkey.modifiers,
                settings.jump_hotkey.vk,
                settings.menu_hotkey.modifiers,
                settings.menu_hotkey.vk,
                i32::from(settings.automatic),
                (settings.enabled && settings.search).then_some(dialog_changed),
                i32::from(settings.filter_by_type),
            )
        };
    }

    pub fn entries(&self, recent: bool) -> Vec<Entry> {
        ENTRIES.with_borrow_mut(Vec::clear);
        unsafe { (self.entries)(self.handle as *mut _, receive_entry, i32::from(recent)) };
        ENTRIES.take()
    }

    pub fn jump(&self, window: usize, path: &Path, automatic: bool) -> io::Result<()> {
        let window = window as HWND;
        if platform::foreground() != window {
            return Err(io::Error::other("Return to the file dialog before jumping"));
        }
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let success = unsafe {
            if automatic {
                (self.auto)(self.handle as *mut _, window, wide.as_ptr())
            } else {
                (self.jump)(window, wide.as_ptr())
            }
        };
        if success != 0 {
            Ok(())
        } else {
            Err(io::Error::other(
                "The file dialog did not accept the directory",
            ))
        }
    }

    pub fn navigate(
        &self,
        dialog: &Dialog,
        path: &Path,
        folder: bool,
        open_file: bool,
        use_name: bool,
    ) -> io::Result<()> {
        let (directory, name) = if folder {
            (path, None)
        } else {
            (
                path.parent()
                    .ok_or_else(|| io::Error::other("The file has no parent directory"))?,
                if dialog.save && !use_name {
                    None
                } else {
                    path.file_name()
                },
            )
        };
        let wide: Vec<_> = directory.as_os_str().encode_wide().chain([0]).collect();
        let name = name.map(|name| name.encode_wide().chain([0]).collect::<Vec<_>>());
        let confirm = name.is_some() && !dialog.save && open_file;
        let accepted = unsafe {
            (self.navigate)(
                dialog.window as HWND,
                wide.as_ptr(),
                name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr()),
                i32::from(confirm),
                std::ptr::null_mut(),
            )
        };
        if accepted != 0 {
            Ok(())
        } else {
            Err(io::Error::other(
                "The file dialog did not accept the selection",
            ))
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe { (self.stop)(self.handle as *mut _) };
        if let Ok(mut sender) = EVENTS.lock() {
            sender.take();
        }
    }
}

extern "system" fn trigger(window: HWND, command: i32, x: i32, y: i32) {
    let event = match command {
        1..=3 => Event::Trigger {
            dialog: window as usize,
            menu: command == 2,
            automatic: command == 3,
            x,
            y,
        },
        10 => Event::Occupied(x),
        _ => return,
    };
    send_event(event);
}

unsafe extern "system" fn dialog_changed(
    window: HWND,
    bounds: RECT,
    flags: i32,
    content: *const u16,
    app: *const u16,
) {
    let dialog = (!window.is_null()).then(|| describe_dialog(window, bounds, flags, content, app));
    send_event(Event::Dialog(dialog));
}

fn describe_dialog(
    window: HWND,
    bounds: RECT,
    flags: i32,
    content: *const u16,
    app: *const u16,
) -> Dialog {
    let wide = PCWSTR(content);
    let app = PCWSTR(app);
    let filter = String::from_utf16_lossy(unsafe { wide.as_wide() });
    Dialog {
        window: window as usize,
        bounds,
        foreground: flags & 1 != 0,
        minimized: flags & 2 != 0,
        save: flags & 4 != 0,
        folders_only: flags & 8 != 0,
        extensions: extensions(&filter),
        app_name: String::from_utf16_lossy(unsafe { app.as_wide() }),
    }
}

fn extensions(filter: &str) -> Option<Vec<String>> {
    static EXTENSIONS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\*\.([a-zA-Z0-9_+.-]+|\*)").expect("file type pattern")
    });
    let values = EXTENSIONS
        .captures_iter(filter)
        .map(|value| value[1].to_ascii_lowercase())
        .collect::<Vec<_>>();
    (!values.is_empty() && !values.iter().any(|value| value == "*")).then_some(values)
}

fn send_event(event: Event) {
    if let Ok(events) = EVENTS.lock()
        && let Some(sender) = &*events
    {
        let _ = sender.try_send(event);
    }
}

thread_local! {
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn receive_entry(path: *const u16, name: *const u16, recent: i32) {
    let path = PCWSTR(path);
    let name = PCWSTR(name);
    let path = PathBuf::from(OsString::from_wide(unsafe { path.as_wide() }));
    let name = String::from_utf16_lossy(unsafe { name.as_wide() });
    ENTRIES.with_borrow_mut(|items| {
        items.push(Entry {
            path,
            name,
            recent: recent != 0,
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the native component and a dedicated Explorer window"]
    fn explorer_folder_jump_watcher_reads_the_live_directory_and_can_disable() {
        let file = PathBuf::from(std::env::var_os("PANE_TEST_NATIVE_DLL").unwrap());
        let directory = PathBuf::from(std::env::var_os("PANE_TEST_EXPLORER_DIR").unwrap());
        let (native, _events) = Native::start_from(&file).unwrap();
        let diagnostics: libloading::Symbol<'_, unsafe extern "C" fn(*mut c_void) -> i32> =
            unsafe { native._library.get(b"PaneFolderJumpDiagnostics\0") }.unwrap();
        assert_ne!(unsafe { diagnostics(native.handle as *mut _) } & 0x3, 0);
        let entries = native.entries(false);
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == directory && !entry.recent)
        );
        native.configure(Settings {
            enabled: false,
            ..Settings::default()
        });
        assert_eq!(unsafe { diagnostics(native.handle as *mut _) }, 0);
    }
}
