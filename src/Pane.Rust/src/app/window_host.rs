use crate::{platform, settings};
use gpui_kit::component::{Theme, ThemeMode as KitThemeMode};
use gpui_kit::*;
use std::collections::HashMap;
use windows_sys::Win32::Foundation::HWND;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Activate,
    Passive,
    Card,
}

struct HostedWindow {
    handle: AnyWindowHandle,
    mode: Mode,
    glass: bool,
    previous: Option<HWND>,
    hotkey: Option<platform::Hotkey>,
    hotkey_task: Option<Task<()>>,
    tasks: Vec<Task<()>>,
}

#[derive(Default)]
pub(super) struct WindowHost {
    windows: HashMap<WindowId, HostedWindow>,
}

impl Global for WindowHost {}

impl WindowHost {
    pub fn install(cx: &mut App) {
        cx.set_global(Self::default());
        cx.on_window_closed(|cx, id| {
            cx.global_mut::<Self>().windows.remove(&id);
        })
        .detach();
        cx.on_app_quit(|cx| {
            cx.global_mut::<Self>().windows.clear();
            std::future::ready(())
        })
        .detach();
    }

    pub fn open<V: Render>(
        mut options: WindowOptions,
        mode: Mode,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> Result<(AnyWindowHandle, Entity<V>), String> {
        let show = options.show;
        let activate = mode == Mode::Activate;
        let glass = options.window_background != WindowBackgroundAppearance::Transparent;
        let previous = (show && activate).then(platform::foreground);
        let bounds = options.window_bounds;
        let display = options.display_id;
        options.focus = show && activate;
        let (handle, entity) =
            gpui_kit::open_window(options, cx, build).map_err(|error| error.to_string())?;
        let host_cfg = super::host_settings(cx);
        let is_dark = Theme::global(cx).is_dark();
        let backdrop = if is_dark {
            host_cfg.glass_dark.backdrop
        } else {
            host_cfg.glass_light.backdrop
        };
        handle
            .update(cx, |_, window, cx| {
                if glass {
                    platform::host::apply_glass(window, is_dark, backdrop, true);
                }
                if !activate {
                    if mode == Mode::Card {
                        platform::keep_mouse_passive(window)?;
                    }
                    if !show && let Some(WindowBounds::Windowed(bounds)) = bounds {
                        platform::place_passive(window, bounds, display)?;
                        window.bounds_changed(cx);
                    }
                }
                Ok::<_, std::io::Error>(())
            })
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        cx.global_mut::<Self>().windows.insert(
            handle.window_id(),
            HostedWindow {
                handle,
                mode,
                glass,
                previous,
                hotkey: None,
                hotkey_task: None,
                tasks: Vec::new(),
            },
        );
        Ok((handle, entity))
    }

    pub fn apply_appearance(cfg: &settings::HostSettings, cx: &mut App) {
        match cfg.theme {
            settings::ThemeMode::System => Theme::sync_system_appearance(None, cx),
            settings::ThemeMode::Light => Theme::change(KitThemeMode::Light, None, cx),
            settings::ThemeMode::Dark => Theme::change(KitThemeMode::Dark, None, cx),
        }
        if !cfg.font_family.trim().is_empty() {
            Theme::global_mut(cx).font_family = SharedString::from(cfg.font_family.clone());
        }
        let is_dark = Theme::global(cx).is_dark();
        let backdrop = if is_dark {
            cfg.glass_dark.backdrop
        } else {
            cfg.glass_light.backdrop
        };
        let targets: Vec<AnyWindowHandle> = cx
            .try_global::<Self>()
            .map(|host| {
                host.windows
                    .values()
                    .filter(|w| w.glass)
                    .map(|w| w.handle)
                    .collect()
            })
            .unwrap_or_default();
        for handle in targets {
            let _ = handle.update(cx, |_, window, _| {
                platform::host::apply_glass(window, is_dark, backdrop, true);
                window.refresh();
            });
        }
    }

    pub fn own(
        window: AnyWindowHandle,
        hotkey: Option<platform::Hotkey>,
        tasks: Vec<Task<()>>,
        cx: &mut App,
    ) {
        if let Some(hosted) = cx.global_mut::<Self>().windows.get_mut(&window.window_id()) {
            hosted.hotkey = hotkey;
            hosted.tasks = tasks;
        }
    }

    pub fn rebind_hotkey(
        window: AnyWindowHandle,
        hotkey: Option<platform::Hotkey>,
        task: Option<Task<()>>,
        cx: &mut App,
    ) {
        if let Some(hosted) = cx.global_mut::<Self>().windows.get_mut(&window.window_id()) {
            hosted.hotkey = hotkey;
            hosted.hotkey_task = task;
        }
    }

    pub fn hold(window: AnyWindowHandle, task: Task<()>, cx: &mut App) {
        if let Some(hosted) = cx.global_mut::<Self>().windows.get_mut(&window.window_id()) {
            hosted.tasks.push(task);
        }
    }

    pub fn show(window: &mut Window, cx: &mut App) {
        let id = window.window_handle().window_id();
        if let Some((clipboard, view)) = cx
            .try_global::<super::ClipboardWindow>()
            .map(|entry| (entry.0, entry.1.clone()))
            && clipboard.window_id() == id
            && !platform::visible(window)
        {
            super::card_workspace::close_active(cx);
            let _ = view.update(cx, |view, cx| view.reset_on_open(window, cx));
            if let Err(error) = platform::place_near_cursor(window) {
                eprintln!("Could not place clipboard near the pointer: {error}");
            }
        }
        if let Some(hosted) = cx.global_mut::<Self>().windows.get_mut(&id) {
            let activate = hosted.mode == Mode::Activate;
            if hosted.mode != Mode::Card {
                hosted.previous = Some(platform::foreground());
            }
            platform::show(window, activate);
        }
    }

    pub fn hide(window: &Window, cx: &mut App, restore: bool) {
        let id = window.window_handle().window_id();
        if let Some(hosted) = cx.global_mut::<Self>().windows.get_mut(&id)
            && let Some(previous) = hosted.previous.take()
            && restore
        {
            platform::restore_foreground(window, previous);
        }
        platform::hide(window);
    }

    pub fn begin_paste(
        window: &Window,
        content: platform::clipboard::Paste,
        cx: &mut App,
    ) -> std::io::Result<platform::PasteTarget> {
        let target = match super::card_workspace::paste_target(window, cx) {
            Some(target) => target,
            None => Self::previous(window, cx),
        }
        .ok_or_else(|| std::io::Error::other("No foreground window was recorded"))?;
        platform::begin_paste(window, target, content)
    }

    pub(super) fn previous(window: &Window, cx: &App) -> Option<HWND> {
        cx.global::<Self>()
            .windows
            .get(&window.window_handle().window_id())
            .and_then(|hosted| hosted.previous)
    }
}
