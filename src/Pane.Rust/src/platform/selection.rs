use std::{io, path::PathBuf};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
    CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::{
    System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound},
    UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
    },
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Variant::VARIANT,
        UI::{
            Shell::{IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows},
            WindowsAndMessaging::{
                GA_ROOT, GUITHREADINFO, GetAncestor, GetClassNameW, GetGUIThreadInfo,
                GetWindowThreadProcessId,
            },
        },
    },
    core::Interface,
};

pub fn selected_text() -> windows::core::Result<Option<String>> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let text = read_text();
    unsafe { CoUninitialize() };
    text
}

#[derive(Clone, Copy)]
pub struct SelectionSource {
    pub window: usize,
    process: u32,
}

impl SelectionSource {
    pub fn foreground() -> Self {
        let window = super::foreground() as usize;
        let mut process = 0;
        if window != 0 {
            unsafe { GetWindowThreadProcessId(HWND(window as *mut _), Some(&mut process)) };
        }
        Self { window, process }
    }

    pub fn matches_foreground(self) -> bool {
        self.matches_window(super::foreground() as usize)
    }

    fn matches_window(self, current: usize) -> bool {
        if current != self.window {
            return false;
        }
        if current == 0 {
            return true;
        }
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(HWND(current as *mut _), Some(&mut process)) };
        process != 0 && self.process == process
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionAnchor {
    pub window: usize,
    control: usize,
    runtime_id: Option<Vec<i32>>,
}

impl SelectionAnchor {
    pub fn capture(window: usize) -> Option<Self> {
        let control = focused_control(window)?;
        let runtime_id = focused_runtime_id(window).ok().flatten();
        (focused_control(window) == Some(control)).then_some(Self {
            window,
            control,
            runtime_id,
        })
    }

    pub fn native_focus_matches(&self) -> bool {
        focused_control(self.window) == Some(self.control)
    }
}

fn focused_control(window: usize) -> Option<usize> {
    let target = HWND(window as *mut _);
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let thread = GetWindowThreadProcessId(target, None);
        if thread == 0 || GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndFocus.0.is_null()
        {
            return None;
        }
        (GetAncestor(info.hwndFocus, GA_ROOT) == target).then_some(info.hwndFocus.0 as usize)
    }
}

fn focused_runtime_id(window: usize) -> windows::core::Result<Option<Vec<i32>>> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let id = (|| unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let focused = automation.GetFocusedElement()?;
        let mut process = 0;
        GetWindowThreadProcessId(HWND(window as *mut _), Some(&mut process));
        if focused.CurrentProcessId()? as u32 != process {
            return Ok(None);
        }
        let array = focused.GetRuntimeId()?;
        if array.is_null() {
            return Ok(None);
        }
        let id = (|| {
            let first = SafeArrayGetLBound(array, 1)?;
            let last = SafeArrayGetUBound(array, 1)?;
            (first..=last)
                .map(|index| {
                    let mut component = 0i32;
                    SafeArrayGetElement(array, &index, (&mut component as *mut i32).cast())?;
                    Ok(component)
                })
                .collect::<windows::core::Result<Vec<_>>>()
        })();
        SafeArrayDestroy(array)?;
        id.map(Some)
    })();
    unsafe { CoUninitialize() };
    id
}

pub fn selected_text_with_copy(
    window: usize,
    clipboard_fallback: bool,
) -> crate::clipboard::Result<Option<String>> {
    if let Some(text) = selected_text()? {
        return Ok(Some(text));
    }
    if !clipboard_fallback {
        return Ok(None);
    }
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .ok_or_else(|| io::Error::other("The Pane executable has no parent directory"))?;
    type CopySelection =
        unsafe extern "C" fn(windows_sys::Win32::Foundation::HWND, *mut u16, i32) -> i32;
    let library = unsafe { libloading::Library::new(directory.join("Pane.Native.dll")) }?;
    let copy = unsafe { library.get::<CopySelection>(b"PaneSelection\0") }?;
    // The companion's existing selection ABI accepts a 32,768-unit buffer.
    // A full buffer is ambiguous, so report it rather than returning truncated text.
    let mut text = vec![0_u16; 32_768];
    let result = unsafe { copy(window as *mut _, text.as_mut_ptr(), text.len() as i32) };
    match result {
        0 => Ok(None),
        1 => {
            let length = text
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(text.len());
            if length >= text.len() - 1 {
                return Err(io::Error::other(
                    "The clipboard selection exceeds the native reader's capacity",
                )
                .into());
            }
            Ok(Some(String::from_utf16(&text[..length])?))
        }
        code => Err(io::Error::other(format!(
            "The clipboard selection could not be read ({code})"
        ))
        .into()),
    }
}

fn read_text() -> windows::core::Result<Option<String>> {
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let focused = automation.GetFocusedElement()?;
        let text: IUIAutomationTextPattern = match focused.GetCurrentPatternAs(UIA_TextPatternId) {
            Ok(text) => text,
            Err(error) if error.code() == windows::core::HRESULT(0x80004002_u32 as i32) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let ranges = text.GetSelection()?;
        let mut selection = Vec::new();
        for index in 0..ranges.Length()? {
            let value = ranges.GetElement(index)?.GetText(-1)?.to_string();
            if !value.trim().is_empty() {
                selection.push(value);
            }
        }
        Ok((!selection.is_empty()).then(|| selection.join("\r\n")))
    }
}

pub fn selected_files(window: usize) -> windows::core::Result<Vec<PathBuf>> {
    let window = HWND(window as *mut _);
    let class = class_name(window);
    if !matches!(
        class.as_str(),
        "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW"
    ) || editing_text(window)
    {
        return Ok(Vec::new());
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let result = explorer_files(window, matches!(class.as_str(), "Progman" | "WorkerW"));
    unsafe { CoUninitialize() };
    result
}

fn explorer_files(window: HWND, desktop: bool) -> windows::core::Result<Vec<PathBuf>> {
    use windows::Win32::UI::Shell::{SWC_DESKTOP, SWFO_NEEDDISPATCH};
    unsafe {
        let catalog: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        if desktop {
            let mut owner = 0;
            let dispatch = catalog.FindWindowSW(
                &VARIANT::from(0_i32),
                &VARIANT::default(),
                SWC_DESKTOP,
                &mut owner,
                SWFO_NEEDDISPATCH,
            )?;
            if owner as usize != window.0 as usize {
                return Ok(Vec::new());
            }
            let browser: IWebBrowser2 = dispatch.cast()?;
            return filesystem_selection(&browser);
        }
        for i in 0..catalog.Count()? {
            if let Ok(item) = catalog.Item(&VARIANT::from(i))
                && let Ok(browser) = item.cast::<IWebBrowser2>()
                && browser.HWND()?.0 as usize == window.0 as usize
            {
                return filesystem_selection(&browser);
            }
        }
        Ok(Vec::new())
    }
}

unsafe fn filesystem_selection(browser: &IWebBrowser2) -> windows::core::Result<Vec<PathBuf>> {
    unsafe {
        let folder: IShellFolderViewDual = browser.Document()?.cast()?;
        let items = folder.SelectedItems()?;
        let mut paths = Vec::new();
        for i in 0..items.Count()? {
            let path = PathBuf::from(items.Item(&VARIANT::from(i))?.Path()?.to_string());
            if !path.is_absolute() {
                return Ok(Vec::new());
            }
            paths.push(path);
        }
        Ok(paths)
    }
}

fn editing_text(window: HWND) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetGUIThreadInfo(GetWindowThreadProcessId(window, None), &mut info).is_err() {
            return false;
        }
        let class = class_name(info.hwndFocus);
        matches!(
            class.as_str(),
            "Edit"
                | "Microsoft.UI.Content.DesktopChildSiteBridge"
                | "Windows.UI.Composition.DesktopWindowContentBridge"
        ) || class.to_ascii_lowercase().contains("richedit")
            || (!info.hwndCaret.0.is_null() && GetAncestor(info.hwndCaret, GA_ROOT) == window)
    }
}

fn class_name(window: HWND) -> String {
    // Use the same class buffer as the native Explorer selection integration.
    let mut name = [0; 128];
    let len = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..len as usize])
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires Pane.Native.dll to create an isolated Windows desktop"]
    fn selection_anchor_detects_a_different_edit_in_the_same_window() {
        use std::ptr::null_mut;
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SW_SHOW, SendMessageW, ShowWindow, WS_CHILD,
                WS_POPUP, WS_VISIBLE,
            },
        };

        let path = std::env::var_os("PANE_TEST_MOUSE_NATIVE").unwrap();
        unsafe {
            let library = libloading::Library::new(path).unwrap();
            let enter = library
                .get::<unsafe extern "C" fn() -> i32>(b"PaneEnterTestDesktop\0")
                .unwrap();
            let leave = library
                .get::<unsafe extern "C" fn()>(b"PaneLeaveTestDesktop\0")
                .unwrap();
            assert_ne!(enter(), 0);
            struct Desktop(unsafe extern "C" fn());
            impl Drop for Desktop {
                fn drop(&mut self) {
                    unsafe { (self.0)() };
                }
            }
            let _desktop = Desktop(*leave);
            let parent = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                windows_sys::core::w!("Selection fixture"),
                WS_POPUP,
                100,
                100,
                400,
                160,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            );
            assert!(!parent.is_null());
            struct Window(windows_sys::Win32::Foundation::HWND);
            impl Drop for Window {
                fn drop(&mut self) {
                    unsafe { DestroyWindow(self.0) };
                }
            }
            let _window = Window(parent);
            let edit = |y| {
                CreateWindowExW(
                    0,
                    windows_sys::core::w!("EDIT"),
                    windows_sys::core::w!("same"),
                    WS_VISIBLE | WS_CHILD,
                    10,
                    y,
                    300,
                    24,
                    parent,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            let first = edit(10);
            let second = edit(52);
            assert!(!first.is_null() && !second.is_null());
            let source = super::SelectionSource {
                window: parent as usize,
                process: std::process::id(),
            };
            assert!(source.matches_window(parent as usize));
            assert!(!source.matches_window(first as usize));
            assert!(
                !super::SelectionSource {
                    process: 0,
                    ..source
                }
                .matches_window(parent as usize)
            );
            ShowWindow(parent, SW_SHOW);
            SetFocus(first);
            assert_eq!(GetFocus(), first);
            SendMessageW(first, 0x00B1, 0, 4);
            assert_eq!(SendMessageW(first, 0x00B0, 0, 0), 4 << 16);
            let anchor = super::SelectionAnchor::capture(parent as usize).unwrap();
            assert!(anchor.native_focus_matches());
            SetFocus(second);
            assert_eq!(GetFocus(), second);
            SendMessageW(second, 0x00B1, 0, 4);
            assert_eq!(SendMessageW(second, 0x00B0, 0, 0), 4 << 16);
            let new_anchor = super::SelectionAnchor::capture(parent as usize).unwrap();
            assert_eq!(anchor.window, new_anchor.window);
            assert_ne!(anchor, new_anchor);
            assert!(!anchor.native_focus_matches());
        }
    }

    #[test]
    #[ignore = "requires an Explorer window with a selected file fixture"]
    fn explorer_selection_returns_both_files_in_view_order() {
        let window = std::env::var("PANE_TEST_EXPLORER_WINDOW")
            .unwrap()
            .parse()
            .unwrap();
        let path = std::path::PathBuf::from(std::env::var_os("PANE_TEST_EXPLORER_DIR").unwrap());
        let selection = super::selected_files(window).unwrap();
        assert_eq!(selection, [path.join("01.txt"), path.join("02.txt")]);
    }
}
