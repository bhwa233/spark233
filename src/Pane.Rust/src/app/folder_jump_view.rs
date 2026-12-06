use super::{Mode, WindowHost};
use crate::{
    clipboard,
    file_panel::DialogTarget,
    folder_jump::{Entry, Event, Native, Settings},
    platform,
    screenshots::PinBounds,
    settings::{HotkeySpec, ModuleId},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::{path::PathBuf, sync::Arc};

actions!(pane, [InlineShowAll]);

struct Host(AnyWindowHandle, WeakEntity<View>);
impl Global for Host {}

struct SearchHost(AnyWindowHandle, WeakEntity<SearchBar>);
impl Global for SearchHost {}

#[derive(Default)]
struct Runtime {
    native: Option<Arc<Native>>,
    settings: Settings,
    error: Option<String>,
}
impl Global for Runtime {}

impl Runtime {
    fn configure(&self, module_enabled: bool) {
        if let Some(native) = &self.native {
            native.configure(Settings {
                enabled: module_enabled && self.settings.enabled,
                ..self.settings
            });
        }
    }

    fn enabled(cx: &App) -> bool {
        cx.global::<Self>().settings.enabled
            && super::host_settings(cx).module_enabled(ModuleId::FolderJump)
    }
}

pub(crate) fn dialog_search_opens_files(shift: bool, cx: &App) -> bool {
    cx.try_global::<Runtime>()
        .is_none_or(|runtime| runtime.settings.open_on_enter)
        != shift
}

struct View {
    native: Option<Arc<Native>>,
    settings: Settings,
    jump_hotkey: Entity<InputState>,
    menu_hotkey: Entity<InputState>,
    busy: bool,
    target: Option<usize>,
    entries: Vec<Entry>,
    error: Option<String>,
}

fn ensure_host(cx: &mut App) -> Result<(AnyWindowHandle, WeakEntity<View>), String> {
    if let Some(Host(handle, view)) = cx.try_global::<Host>() {
        return Ok((*handle, view.clone()));
    }
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(420.), px(430.)),
            cx,
        ))),
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (native, settings, error) = cx
        .try_global::<Runtime>()
        .map(|r| (r.native.clone(), r.settings, r.error.clone()))
        .unwrap_or_default();
    let (handle, view) = WindowHost::open(options, Mode::Passive, cx, |window, cx| {
        window.set_window_title("spark233 Folder Jump");
        cx.new(|cx| {
            let jump_hotkey = cx.new(|cx| InputState::new(window, cx));
            let menu_hotkey = cx.new(|cx| InputState::new(window, cx));
            let view = View {
                native,
                settings,
                jump_hotkey,
                menu_hotkey,
                busy: false,
                target: None,
                entries: Vec::new(),
                error,
            };
            view.populate_hotkeys(window, cx);
            view
        })
    })?;
    handle
        .update(cx, |_, window, _| platform::keep_mouse_passive(window))
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let weak = view.downgrade();
    cx.set_global(Host(handle, weak.clone()));
    Ok((handle, weak))
}

fn ensure_search_bar(cx: &mut App) -> Result<(AnyWindowHandle, WeakEntity<SearchBar>), String> {
    if let Some(SearchHost(handle, view)) = cx.try_global::<SearchHost>() {
        return Ok((*handle, view.clone()));
    }
    let (handle, view) = search_bar(cx)?;
    cx.set_global(SearchHost(handle, view.clone()));
    Ok((handle, view))
}

pub(super) fn set_module_enabled(enabled: bool, cx: &mut App) {
    if let Some(rt) = cx.try_global::<Runtime>() {
        rt.configure(enabled);
    }
    if let Some(Host(handle, _)) = cx.try_global::<Host>()
        && !enabled
    {
        let handle = *handle;
        let _ = handle.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
    }
    if let Some(SearchHost(handle, view)) = cx.try_global::<SearchHost>()
        && !enabled
    {
        let (handle, view) = (*handle, view.clone());
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.close(window, cx));
        });
    }
}

pub(super) fn install(owner: AnyWindowHandle, cx: &mut App) -> Result<(), String> {
    cx.bind_keys([KeyBinding::new(
        "tab",
        InlineShowAll,
        Some("PaneInlineDialogMore > Input"),
    )]);
    cx.set_global(Runtime::default());
    let initialize = cx.background_spawn(async {
        let settings = Settings::read(&clipboard::data_directory()?)?;
        let (native, events) = Native::start()?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((Arc::new(native), settings, events))
    });
    let listener = cx.spawn(async move |cx| {
        let (native, settings, events) = match initialize.await {
            Ok(result) => result,
            Err(error) => {
                let message = error.to_string();
                cx.update(|cx| {
                    cx.global_mut::<Runtime>().error = Some(message.clone());
                    if let Some(Host(_, view)) = cx.try_global::<Host>() {
                        let view = view.clone();
                        let _ = view.update(cx, |view, cx| {
                            view.error = Some(message);
                            cx.notify();
                        });
                    }
                });
                return;
            }
        };
        cx.update(|cx| {
            let allowed = super::host_settings(cx).module_enabled(ModuleId::FolderJump);
            let rt = cx.global_mut::<Runtime>();
            rt.native = Some(native.clone());
            rt.settings = settings;
            rt.configure(allowed);
            if let Some(Host(handle, view)) = cx.try_global::<Host>() {
                let (handle, view) = (*handle, view.clone());
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.native = Some(native.clone());
                        view.settings = settings;
                        view.populate_hotkeys(window, cx);
                        cx.notify();
                    });
                });
            }
        });
        while let Ok(event) = events.recv().await {
            match event {
                Event::Dialog(dialog) => {
                    let enabled = cx.update(|cx| {
                        Runtime::enabled(cx) && cx.global::<Runtime>().settings.search
                    });
                    if !enabled {
                        continue;
                    }
                    let active = dialog
                        .clone()
                        .filter(|state| state.foreground && !state.minimized);
                    if active.is_none() {
                        cx.update(|cx| {
                            if let Some(SearchHost(search_handle, search_view)) =
                                cx.try_global::<SearchHost>()
                            {
                                let (search_handle, search_view) =
                                    (*search_handle, search_view.clone());
                                let _ = search_handle.update(cx, |_, window, cx| {
                                    let _ = search_view.update(cx, |view, cx| {
                                        if dialog.as_ref().is_some_and(|state| {
                                            !state.minimized
                                                && platform::has_foreground(window)
                                                && view.target.as_ref().is_some_and(
                                                    |DialogTarget(_, target)| {
                                                        target.window == state.window
                                                    },
                                                )
                                        }) {
                                            return;
                                        }
                                        view.close(window, cx);
                                    });
                                });
                            }
                        });
                        continue;
                    }
                    let Some(dialog) = active else { continue };
                    let target = cx.update(|cx| ensure_search_bar(cx).ok());
                    let Some((search_handle, search_view)) = target else {
                        continue;
                    };
                    let _ = search_handle.update(cx, |_, window, cx| {
                        let _ = search_view.update(cx, |view, cx| {
                            let search_changed =
                                view.target
                                    .as_ref()
                                    .is_none_or(|DialogTarget(_, previous)| {
                                        previous.window != dialog.window
                                            || previous.folders_only != dialog.folders_only
                                            || previous.extensions != dialog.extensions
                                    });
                            view.target = Some(DialogTarget(native.clone(), dialog));
                            view.place(window);
                            if search_changed {
                                let query = view.input.read(cx).value().to_string();
                                view.run_search(query, window, cx);
                            }
                            if !platform::visible(window) {
                                WindowHost::show(window, cx);
                            }
                            cx.notify();
                        });
                    });
                }
                Event::Occupied(keys) => {
                    cx.update(|cx| {
                        let msg = (keys != 0)
                            .then(|| "The file dialog shortcut is already in use".to_owned());
                        cx.global_mut::<Runtime>().error = msg.clone();
                        if let Some(Host(_, view)) = cx.try_global::<Host>() {
                            let view = view.clone();
                            let _ = view.update(cx, |view, cx| {
                                view.error = msg;
                                cx.notify();
                            });
                        }
                    });
                }
                Event::Trigger {
                    dialog,
                    menu,
                    automatic,
                    x,
                    y,
                } => {
                    let Some(config) = cx
                        .update(|cx| Runtime::enabled(cx).then(|| cx.global::<Runtime>().settings))
                    else {
                        continue;
                    };
                    let native = native.clone();
                    let result = cx
                        .background_spawn(async move {
                            if platform::foreground() as usize != dialog {
                                return Ok(None);
                            }
                            let entries = native.entries(config.show_recent);
                            let mut explorers = entries.iter().filter(|entry| !entry.recent);
                            if !menu
                                && let Some(entry) = explorers.next()
                                && (automatic
                                    || !config.menu_when_many
                                    || explorers.next().is_none())
                            {
                                native.jump(dialog, &entry.path, automatic)?;
                                return Ok(None);
                            }
                            if automatic {
                                return Ok(None);
                            }
                            Ok::<_, std::io::Error>(Some(entries))
                        })
                        .await;
                    let host = cx
                        .update(|cx| Runtime::enabled(cx).then(|| ensure_host(cx).ok()).flatten());
                    let Some((handle, view)) = host else { continue };
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            match result {
                                Ok(Some(entries)) if platform::foreground() as usize == dialog => {
                                    view.entries = entries;
                                    view.target = Some(dialog);
                                    if x != 0 || y != 0 {
                                        let bounds =
                                            window.bounds().to_device_pixels(window.scale_factor());
                                        let width = bounds.size.width.0;
                                        let height = bounds.size.height.0;
                                        let (x, y) = platform::work_area(dialog)
                                            .map(|work| {
                                                let x = x.clamp(
                                                    work.left,
                                                    (work.right - width).max(work.left),
                                                );
                                                let y = if y + height > work.bottom {
                                                    (y - height).max(work.top)
                                                } else {
                                                    y.max(work.top)
                                                };
                                                (x, y)
                                            })
                                            .unwrap_or((x, y));
                                        if let Err(error) = platform::set_pin_bounds(
                                            window,
                                            PinBounds {
                                                x,
                                                y,
                                                width: bounds.size.width.0,
                                                height: bounds.size.height.0,
                                            },
                                            true,
                                        ) {
                                            view.error = Some(error.to_string());
                                        }
                                    }
                                    WindowHost::show(window, cx);
                                }
                                Err(error) => view.error = Some(error.to_string()),
                                _ => {}
                            }
                            cx.notify();
                        });
                    });
                }
            }
        }
    });
    WindowHost::hold(owner, listener, cx);
    Ok(())
}

const INLINE_WIDTH: f32 = 380.;
const INLINE_TOOLBAR: f32 = 48.; // 32 px controls and 8 px padding on both sides.
const INLINE_EXPANDED: f32 = 220.;

struct SearchBar {
    target: Option<DialogTarget>,
    input: Entity<InputState>,
    hits: Vec<SearchRow>,
    total: i32,
    selected: usize,
    scroll: ScrollHandle,
    above: bool,
    _cancel: Option<crate::files::Cancel>,
    _job: Option<Task<()>>,
    _sub: Subscription,
    _activation: Subscription,
    _focus_in: Subscription,
    error: Option<String>,
}

#[derive(Clone)]
struct SearchRow {
    hit: crate::files::Hit,
    recent: bool,
}

impl From<Entry> for SearchRow {
    fn from(entry: Entry) -> Self {
        Self {
            hit: crate::files::Hit {
                path: entry.path,
                name: entry.name.into(),
                folder: true,
                bytes: None,
                modified: None,
            },
            recent: entry.recent,
        }
    }
}

impl SearchBar {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Inline dialog search..."));
        let sub = cx.subscribe_in(
            &input,
            window,
            |view, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    view.run_search(query, window, cx);
                }
                InputEvent::PressEnter { shift, secondary } => {
                    if let Some(row) = view.hits.get(view.selected).cloned() {
                        let open = !*secondary && dialog_search_opens_files(*shift, cx);
                        view.choose_hit(row.hit, open, *secondary, window, cx);
                    } else if view.has_more() {
                        view.show_all(cx);
                    }
                }
                _ => {}
            },
        );
        let focus = input.read(cx).focus_handle(cx);
        let focus_in = cx.on_focus_in(&focus, window, |view, window, cx| {
            if view.input.read(cx).value().trim().is_empty() {
                view.load_folders(false, window, cx);
            }
        });
        let activation = cx.observe_window_activation(window, |view, window, cx| {
            if window.is_window_active() {
                return;
            }
            if view.target.as_ref().is_some_and(|DialogTarget(_, dialog)| {
                platform::foreground() as usize != dialog.window
            }) {
                view.close(window, cx);
            }
        });
        Self {
            target: None,
            input,
            hits: Vec::new(),
            total: 0,
            selected: 0,
            scroll: ScrollHandle::new(),
            above: false,
            _cancel: None,
            _job: None,
            _sub: sub,
            _activation: activation,
            _focus_in: focus_in,
            error: None,
        }
    }

    fn close(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.target = None;
        self.hits.clear();
        self._cancel = None;
        self._job = None;
        WindowHost::hide(window, cx, false);
        cx.notify();
    }

    fn place(&mut self, window: &Window) {
        let Some(DialogTarget(_, dialog)) = &self.target else {
            return;
        };
        let scale = window.scale_factor();
        let compact = (INLINE_TOOLBAR * scale).round() as i32;
        let expanded = (INLINE_EXPANDED * scale).round() as i32;
        let height = if self.hits.is_empty() && self.error.is_none() {
            compact
        } else {
            expanded
        };
        let width = (INLINE_WIDTH * scale).round() as i32;
        let gap = (8. * scale).round() as i32;
        let below = dialog.bounds.bottom + gap;
        let above = dialog.bounds.top - gap;
        let center = dialog.bounds.left + (dialog.bounds.right - dialog.bounds.left - width) / 2;
        let mut bounds = PinBounds {
            x: center,
            y: below,
            width,
            height,
        };
        self.above = false;
        if let Some(work) = platform::work_area(dialog.window) {
            let room_above = above - work.top;
            let room_below = work.bottom - below;
            self.above = room_below < expanded && room_above > room_below;
            let room = if self.above { room_above } else { room_below };
            bounds.height = height.min(room.max(compact)).min(work.bottom - work.top);
            bounds.width = width.min(work.right - work.left);
            bounds.x = center.clamp(work.left, work.right - bounds.width);
            bounds.y = if self.above {
                above - bounds.height
            } else {
                below
            };
            bounds.y = bounds.y.clamp(work.top, work.bottom - bounds.height);
        }
        if let Err(error) = platform::set_pin_bounds(window, bounds, true) {
            self.error = Some(error.to_string());
        }
    }

    fn run_search(&mut self, query: String, window: &Window, cx: &mut Context<Self>) {
        self.error = None;
        self.hits.clear();
        self.total = 0;
        self.selected = 0;
        self._cancel = None;
        self._job = None;
        self.place(window);
        cx.notify();
        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            if self.input.read(cx).focus_handle(cx).is_focused(window) {
                self.load_folders(false, window, cx);
            }
            return;
        }
        let Some(DialogTarget(_, dialog)) = &self.target else {
            return;
        };
        let mut effective = trimmed;
        let category = if dialog.folders_only {
            crate::files::Category::Folders
        } else {
            if let Some(exts) = &dialog.extensions
                && !exts.is_empty()
            {
                effective = format!("<{effective}> <folder:|<file: ext:{}>>", exts.join(";"));
            }
            crate::files::Category::All
        };
        let Ok((search, cancel)) = crate::files::Search::new() else {
            return;
        };
        self._cancel = Some(cancel);
        let job = cx.background_spawn(async move { search.page(&effective, category, true, 0) });
        self._job = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    match result {
                        Ok(page) => {
                            view.total = page.total;
                            view.hits = page
                                .hits
                                .into_iter()
                                .take(6)
                                .map(|hit| SearchRow { hit, recent: false })
                                .collect();
                        }
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    view.place(window);
                    cx.notify();
                });
            });
        }));
    }

    fn load_folders(&mut self, jump_current: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(DialogTarget(native, dialog)) = self.target.clone() else {
            return;
        };
        let show_recent = cx.global::<Runtime>().settings.show_recent;
        self._cancel = None;
        let job = cx.background_spawn(async move {
            let entries = native.entries(show_recent);
            if jump_current && let Some(entry) = entries.iter().find(|entry| !entry.recent) {
                native.navigate(&dialog, &entry.path, true, false, false)?;
                return Ok(None);
            }
            Ok::<_, std::io::Error>(Some(entries))
        });
        self._job = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.error = None;
                    view.total = 0;
                    view.selected = 0;
                    match result {
                        Ok(entries) => {
                            view.hits =
                                entries.into_iter().flatten().map(SearchRow::from).collect();
                            if jump_current && !view.hits.is_empty() {
                                view.input.update(cx, |input, cx| {
                                    input.set_value(String::new(), window, cx);
                                    input.focus_handle(cx).focus(window, cx);
                                });
                            }
                        }
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    view.place(window);
                    cx.notify();
                });
            });
        }));
    }

    fn has_more(&self) -> bool {
        !self.hits.is_empty() && self.total as usize > self.hits.len()
    }

    fn show_all(&self, cx: &mut Context<Self>) {
        if let Some(target) = self.target.clone() {
            let query = self.input.read(cx).value().to_string();
            super::show_file_search(query, Some(target), cx);
        }
    }

    fn choose_hit(
        &mut self,
        hit: crate::files::Hit,
        open: bool,
        use_name: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(DialogTarget(native, dialog)) = self.target.clone() else {
            return;
        };
        let path = hit.path;
        let folder = hit.folder;
        let job =
            cx.background_spawn(
                async move { native.navigate(&dialog, &path, folder, open, use_name) },
            );
        cx.spawn_in(window, async move |view, cx| {
            let res = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if let Err(error) = res {
                        view.error = Some(error.to_string());
                    } else {
                        view.hits.clear();
                    }
                    view.place(window);
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

fn search_bar(cx: &mut App) -> Result<(AnyWindowHandle, WeakEntity<SearchBar>), String> {
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        is_resizable: false,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(INLINE_WIDTH), px(INLINE_TOOLBAR)),
            cx,
        ))),
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Passive, cx, |window, cx| {
        window.set_window_title("spark233 Dialog Search");
        cx.new(|cx| SearchBar::new(window, cx))
    })?;
    Ok((handle, view.downgrade()))
}

impl Render for SearchBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .when(self.above, |bar| bar.flex_col_reverse())
            .gap_1()
            .when(self.has_more(), |bar| {
                bar.key_context("PaneInlineDialogMore")
                    .on_action(cx.listener(|view, _: &InlineShowAll, _, cx| view.show_all(cx)))
            })
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.modified()
                    || !view.input.read(cx).focus_handle(cx).is_focused(window)
                {
                    return;
                }
                match key.key.as_str() {
                    "escape" => {
                        if view.input.read(cx).value().is_empty() {
                            view.hits.clear();
                            view._job = None;
                            view.place(window);
                            window.blur(cx);
                            if let Some(DialogTarget(_, dialog)) = &view.target {
                                platform::restore_foreground(window, dialog.window as _);
                            }
                        } else {
                            view.input
                                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
                        }
                    }
                    "up" | "down" if !view.hits.is_empty() => {
                        let last = view.hits.len() - usize::from(!view.has_more());
                        view.selected = if key.key == "up" {
                            view.selected.saturating_sub(1)
                        } else {
                            (view.selected + 1).min(last)
                        };
                        view.scroll.scroll_to_item(view.selected);
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.input)))
                    .child(
                        Button::new("inline-current-folder")
                            .icon(IconName::FolderOpen)
                            .ghost()
                            .tooltip("Jump to current Explorer folder")
                            .accessibility_label("Jump to current Explorer folder")
                            .disabled(self.target.is_none())
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.load_folders(true, window, cx);
                            })),
                    )
                    .child(
                        Button::new("inline-choose-folder")
                            .icon(IconName::Clock)
                            .ghost()
                            .tooltip("Choose a current or recent folder")
                            .accessibility_label("Choose a current or recent folder")
                            .disabled(self.target.is_none())
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.input.update(cx, |input, cx| {
                                    input.set_value(String::new(), window, cx);
                                    input.focus_handle(cx).focus(window, cx);
                                });
                                view.load_folders(false, window, cx);
                            })),
                    )
                    .child(
                        Button::new("search-dialog")
                            .icon(IconName::Search)
                            .ghost()
                            .tooltip("Open full file search")
                            .accessibility_label("Open full file search")
                            .disabled(self.target.is_none())
                            .on_click(cx.listener(|view, _, _, cx| view.show_all(cx))),
                    ),
            )
            .when(!self.hits.is_empty(), |bar| {
                bar.child(
                    div()
                        .id("inline-dialog-hits")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .flex()
                        .flex_col()
                        .children(self.hits.iter().enumerate().map(|(i, row)| {
                            let hit = &row.hit;
                            let chosen = hit.clone();
                            let name = hit.name.to_string_lossy().into_owned();
                            Button::new(("inline-hit", i))
                                .ghost()
                                .selected(i == self.selected)
                                .icon(if row.recent {
                                    IconName::Clock
                                } else if hit.folder {
                                    IconName::FolderOpen
                                } else {
                                    IconName::FileText
                                })
                                .label(name)
                                .tooltip(hit.path.to_string_lossy().into_owned())
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    let open = dialog_search_opens_files(false, cx);
                                    view.choose_hit(chosen.clone(), open, false, window, cx);
                                }))
                        }))
                        .when(self.has_more(), |results| {
                            results.child(
                                Button::new("inline-all-results")
                                    .ghost()
                                    .selected(self.selected == self.hits.len())
                                    .label(format!("View all {} results", self.total))
                                    .on_click(cx.listener(|view, _, _, cx| view.show_all(cx))),
                            )
                        }),
                )
            })
            .when_some(self.error.clone(), |bar, error| {
                bar.child(div().text_xs().child(error))
            })
    }
}

pub(super) fn show_settings(cx: &mut App) {
    let Ok((handle, view)) = ensure_host(cx) else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        let _ = view.update(cx, |view, cx| {
            view.target = None;
            WindowHost::show(window, cx);
            window.activate_window();
            cx.notify();
        });
    });
}

impl View {
    fn populate_hotkeys(&self, window: &mut Window, cx: &mut Context<Self>) {
        for (input, spec) in [
            (&self.jump_hotkey, self.settings.jump_hotkey),
            (&self.menu_hotkey, self.settings.menu_hotkey),
        ] {
            input.update(cx, |state, cx| state.set_value(spec.format(), window, cx));
        }
    }

    fn apply_hotkeys(&mut self, window: &Window, cx: &mut Context<Self>) {
        let jump = HotkeySpec::parse(self.jump_hotkey.read(cx).value().as_ref());
        let menu = HotkeySpec::parse(self.menu_hotkey.read(cx).value().as_ref());
        let mut settings = self.settings;
        self.error = match (jump, menu) {
            (None, _) => Some("Invalid jump to current folder shortcut".to_owned()),
            (_, None) => Some("Invalid choose a folder shortcut".to_owned()),
            (Some(jump), Some(menu)) if jump.modifiers == 0 || menu.modifiers == 0 => {
                Some("Folder jump shortcuts require a modifier key".to_owned())
            }
            (Some(jump), Some(menu)) if jump == menu => {
                Some("Folder jump shortcuts must be different".to_owned())
            }
            (Some(jump), Some(menu)) => {
                settings.jump_hotkey = jump;
                settings.menu_hotkey = menu;
                self.change(settings, window, cx);
                return;
            }
        };
        cx.notify();
    }

    fn change(&mut self, settings: Settings, window: &Window, cx: &mut Context<Self>) {
        if self.native.is_none() {
            return;
        }
        self.busy = true;
        self.error = None;
        let job = cx.background_spawn(async move { settings.write(&clipboard::data_directory()?) });
        cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(()) => {
                        view.settings = settings;
                        let module_enabled =
                            super::host_settings(cx).module_enabled(ModuleId::FolderJump);
                        let runtime = cx.global_mut::<Runtime>();
                        runtime.settings = settings;
                        runtime.configure(module_enabled);
                        if (!settings.enabled || !settings.search)
                            && let Some(SearchHost(handle, search_view)) =
                                cx.try_global::<SearchHost>()
                        {
                            let (handle, search_view) = (*handle, search_view.clone());
                            let _ = handle.update(cx, |_, window, cx| {
                                let _ =
                                    search_view.update(cx, |search, cx| search.close(window, cx));
                            });
                        }
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let (Some(dialog), Some(native)) = (self.target, self.native.clone()) else {
            return;
        };
        WindowHost::hide(window, cx, false);
        let job = cx.background_spawn(async move { native.jump(dialog, &path, false) });
        cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            if let Err(error) = result {
                let _ = cx.update(|window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.error = Some(error.to_string());
                        WindowHost::show(window, cx);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings;
        let no_service = self.native.is_none();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if self.target.is_some() {
                        "Jump to folder"
                    } else {
                        "Folder jump"
                    })
                    .child(
                        Button::new("close-folder-jump")
                            .icon(IconName::X)
                            .ghost()
                            .tooltip("Close")
                            .accessibility_label("Close")
                            .on_click(|_, window, cx| WindowHost::hide(window, cx, true)),
                    ),
            )
            .when(self.target.is_some(), |view| {
                view.child(
                    div()
                        .id("folder-destinations")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(self.entries.iter().enumerate().map(|(index, entry)| {
                            let path = entry.path.clone();
                            Button::new(("folder-target", index))
                                .ghost()
                                .icon(if entry.recent {
                                    IconName::Clock
                                } else {
                                    IconName::FolderOpen
                                })
                                .label(entry.name.clone())
                                .tooltip(path.to_string_lossy().into_owned())
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.choose(path.clone(), window, cx)
                                }))
                        }))
                        .when(self.entries.is_empty(), |view| {
                            view.child("No current or recent folders")
                        }),
                )
            })
            .when(self.target.is_none(), |view| {
                let disabled = no_service || self.busy;
                view.child(
                    Checkbox::new("folder-jump-enabled")
                        .label("Enable folder jump")
                        .checked(settings.enabled)
                        .disabled(disabled)
                        .on_click(cx.listener(move |view, checked: &bool, window, cx| {
                            view.change(
                                Settings {
                                    enabled: *checked,
                                    ..settings
                                },
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Checkbox::new("folder-jump-auto")
                        .label("Jump automatically when a dialog opens")
                        .checked(settings.automatic)
                        .disabled(disabled || !settings.enabled)
                        .on_click(cx.listener(move |view, checked: &bool, window, cx| {
                            view.change(
                                Settings {
                                    automatic: *checked,
                                    ..settings
                                },
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Checkbox::new("folder-jump-recent")
                        .label("Include recent folders")
                        .checked(settings.show_recent)
                        .disabled(disabled || !settings.enabled)
                        .on_click(cx.listener(move |view, checked: &bool, window, cx| {
                            view.change(
                                Settings {
                                    show_recent: *checked,
                                    ..settings
                                },
                                window,
                                cx,
                            )
                        })),
                )
                .children(
                    [
                        (
                            "folder-jump-menu-when-many",
                            "Choose a folder when multiple Explorer windows are open",
                            settings.menu_when_many,
                            false,
                            (|s: &mut Settings, value| s.menu_when_many = value)
                                as fn(&mut Settings, bool),
                        ),
                        (
                            "folder-jump-search",
                            "Show search in file dialogs",
                            settings.search,
                            false,
                            |s: &mut Settings, value| s.search = value,
                        ),
                        (
                            "folder-jump-filter",
                            "Filter by the dialog file type",
                            settings.filter_by_type,
                            true,
                            |s: &mut Settings, value| s.filter_by_type = value,
                        ),
                        (
                            "folder-jump-open",
                            "Open files on Enter",
                            settings.open_on_enter,
                            true,
                            |s: &mut Settings, value| s.open_on_enter = value,
                        ),
                    ]
                    .into_iter()
                    .map(|(id, label, checked, needs_search, apply)| {
                        Checkbox::new(id)
                            .label(label)
                            .checked(checked)
                            .disabled(
                                disabled || !settings.enabled || (needs_search && !settings.search),
                            )
                            .on_click(cx.listener(move |view, checked: &bool, window, cx| {
                                let mut next = view.settings;
                                apply(&mut next, *checked);
                                view.change(next, window, cx);
                            }))
                    }),
                )
                .children(
                    [
                        ("Jump to current folder shortcut", &self.jump_hotkey),
                        ("Choose a folder shortcut", &self.menu_hotkey),
                    ]
                    .into_iter()
                    .map(|(label, input)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(label)
                            .child(
                                div().w(px(150.)).child(
                                    Input::new(input)
                                        .aria_label(label)
                                        .disabled(disabled || !settings.enabled),
                                ),
                            )
                    }),
                )
                .child(
                    Button::new("folder-jump-apply-hotkeys")
                        .label("Apply folder jump shortcuts")
                        .disabled(disabled || !settings.enabled)
                        .on_click(
                            cx.listener(|view, _, window, cx| view.apply_hotkeys(window, cx)),
                        ),
                )
            })
            .when_some(self.error.clone(), |view, error| {
                view.child(
                    div()
                        .id("folder-jump-status")
                        .role(Role::Status)
                        .aria_label(error.clone())
                        .text_sm()
                        .child(error),
                )
            })
    }
}
