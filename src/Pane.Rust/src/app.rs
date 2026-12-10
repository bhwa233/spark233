pub(crate) mod card_workspace;
pub(crate) mod chrome;
pub(crate) mod desktop_cards_view;
mod folder_jump_view;
pub(crate) use folder_jump_view::dialog_search_opens_files;
pub(crate) mod note_capsules;
pub(crate) mod note_cards;
pub(crate) mod note_reminders;
pub(crate) mod plugin_views;
pub(crate) mod screenshot_cards;
pub(crate) mod settings_view;
mod tray_menu;
pub(crate) mod window_host;

use crate::{
    ai_panel::AiPanel,
    clipboard,
    clipboard_panel::{Command, HistoryPanel},
    dictionary_panel::DictionaryPanel,
    file_panel::FilePanel,
    launcher, notes,
    notes_panel::{Command as NoteCommand, NotesPanel, Response as NoteResponse},
    platform,
    screenshot_panel::ScreenshotPanel,
    traffic_panel::{Monitor as TrafficMonitor, TrafficPanel},
    translation_panel::TranslationPanel,
    ui, win_v,
    words_panel::{Source as WordsSource, WordsPanel},
};
use gpui_kit::*;
use std::{cell::RefCell, rc::Rc};
use window_host::{Mode, WindowHost};

actions!(pane, [Quit]);

struct WordsWindow(AnyWindowHandle, WeakEntity<WordsPanel>);

impl Global for WordsWindow {}

struct LauncherWindow(AnyWindowHandle, WeakEntity<ui::Launcher>);

impl Global for LauncherWindow {}

struct NotesWindow(AnyWindowHandle, WeakEntity<NotesPanel>);
impl Global for NotesWindow {}

struct HostState(crate::settings::HostSettings);
impl Global for HostState {}

struct WindowProbe(bool);
impl Global for WindowProbe {}

struct AppHotkeys(Vec<(platform::Hotkey, Task<()>)>);
impl Global for AppHotkeys {}

#[derive(Default)]
struct AuxHotkeys {
    words: Option<(platform::Hotkey, Task<()>)>,
    screenshots: Option<(platform::Hotkey, Task<()>)>,
    screenshot_history: Option<(platform::Hotkey, Task<()>)>,
    desktop_cards: Option<(platform::Hotkey, Task<()>)>,
    modifier: Option<(platform::modifier_hotkeys::ModifierHotkeys, Task<()>)>,
}
impl Global for AuxHotkeys {}

#[derive(Default)]
struct PendingUpdate(Option<crate::updates::ReleaseInfo>);
impl Global for PendingUpdate {}

#[derive(Default)]
struct PendingInstall(Option<(std::path::PathBuf, std::path::PathBuf)>);
impl Global for PendingInstall {}

type BackupToRestore = tempfile::TempPath;

struct BackupRestore {
    requested: Option<BackupToRestore>,
    after_exit: Rc<RefCell<Option<BackupToRestore>>>,
}
impl Global for BackupRestore {}

pub(crate) fn pending_update(cx: &App) -> Option<crate::updates::ReleaseInfo> {
    cx.try_global::<PendingUpdate>().and_then(|u| u.0.clone())
}

struct TrayState {
    owner: AnyWindowHandle,
    clipboard: (AnyWindowHandle, WeakEntity<HistoryPanel>),
    notes: (AnyWindowHandle, WeakEntity<NotesPanel>),
    installed: bool,
    listener: Option<Task<()>>,
}
impl Global for TrayState {}

struct RecentClipboard {
    entry: clipboard::Entry,
    at: std::time::Instant,
}

#[derive(Default)]
struct RecentClipboardSlot(Option<RecentClipboard>);
impl Global for RecentClipboardSlot {}

pub(crate) fn host_settings(cx: &App) -> crate::settings::HostSettings {
    cx.try_global::<HostState>()
        .map(|s| s.0.clone())
        .unwrap_or_default()
}

fn bind_launcher_hotkey(
    spec: crate::settings::HotkeySpec,
    enabled: bool,
    cx: &mut App,
) -> Result<(), String> {
    let Some(LauncherWindow(window, view)) = cx.try_global::<LauncherWindow>() else {
        return Ok(());
    };
    let (window, view) = (*window, view.clone());
    WindowHost::rebind_hotkey(window, None, None, cx);
    if !enabled {
        let _ = window.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
        return Ok(());
    }
    if spec.double_tap_key().is_some() {
        return Ok(());
    }
    let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
        crate::i18n::tr_format!(
            "无法注册快捷键 {}：{error}",
            "Could not register {}: {error}",
            spec.format()
        )
    })?;
    let listen = cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            let result = window.update(cx, |_, window, cx| {
                toggle_launcher_hotkey(window, &view, cx);
            });
            if result.is_err() {
                break;
            }
        }
    });
    WindowHost::rebind_hotkey(window, Some(hotkey), Some(listen), cx);
    Ok(())
}

fn toggle_launcher_hotkey(window: &mut Window, view: &WeakEntity<ui::Launcher>, cx: &mut App) {
    if platform::visible(window) && platform::has_foreground(window) {
        WindowHost::hide(window, cx, true);
    } else {
        show_launcher(window, view, true, cx);
    }
}

fn bind_clipboard_hotkey(
    spec: crate::settings::HotkeySpec,
    enabled: bool,
    cx: &mut App,
) -> Result<(), String> {
    let Some(ClipboardWindow(window, view)) = cx.try_global::<ClipboardWindow>() else {
        return Ok(());
    };
    let (window, view) = (*window, view.clone());
    WindowHost::rebind_hotkey(window, None, None, cx);
    if !enabled {
        let _ = window.update(cx, |_, window, cx| {
            WindowHost::hide(window, cx, false);
            let _ = view.update(cx, |view, cx| {
                view.configure_win_v(win_v::Action::Disable, cx)
            });
        });
        return Ok(());
    }
    if spec.double_tap_key().is_some() {
        return Ok(());
    }
    let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
        crate::i18n::tr_format!(
            "无法注册快捷键 {}：{error}",
            "Could not register {}: {error}",
            spec.format()
        )
    })?;
    let task = watch_clipboard_hotkey(window, view, presses, cx);
    WindowHost::rebind_hotkey(window, Some(hotkey), Some(task), cx);
    Ok(())
}

fn bind_notes_hotkey(
    spec: crate::settings::HotkeySpec,
    enabled: bool,
    cx: &mut App,
) -> Result<(), String> {
    let Some(NotesWindow(window, view)) = cx.try_global::<NotesWindow>() else {
        return Ok(());
    };
    let (window, view) = (*window, view.clone());
    WindowHost::rebind_hotkey(window, None, None, cx);
    if !enabled {
        let _ = window.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
        return Ok(());
    }
    let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
        crate::i18n::tr_format!(
            "无法注册快捷键 {}：{error}",
            "Could not register {}: {error}",
            spec.format()
        )
    })?;
    let task = cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            if window
                .update(cx, |_, window, cx| {
                    if platform::visible(window) {
                        let _ = view.update(cx, |view, cx| view.request_close(window, cx));
                    } else {
                        WindowHost::show(window, cx);
                    }
                })
                .is_err()
            {
                break;
            }
        }
    });
    WindowHost::rebind_hotkey(window, Some(hotkey), Some(task), cx);
    Ok(())
}

fn bind_words_hotkey(
    spec: Option<crate::settings::HotkeySpec>,
    enabled: bool,
    cx: &mut App,
) -> Result<(), String> {
    if cx.has_global::<AuxHotkeys>() {
        cx.global_mut::<AuxHotkeys>().words = None;
    }
    if !enabled {
        if let Some(WordsWindow(window, _)) = cx.try_global::<WordsWindow>() {
            let window = *window;
            let _ = window.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
        }
        return Ok(());
    }
    let Some(spec) = spec.filter(|spec| spec.double_tap_key().is_none()) else {
        return Ok(());
    };
    let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
        crate::i18n::tr_format!(
            "无法注册快捷键 {}：{error}",
            "Could not register {}: {error}",
            spec.format()
        )
    })?;
    let task = cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            cx.update(load_words_from_foreground);
        }
    });
    cx.global_mut::<AuxHotkeys>().words = Some((hotkey, task));
    Ok(())
}

fn load_words_from_foreground(cx: &mut App) {
    if let Ok((window, view)) = ensure_words_window(cx) {
        let _ = window.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| {
                view.load(WordsSource::ForegroundSelection, window, cx)
            });
        });
    }
}

fn bind_modifier_hotkeys(
    launcher: crate::settings::HotkeySpec,
    settings: &crate::settings::HostSettings,
    cx: &mut App,
) -> Result<(), String> {
    use crate::settings::ModuleId;
    let keys = [
        (ModuleId::Launcher, Some(launcher)),
        (ModuleId::Clipboard, Some(settings.hotkeys.clipboard)),
        (ModuleId::Words, settings.hotkeys.words),
    ]
    .map(|(module, spec)| {
        spec.filter(|_| settings.module_enabled(module))
            .and_then(crate::settings::HotkeySpec::double_tap_key)
            .unwrap_or(0)
    });
    if cx.global::<AuxHotkeys>().modifier.is_none() {
        if keys == [0; 3] {
            return Ok(());
        }
        let owner = cx.global::<LauncherWindow>().0;
        let (binding, presses) = owner
            .update(cx, |_, window, _| {
                platform::modifier_hotkeys::ModifierHotkeys::listen(window)
            })
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        let task = cx.spawn(async move |cx| {
            while let Ok(press) = presses.recv().await {
                cx.update(|cx| {
                    let action = cx
                        .global::<AuxHotkeys>()
                        .modifier
                        .as_ref()
                        .and_then(|(binding, _)| binding.action(press));
                    match action {
                        Some(ModuleId::Launcher) => {
                            let LauncherWindow(window, view) = cx.global::<LauncherWindow>();
                            let (window, view) = (*window, view.clone());
                            let _ = window.update(cx, |_, window, cx| {
                                toggle_launcher_hotkey(window, &view, cx)
                            });
                        }
                        Some(ModuleId::Clipboard) => {
                            let ClipboardWindow(window, view) = cx.global::<ClipboardWindow>();
                            let (window, view) = (*window, view.clone());
                            let _ = window.update(cx, |_, window, cx| {
                                toggle_clipboard_hotkey(window, &view, cx)
                            });
                        }
                        Some(ModuleId::Words) => load_words_from_foreground(cx),
                        _ => {}
                    }
                });
            }
        });
        cx.global_mut::<AuxHotkeys>().modifier = Some((binding, task));
        cx.on_app_quit(|cx| {
            cx.global_mut::<AuxHotkeys>().modifier = None;
            std::future::ready(())
        })
        .detach();
    }
    if let Some((binding, _)) = &mut cx.global_mut::<AuxHotkeys>().modifier {
        binding
            .bind(keys, settings.hotkeys.pause_double_tap_in_fullscreen)
            .map_err(|error| {
                crate::i18n::tr_format!(
                    "无法注册修饰键双击快捷键：{error}",
                    "Could not register modifier double-tap hotkeys: {error}"
                )
            })?;
    }
    Ok(())
}

fn bind_screenshots_hotkey(
    spec: crate::settings::HotkeySpec,
    enabled: bool,
    cx: &mut App,
) -> Result<(), String> {
    if cx.has_global::<AuxHotkeys>() {
        cx.global_mut::<AuxHotkeys>().screenshots = None;
    }
    if !enabled {
        if let Some(ScreenshotWindow(window, _)) = cx.try_global::<ScreenshotWindow>() {
            let window = *window;
            let _ = window.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
        }
        return Ok(());
    }
    let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
        crate::i18n::tr_format!(
            "无法注册快捷键 {}：{error}",
            "Could not register {}: {error}",
            spec.format()
        )
    })?;
    let task = cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            let target = cx.update(|cx| ensure_screenshots_window(cx).ok());
            let Some((window, view)) = target else {
                continue;
            };
            let _ = window.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| view.capture(None, window, cx));
            });
        }
    });
    cx.global_mut::<AuxHotkeys>().screenshots = Some((hotkey, task));
    Ok(())
}

fn bind_screenshot_history_hotkey(
    spec: crate::settings::HotkeySpec,
    enabled: bool,
    cx: &mut App,
) -> Result<(), String> {
    if !enabled {
        return Ok(());
    }
    let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
        crate::i18n::tr_format!(
            "无法注册截图历史快捷键（{}）：{error}",
            "Could not register screenshot history ({}) {error}",
            spec.format()
        )
    })?;
    let task = cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            cx.update(open_screenshot_history);
        }
    });
    cx.global_mut::<AuxHotkeys>().screenshot_history = Some((hotkey, task));
    Ok(())
}

fn bind_aux_hotkeys(hotkeys: &crate::settings::HotkeysConfig, cx: &mut App) {
    let probe = cx.try_global::<WindowProbe>().is_some_and(|p| p.0);
    if !cx.has_global::<AuxHotkeys>() {
        cx.set_global(AuxHotkeys::default());
    }
    // Drop old hotkeys before registering new ones so overlapping rebinds succeed.
    cx.global_mut::<AuxHotkeys>().desktop_cards = None;

    if !probe && let Ok((hk, presses)) = platform::Hotkey::register_spec(hotkeys.desktop_cards) {
        let task = cx.spawn(async move |cx| {
            while presses.recv().await.is_ok() {
                cx.update(desktop_cards_view::open_overview);
            }
        });
        cx.global_mut::<AuxHotkeys>().desktop_cards = Some((hk, task));
    }
}

fn show_launcher(
    window: &mut Window,
    view: &WeakEntity<ui::Launcher>,
    auto_attach: bool,
    cx: &mut App,
) {
    if !platform::visible(window) {
        let hidden_at = WindowHost::launcher_hidden_at(window, cx);
        let _ = view.update(cx, |view, cx| {
            view.prepare_open(hidden_at, window, cx);
            if auto_attach
                && host_settings(cx).module_enabled(crate::settings::ModuleId::Clipboard)
                && let Some(recent) = cx.global::<RecentClipboardSlot>().0.as_ref()
                && recent.at.elapsed()
                    < std::time::Duration::from_secs(view.auto_attach_seconds(cx))
            {
                view.use_clipboard_entry(recent.entry.clone(), false, window, cx);
            }
        });
    }
    WindowHost::show(window, cx);
    let _ = view.update(cx, |view, cx| view.focus(window, cx));
}

pub(crate) fn reload_app_hotkeys(cx: &mut App) {
    // Release previous app hotkeys before re-registering.
    if cx.has_global::<AppHotkeys>() {
        cx.global_mut::<AppHotkeys>().0.clear();
    } else {
        cx.set_global(AppHotkeys(Vec::new()));
    }
    if cx
        .try_global::<HotkeyRecording>()
        .is_some_and(|state| state.0)
    {
        return;
    }
    let Ok(dir) = clipboard::data_directory() else {
        return;
    };
    let Ok(state) = launcher::LauncherState::read(&dir) else {
        return;
    };
    if state.app_hotkeys.is_empty() {
        return;
    }
    let shortcuts = cx
        .try_global::<LauncherWindow>()
        .and_then(|lw| lw.1.upgrade())
        .map(|view| view.read(cx).shortcuts_map(cx))
        .unwrap_or_default();
    let mut active = Vec::new();
    for binding in state.app_hotkeys {
        let target = shortcuts
            .get(&binding.app_id)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(binding.app_id);
        if let Ok((hk, presses)) = platform::Hotkey::register_spec(binding.spec) {
            let task = cx.spawn(async move |_| {
                while presses.recv().await.is_ok() {
                    let _ = platform::host::open_target(&target, None, false);
                }
            });
            active.push((hk, task));
        }
    }
    cx.global_mut::<AppHotkeys>().0 = active;
}

#[derive(Default)]
struct HotkeyRecording(bool);
impl Global for HotkeyRecording {}

fn release_host_hotkeys(cx: &mut App) {
    // Drop all current bindings before re-registering so swapping two hotkeys never self-conflicts.
    for handle in [
        cx.try_global::<LauncherWindow>().map(|w| w.0),
        cx.try_global::<ClipboardWindow>().map(|w| w.0),
        cx.try_global::<NotesWindow>().map(|w| w.0),
        cx.try_global::<WordsWindow>().map(|w| w.0),
        cx.try_global::<ScreenshotWindow>().map(|w| w.0),
    ]
    .into_iter()
    .flatten()
    {
        WindowHost::rebind_hotkey(handle, None, None, cx);
    }
    if cx.has_global::<AuxHotkeys>() {
        let aux = cx.global_mut::<AuxHotkeys>();
        aux.words = None;
        aux.screenshots = None;
        aux.screenshot_history = None;
        aux.desktop_cards = None;
    }
}

fn bind_host_hotkeys(settings: &crate::settings::HostSettings, cx: &mut App) -> Vec<String> {
    use crate::settings::ModuleId;
    if cx
        .try_global::<HotkeyRecording>()
        .is_some_and(|state| state.0)
    {
        return Vec::new();
    }
    release_host_hotkeys(cx);
    let probe = cx.try_global::<WindowProbe>().is_some_and(|p| p.0);
    let launcher_spec = if probe {
        crate::settings::HotkeySpec::new(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL
                | windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_ALT
                | windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_SHIFT,
            u32::from(b'R'),
        )
    } else {
        settings.hotkeys.launcher
    };
    let mut warnings = Vec::new();
    if let Err(e) = bind_launcher_hotkey(
        launcher_spec,
        settings.module_enabled(ModuleId::Launcher),
        cx,
    ) {
        warnings.push(e);
    }
    if let Err(e) = bind_clipboard_hotkey(
        settings.hotkeys.clipboard,
        settings.module_enabled(ModuleId::Clipboard),
        cx,
    ) {
        warnings.push(e);
    }
    if let Err(e) = bind_notes_hotkey(
        settings.hotkeys.notes,
        settings.module_enabled(ModuleId::Notes),
        cx,
    ) {
        warnings.push(e);
    }
    if let Err(e) = bind_words_hotkey(
        settings.hotkeys.words,
        settings.module_enabled(ModuleId::Words),
        cx,
    ) {
        warnings.push(e);
    }
    if let Err(error) = bind_modifier_hotkeys(launcher_spec, settings, cx) {
        warnings.push(error);
    }
    if let Err(e) = bind_screenshots_hotkey(
        settings.hotkeys.screenshots,
        settings.module_enabled(ModuleId::Screenshots),
        cx,
    ) {
        warnings.push(e);
    }
    bind_aux_hotkeys(&settings.hotkeys, cx);
    if let Err(error) = bind_screenshot_history_hotkey(
        settings.hotkeys.screenshot_history,
        settings.module_enabled(ModuleId::Screenshots),
        cx,
    ) {
        warnings.push(error);
    }

    warnings
}

pub(super) fn set_hotkey_recording(recording: bool, cx: &mut App) -> Result<(), String> {
    cx.set_global(HotkeyRecording(recording));
    if recording {
        release_host_hotkeys(cx);
        if let Some((modifier, _)) = &mut cx.global_mut::<AuxHotkeys>().modifier {
            // The native entry point stops the worker when all three keys are zero.
            let _ = modifier.bind([0; 3], false);
        }
    }
    let warnings = if recording {
        Vec::new()
    } else {
        bind_host_hotkeys(&host_settings(cx), cx)
    };
    reload_app_hotkeys(cx);
    if warnings.is_empty() {
        Ok(())
    } else {
        Err(warnings.join("; "))
    }
}

pub(crate) fn apply_host_settings(
    settings: crate::settings::HostSettings,
    queue_sync: bool,
    cx: &mut App,
) -> Result<(), String> {
    use crate::settings::ModuleId;
    let dir = clipboard::data_directory().map_err(|e| e.to_string())?;
    settings.save(&dir).map_err(|e| e.to_string())?;
    if queue_sync
        && crate::sync::StoredCredentials::read(&dir)
            .ok()
            .flatten()
            .is_some()
        && let Ok(mut store) = crate::sync::SyncStore::open(&dir)
        && let Ok(payload) = serde_json::to_string(&settings.sync_allowlist())
    {
        let _ = store.enqueue_record("setting", "host", "general", Some(&payload), false);
    }
    crate::i18n::set_language(settings.language);
    cx.refresh_windows();
    cx.set_global(HostState(settings.clone()));
    WindowHost::apply_appearance(&settings, cx);
    sync_tray_visibility(settings.show_tray_icon, cx);
    card_workspace::refresh_trigger(cx);

    let warnings = bind_host_hotkeys(&settings, cx);
    folder_jump_view::set_module_enabled(settings.module_enabled(ModuleId::FolderJump), cx);

    if !settings.module_enabled(ModuleId::Traffic)
        && let Some(traffic) = cx.try_global::<Traffic>()
    {
        let windows = {
            let m = traffic.0.read(cx);
            [m.detail, m.card]
        };
        for h in windows.into_iter().flatten() {
            let _ = h.update(cx, |_, window, _| window.remove_window());
        }
    }
    if !settings.module_enabled(ModuleId::Ai) {
        if let Some(AiWindow(h, _)) = cx.try_global::<AiWindow>() {
            let h = *h;
            let _ = h.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
        }
        if let Some(TranslationWindow(h, _)) = cx.try_global::<TranslationWindow>() {
            let h = *h;
            let _ = h.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
        }
    }

    reload_launcher_state(cx);
    reload_app_hotkeys(cx);
    if warnings.is_empty() {
        Ok(())
    } else {
        Err(warnings.join("; "))
    }
}

pub(crate) fn open_settings(cx: &mut App) {
    settings_view::open(cx);
}

pub(crate) fn reload_launcher_state(cx: &mut App) {
    if let Some(LauncherWindow(handle, view)) = cx.try_global::<LauncherWindow>() {
        let (handle, view) = (*handle, view.clone());
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |launcher, cx| launcher.reload_state(window, cx));
        });
    }
}

pub(crate) fn launcher_catalog(cx: &App) -> Option<Entity<ui::Launcher>> {
    cx.try_global::<LauncherWindow>()?.1.upgrade()
}

pub(crate) fn reload_launcher_plugins(cx: &mut App) {
    if let Some(LauncherWindow(handle, view)) = cx.try_global::<LauncherWindow>() {
        let (handle, view) = (*handle, view.clone());
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |launcher, cx| launcher.reload_plugins(window, cx));
        });
    }
}

pub(crate) fn launcher_text(text: String, cx: &mut App) {
    let Some(LauncherWindow(handle, view)) = cx.try_global::<LauncherWindow>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            if !platform::visible(window) {
                show_launcher(window, &view, false, cx);
            }
            let _ = view.update(cx, |view, cx| view.attach_text(text, window, cx));
        });
    });
}

pub(crate) fn clipboard_over_launcher(cx: &App) -> bool {
    WindowHost::clipboard_over_launcher(cx)
}

pub(crate) fn dismiss_launcher_if_blurred(cx: &mut App) {
    let Some(LauncherWindow(handle, view)) = cx.try_global::<LauncherWindow>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.dismiss_if_blurred(window, cx));
        });
    });
}

pub(crate) fn use_launcher_clipboard_entry(
    entry: crate::clipboard::Entry,
    clipboard: &Window,
    cx: &mut App,
) {
    let Some(LauncherWindow(handle, view)) = cx.try_global::<LauncherWindow>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    let previous = WindowHost::previous(clipboard, cx);
    let fill_short_query = clipboard_over_launcher(cx);
    dismiss(clipboard, cx, true);
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            if !platform::visible(window) {
                show_launcher(window, &view, false, cx);
                if let Some(previous) = previous.filter(|&hwnd| hwnd != platform::hwnd(window)) {
                    WindowHost::set_previous(handle, Some(previous), cx);
                }
            }
            let _ = view.update(cx, |view, cx| {
                view.use_clipboard_entry(entry, fill_short_query, window, cx)
            });
        });
    });
}

pub(crate) fn open_clipboard_from_launcher(launcher: &Window, cx: &mut App) {
    let Some(ClipboardWindow(handle, _)) = cx.try_global::<ClipboardWindow>() else {
        return;
    };
    let handle = *handle;
    let previous = WindowHost::previous(launcher, cx);
    WindowHost::hide(launcher, cx, true);
    let _ = handle.update(cx, |_, clipboard, cx| {
        WindowHost::show(clipboard, cx);
        WindowHost::set_previous(handle, previous, cx);
    });
}

pub(crate) fn open_note_from_launcher(id: i64, cx: &mut App) {
    open_note(id, cx);
}

pub(crate) fn save_attachment_note(
    text: String,
    desktop: bool,
    cx: &mut App,
) -> Result<(), String> {
    let notes = cx
        .global::<NotesWindow>()
        .1
        .upgrade()
        .ok_or("The notes service is unavailable")?;
    let commands = notes.read(cx).card_commands();
    let (reply, receipt) = async_channel::bounded(1);
    commands
        .try_send(NoteCommand::CreateNote(
            notes::Draft {
                body: text,
                ..Default::default()
            },
            reply,
        ))
        .map_err(|error| error.to_string())?;
    cx.spawn(async move |cx| {
        let result = receipt
            .recv()
            .await
            .map_err(|error| error.to_string())
            .and_then(|result| result.map_err(|error| error.to_string()));
        cx.update(|cx| {
            let result = result.and_then(|note| {
                if desktop {
                    note_cards::display(note, None, None, commands, cx)?;
                }
                Ok(())
            });
            if let Err(error) = result {
                platform::startup_error(error, cx).detach();
            }
        });
    })
    .detach();
    Ok(())
}

pub(crate) fn run_builtin_action(
    action: crate::launcher::commands::PaneBuiltinAction,
    cx: &mut App,
) {
    use crate::launcher::commands::PaneBuiltinAction as A;
    match action {
        A::OpenNotes => {
            if let Some(NotesWindow(handle, _)) = cx.try_global::<NotesWindow>() {
                let handle = *handle;
                let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
            }
        }
        A::NewDesktopNote => {
            let NotesWindow(_, view) = cx.global::<NotesWindow>();
            if let Some(view) = view.upgrade() {
                let commands = view.read(cx).card_commands();
                if let Err(error) = note_cards::new_draft(commands, cx) {
                    platform::startup_error(error, cx).detach();
                }
            }
        }
        A::OpenClipboard => {
            if let Some(ClipboardWindow(handle, _)) = cx.try_global::<ClipboardWindow>() {
                let handle = *handle;
                let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
            }
        }
        A::OpenSettings => open_settings(cx),
        A::OpenLauncher => {
            let LauncherWindow(handle, view) = cx.global::<LauncherWindow>();
            let (handle, view) = (*handle, view.clone());
            let _ = handle.update(cx, |_, window, cx| show_launcher(window, &view, true, cx));
        }
        A::DesktopCardsOverview => desktop_cards_view::open_overview(cx),
        A::CardDesktop => card_workspace::open(cx),
        A::CaptureScreenshot => open_screenshot_history(cx),
        A::OpenTraffic => show_traffic(cx),
        A::OpenDictionary => open_dictionary(None, cx),
    }
}

struct ClipboardWindow(AnyWindowHandle, WeakEntity<HistoryPanel>);
impl Global for ClipboardWindow {}

fn report_note_error(error: String, cx: &mut App) {
    if let Some(NotesWindow(_, view)) = cx.try_global::<NotesWindow>() {
        let view = view.clone();
        let _ = view.update(cx, |view, cx| view.card_error(error, cx));
    }
}

fn open_note(id: i64, cx: &mut App) {
    if note_cards::focus(id, cx) {
        return;
    }
    open_note_manager(id, cx);
}

fn open_note_manager(id: i64, cx: &mut App) {
    let NotesWindow(handle, view) = cx.global::<NotesWindow>();
    let (handle, view) = (*handle, view.clone());
    let _ = handle.update(cx, |_, window, cx| {
        WindowHost::show(window, cx);
        let _ = view.update(cx, |view, cx| view.open_note(id, window, cx));
    });
}

struct FileSearchWindow(AnyWindowHandle, WeakEntity<FilePanel>);

impl Global for FileSearchWindow {}

struct AiWindow(AnyWindowHandle, WeakEntity<AiPanel>);

impl Global for AiWindow {}

pub(crate) fn open_ai_settings(cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(AiWindow(handle, view)) = cx.try_global::<AiWindow>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| view.reload(window, cx));
                })
                .is_ok()
            {
                return;
            }
        }
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            titlebar: None,
            show: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(620.), px(560.)),
                cx,
            ))),
            window_min_size: Some(size(px(480.), px(420.))),
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 AI Settings");
            cx.new(|cx| AiPanel::new(window, cx))
        }) {
            Ok((handle, view)) => {
                cx.set_global(AiWindow(handle, view.downgrade()));
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

type LauncherHandoff = (
    AnyWindowHandle,
    Option<windows_sys::Win32::Foundation::HWND>,
);

struct DictionaryWindow(AnyWindowHandle, WeakEntity<DictionaryPanel>);

impl Global for DictionaryWindow {}

struct TranslationWindow(AnyWindowHandle, WeakEntity<TranslationPanel>);

impl Global for TranslationWindow {}

pub(crate) fn open_translation(text: Option<String>, cx: &mut App) {
    show_translation(text, None, cx);
}

pub(crate) fn continue_launcher_translation(text: String, launcher: &Window, cx: &mut App) {
    show_translation(
        Some(text),
        Some((launcher.window_handle(), WindowHost::previous(launcher, cx))),
        cx,
    );
}

fn show_translation(text: Option<String>, launcher: Option<LauncherHandoff>, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(TranslationWindow(handle, view)) = cx.try_global::<TranslationWindow>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| view.show(text.clone(), window, cx));
                })
                .is_ok()
            {
                WindowHost::finish_launcher_handoff(launcher, handle, cx);
                return;
            }
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(760.), px(460.)),
                cx,
            ))),
            window_min_size: Some(size(px(560.), px(340.))),
            titlebar: None,
            kind: WindowKind::PopUp,
            show: true,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 Translate");
            cx.new(|cx| {
                let mut view = TranslationPanel::new(window, cx);
                view.show(text, window, cx);
                view
            })
        }) {
            Ok((handle, view)) => {
                cx.set_global(TranslationWindow(handle, view.downgrade()));
                WindowHost::finish_launcher_handoff(launcher, handle, cx);
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(crate) fn open_dictionary(text: Option<String>, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(DictionaryWindow(handle, view)) = cx.try_global::<DictionaryWindow>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| view.show(text.clone(), window, cx));
                })
                .is_ok()
            {
                return;
            }
        }
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            titlebar: None,
            show: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(655.), px(390.)),
                cx,
            ))),
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 Dictionary");
            cx.new(|cx| {
                let mut view = DictionaryPanel::new(window, cx);
                view.show(text, window, cx);
                view
            })
        }) {
            Ok((handle, view)) => cx.set_global(DictionaryWindow(handle, view.downgrade())),
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(crate) fn show_files_error(window: &mut Window, cx: &mut App) {
    WindowHost::show(window, cx);
}

pub(crate) fn open_file_search(query: String, launcher: &Window, cx: &mut App) {
    WindowHost::hide(launcher, cx, true);
    show_file_search(query, None, cx);
}

fn show_file_search(query: String, dialog: Option<crate::file_panel::DialogTarget>, cx: &mut App) {
    cx.defer(move |cx| {
        let existing = cx
            .try_global::<FileSearchWindow>()
            .map(|entry| (entry.0, entry.1.clone()));
        if let Some((handle, view)) = existing
            && handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| {
                        view.search(&query, dialog.clone(), window, cx)
                    });
                })
                .is_ok()
        {
            return;
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(880.), px(580.)),
                cx,
            ))),
            window_min_size: Some(size(px(640.), px(420.))),
            titlebar: None,
            kind: WindowKind::PopUp,
            show: false,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 Files");
            cx.new(|cx| {
                let mut view = FilePanel::new(window, cx);
                view.search(&query, dialog, window, cx);
                view
            })
        }) {
            Ok((handle, view)) => {
                cx.set_global(FileSearchWindow(handle, view.downgrade()));
                let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

struct ScreenshotWindow(AnyWindowHandle, WeakEntity<ScreenshotPanel>);

impl Global for ScreenshotWindow {}

struct Traffic(Entity<TrafficMonitor>);

impl Global for Traffic {}

pub fn run(
    hidden: bool,
    window_probe: bool,
    restore_notice: Option<String>,
) -> Option<BackupToRestore> {
    let restored_on_exit = Rc::new(RefCell::new(None));
    let after_exit = restored_on_exit.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::bind_keys(cx);
            let initial_host = clipboard::data_directory()
                .ok()
                .and_then(|d| crate::settings::HostSettings::read(&d).ok())
                .unwrap_or_default();
            crate::i18n::set_language(initial_host.language);
            cx.set_global(HostState(initial_host.clone()));
            cx.set_global(WindowProbe(window_probe));
            cx.set_global(RecentClipboardSlot::default());
            cx.set_global(AuxHotkeys::default());
            cx.set_global(AppHotkeys(Vec::new()));
            cx.set_global(PendingUpdate::default());
            cx.set_global(PendingInstall::default());
            cx.set_global(BackupRestore {
                requested: None,
                after_exit,
            });
            cx.bind_keys([
                KeyBinding::new("ctrl-q", Quit, None),
                KeyBinding::new(
                    "shift-enter",
                    crate::file_panel::DialogShiftEnter,
                    Some("PaneDialogFiles"),
                ),
            ]);
            WindowHost::install(cx);
            WindowHost::apply_appearance(&initial_host, cx);
            desktop_cards_view::install(cx);
            note_cards::install(cx);
            plugin_views::install(cx);
            let started = (|| {
                let launcher = start_launcher(cx)?;
                card_workspace::install(launcher.0, cx)?;
                let clipboard = start_clipboard(window_probe, cx)?;
                cx.set_global(ClipboardWindow(clipboard.0, clipboard.1.clone()));
                let notes = start_notes(cx)?;
                note_reminders::install(notes.0, cx)?;
                note_capsules::install(cx)?;
                start_traffic(cx);
                if !window_probe
                    && initial_host.module_enabled(crate::settings::ModuleId::Traffic)
                    && desktop_cards_view::saved_bounds(
                        &crate::desktop_cards::CardKind::Traffic,
                        cx,
                    )
                    .is_some()
                {
                    toggle_traffic_card(cx);
                }
                screenshot_cards::install(cx);
                restore_screenshot_cards(cx);
                if window_probe {
                    ensure_words_window(cx)?;
                    ensure_screenshots_window(cx)?;
                    start_card_probe(cx)?;
                }
                // Windows can refuse an occupied shortcut. Keep the other modules usable
                // and report failed registrations after startup so the user can rebind them.
                let warnings = bind_host_hotkeys(&initial_host, cx);
                folder_jump_view::install(launcher.0, cx)?;
                if let Err(error) = plugin_views::restore_hotkeys(cx) {
                    platform::startup_error(error, cx).detach();
                }
                start_tray(
                    launcher.0,
                    clipboard.clone(),
                    notes.clone(),
                    initial_host.show_tray_icon || window_probe,
                    cx,
                )?;
                if !window_probe && initial_host.update.auto_update {
                    let mirror = initial_host.update.mirror_url.clone();
                    let check =
                        cx.background_spawn(
                            async move { crate::updates::check_latest(&mirror).await },
                        );
                    cx.spawn(async move |cx| {
                        if let Ok(Some(info)) = check.await {
                            cx.update(|cx| {
                                cx.set_global(PendingUpdate(Some(info)));
                            });
                        }
                    })
                    .detach();
                }
                cx.on_action(move |_: &Quit, cx| {
                    let clipboard = clipboard.clone();
                    let notes = notes.clone();
                    cx.defer(move |cx| {
                        request_quit(clipboard, notes, cx);
                    });
                });
                if let Some(message) = restore_notice {
                    settings_view::show_backup_status(message, cx);
                }
                if !hidden {
                    launcher
                        .0
                        .update(cx, |_, window, cx| {
                            show_launcher(window, &launcher.1, true, cx);
                        })
                        .map_err(|error| error.to_string())?;
                }
                if !warnings.is_empty() {
                    let message = crate::i18n::tr("以下热键注册失败。其他功能可以正常使用，请在设置的热键页面修改冲突的组合键。", "The following hotkeys could not be registered. Other features remain available. Change conflicting shortcuts in Settings > Hotkeys & Modules.");
                    platform::startup_error(
                        format!("{message}\n\n{}", warnings.join("\n")),
                        cx,
                    )
                    .detach();
                }
                Ok::<_, String>(())
            })();
            if let Err(error) = started {
                if let Some(LauncherWindow(window, _)) = cx.try_global::<LauncherWindow>() {
                    WindowHost::rebind_hotkey(*window, None, None, cx);
                }
                let dialog = platform::startup_error(error, cx);
                cx.spawn(async move |cx| {
                    dialog.await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    restored_on_exit.take()
}

fn request_quit(
    (clipboard_window, clipboard): (AnyWindowHandle, WeakEntity<HistoryPanel>),
    (notes_window, notes): (AnyWindowHandle, WeakEntity<NotesPanel>),
    cx: &mut App,
) -> bool {
    let plugins = match plugin_views::begin_drain(true, cx) {
        Ok(plugins) => plugins,
        Err(error) => {
            settings_view::show_plugin_status(error, cx);
            return false;
        }
    };
    let done = move |cx: &mut App| {
        request_quit_after_plugins((clipboard_window, clipboard), (notes_window, notes), cx)
    };
    if plugins.is_empty() {
        done(cx);
    } else {
        settings_view::quit_after_plugins(plugins, Box::new(done), cx);
    }
    true
}

pub(crate) fn recover_after_failed_quit(cx: &mut App) {
    if !plugin_views::quit_draining(cx) {
        return;
    }
    cancel_pending_install(cx);
    cx.global_mut::<BackupRestore>().requested = None;
    plugin_views::end_drain(cx);
    let result = clipboard::data_directory()
        .map_err(|error| error.to_string())
        .and_then(|dir| crate::plugins::list(&dir).map_err(|error| error.to_string()))
        .and_then(|plugins| plugin_views::restore_missing(&plugins, cx));
    if let Err(error) = result {
        settings_view::mark_quit_aborted(
            format!("Exit cancelled; plugin restoration failed: {error}"),
            cx,
        );
        platform::startup_error(
            format!("Could not restart plugins after cancelled exit: {error}"),
            cx,
        )
        .detach();
    } else {
        settings_view::mark_quit_aborted(
            "Exit cancelled; eligible plugins were restored".into(),
            cx,
        );
    }
    reload_launcher_plugins(cx);
}

pub(crate) fn cancel_pending_install(cx: &mut App) {
    if cx.has_global::<PendingInstall>() {
        cx.global_mut::<PendingInstall>().0 = None;
    }
}

pub(crate) fn request_update_install(
    staged: std::path::PathBuf,
    directory: std::path::PathBuf,
    cx: &mut App,
) -> Result<(), String> {
    if plugin_views::is_draining(cx)
        || cx.global::<PendingInstall>().0.is_some()
        || cx.global::<BackupRestore>().requested.is_some()
    {
        return Err("An exit or update is already in progress".into());
    }
    let state = cx
        .try_global::<TrayState>()
        .ok_or("Application is not ready to exit")?;
    let (clipboard, notes) = (state.clipboard.clone(), state.notes.clone());
    cx.global_mut::<PendingInstall>().0 = Some((staged, directory));
    cx.defer(move |cx| {
        if !request_quit(clipboard, notes, cx) {
            cancel_pending_install(cx);
        }
    });
    Ok(())
}

pub(crate) fn request_backup_restore(backup: BackupToRestore, cx: &mut App) -> Result<(), String> {
    if plugin_views::is_draining(cx)
        || cx.global::<PendingInstall>().0.is_some()
        || cx.global::<BackupRestore>().requested.is_some()
    {
        return Err("An exit or restart is already in progress".into());
    }
    let state = cx
        .try_global::<TrayState>()
        .ok_or("Application is not ready to exit")?;
    let (clipboard, notes) = (state.clipboard.clone(), state.notes.clone());
    cx.global_mut::<BackupRestore>().requested = Some(backup);
    cx.defer(move |cx| {
        if !request_quit(clipboard, notes, cx) {
            cx.global_mut::<BackupRestore>().requested = None;
        }
    });
    Ok(())
}

pub(crate) fn finish_quit(cx: &mut App) {
    let install = cx.global_mut::<PendingInstall>().0.take();
    if let Some((staged, directory)) = install
        && let Err(error) = crate::updates::launch_staged_update(&staged, &directory)
    {
        recover_after_failed_quit(cx);
        platform::startup_error(format!("Could not start update: {error}"), cx).detach();
        return;
    }
    let restore = cx.global_mut::<BackupRestore>();
    restore.after_exit.replace(restore.requested.take());
    cx.quit();
}

fn request_quit_after_plugins(
    (clipboard_window, clipboard): (AnyWindowHandle, WeakEntity<HistoryPanel>),
    (notes_window, notes): (AnyWindowHandle, WeakEntity<NotesPanel>),
    cx: &mut App,
) {
    card_workspace::flush_notes(cx);
    let drafts = note_cards::drafts(cx);
    let receipt = clipboard_window
        .update(cx, |_, _, cx| {
            clipboard.update(cx, |view, cx| view.flush_for_quit(cx))
        })
        .map_err(|error| error.to_string())
        .and_then(|result| result.map_err(|error| error.to_string()))
        .and_then(|result| result.map_err(|error| error.to_string()));
    cx.spawn(async move |cx| {
        let result = async {
            receipt.map_err(std::io::Error::other)?.recv().await??;
            note_cards::flush_for_quit(drafts).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        }
        .await;
        if let Err(error) = result {
            cx.update(recover_after_failed_quit);
            let _ = clipboard_window.update(cx, |_, window, cx| {
                if !platform::visible(window) {
                    WindowHost::show(window, cx);
                }
                let _ = clipboard.update(cx, |view, cx| view.quit_error(error.to_string(), cx));
            });
        } else {
            let requested = notes_window.update(cx, |_, window, cx| {
                notes.update(cx, |view, cx| view.request_quit(window, cx))
            });
            if !requested.is_ok_and(|result| result.is_ok()) {
                cx.update(|cx| {
                    recover_after_failed_quit(cx);
                    platform::startup_error("Could not save notes before exiting".to_owned(), cx)
                        .detach();
                });
            }
        }
    })
    .detach();
}

fn start_launcher(cx: &mut App) -> Result<(AnyWindowHandle, WeakEntity<ui::Launcher>), String> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(592.), px(60.)),
            cx,
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_resizable: false,
        show: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (window, view) = WindowHost::open(options, Mode::Activate, cx, |window, cx| {
        window.set_window_title("spark233");
        cx.new(|cx| ui::Launcher::new(window, cx))
    })?;
    let index = cx.background_spawn(async {
        launcher::index(
            &clipboard::data_directory()?,
            &platform::programs_folders()?,
            None,
        )
    });
    let tray_view = view.downgrade();
    cx.set_global(LauncherWindow(window, tray_view.clone()));
    let moves = window
        .update(cx, |_, window, cx| {
            let size = view.read(cx).placement_size(window, cx);
            WindowHost::track_launcher(window, size, cx)
        })
        .map_err(|error| error.to_string())?;
    if let Ok(events) = moves {
        let watch = cx.spawn(async move |cx| {
            while let Ok(event) = events.recv().await {
                if window
                    .update(cx, |_, window, cx| {
                        if let Err(error) = WindowHost::update_launcher_position(window, event, cx)
                        {
                            eprintln!("Could not update launcher position: {error}");
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        WindowHost::hold(window, watch, cx);
    } else if let Err(error) = moves {
        eprintln!("Could not initialize launcher positioning: {error}");
    }
    let load = cx.spawn({
        let view = view.downgrade();
        async move |cx| {
            let result = index.await;
            let _ = window.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| view.set_index(result, window, cx));
                reload_app_hotkeys(cx);
            });
        }
    });
    WindowHost::hold(window, load, cx);
    Ok((window, tray_view))
}

pub(crate) fn fit_launcher(window: &Window, size: (f32, f32), cx: &mut App) -> std::io::Result<()> {
    WindowHost::fit_launcher(window, size, cx)
}

fn start_tray(
    launcher: AnyWindowHandle,
    clipboard: (AnyWindowHandle, WeakEntity<HistoryPanel>),
    notes: (AnyWindowHandle, WeakEntity<NotesPanel>),
    show: bool,
    cx: &mut App,
) -> Result<(), String> {
    cx.set_global(TrayState {
        owner: launcher,
        clipboard,
        notes,
        installed: false,
        listener: None,
    });
    cx.on_app_quit(move |cx| {
        let _ = launcher.update(cx, |_, window, _| platform::tray::remove(window));
        std::future::ready(())
    })
    .detach();
    if show {
        install_tray_icon(cx)?;
    }
    Ok(())
}

fn sync_tray_visibility(show: bool, cx: &mut App) {
    if !cx.has_global::<TrayState>() {
        return;
    }
    let currently = cx.global::<TrayState>().installed;
    if show == currently {
        return;
    }
    if show {
        let _ = install_tray_icon(cx);
    } else {
        let owner = cx.global::<TrayState>().owner;
        cx.global_mut::<TrayState>().installed = false;
        cx.global_mut::<TrayState>().listener = None;
        let _ = owner.update(cx, |_, window, _| platform::tray::remove(window));
    }
}

pub(crate) fn notify_tray(title: &str, text: &str, cx: &mut App) -> Result<(), String> {
    let owner = cx
        .try_global::<TrayState>()
        .filter(|state| state.installed)
        .map(|state| state.owner)
        .ok_or("The spark233 tray icon must be enabled for notifications")?;
    owner
        .update(cx, |_, window, _| {
            platform::tray::notify(window, title, text)
        })
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn install_tray_icon(cx: &mut App) -> Result<(), String> {
    use platform::tray::Command as Tray;
    let launcher = cx.global::<TrayState>().owner;
    let events =
        launcher
            .update(cx, |_, window, _| {
                platform::tray::install(window, || {
                    match clipboard::data_directory()
                        .map_err(Into::into)
                        .and_then(|dir| crate::plugins::list(&dir))
                    {
                        Ok(plugins) => plugins
                            .into_iter()
                            .filter(|plugin| plugin.enabled())
                            .flat_map(|plugin| {
                                let id = plugin.manifest.id;
                                let name = plugin.manifest.name;
                                plugin.manifest.extensions.tray_panels.into_iter().map(
                                    move |panel| {
                                        let label = format!("{name}: {panel}").replace('&', "&&");
                                        (
                                            Tray::PluginPanel {
                                                plugin_id: id.clone(),
                                                panel,
                                            },
                                            label,
                                        )
                                    },
                                )
                            })
                            .collect(),
                        Err(error) => {
                            eprintln!("Could not list tray plugin panels: {error}");
                            Vec::new()
                        }
                    }
                })
            })
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
    let listener = cx.spawn(async move |cx| {
        while let Ok(command) = events.recv().await {
            cx.update(|cx| dispatch_tray_command(command, cx));
        }
    });
    let st = cx.global_mut::<TrayState>();
    st.installed = true;
    st.listener = Some(listener);
    Ok(())
}

pub(super) fn dispatch_tray_command(command: platform::tray::Command, cx: &mut App) {
    use platform::tray::Command as Tray;
    let (clipboard, notes) = {
        let st = cx.global::<TrayState>();
        (st.clipboard.clone(), st.notes.clone())
    };
    match command {
        Tray::OpenMenu(x, y) => tray_menu::show(x, y, cx),
        Tray::Launcher => {
            run_builtin_action(launcher::commands::PaneBuiltinAction::OpenLauncher, cx)
        }
        Tray::Clipboard | Tray::Notes => {
            let handle = if matches!(command, Tray::Clipboard) {
                clipboard.0
            } else {
                notes.0
            };
            let _ = handle.update(cx, |_, window, cx| {
                if !platform::visible(window) {
                    WindowHost::show(window, cx);
                } else if matches!(command, Tray::Notes) {
                    platform::show(window, true);
                }
            });
        }
        Tray::Words => {
            if let Ok((handle, view)) = ensure_words_window(cx) {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ =
                        view.update(cx, |view, cx| view.load(WordsSource::Clipboard, window, cx));
                });
            }
        }
        Tray::Traffic => show_traffic(cx),
        Tray::Screenshots => open_screenshot_history(cx),
        Tray::Translate => open_translation(None, cx),
        Tray::Settings => open_settings(cx),
        Tray::PluginPanel { plugin_id, panel } => {
            plugin_views::open_by_id(&plugin_id, crate::plugins::ViewKind::Panel, &panel, cx);
        }
        Tray::Quit => {
            request_quit(clipboard, notes, cx);
        }
    }
}

pub(crate) fn show_screenshot_window(window: &mut Window, cx: &mut App) {
    if !platform::visible(window) {
        WindowHost::show(window, cx);
    }
}

pub(crate) fn recognize_clipboard_image(path: std::path::PathBuf, window: &Window, cx: &mut App) {
    WindowHost::hide(window, cx, true);
    cx.defer(move |cx| {
        if let Ok((handle, view)) = ensure_screenshots_window(cx) {
            let _ = handle.update(cx, |_, window, cx| {
                show_screenshot_window(window, cx);
                let _ = view.update(cx, |view, cx| view.recognize(path, window, cx));
            });
        }
    });
}

fn edit_screenshot(id: String, cx: &mut App) {
    cx.defer(move |cx| {
        if let Ok((handle, view)) = ensure_screenshots_window(cx) {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| view.capture(Some(id), window, cx));
            });
        }
    });
}

fn restore_screenshot_cards(cx: &mut App) {
    let cards =
        cx.background_spawn(async { crate::screenshots::pinned(&clipboard::data_directory()?) });
    cx.spawn(async move |cx| {
        let result = cards.await;
        cx.update(|cx| match result {
            Ok(cards) => {
                for (image, bounds) in cards {
                    if let Err(error) = screenshot_cards::show(image, bounds, cx) {
                        platform::startup_error(error, cx).detach();
                    }
                }
            }
            Err(error) => platform::startup_error(error.to_string(), cx).detach(),
        });
    })
    .detach();
}

fn open_screenshot_history(cx: &mut App) {
    if let Ok((handle, view)) = ensure_screenshots_window(cx) {
        let _ = handle.update(cx, |_, window, cx| {
            if !platform::has_foreground(window) {
                WindowHost::show(window, cx);
            }
            let _ = view.update(cx, |view, cx| view.reload(cx));
        });
    }
}

fn ensure_screenshots_window(
    cx: &mut App,
) -> Result<(AnyWindowHandle, WeakEntity<ScreenshotPanel>), String> {
    if let Some(ScreenshotWindow(handle, view)) = cx.try_global::<ScreenshotWindow>() {
        return Ok((*handle, view.clone()));
    }
    let display = platform::host::cursor_monitor()
        .and_then(|monitor| {
            cx.displays()
                .into_iter()
                .find(|display| display.id() == monitor.display)
        })
        .or_else(|| cx.primary_display());
    let preferred = size(px(620.), px(430.));
    let bounds = display.as_ref().map_or_else(
        || Bounds::centered(None, preferred, cx),
        |display| {
            let work = display.visible_bounds();
            Bounds::new(
                point(
                    work.left() + (work.size.width - preferred.width) / 2.,
                    work.top() + (work.size.height - preferred.height) / 4.,
                ),
                preferred,
            )
        },
    );
    let options = WindowOptions {
        display_id: display.map(|display| display.id()),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(480.), px(320.))),
        titlebar: None,
        kind: WindowKind::PopUp,
        show: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Activate, cx, |window, cx| {
        window.set_window_title("spark233 Screenshots");
        cx.new(|cx| ScreenshotPanel::new(window, cx))
    })?;
    let weak = view.downgrade();
    cx.set_global(ScreenshotWindow(handle, weak.clone()));
    Ok((handle, weak))
}

fn start_traffic(cx: &mut App) {
    let monitor = cx.new(|_| TrafficMonitor::default());
    cx.set_global(Traffic(monitor.clone()));
    cx.on_window_closed(move |cx, id| {
        monitor.update(cx, |monitor, cx| {
            let detail = monitor
                .detail
                .is_some_and(|window| window.window_id() == id);
            let card = monitor.card.is_some_and(|window| window.window_id() == id);
            if detail {
                monitor.detail = None;
            }
            if card {
                monitor.card = None;
                desktop_cards_view::remove_card("traffic", cx);
            }
            if detail || card {
                monitor.refresh(cx);
            }
        });
    })
    .detach();
}

pub(crate) fn show_traffic(cx: &mut App) {
    let monitor = cx.global::<Traffic>().0.clone();
    if let Some(handle) = monitor.read(cx).detail {
        let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
        return;
    }
    if let Err(error) = open_traffic(monitor, false, cx) {
        platform::startup_error(error, cx).detach();
    }
}

fn workspace_traffic(visible: bool, cx: &mut App) {
    let monitor = cx.global::<Traffic>().0.clone();
    monitor.update(cx, |monitor, cx| {
        if monitor.workspace != visible {
            monitor.workspace = visible;
            monitor.refresh(cx);
        }
    });
}

pub(crate) fn toggle_traffic_card(cx: &mut App) {
    let monitor = cx.global::<Traffic>().0.clone();
    if let Some(handle) = monitor.read(cx).card {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        desktop_cards_view::remove_card("traffic", cx);
        return;
    }
    if let Err(error) = open_traffic(monitor, true, cx) {
        platform::startup_error(error, cx).detach();
    }
}

fn open_traffic(monitor: Entity<TrafficMonitor>, card: bool, cx: &mut App) -> Result<(), String> {
    let saved = if card {
        desktop_cards_view::saved_bounds(&crate::desktop_cards::CardKind::Traffic, cx)
    } else {
        None
    };
    let detail_bounds = if card {
        None
    } else {
        monitor.read(cx).detail_bounds
    };
    let display = (!card)
        .then(platform::host::cursor_monitor)
        .flatten()
        .map(|monitor| monitor.display);
    let detail_bounds =
        detail_bounds.filter(|(id, _)| cx.displays().iter().any(|display| display.id() == *id));
    let display = detail_bounds.map(|(id, _)| id).or(display);
    let mut bounds = Bounds::centered(
        display,
        if card {
            size(px(248.), px(44.))
        } else {
            size(px(780.), px(540.))
        },
        cx,
    );
    if let Some((_, saved)) = detail_bounds {
        bounds = saved;
    }
    if card && let Some(display) = cx.primary_display() {
        let work = display.visible_bounds();
        bounds.origin = point(
            work.origin.x + work.size.width - bounds.size.width - px(16.),
            work.origin.y + px(16.),
        );
    }
    let options = WindowOptions {
        display_id: display,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: (!card).then_some(size(px(640.), px(380.))),
        titlebar: None,
        kind: if card {
            WindowKind::PopUp
        } else {
            WindowKind::Normal
        },
        show: !card,
        is_resizable: !card,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let mode = if card { Mode::Card } else { Mode::Activate };
    let (handle, view) = WindowHost::open(options, mode, cx, |window, cx| {
        window.set_window_title(if card {
            "spark233 Traffic Card"
        } else {
            "spark233 Traffic"
        });
        cx.new(|cx| {
            let panel = TrafficPanel::new(monitor.clone(), card, window, cx);
            if !card {
                panel.focus(window, cx);
            }
            panel
        })
    })?;
    if !card {
        let monitor = monitor.clone();
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |_, cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    if let WindowBounds::Windowed(bounds) = window.window_bounds()
                        && let Some(display) = window.display(cx)
                    {
                        monitor.update(cx, |monitor, _| {
                            monitor.detail_bounds = Some((display.id(), bounds));
                        });
                    }
                })
                .detach();
            });
        });
    }
    if card {
        let placed = handle.update(cx, |_, window, cx| {
            if let Some(bounds) = saved {
                let bounds = platform::recover_pin_bounds(bounds)?;
                platform::set_pin_bounds(
                    window,
                    bounds,
                    desktop_cards_view::cards_topmost(bounds, cx),
                )?;
                window.bounds_changed(cx);
            }
            desktop_cards_view::show_card(window, cx);
            Ok::<_, std::io::Error>(())
        });
        if let Err(error) = placed
            .map_err(|error| error.to_string())
            .and_then(|result| result.map_err(|error| error.to_string()))
        {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            return Err(error);
        }
    }
    monitor.update(cx, |monitor, cx| {
        if card {
            monitor.card = Some(handle);
        } else {
            monitor.detail = Some(handle);
        }
        monitor.refresh(cx);
    });
    if card {
        let _ = handle.update(cx, |_, window, cx| {
            if let Ok(pin) = platform::pin_bounds(window) {
                desktop_cards_view::record_card(
                    crate::desktop_cards::CardKind::Traffic,
                    "Network Traffic".to_owned(),
                    pin,
                    window,
                    cx,
                );
            }
            view.update(cx, |_, cx| {
                cx.observe_window_bounds(window, |_, window, cx| {
                    if let Ok(pin) = platform::pin_bounds(window) {
                        desktop_cards_view::record_card(
                            crate::desktop_cards::CardKind::Traffic,
                            "Network Traffic".to_owned(),
                            pin,
                            window,
                            cx,
                        );
                    }
                })
                .detach();
            });
        });
    }
    Ok(())
}

pub(crate) fn dismiss(window: &Window, cx: &mut App, restore: bool) {
    WindowHost::hide(window, cx, restore);
    card_workspace::dismiss_if_workspace(window, cx);
}

pub(crate) fn show_notes(window: &mut Window, cx: &mut App) {
    WindowHost::show(window, cx);
}

pub(crate) fn show_words_window(window: &mut Window, cx: &mut App) {
    WindowHost::show(window, cx);
}

pub(crate) fn words_from_history(text: String, window: &Window, cx: &mut App) {
    dismiss(window, cx, true);
    cx.defer(move |cx| {
        if let Ok((handle, view)) = ensure_words_window(cx) {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.load(WordsSource::History(text), window, cx)
                });
            });
        }
    });
}

fn ensure_words_window(cx: &mut App) -> Result<(AnyWindowHandle, WeakEntity<WordsPanel>), String> {
    if let Some(WordsWindow(handle, view)) = cx.try_global::<WordsWindow>() {
        return Ok((*handle, view.clone()));
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(610.), px(380.)),
            cx,
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        show: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Activate, cx, |window, cx| {
        window.set_window_title("spark233 Words");
        cx.new(WordsPanel::new)
    })?;
    let weak = view.downgrade();
    cx.set_global(WordsWindow(handle, weak.clone()));
    Ok((handle, weak))
}

pub(crate) fn begin_clipboard_paste(
    window: &Window,
    content: platform::clipboard::Paste,
    cx: &mut App,
) -> std::io::Result<platform::PasteTarget> {
    WindowHost::begin_paste(window, content, cx)
}

pub(crate) fn clipboard_has_paste_focus(window: &Window, cx: &mut App) -> bool {
    platform::has_foreground(window)
        || (WindowHost::panel_keys(window, cx).is_some_and(|keys| keys.owns_route())
            && clipboard_target_is_foreground(window, cx))
}

pub(crate) fn clipboard_target_is_foreground(window: &Window, cx: &App) -> bool {
    WindowHost::previous(window, cx) == Some(platform::foreground())
}

pub(crate) fn engage_clipboard(window: &mut Window, cx: &mut App, replay: bool) {
    if !WindowHost::panel_keys(window, cx).is_some_and(|keys| keys.owns_route()) {
        return;
    }
    let activated = platform::engage_popup(window);
    if let Some(keys) = WindowHost::panel_keys(window, cx) {
        if replay && activated {
            keys.replay();
        } else {
            keys.end();
        }
    }
    if !activated {
        window.activate_window();
    }
}

pub(crate) fn close_probe(window: &mut Window, cx: &mut App) {
    WindowHost::hide(window, cx, true);
    window.remove_window();
}

fn start_card_probe(cx: &mut App) -> Result<(), String> {
    let mut card = Bounds::centered(None, size(px(245.), px(124.)), cx);
    if let Some(display) = cx.primary_display() {
        let work = display.visible_bounds();
        card.origin = point(
            work.origin.x + work.size.width - card.size.width - px(20.),
            work.origin.y + px(20.),
        );
    }
    WindowHost::open(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(card)),
            titlebar: None,
            kind: WindowKind::PopUp,
            show: true,
            is_resizable: false,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        },
        Mode::Card,
        cx,
        |window, cx| {
            window.set_window_title("spark233 Desktop Card Preview");
            cx.new(|_| ui::CardProbe)
        },
    )?;
    Ok(())
}

fn start_clipboard(
    probe: bool,
    cx: &mut App,
) -> Result<(AnyWindowHandle, WeakEntity<HistoryPanel>), String> {
    let (commands, incoming) = async_channel::unbounded();
    let win_v =
        (!probe && std::env::var_os("PANE_RUST_DATA_DIR").is_none()).then(async_channel::unbounded);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(372.), px(640.)),
            cx,
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_resizable: false,
        show: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (window, view) = WindowHost::open(options, Mode::Passive, cx, |window, cx| {
        window.set_window_title(if probe {
            "spark233 Clipboard Preview"
        } else {
            "spark233 Clipboard"
        });
        let panel = cx.new(|cx| {
            HistoryPanel::new(
                window,
                commands.clone(),
                win_v.as_ref().map(|(sender, _)| sender.clone()),
                probe,
                cx,
            )
        });
        if !probe {
            let view = panel.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                if platform::visible(window) {
                    toggle_clipboard_hotkey(window, &view, cx);
                }
                false
            });
        }
        panel
    })?;
    let panel_key_task = if probe {
        None
    } else {
        match window.update(cx, |_, window, cx| {
            WindowHost::listen_panel_keys(window, cx)
        }) {
            Ok(Ok(presses)) => {
                let view = view.downgrade();
                Some(cx.spawn(async move |cx| {
                    while let Ok(press) = presses.recv().await {
                        if window
                            .update(cx, |_, window, cx| {
                                if !platform::visible(window) {
                                    return;
                                }
                                let Some((action, number)) = WindowHost::panel_keys(window, cx)
                                    .and_then(|keys| keys.code(press))
                                else {
                                    return;
                                };
                                if clipboard_target_is_foreground(window, cx) {
                                    let _ = view.update(cx, |view, cx| {
                                        view.handle_routed_key(action, number, window, cx);
                                    });
                                } else if action == 8 {
                                    let _ = view.update(cx, |view, cx| view.flush_draft(cx));
                                    WindowHost::hide(window, cx, false);
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }))
            }
            Ok(Err(error)) => {
                eprintln!("Could not initialize clipboard keyboard routing: {error}");
                None
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    let clipboard_events = window
        .update(cx, |_, window, _| platform::clipboard::listen(window))
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let win_v_refresh = win_v.as_ref().map(|(sender, _)| sender.clone());
    let capture = cx.spawn(async move |_| {
        while let Ok(event) = clipboard_events.recv().await {
            match event {
                platform::clipboard::Event::Changed(sequence) => {
                    if commands
                        .send(Command::Capture(sequence, std::time::Instant::now()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                platform::clipboard::Event::TaskbarCreated => {
                    if let Some(sender) = &win_v_refresh {
                        let _ = sender.try_send(win_v::Action::Refresh);
                    }
                }
            }
        }
    });
    let data =
        cx.background_spawn(async { clipboard::History::open(&clipboard::data_directory()?) });
    let quit_view = view.downgrade();
    let replacement = win_v.map(|(send, receive)| {
        let _ = send.try_send(win_v::Action::Refresh);
        start_win_v(window, quit_view.clone(), receive, cx)
    });
    let storage = cx.spawn(async move |cx| {
        let history = match data.await {
            Ok(history) => std::sync::Arc::new(history),
            Err(error) => {
                let _ = window.update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.update_entries(Err(error), window, cx));
                });
                return;
            }
        };
        let initial = cx
            .background_spawn({
                let history = history.clone();
                async move { (history.entries(), history.exclusions()) }
            })
            .await;
        let _ = window.update(cx, |_, window, cx| {
            if let Ok(entries) = &initial.0
                && let Some(entry) = entries
                    .iter()
                    .filter(|entry| !entry.archived)
                    .max_by_key(|entry| entry.copied_at)
                && let Some(stamp) = entry.copied_at
                && let Ok(age) = u64::try_from(chrono::Utc::now().timestamp() - stamp)
                && let Some(at) =
                    std::time::Instant::now().checked_sub(std::time::Duration::from_secs(age))
            {
                cx.global_mut::<RecentClipboardSlot>().0 = Some(RecentClipboard {
                    entry: entry.clone(),
                    at,
                });
            }
            view.update(cx, |view, cx| {
                view.update_exclusions(initial.1, cx);
                view.update_entries(initial.0, window, cx);
            });
        });
        while let Ok(command) = incoming.recv().await {
            let history = history.clone();
            if let Command::QuitDraft(draft, reply) = command {
                let result = cx
                    .background_spawn(async move {
                        if let Some((id, draft)) = draft {
                            history.set_draft(id, draft.as_deref())?;
                        }
                        Ok(())
                    })
                    .await;
                let _ = reply.try_send(result);
                continue;
            }
            if let Command::Paste {
                window: origin,
                request,
                id,
                plain_only,
            } = command
            {
                let result = cx
                    .background_spawn(async move {
                        Ok(platform::clipboard::prepare(
                            history.content(id, plain_only)?,
                        )?)
                    })
                    .await;
                let _ = origin.update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.finish_paste(request, result, window, cx)
                    });
                });
                continue;
            }
            if let Command::SetExclusions(programs) = command {
                let result = cx
                    .background_spawn(async move {
                        history.set_exclusions(&programs)?;
                        Ok(programs)
                    })
                    .await;
                if window
                    .update(cx, |_, _, cx| {
                        view.update(cx, |view, cx| view.update_exclusions(result, cx));
                    })
                    .is_err()
                {
                    break;
                }
                continue;
            }
            if let Command::Export(id, path) = command {
                let result = cx
                    .background_spawn(async move { history.export(id, &path) })
                    .await;
                if window
                    .update(cx, |_, _, cx| {
                        view.update(cx, |view, cx| view.finish_export(result, cx));
                    })
                    .is_err()
                {
                    break;
                }
                continue;
            }
            if let Command::ImportGallery(paths, group) = command {
                let import_group = group.clone();
                let result = cx
                    .background_spawn(async move {
                        let report = history.import_gallery(&paths, &import_group)?;
                        history.entries().map(|entries| (report, entries))
                    })
                    .await;
                if window
                    .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.finish_gallery(result, group, window, cx)
                        });
                    })
                    .is_err()
                {
                    break;
                }
                continue;
            }
            let editing_details = matches!(&command, Command::SetDetails(..));
            let saving_copy = matches!(&command, Command::SaveCopy(..));
            let merging = matches!(&command, Command::Merge(..));
            if matches!(&command, Command::Capture(..)) {
                let enabled = cx.update(|cx| {
                    host_settings(cx).module_enabled(crate::settings::ModuleId::Clipboard)
                });
                if !enabled {
                    continue;
                }
            }
            let result = cx
                .background_spawn(async move {
                    let mut preferred = None;
                    let mut recent_capture = None;
                    match command {
                        Command::Capture(sequence, at) => {
                            if let Some((content, program)) =
                                platform::clipboard::read(sequence, &history.exclusions()?)?
                            {
                                recent_capture = history
                                    .record(
                                        &content,
                                        program.as_deref(),
                                        clipboard::RecordMode::History,
                                    )?
                                    .map(|id| (id, at));
                                let (sync_kind, sync_text, sync_image_hash) = match &content {
                                    clipboard::Content::Text { plain, .. } => {
                                        ("text", Some(plain.clone()), None)
                                    }
                                    clipboard::Content::Files { display, .. } => {
                                        ("files", Some(display.clone()), None)
                                    }
                                    clipboard::Content::Image(png) => {
                                        use sha2::{Digest, Sha256};
                                        use std::fmt::Write as _;
                                        let mut hash = String::new();
                                        for b in Sha256::digest(png) {
                                            let _ = write!(&mut hash, "{b:02x}");
                                        }
                                        ("image", None, Some(hash))
                                    }
                                };
                                if let Ok(dir) = clipboard::data_directory()
                                    && crate::sync::StoredCredentials::read(&dir)
                                        .ok()
                                        .flatten()
                                        .is_some()
                                    && let Ok(mut store) = crate::sync::SyncStore::open(&dir)
                                {
                                    let entry_id = uuid::Uuid::new_v4().to_string();
                                    let copied_at = chrono::Utc::now().timestamp_millis();
                                    let (object_id, image_path) = match sync_image_hash {
                                        Some(hash) => {
                                            let path = dir
                                                .join("clipboard-images")
                                                .join(format!("{hash}.png"));
                                            (
                                                Some(uuid::Uuid::new_v4().to_string()),
                                                Some(path.to_string_lossy().into_owned()),
                                            )
                                        }
                                        None => (None, None),
                                    };
                                    let payload = serde_json::json!({
                                        "kind": sync_kind,
                                        "text": sync_text,
                                        "source": program,
                                        "copiedAt": copied_at,
                                        "imageObjectId": object_id,
                                    })
                                    .to_string();
                                    let _ = store.enqueue_clipboard(
                                        &entry_id,
                                        copied_at,
                                        false,
                                        Some(&payload),
                                        object_id.as_deref(),
                                        image_path.as_deref(),
                                    );
                                }
                            } else {
                                return Ok(None);
                            }
                        }
                        Command::Pin(id, pinned) => history.pin(id, pinned)?,
                        Command::Favorite(id, favorite) => history.favorite(id, favorite)?,
                        Command::Remove(id) => history.remove(id)?,
                        Command::SetDetails(id, details) => history.set_details(id, &details)?,
                        Command::Draft(id, draft) => history.set_draft(id, draft.as_deref())?,
                        Command::SaveCopy(id, body) => {
                            preferred = Some(history.save_text_copy(id, &body)?)
                        }
                        Command::Merge(ids) => {
                            preferred = crate::clipboard_merge::merge(&history, &ids)?
                        }
                        Command::Paste { .. }
                        | Command::SetExclusions(_)
                        | Command::Export(..)
                        | Command::ImportGallery(..)
                        | Command::QuitDraft(..) => {
                            unreachable!()
                        }
                    }
                    history
                        .entries()
                        .map(|entries| Some((entries, preferred, recent_capture)))
                })
                .await;
            let (result, preferred, recent_capture) = match result {
                Ok(None) => continue,
                Ok(Some((entries, preferred, recent))) => (Ok(entries), preferred, recent),
                Err(error) => (Err(error), None, None),
            };
            if let Some((id, at)) = recent_capture
                && let Ok(entries) = &result
                && let Some(entry) = entries.iter().find(|entry| entry.id == id).cloned()
            {
                cx.update(|cx| {
                    cx.global_mut::<RecentClipboardSlot>().0 = Some(RecentClipboard { entry, at });
                });
            }
            if window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        if editing_details {
                            view.finish_details(result.is_ok(), cx);
                        }
                        if saving_copy {
                            view.finish_text_copy(result.is_ok(), cx);
                        }
                        if merging {
                            view.finish_merge(result.is_ok(), cx);
                        }
                        view.set_entries(result, preferred, window, cx);
                    });
                })
                .is_err()
            {
                break;
            }
        }
    });
    let mut tasks = vec![capture, storage];
    tasks.extend(panel_key_task);
    tasks.extend(replacement);
    WindowHost::own(window, None, tasks, cx);
    Ok((window, quit_view))
}

fn watch_clipboard_hotkey(
    window: AnyWindowHandle,
    view: WeakEntity<HistoryPanel>,
    presses: async_channel::Receiver<()>,
    cx: &mut App,
) -> Task<()> {
    cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            if window
                .update(cx, |_, window, cx| {
                    toggle_clipboard_hotkey(window, &view, cx)
                })
                .is_err()
            {
                break;
            }
        }
    })
}

fn toggle_clipboard_hotkey(window: &mut Window, view: &WeakEntity<HistoryPanel>, cx: &mut App) {
    if platform::visible(window) {
        let _ = view.update(cx, |view, cx| {
            view.cancel_paste(cx);
            view.flush_draft(cx);
        });
        WindowHost::hide(window, cx, true);
    } else {
        WindowHost::show(window, cx);
    }
}

fn start_win_v(
    window: AnyWindowHandle,
    view: WeakEntity<HistoryPanel>,
    incoming: async_channel::Receiver<win_v::Action>,
    cx: &mut App,
) -> Task<()> {
    cx.spawn(async move |cx| {
        let mut binding = None;
        let mut state = win_v::State::default();
        while let Ok(action) = incoming.recv().await {
            let clipboard_enabled = cx.update(|cx| host_settings(cx).module_enabled(crate::settings::ModuleId::Clipboard));
            let action = action.for_clipboard_module(clipboard_enabled);
            if matches!(action, win_v::Action::Disable) {
                binding = None;
            }
            let result = cx.background_spawn(async move {
                win_v::configure(&clipboard::data_directory()?, action)
            }).await;
            let mut error = None;
            match result {
                Ok(updated) => {
                    state = updated;
                    let clipboard_enabled = cx.update(|cx| host_settings(cx).module_enabled(crate::settings::ModuleId::Clipboard));
                    if !state.enabled || !clipboard_enabled {
                        binding = None;
                    } else if binding.is_none() {
                        match platform::Hotkey::win_v() {
                            Ok((hotkey, presses)) => {
                                let task = cx.update(|cx| {
                                    watch_clipboard_hotkey(window, view.clone(), presses, cx)
                                });
                                binding = Some((hotkey, task));
                            }
                            Err(registration) => {
                                if registration.raw_os_error() != Some(windows_sys::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED as i32) {
                                    error = Some(registration.to_string());
                                }
                            }
                        }
                    }
                }
                Err(failed) => error = Some(failed.to_string()),
            }
            if window.update(cx, |_, _, cx| {
                let _ = view.update(cx, |view, cx| view.finish_win_v(state, binding.is_some(), error, cx));
            }).is_err() {
                break;
            }
        }
    })
}

fn enqueue_note_sync(
    directory: &std::path::Path,
    db: &rusqlite::Connection,
    note_id: i64,
    deleted: bool,
) {
    if crate::sync::StoredCredentials::read(directory)
        .ok()
        .flatten()
        .is_none()
    {
        return;
    }
    let Ok(sync_id) = notes::ensure_sync_id(db, note_id) else {
        return;
    };
    let Ok(mut store) = crate::sync::SyncStore::open(directory) else {
        return;
    };
    if deleted {
        let _ = store.enqueue_record("note", &sync_id, "recycled", Some("true"), false);
        return;
    }
    if let Ok(all) = notes::list(db, false)
        && let Some(note) = all.into_iter().find(|n| n.id == note_id)
    {
        let payload = serde_json::json!({
            "title": note.draft.title,
            "body": note.draft.body,
            "category": note.draft.category,
        })
        .to_string();
        let _ = store.enqueue_record("note", &sync_id, "content", Some(&payload), false);
    }
}

fn start_notes(cx: &mut App) -> Result<(AnyWindowHandle, WeakEntity<NotesPanel>), String> {
    let (commands, incoming) = async_channel::unbounded();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(840.), px(580.)),
            cx,
        ))),
        window_min_size: Some(size(px(600.), px(360.))),
        titlebar: None,
        kind: WindowKind::PopUp,
        show: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (window, view) = WindowHost::open(options, Mode::Activate, cx, |window, cx| {
        window.set_window_title("spark233 Notes");
        cx.new(|cx| NotesPanel::new(window, commands.clone(), cx))
    })?;
    commands
        .try_send(NoteCommand::List(false))
        .map_err(|error| error.to_string())?;
    let quit_view = view.downgrade();
    let close_view = view.downgrade();
    let card_commands = commands.clone();
    cx.set_global(NotesWindow(window, quit_view.clone()));
    window
        .update(cx, |_, window, cx| {
            window.on_window_should_close(cx, move |window, cx| {
                let _ = close_view.update(cx, |view, cx| view.request_close(window, cx));
                false
            });
        })
        .map_err(|error| error.to_string())?;
    let storage = cx.spawn(async move |cx| {
        let mut restored_cards = false;
        while let Ok(command) = incoming.recv().await {
            let (command, result) = cx
                .background_spawn(async move {
                    let result = (|| -> clipboard::Result<_> {
                        let directory = clipboard::data_directory()?;
                        std::fs::create_dir_all(&directory)?;
                        let mut db = notes::open(&directory.join("notes.sqlite3"))?;
                        match &command {
                            NoteCommand::List(deleted) => {
                                Ok(NoteResponse::Notes(notes::list(&db, *deleted)?))
                            }
                            NoteCommand::Save(id, draft, checkpoint) => {
                                let id = notes::save(&mut db, *id, draft, *checkpoint)?;
                                enqueue_note_sync(&directory, &db, id, false);
                                Ok(NoteResponse::Saved(id, notes::list(&db, false)?))
                            }
                            NoteCommand::Metadata(id, draft) => {
                                notes::save_metadata(&db, *id, draft)?;
                                enqueue_note_sync(&directory, &db, *id, false);
                                Ok(NoteResponse::Saved(*id, notes::list(&db, false)?))
                            }
                            NoteCommand::Recycle(id, deleted) => {
                                notes::set_deleted(&db, *id, *deleted)?;
                                enqueue_note_sync(&directory, &db, *id, *deleted);
                                Ok(NoteResponse::Notes(notes::list(&db, !*deleted)?))
                            }
                            NoteCommand::History(id) => {
                                Ok(NoteResponse::Versions(notes::versions(&db, *id)?))
                            }
                            NoteCommand::Restore(id, version, expected) => {
                                notes::restore(&mut db, *id, *version, expected)?;
                                enqueue_note_sync(&directory, &db, *id, false);
                                Ok(NoteResponse::Notes(notes::list(&db, false)?))
                            }
                            NoteCommand::Import(paths) => {
                                let mut first = None;
                                let mut imported = 0;
                                let mut failures = Vec::new();
                                for path in paths {
                                    match notes::import_txt(&mut db, path) {
                                        Ok(id) => {
                                            first.get_or_insert(id);
                                            imported += 1;
                                        }
                                        Err(error) => {
                                            failures.push(format!("{} ({error})", path.display()))
                                        }
                                    }
                                }
                                let mut status = format!("Imported {imported} TXT file(s)");
                                if !failures.is_empty() {
                                    status.push_str(&format!("\nFailed: {}", failures.join(", ")));
                                }
                                Ok(NoteResponse::Imported(
                                    notes::list(&db, false)?,
                                    first,
                                    status,
                                ))
                            }
                            NoteCommand::Export(path, body) => {
                                notes::export_txt(path, body)?;
                                Ok(NoteResponse::Exported)
                            }
                            NoteCommand::Category(from, to, deleted) => {
                                notes::replace_category(&db, from, to)?;
                                Ok(NoteResponse::Notes(notes::list(&db, *deleted)?))
                            }
                            NoteCommand::CardBody(note, body, checkpoint, _) => {
                                use crate::notes_panel::CardNote;
                                use std::sync::atomic::Ordering;
                                let id = match note {
                                    CardNote::Saved(id) => {
                                        notes::save_body(&mut db, *id, body, *checkpoint)?;
                                        *id
                                    }
                                    CardNote::Draft(saved, bounds) => {
                                        let id = saved.load(Ordering::Acquire);
                                        if id != 0 {
                                            notes::save_body(&mut db, id, body, *checkpoint)?;
                                            id
                                        } else if body.trim().is_empty() {
                                            return Ok(NoteResponse::CardSaved(None, Vec::new()));
                                        } else {
                                            let id = notes::create_card(&mut db, body, *bounds)?;
                                            saved.store(id, Ordering::Release);
                                            id
                                        }
                                    }
                                };
                                enqueue_note_sync(&directory, &db, id, false);
                                Ok(NoteResponse::CardSaved(Some(id), notes::list(&db, false)?))
                            }
                            NoteCommand::CardLayout(id, bounds) => {
                                notes::set_card(&db, *id, *bounds)?;
                                Ok(NoteResponse::LayoutSaved)
                            }
                            NoteCommand::CreateNote(draft, _) => {
                                let id = notes::save(&mut db, None, draft, false)?;
                                enqueue_note_sync(&directory, &db, id, false);
                                Ok(NoteResponse::Saved(id, notes::list(&db, false)?))
                            }
                            NoteCommand::UnpinCard(id, _) => {
                                notes::set_card(&db, *id, None)?;
                                Ok(NoteResponse::LayoutSaved)
                            }
                            NoteCommand::ReadReminder(id) => {
                                Ok(NoteResponse::Reminder(notes::reminder(&db, *id)?))
                            }
                            NoteCommand::SetReminder(id, due) => {
                                notes::set_reminder(&db, *id, *due)?;
                                Ok(NoteResponse::Reminder(*due))
                            }
                            NoteCommand::LoadAttachments(id) => Ok(NoteResponse::Attachments(
                                *id,
                                notes::attachments(&db, *id)?,
                            )),
                            NoteCommand::AddAttachment(id, source) => {
                                notes::add_attachment(&directory, &db, *id, source)?;
                                Ok(NoteResponse::Attachments(
                                    *id,
                                    notes::attachments(&db, *id)?,
                                ))
                            }
                            NoteCommand::RemoveAttachment(note_id, attachment_id) => {
                                notes::remove_attachment(&db, *attachment_id)?;
                                Ok(NoteResponse::Attachments(
                                    *note_id,
                                    notes::attachments(&db, *note_id)?,
                                ))
                            }
                        }
                    })();
                    (command, result)
                })
                .await;
            if window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.finished(result, &command, window, cx));
                })
                .is_err()
            {
                break;
            }
            if !restored_cards {
                restored_cards = true;
                let restored = cx
                    .background_spawn(async {
                        let db = notes::open(&clipboard::data_directory()?.join("notes.sqlite3"))?;
                        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(notes::cards(&db)?)
                    })
                    .await;
                cx.update(|cx| match restored {
                    Ok(cards) => {
                        for (note, bounds) in cards {
                            let body = view.read(cx).editor_for(note.id);
                            if let Err(error) = note_cards::display(
                                note,
                                body,
                                Some(bounds),
                                card_commands.clone(),
                                cx,
                            ) {
                                view.update(cx, |view, cx| view.card_error(error, cx));
                            }
                        }
                    }
                    Err(error) => {
                        view.update(cx, |view, cx| view.card_error(error.to_string(), cx))
                    }
                });
            }
        }
    });
    WindowHost::own(window, None, vec![storage], cx);
    Ok((window, quit_view))
}
