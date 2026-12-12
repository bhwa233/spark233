use super::{Mode, WindowHost};
use crate::{clipboard, notes, platform, screenshots::PinBounds, storage};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, fs, io, path::Path, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
    Free,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapsuleBarState {
    pub hidden: bool,
    pub topmost: bool,
    pub first: usize,
    pub edge: DockEdge,
    pub offset_y: i32,
    pub offset_x: i32,
    pub sizes: std::collections::BTreeMap<i64, (i32, i32)>,
    pub anchor: Option<(uuid::Uuid, i32)>,
    pub collapsed: bool,
    pub note_ids: Vec<i64>,
}

impl Default for CapsuleBarState {
    fn default() -> Self {
        Self {
            hidden: false,
            topmost: true,
            first: 0,
            edge: DockEdge::Right,
            offset_y: 8,
            offset_x: 0,
            sizes: Default::default(),
            anchor: None,
            collapsed: false,
            note_ids: Vec::new(),
        }
    }
}

impl CapsuleBarState {
    fn load() -> Result<Self, String> {
        clipboard::data_directory().map_err(|e| e.to_string()).and_then(|dir| {
            Self::read(&dir).map_err(|e| format!("{}: {e}", dir.join("note-capsules.json").display()))
        })
    }

    pub fn read(data: &Path) -> clipboard::Result<Self> {
        match fs::read(data.join("note-capsules.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, data: &Path) -> clipboard::Result<()> {
        fs::create_dir_all(data)?;
        storage::write_atomic(
            &data.join("note-capsules.json"),
            &serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }
}

struct CapsuleHost(AnyWindowHandle, WeakEntity<CapsuleBarView>);
impl Global for CapsuleHost {}

pub(super) fn install(cx: &mut App) -> Result<(), String> {
    let state = CapsuleBarState::load()?;
    if !state.hidden {
        ensure_window(Some(state), true, cx)?;
        position_bar(cx);
    }
    Ok(())
}

fn ensure_window(
    initial: Option<CapsuleBarState>,
    show: bool,
    cx: &mut App,
) -> Result<(AnyWindowHandle, WeakEntity<CapsuleBarView>), String> {
    if let Some(CapsuleHost(handle, view)) = cx.try_global::<CapsuleHost>() {
        return Ok((*handle, view.clone()));
    }
    let state = match initial {
        Some(state) => state,
        None => CapsuleBarState::load()?,
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(150.), px(240.)),
            cx,
        ))),
        kind: WindowKind::PopUp,
        titlebar: None,
        show,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Card, cx, |window, cx| {
        window.set_window_title("spark233 Note Capsules");
        cx.new(|cx| CapsuleBarView::new(state, cx))
    })?;
    let weak = view.downgrade();
    cx.set_global(CapsuleHost(handle, weak.clone()));
    Ok((handle, weak))
}

pub(crate) fn fold_note(id: i64, slot: usize, bounds: Option<PinBounds>, cx: &mut App) {
    let (handle, view) = match ensure_window(None, false, cx) {
        Ok(host) => host,
        Err(error) => return platform::startup_error(error, cx).detach(),
    };
    let _ = handle.update(cx, |_, window, cx| {
        let _ = view.update(cx, |bar, cx| {
            if !bar.state.note_ids.contains(&id) {
                let index = slot.min(bar.state.note_ids.len());
                bar.state.note_ids.insert(index, id);
            }
            bar.state.hidden = false;
            if let Some(b) = bounds {
                bar.state.sizes.insert(id, (b.width, b.height));
            }
            bar.persist(cx);
            bar.reload_titles(cx);
        });
        if !platform::visible(window) {
            WindowHost::show(window, cx);
        }
    });
    position_bar(cx);
}

fn create_card(body: String, cx: &mut App) {
    let Some(super::NotesWindow(_, view)) = cx.try_global::<super::NotesWindow>() else {
        return;
    };
    let Some(view) = view.upgrade() else {
        return;
    };
    let commands = view.read(cx).card_commands();
    let bounds = match card_bounds(cursor()) {
        Ok(bounds) => bounds,
        Err(error) => {
            platform::startup_error(error.to_string(), cx).detach();
            return;
        }
    };
    if let Err(error) = super::note_cards::new_draft(commands, Some(bounds), body, cx) {
        platform::startup_error(error, cx).detach();
    }
}

fn expand(id: i64, edit: bool, cx: &mut App) {
    let saved = cx
        .try_global::<CapsuleHost>()
        .and_then(|h| h.1.upgrade())
        .and_then(|v| v.read(cx).state.sizes.get(&id).copied());
    let pos = cursor();
    match card_bounds(pos) {
        Ok(mut b) => {
            if let Some((w, h)) = saved {
                b.width = w;
                b.height = h;
                b.x = pos.0 - w / 2;
                b.y = pos.1 - h / 2;
            }
            restore_card(id, b, edit, cx);
        }
        Err(e) => platform::startup_error(e.to_string(), cx).detach(),
    }
}
fn restore_card(id: i64, bounds: PinBounds, edit: bool, cx: &mut App) {
    let Some(super::NotesWindow(_, panel)) = cx.try_global::<super::NotesWindow>() else {
        return;
    };
    let Some(panel) = panel.upgrade() else {
        return;
    };
    let shared = panel.read(cx).editor_for(id);
    let commands = panel.read(cx).card_commands();
    let load = cx.background_spawn(async move {
        let directory = clipboard::data_directory()?;
        let db = notes::open(&directory.join("notes.sqlite3"))?;
        let note = notes::list(&db, false)?
            .into_iter()
            .find(|note| note.id == id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Note was not found"))?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(note)
    });
    cx.spawn(async move |cx| {
        let result = load.await;
        cx.update(|cx| match result {
            Ok(note) => {
                match super::note_cards::display(note, shared, Some(bounds), commands, cx) {
                    Ok(()) => {
                        remove_from_queue(id, cx);
                        super::note_cards::focus(id, cx);
                        if edit {
                            super::note_cards::edit_body(id, cx);
                        }
                    }
                    Err(error) => platform::startup_error(error, cx).detach(),
                }
            }
            Err(error) => platform::startup_error(error.to_string(), cx).detach(),
        });
    })
    .detach();
}

fn card_bounds(point: (i32, i32)) -> io::Result<PinBounds> {
    let monitor = platform::host::monitor_at(windows_sys::Win32::Foundation::POINT {
        x: point.0,
        y: point.1,
    })
    .ok_or_else(|| io::Error::other("Could not find the display at the cursor"))?;
    let scale = platform::launcher_position::Monitor::read(monitor.display)?.scale;
    let width = ((315. * scale).round() as i32).min(monitor.work.right - monitor.work.left);
    let height = ((255. * scale).round() as i32).min(monitor.work.bottom - monitor.work.top);
    Ok(PinBounds {
        x: (point.0 - width / 2).clamp(monitor.work.left, monitor.work.right - width),
        y: (point.1 - height / 2).clamp(monitor.work.top, monitor.work.bottom - height),
        width,
        height,
    })
}

pub(crate) fn remove_from_queue(id: i64, cx: &mut App) {
    if let Some(CapsuleHost(_, view)) = cx.try_global::<CapsuleHost>() {
        let _ = view.clone().update(cx, |bar, cx| bar.remove_note(id, cx));
    }
}

fn hide_bar(cx: &mut App) {
    if let Some(CapsuleHost(handle, _)) = cx.try_global::<CapsuleHost>() {
        let handle = *handle;
        let _ = handle.update(cx, |_, window, cx| WindowHost::hide(window, cx, false));
    }
}

pub(super) fn watch_card(id: i64, cx: &mut App) {
    let Some(CapsuleHost(_, view)) = cx.try_global::<CapsuleHost>() else {
        return;
    };
    let _ = view.clone().update(cx, |bar, cx| {
        if bar.state.hidden {
            return;
        }
        let original_hidden = bar.state.hidden;
        let original_collapsed = bar.state.collapsed;
        bar.slot = None;
        let original_monitor = bar.monitor;
        bar.member = Some(MemberDrag {
            id,
            start: cursor(),
            moved: true,
            grab: (0., 0.),
            from_capsule: false,
            original_monitor,
            original_hidden,
            original_collapsed,
        });
        cx.notify();
    });
}

pub(crate) fn toggle_bar(cx: &mut App) {
    let (handle, view) = match ensure_window(None, false, cx) {
        Ok(host) => host,
        Err(error) => return platform::startup_error(error, cx).detach(),
    };
    let _ = handle.update(cx, |_, window, cx| {
        let visible = platform::visible(window);
        let _ = view.update(cx, |bar, cx| {
            bar.state.hidden = visible;
            bar.persist(cx);
            if !visible {
                bar.reload_titles(cx);
            }
        });
        if visible {
            WindowHost::hide(window, cx, false);
        } else {
            WindowHost::show(window, cx);
        }
    });
    position_bar(cx);
}

pub(super) fn apply_topmost(cx: &mut App) {
    position_bar(cx);
}

fn position_bar(cx: &mut App) {
    let Some(CapsuleHost(handle, view)) = cx.try_global::<CapsuleHost>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    let _ = handle.update(cx, |_, window, cx| {
        let Some(entity) = view.upgrade() else { return };
        if let Some(mon) = entity.update(cx, |bar, cx| bar.current_monitor(cx)) {
            let bar = entity.read(cx);
            let physical = |n: i32| (n as f32 * mon.scale).round() as i32;
            let work = mon.work;
            let layout = bar.layout(work, mon.scale);
            let x = work.left + physical(layout.x);
            let y = work.top + physical(layout.y);
            let width = physical(layout.width);
            let height = physical(if layout.horizontal {
                32
            } else {
                32 + layout.capacity as i32 * 40
            });
            let origin = (0., 0.);
            if bar.origin.replace((origin, layout)) != (origin, layout) {
                entity.update(cx, |_, cx| cx.notify());
            }
            let bar = entity.read(cx);
            let bounds = PinBounds {
                x,
                y,
                width,
                height,
            };
            let client = windows_sys::Win32::Foundation::RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            };
            match platform::fit_client_bounds(
                window,
                client,
                bar.drag.is_some()
                    || (bar.state.topmost && super::desktop_cards_view::cards_topmost(bounds, cx)),
            ) {
                Ok(true) => window.bounds_changed(cx),
                Ok(false) => (),
                Err(error) => platform::startup_error(error.to_string(), cx).detach(),
            }
        }
    });
}

struct CapsuleBarView {
    member: Option<MemberDrag>,
    slot: Option<usize>,
    new_pressed: bool,
    scale: f32,
    state: CapsuleBarState,
    items: Vec<(i64, String, String)>,
    monitor: Option<DisplayId>,
    monitor_failed: bool,
    press: Option<Press>,
    drag: Option<Drag>,
    highlighted: Option<i64>,
    preview: Option<i64>,
    hovered_note: Option<i64>,
    preview_watch: Option<Task<()>>,
    overlay_visible: bool,
    hover: Option<Task<()>>,
    origin: std::cell::Cell<((f32, f32), Layout)>,
    hit_bounds: Rc<RefCell<Vec<Bounds<ScaledPixels>>>>,
}

impl CapsuleBarView {
    fn new(state: CapsuleBarState, cx: &mut Context<Self>) -> Self {
        let monitor = state
            .anchor
            .and_then(|(id, _)| {
                cx.displays()
                    .into_iter()
                    .find(|d| d.uuid().ok() == Some(id))
                    .map(|d| d.id())
            })
            .or_else(|| platform::host::cursor_monitor().map(|m| m.display));
        let mut bar = Self {
            member: None,
            slot: None,
            new_pressed: false,
            scale: 1.,
            state,
            items: Vec::new(),
            monitor,
            monitor_failed: false,
            press: None,
            drag: None,
            highlighted: None,
            preview: None,
            hovered_note: None,
            preview_watch: None,
            overlay_visible: false,
            hover: None,
            origin: Default::default(),
            hit_bounds: Rc::default(),
        };
        bar.reload_titles(cx);
        bar
    }

    fn current_monitor(&mut self, cx: &mut Context<Self>) -> Option<platform::launcher_position::Monitor> {
        use platform::launcher_position::Monitor;
        use windows_sys::Win32::Foundation::ERROR_INVALID_MONITOR_HANDLE;

        let display = self.drag.as_ref().map(|d| d.display).or(self.monitor);
        let result = match display.map(Monitor::read) {
            Some(Err(e)) if e.raw_os_error() != Some(ERROR_INVALID_MONITOR_HANDLE as i32) => Err(e),
            Some(Ok(m)) => Ok(m),
            _ => {
                // Windows invalidates HMONITOR on display changes. Use the live cursor
                // monitor as at startup, including when a cancelled drag restores its origin.
                self.drag = None;
                self.press = None;
                self.monitor = platform::host::cursor_monitor().map(|m| m.display);
                if let Some(member) = self.member.as_mut() {
                    member.original_monitor = self.monitor;
                }
                self.monitor.ok_or_else(|| io::Error::other("No display available for note capsules"))
                    .and_then(Monitor::read)
            }
        };
        // Positioning can run every frame. Report a continuous outage only once.
        if let Err(error) = &result && !self.monitor_failed {
            platform::startup_error(error.to_string(), cx).detach();
        }
        self.monitor_failed = result.is_err();
        result.ok()
    }

    fn persist(&self, cx: &App) {
        let save = || -> clipboard::Result<()> { self.state.save(&clipboard::data_directory()?) };
        if let Err(error) = save() {
            let label = crate::i18n::tr("胶囊布局保存失败", "Could not save capsule layout");
            platform::startup_error(format!("{label}: {error}"), cx).detach();
        }
    }

    fn reload_titles(&mut self, cx: &mut Context<Self>) {
        let ids = self.state.note_ids.clone();
        let requested = ids.clone();
        let job = cx.background_spawn(async move {
            let dir = clipboard::data_directory().ok()?;
            let db = notes::open(&dir.join("notes.sqlite3")).ok()?;
            let list = notes::list(&db, false).ok()?;
            let mut out = Vec::new();
            for id in ids {
                if let Some(note) = list.iter().find(|n| n.id == id) {
                    let preview: String = note.draft.body.clone();
                    let title = if note.draft.title.trim().is_empty() {
                        preview
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or(crate::i18n::tr("未命名便签", "Untitled note"))
                            .to_owned()
                    } else {
                        note.draft.title.clone()
                    };
                    out.push((note.id, title, preview));
                }
            }
            Some(out)
        });
        cx.spawn(async move |view, cx| {
            if let Some(items) = job.await {
                let _ = view.update(cx, |bar, cx| {
                    if requested != bar.state.note_ids {
                        return;
                    }
                    bar.items = items;
                    cx.defer(position_bar);
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn layout(&self, work: windows_sys::Win32::Foundation::RECT, scale: f32) -> Layout {
        let w = ((work.right - work.left) as f32 / scale).round() as i32;
        let h = ((work.bottom - work.top) as f32 / scale).round() as i32;
        let count = if self.state.collapsed {
            0
        } else {
            self.items.len()
        };
        let master = master_width(self.items.len());
        let edge = self.state.edge;
        let span = if edge == DockEdge::Top {
            work.right - work.left
        } else {
            work.bottom - work.top
        };
        let offset = self
            .state
            .anchor
            .filter(|(_, old)| *old > 0)
            .map_or(self.state.offset_y as f32, |(_, old)| {
                self.state.offset_y as f32 * span as f32 / old as f32
            })
            / scale;
        let (mx, my) = self
            .drag
            .as_ref()
            .map(|d| d.pos)
            .unwrap_or_else(|| match edge {
                DockEdge::Left => (0., offset),
                DockEdge::Right => ((w - master) as f32, offset),
                DockEdge::Top => (offset, 0.),
                DockEdge::Bottom => (self.state.offset_x as f32 / scale, (h - 32) as f32),
                DockEdge::Free => {
                    nearest(
                        self.state.offset_x as f32 / scale,
                        offset,
                        (w - master) as f32,
                        (h - 32) as f32,
                    )
                    .1
                }
            });
        // A restored monitor may have a smaller work area than when the group was saved.
        let mx = (mx.round() as i32).clamp(0, (w - master).max(0));
        let my = (my.round() as i32).clamp(0, (h - 32).max(0));
        let horizontal = edge == DockEdge::Top && self.drag.is_none();
        // Only whole pills fit inside the monitor work area. The wheel exposes all other rows.
        let available = if horizontal {
            (w - master).max(0) / 168
        } else {
            (h - 32).max(0) / 40
        } as usize;
        let extra = usize::from(
            self.slot.is_some()
                && self.member.is_some_and(|m| !m.from_capsule)
                && !self.state.collapsed,
        );
        let capacity = (count + extra).min(available);
        let first = self.state.first.min(count.saturating_sub(capacity));
        let rows = if horizontal { 0 } else { capacity as i32 * 40 };
        let width = if horizontal {
            master + capacity as i32 * 168
        } else if capacity == 0 {
            master
        } else {
            160
        };
        let up = my + 32 + rows > h && my > h - 32 - my;
        let x = mx.clamp(0, (w - width).max(0));
        let y = (my - if up { rows } else { 0 }).clamp(0, (h - 32 - rows).max(0));
        Layout {
            x,
            y,
            width,
            master_x: if horizontal { 0 } else { mx - x },
            master_y: if up { rows } else { 0 },
            up,
            horizontal,
            first,
            capacity,
        }
    }
    fn restore_member_state(&mut self, member: MemberDrag, cx: &mut Context<Self>) {
        self.monitor = member.original_monitor;
        self.state.hidden = member.original_hidden;
        self.state.collapsed = member.original_collapsed;
        self.slot = None;
        self.persist(cx);
        cx.defer(position_bar);
        if member.original_hidden {
            cx.defer(hide_bar);
        }
    }

    fn remove_note(&mut self, id: i64, cx: &mut Context<Self>) {
        self.state.sizes.remove(&id);
        self.state.note_ids.retain(|note| *note != id);
        self.items.retain(|note| note.0 != id);
        self.persist(cx);
        cx.defer(position_bar);
        cx.notify();
    }
}

fn master_width(count: usize) -> i32 {
    104 + 10 * (count.to_string().len() as i32 - 1)
}

pub(super) fn highlight(note: Option<i64>, cx: &mut App) {
    if let Some(CapsuleHost(_, view)) = cx.try_global::<CapsuleHost>() {
        let _ = view.clone().update(cx, |bar, cx| {
            bar.highlighted = note;
            cx.notify();
        });
    }
}

fn cursor() -> (i32, i32) {
    let mut p = windows_sys::Win32::Foundation::POINT::default();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

struct Press {
    start: (i32, i32),
    grab: (f32, f32),
    scale: f32,
}
#[derive(Clone, Copy)]
struct MemberDrag {
    id: i64,
    start: (i32, i32),
    moved: bool,
    grab: (f32, f32),
    from_capsule: bool,
    original_monitor: Option<DisplayId>,
    original_hidden: bool,
    original_collapsed: bool,
}
#[derive(Clone, Copy, Default, PartialEq)]
struct Layout {
    x: i32,
    y: i32,
    width: i32,
    master_x: i32,
    master_y: i32,
    up: bool,
    horizontal: bool,
    first: usize,
    capacity: usize,
}
impl Layout {
    fn visible(self, i: usize) -> bool {
        i >= self.first && i - self.first < self.capacity
    }
    fn item(self, i: usize) -> (i32, i32) {
        let n = i as i32 - self.first as i32;
        if self.horizontal {
            (
                self.master_x + self.width - 168 * self.capacity as i32 + 8 + 168 * n,
                0,
            )
        } else {
            (0, self.master_y + (n + 1) * if self.up { -40 } else { 40 })
        }
    }
    fn insertion(self, x: f32, y: f32, count: usize) -> Option<usize> {
        let x = x - self.x as f32;
        let y = y - (self.y + self.master_y) as f32;
        let y = if self.up { 32. - y } else { y };
        if self.horizontal
            && (0. ..=32.).contains(&y)
            && x > master_width(count) as f32
            && x <= self.width as f32
        {
            return Some(
                (self.first + ((x - master_width(count) as f32 + 80.) / 168.) as usize).min(count),
            );
        }
        if (0. ..=32.).contains(&y)
            && (self.master_x as f32..=(self.master_x + master_width(count)) as f32).contains(&x)
        {
            return Some(count);
        }
        // Include the existing 8 DIP gaps so crossing between rows never tears off a note.
        if !self.horizontal
            && count > 0
            && (0. ..=160.).contains(&x)
            && (32. ..=40. + (count - self.first) as f32 * 40.).contains(&y)
        {
            return Some((self.first + ((y - 16.) / 40.) as usize).min(count));
        }
        None
    }
}
fn nearest(x: f32, y: f32, right: f32, bottom: f32) -> (DockEdge, (f32, f32)) {
    let (_, edge, pos) = [
        (x, DockEdge::Left, (0., y)),
        (right - x, DockEdge::Right, (right, y)),
        (y, DockEdge::Top, (x, 0.)),
        (bottom - y, DockEdge::Bottom, (x, bottom)),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .unwrap();
    (edge, pos)
}
struct Drag {
    display: DisplayId,
    pos: (f32, f32),
    scale: f32,
    work: windows_sys::Win32::Foundation::RECT,
}
fn native_menu(hwnd: windows_sys::Win32::Foundation::HWND, labels: &[&str]) -> io::Result<i32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let (x, y) = cursor();
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return Err(io::Error::last_os_error());
        }
        for (i, label) in labels.iter().enumerate() {
            let text: Vec<_> = label.encode_utf16().chain([0]).collect();
            if AppendMenuW(menu, MF_STRING, i + 1, text.as_ptr()) == 0 {
                let error = io::Error::last_os_error();
                DestroyMenu(menu);
                return Err(error);
            }
        }
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            x,
            y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        Ok(choice)
    }
}
impl MemberDrag {
    fn bounds(self, pos: (i32, i32), saved: Option<(i32, i32)>) -> io::Result<PinBounds> {
        let m = platform::host::monitor_at(windows_sys::Win32::Foundation::POINT {
            x: pos.0,
            y: pos.1,
        })
        .ok_or_else(|| io::Error::other("Could not find the display at the cursor"))?;
        let scale = platform::launcher_position::Monitor::read(m.display)?.scale;
        let (w, h) =
            saved.unwrap_or(((315. * scale).round() as i32, (255. * scale).round() as i32));
        let width = w.min(m.work.right - m.work.left);
        let height = h.min(m.work.bottom - m.work.top);
        Ok(PinBounds {
            x: (pos.0 - (self.grab.0 * scale).round() as i32)
                .clamp(m.work.left, m.work.right - width),
            y: (pos.1 - (self.grab.1 * scale).round() as i32)
                .clamp(m.work.top, m.work.bottom - height),
            width,
            height,
        })
    }
}
impl CapsuleBarView {
    fn hover_note(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.member.is_some() || self.press.is_some() || self.drag.is_some()
            || self.preview == Some(id) || (self.hovered_note == Some(id) && self.hover.is_some())
        {
            return;
        }
        self.hovered_note = Some(id);
        if self.preview.is_some() {
            self.hover = None;
            self.preview = Some(id);
            cx.notify();
            return;
        }
        self.hover = Some(cx.spawn(async move |view, cx| {
            // Preserve the original 400 ms dwell and verify the pointer across HWNDs.
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let _ = view.update(cx, |bar, cx| {
                bar.hovered_note = None;
                let Some(mon) = bar.current_monitor(cx) else { return };
                let layout = bar.origin.get().1;
                let Some(i) = bar.items.iter().position(|item| item.0 == id) else { return };
                if !layout.visible(i) || bar.state.hidden || bar.state.collapsed { return; }
                let (x, y) = layout.item(i);
                let (mx, my) = cursor();
                let dx = (mx - mon.work.left) as f32 / mon.scale - (layout.x + x) as f32;
                let dy = (my - mon.work.top) as f32 / mon.scale - (layout.y + y) as f32;
                if (0.0..160.0).contains(&dx) && (0.0..32.0).contains(&dy) {
                    bar.preview = Some(id);
                    cx.notify();
                }
            });
        }));
    }

    fn track(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.press else { return };
        let (x, y) = cursor();
        // Pane allows 5 DIP of pointer jitter during a click.
        if self.drag.is_none()
            && ((x - p.start.0) as f32).hypot((y - p.start.1) as f32) <= 5. * p.scale
        {
            return;
        }
        let Some(mon) = platform::host::monitor_at(windows_sys::Win32::Foundation::POINT { x, y })
        else {
            return;
        };
        let prev = self.drag.as_ref().filter(|d| d.display == mon.display);
        let scale = if let Some(d) = prev {
            d.scale
        } else {
            match platform::launcher_position::Monitor::read(mon.display) {
                Ok(m) => m.scale,
                Err(e) => {
                    self.press = None;
                    self.drag = None;
                    cx.defer(position_bar);
                    platform::startup_error(e.to_string(), cx).detach();
                    return;
                }
            }
        };
        let w = (mon.work.right - mon.work.left) as f32 / scale;
        let h = (mon.work.bottom - mon.work.top) as f32 / scale;
        let pos = (
            ((x - mon.work.left) as f32 / scale - p.grab.0)
                .clamp(0., (w - master_width(self.items.len()) as f32).max(0.)),
            ((y - mon.work.top) as f32 / scale - p.grab.1).clamp(0., (h - 32.).max(0.)),
        );
        self.drag = Some(Drag {
            display: mon.display,
            pos,
            scale,
            work: mon.work,
        });
        cx.defer(position_bar);
        self.hover = None;
        self.preview = None;
        cx.notify();
    }
    fn release(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.press.is_some() {
            if self.drag.is_some() {
                self.track(cx);
            }
            self.finish_press(cx);
        }
    }
    fn finish_press(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        let new_pressed = std::mem::take(&mut self.new_pressed);
        if let Some(d) = self.drag.take() {
            let w = d.work.right - d.work.left;
            let h = d.work.bottom - d.work.top;
            let (x, y) = d.pos;
            let (edge, _) = nearest(
                x,
                y,
                w as f32 / d.scale - master_width(self.items.len()) as f32,
                h as f32 / d.scale - 32.,
            );
            self.state.edge = edge;
            self.state.offset_x = (x * d.scale).round() as i32;
            self.state.offset_y = if edge == DockEdge::Top {
                self.state.offset_x
            } else {
                (y * d.scale).round() as i32
            };
            self.state.anchor = cx
                .displays()
                .into_iter()
                .find(|m| m.id() == d.display)
                .and_then(|m| m.uuid().ok())
                .map(|id| (id, if edge == DockEdge::Top { w } else { h }));
            self.monitor = Some(d.display);
            self.persist(cx);
            cx.defer(position_bar);
        } else {
            let create_on_master = self.items.is_empty() || new_pressed;
            if !new_pressed && !self.items.is_empty() {
                self.state.collapsed = !self.state.collapsed;
            }
            if create_on_master {
                cx.defer(|cx| create_card(String::new(), cx));
            }
            self.hover = None;
            self.preview = None;
            self.persist(cx);
            cx.defer(position_bar);
        }
        cx.notify();
    }
    fn frame(&mut self, cx: &mut Context<Self>) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON,
        };
        if let Some(mut member) = self.member {
            let pos = cursor();
            let was_moved = member.moved;
            member.moved |= ((pos.0 - member.start.0) as f32)
                .hypot((pos.1 - member.start.1) as f32)
                > 5. * self.scale;
            if unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0 {
                self.member = None;
                self.restore_member_state(member, cx);
                cx.notify();
                return;
            }
            if member.moved {
                let previous = self.slot;
                let previous_display = self.monitor;
                let Some(m) = self.current_monitor(cx) else {
                    self.member = None;
                    self.restore_member_state(member, cx);
                    cx.notify();
                    return;
                };
                if previous_display != self.monitor {
                    member.original_monitor = self.monitor;
                    cx.defer(position_bar);
                }
                self.slot = {
                        self.layout(m.work, m.scale).insertion(
                            (pos.0 - m.work.left) as f32 / m.scale,
                            (pos.1 - m.work.top) as f32 / m.scale,
                            if self.state.collapsed {
                                0
                            } else {
                                self.items.len()
                            },
                        )
                    }
                    .map(|slot| {
                        if self.state.collapsed {
                            self.items.len()
                        } else {
                            slot
                        }
                    });
                if !was_moved || (!member.from_capsule && previous.is_some() != self.slot.is_some())
                {
                    cx.defer(position_bar);
                }
                self.hover = None;
                self.preview = None;
            }
            if unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } >= 0 {
                self.member = None;
                let slot = self.slot.take();
                if member.from_capsule && !member.moved {
                    cx.defer(move |cx| expand(member.id, false, cx));
                } else if member.moved
                    && member.from_capsule
                    && let Some(slot) = slot
                {
                    if let Some(old) = self.state.note_ids.iter().position(|n| *n == member.id) {
                        self.state.note_ids.remove(old);
                        self.state
                            .note_ids
                            .insert(slot - usize::from(old < slot), member.id);
                        self.items.sort_by_key(|item| {
                            self.state.note_ids.iter().position(|n| *n == item.0)
                        });
                        self.persist(cx);
                    }
                } else if member.moved && member.from_capsule {
                    self.monitor = member.original_monitor;
                    match member.bounds(pos, self.state.sizes.get(&member.id).copied()) {
                        Ok(bounds) => {
                            cx.defer(move |cx| restore_card(member.id, bounds, false, cx))
                        }
                        Err(e) => platform::startup_error(e.to_string(), cx).detach(),
                    }
                } else if member.moved
                    && let Some(slot) = slot
                {
                    cx.defer(move |cx| super::note_cards::collect(Some(member.id), slot, cx));
                }
                if member.moved && (member.from_capsule || slot.is_some()) {
                    cx.defer(position_bar);
                }
            } else {
                self.member = Some(member);
            }
            cx.notify();
            return;
        }
        if self.drag.is_none() && self.press.is_none() {
            return;
        }
        if unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0 {
            self.drag = None;
            self.press = None;
            cx.defer(position_bar);
            cx.notify();
            return;
        }
        if self.press.is_some() {
            self.track(cx);
            if self.press.is_some() && unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } >= 0 {
                self.finish_press(cx);
            }
            cx.notify();
            return;
        }
    }
}
struct OverlayHost(AnyWindowHandle, Entity<Overlay>);
impl Global for OverlayHost {}
struct Overlay {
    title: String,
    body: String,
    pill: bool,
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("capsule-overlay")
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_center()
            .px(px(14.))
            .rounded(px(14.))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .border_2()
            .border_color(cx.theme().primary)
            .text_size(px(12.))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .when(!self.pill, |d| {
                d.py(px(12.)).gap(px(7.)).child(
                    div()
                        .id("preview-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.body.clone()),
                )
            })
    }
}

fn update_overlay(view: WeakEntity<CapsuleBarView>, cx: &mut App) {
    let Some(entity) = view.upgrade() else { return };
    let monitor = if entity.read(cx).preview.is_some() {
        let before = entity.read(cx).monitor;
        let monitor = entity.update(cx, |bar, cx| bar.current_monitor(cx));
        if before != entity.read(cx).monitor && monitor.is_some() {
            position_bar(cx);
        }
        monitor
    } else {
        None
    };
    let bar = entity.read(cx);
    let drag = bar.member.filter(|m| m.from_capsule && m.moved);
    let id = drag.map(|m| m.id).or(monitor.as_ref().and(bar.preview));
    let Some((i, (_, title, body))) = bar
        .items
        .iter()
        .enumerate()
        .find(|(_, item)| Some(item.0) == id)
    else {
        if let Some(host) = cx.try_global::<OverlayHost>() {
            let _ = host.0.update(cx, |_, window, _| platform::hide(window));
        }
        return;
    };
    let pill = drag.is_some() && bar.slot.is_some();
    let pos = cursor();
    let placement = (|| -> io::Result<PinBounds> {
        if let Some(m) = drag {
            let saved = if pill {
                Some((
                    (160. * bar.scale).round() as i32,
                    (32. * bar.scale).round() as i32,
                ))
            } else {
                bar.state.sizes.get(&m.id).copied()
            };
            return m.bounds(pos, saved);
        }
        let mon = monitor.as_ref().ok_or_else(|| io::Error::other("Missing capsule monitor"))?;
        let work = mon.work;
        let physical = |n: i32| (n as f32 * mon.scale).round() as i32;
        let l = bar.origin.get().1;
        let (x, y) = l.item(i);
        let left = work.left + physical(l.x + x);
        let top = work.top + physical(l.y + y);
        let width = physical(300).min(work.right - work.left);
        let height = physical(220).min(work.bottom - work.top);
        let x = if l.horizontal {
            left
        } else if left + physical(168) + width <= work.right {
            left + physical(168)
        } else {
            left - physical(8) - width
        };
        Ok(PinBounds {
            x: x.clamp(work.left, work.right - width),
            y: (top + if l.horizontal { physical(40) } else { 0 })
                .clamp(work.top, work.bottom - height),
            width,
            height,
        })
    })();
    let bounds = match placement {
        Ok(b) => b,
        Err(e) => {
            platform::startup_error(e.to_string(), cx).detach();
            return;
        }
    };
    let overlay = Overlay {
        title: title.clone(),
        body: body.clone(),
        pill,
    };
    if drag.is_none() && let Some(mon) = monitor.as_ref() {
        let layout = bar.origin.get().1;
        let (x, y) = layout.item(i);
        let scale = mon.scale;
        let physical = move |v: i32| (v as f32 * scale).round() as i32;
        let left = mon.work.left + physical(layout.x + x);
        let top = mon.work.top + physical(layout.y + y);
        entity.update(cx, |bar, cx| {
            // Separate HWNDs can miss mouse-leave. Keep the existing crossing grace
            // while the cursor travels between the source pill and its preview.
            bar.preview_watch = Some(cx.spawn(async move |view, cx| {
                let mut outside = false;
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    let (x, y) = cursor();
                    let inside = ((left..left + physical(160)).contains(&x)
                        && (top..top + physical(32)).contains(&y))
                        || ((bounds.x..bounds.x + bounds.width).contains(&x)
                            && (bounds.y..bounds.y + bounds.height).contains(&y));
                    if outside && !inside {
                        let _ = view.update(cx, |bar, cx| {
                            if bar.preview == id {
                                bar.preview = None;
                                bar.hovered_note = None;
                                cx.notify();
                            }
                        });
                        break;
                    }
                    outside = !inside;
                }
            }));
        });
    }
    if !cx.has_global::<OverlayHost>() {
        let options = WindowOptions {
            show: false,
            focus: false,
            titlebar: None,
            kind: WindowKind::PopUp,
            is_resizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Card, cx, |window, cx| {
            window.set_window_title("spark233 Capsule Preview");
            cx.new(|_| Overlay {
                title: String::new(),
                body: String::new(),
                pill: false,
            })
        }) {
            Ok((handle, view)) => cx.set_global(OverlayHost(handle, view)),
            Err(e) => {
                platform::startup_error(e, cx).detach();
                return;
            }
        }
    }
    let host = cx.global::<OverlayHost>();
    let (handle, view) = (host.0, host.1.clone());
    let _ = handle.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            *v = overlay;
            cx.notify();
        });
        let rect = windows_sys::Win32::Foundation::RECT {
            left: bounds.x,
            top: bounds.y,
            right: bounds.x + bounds.width,
            bottom: bounds.y + bounds.height,
        };
        let placement = if drag.is_some() && !pill {
            platform::set_pin_bounds(window, bounds, true).map(|()| true)
        } else {
            platform::fit_client_bounds(window, rect, true)
        };
        match placement {
            Ok(changed) => {
                if changed {
                    window.bounds_changed(cx);
                }
                if !platform::visible(window) {
                    platform::show(window, false);
                }
            }
            Err(e) => platform::startup_error(e.to_string(), cx).detach(),
        }
    });
}
impl Render for CapsuleBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scale = window.scale_factor();
        if self.drag.is_some() || self.press.is_some() || self.member.is_some() {
            let view = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = view.update(cx, |bar, cx| bar.frame(cx));
            });
        }
        let hit_bounds = self.hit_bounds.clone();
        let ((ox, oy), layout) = self.origin.get();
        let count = self.items.len();
        let collapsed = self.state.collapsed;
        let moving = self.member.filter(|m| m.moved);
        let source = moving
            .filter(|m| m.from_capsule)
            .and_then(|m| self.items.iter().position(|item| item.0 == m.id));
        let target = self
            .slot
            .map(|s| s - usize::from(source.is_some_and(|old| old < s)));
        let overlay = source.map(|i| (i, true)).or_else(|| {
            self.preview
                .and_then(|id| self.items.iter().position(|item| item.0 == id))
                .map(|i| (i, false))
        });
        if overlay.is_some() || self.overlay_visible {
            if self.preview.is_none() {
                self.preview_watch = None;
            }
            self.overlay_visible = overlay.is_some();
            let view = cx.entity().downgrade();
            cx.defer(move |cx| update_overlay(view, cx));
        }
        let theme = cx.theme();
        let accent = theme.primary;
        let ink = theme.primary_foreground;
        let fill = rgb(if theme.is_dark() { 0x1c1c20 } else { 0xf6f6f8 });
        let fg = theme.foreground;
        let hover = theme.list_hover;
        let arrow = if layout.horizontal {
            if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronLeft
            }
        } else if collapsed != layout.up {
            IconName::ChevronDown
        } else {
            IconName::ChevronUp
        };
        let pill = || {
            div()
                .h(px(32.))
                .border_1()
                .border_color(accent)
                .flex_shrink_0()
                .flex()
                .items_center()
                .text_size(px(12.))
                .cursor_pointer()
                .absolute()
                .rounded(px(16.))
        };
        div()
            .size_full()
            .flex()
            .gap(px(8.))
            .overflow_hidden()
            .on_scroll(cx.listener(move |bar,event:&ScrollEvent,_,cx|{
                if bar.member.is_some()||bar.press.is_some()||collapsed{return;}
                let delta=event.delta.pixel_delta(px(40.));
                let amount=if delta.y==px(0.) {delta.x}else{delta.y};
                let step=f32::from(amount).signum() as isize;
                let next=layout.first.saturating_add_signed(-step).min(count.saturating_sub(layout.capacity));
                if next!=layout.first {bar.state.first=next;bar.hover=None;bar.preview=None;bar.persist(cx);cx.defer(position_bar);cx.notify();}
            }))
            .on_mouse_move(cx.listener(|bar, e: &MouseMoveEvent, _, cx| {
                if e.dragging() && bar.drag.is_none() {
                    bar.track(cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .child(
                pill()
                    .id("capsule-master")
                    .left(px(ox + layout.master_x as f32))
                    .top(px(oy + layout.master_y as f32))
                    .role(Role::Button)
                    .aria_label(if count == 0 {
                        crate::i18n::tr("新建便签", "New note")
                    } else if collapsed {
                        crate::i18n::tr("展开胶囊", "Expand capsules")
                    } else {
                        crate::i18n::tr("收起胶囊", "Collapse capsules")
                    })
                    .on_click(cx.listener(|bar, event: &ClickEvent, _, cx| {
                        if matches!(event, ClickEvent::Keyboard(_)) {
                            bar.finish_press(cx);
                        }
                    }))
                    .w(px(master_width(count) as f32))
                    .px(px(10.))
                    .justify_between()
                    .bg(accent)
                    .text_color(ink)
                    .hover(|d| d.opacity(0.82))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|bar, e: &MouseDownEvent, window, cx| {
                            if bar.drag.is_some() {
                                return;
                            }
                            let ((x, y), l) = bar.origin.get();
                            let left = x + l.master_x as f32;
                            bar.hover = None;
                            bar.new_pressed = f32::from(e.position.x) - left < 34.;
                            bar.press = Some(Press {
                                start: cursor(),
                                grab: (
                                    f32::from(e.position.x) - left,
                                    f32::from(e.position.y) - y - l.master_y as f32,
                                ),
                                scale: window.scale_factor(),
                            });
                            cx.notify();
                        }),
                    )
                    .when(self.slot.is_some(), |d| d.border_2().border_color(ink))
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(|bar, _, window, cx| {
                            use crate::i18n::tr;
                            bar.hover=None;bar.preview=None;cx.notify();
                            let pin_label=if bar.state.topmost{tr("取消胶囊置顶","Disable always on top")}else{tr("胶囊置顶","Always on top")};
                            let hwnd=platform::hwnd(window);
                            // TrackPopupMenu pumps Windows messages; release the GPUI input borrow first.
                            cx.spawn(async move |view, cx| {
                                let choice = native_menu(
                                    hwnd,
                                    &[
                                        tr("新建便签", "New note"),
                                        tr("从剪贴板新建", "New note from clipboard"),
                                        tr("打开便签管理", "Open notes"),tr("显示所有桌面便签","Show all desktop notes"),pin_label,tr("隐藏胶囊栏","Hide capsule bar"),
                                    ],
                                );
                                let _ = view.update(cx, |bar, cx| match choice {
                                    Ok(4)=>cx.defer(super::note_cards::show_all),
                                    Ok(5)=>{bar.state.topmost=!bar.state.topmost;bar.persist(cx);cx.defer(position_bar);},
                                    Ok(6)=>cx.defer(toggle_bar),
                                    Ok(1) => cx.defer(|cx| create_card(String::new(), cx)),
                                    Ok(2) => {
                                        cx.defer(|cx| match platform::clipboard::current_text() {
                                            Ok(body) => create_card(body.unwrap_or_default(), cx),
                                            Err(e) => {
                                                platform::startup_error(e.to_string(), cx).detach()
                                            }
                                        })
                                    }
                                    Ok(3) => cx.defer(|cx| {
                                        super::run_builtin_action(
                                            crate::launcher::commands::PaneBuiltinAction::OpenNotes,
                                            cx,
                                        )
                                    }),
                                    Err(e) => platform::startup_error(e.to_string(), cx).detach(),
                                    _ => (),
                                });
                            })
                            .detach();
                        }),
                    )
                    .child(
                        div()
                            .id("quick-create")
                            .role(Role::Button)
                            .aria_label(crate::i18n::tr("新建便签", "New note"))
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(Icon::new(IconName::Plus).size(px(16.)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| {
                                cx.stop_propagation();
                                cx.defer(|cx| create_card(String::new(), cx));
                            }),
                    )
                    .when(count == 0, |d| {
                        d.child(crate::i18n::tr("新建便签", "New note"))
                    })
                    .when(count > 0, |d| {
                        d.child(count.to_string())
                            .child(Icon::new(arrow).size(px(12.)))
                    }),
            )
            .when(!collapsed, |bar| {
                bar.children(self.items.iter().enumerate().filter_map(|(i,(id,title,_))|{
                    let id=*id;
                    let index=i-usize::from(source.is_some_and(|s|s<i));
                    let index=index+usize::from(target.is_some_and(|t|t<=index));
                    if source==Some(i)|| !layout.visible(index){return None;}
                    let (x,y)=layout.item(index);
                    Some(pill().id(("capsule-note",i)).border_2().left(px(ox+x as f32)).top(px(oy+y as f32))
                        .on_mouse_up(
                            MouseButton::Right,
                            cx.listener(move |bar, _, window, cx| {
                                use crate::i18n::tr;
                                bar.hover = None;
                                bar.preview = None;
                                cx.defer(position_bar);
                                cx.notify();
                                let hwnd = platform::hwnd(window);
                                // TrackPopupMenu pumps Windows messages; release the GPUI input borrow first.
                                cx.spawn(async move |view, cx| {
                                    let choice = native_menu(
                                        hwnd,
                                        &[tr("展开为桌面便签","Open on desktop"),tr("编辑便签","Edit note"),tr("隐藏便签","Hide note"),tr("移到回收站","Move to recycle bin")],
                                    );
                                    let _ = view.update(cx, |bar, cx| match choice {
                                        Ok(1|2)=>cx.defer(move|cx|expand(id,matches!(choice,Ok(2)),cx)),
                                        Ok(3)=>bar.remove_note(id,cx),
                                        Ok(4)=>cx.defer(move|cx|{
                                            if let Some(super::NotesWindow(_,panel))=cx.try_global::<super::NotesWindow>() && let Some(panel)=panel.upgrade(){
                                                if let Err(e)=panel.read(cx).card_commands().try_send(crate::notes_panel::Command::Recycle(id,true)){platform::startup_error(e.to_string(),cx).detach();}
                                            }
                                        }),
                                        Err(e) => {
                                            platform::startup_error(e.to_string(), cx).detach()
                                        }
                                        _ => (),
                                    });
                                })
                                .detach();
                            }),
                        )
                        .w(px(160.))
                        .pl(px(14.))
                        .pr(px(4.))
                        .gap(px(6.))
                        .bg(fill)
                        .text_color(fg)
                        .when(self.highlighted == Some(id), |d| {
                            d.border_2().border_color(accent)
                        })
                        .on_hover(cx.listener(move |bar, over: &bool, _, cx| {
                            if *over {
                                bar.hover_note(id, cx);
                            } else if bar.hovered_note == Some(id) {
                                bar.hovered_note = None;
                                bar.hover = None;
                            }
                        }))
                        .on_mouse_move(cx.listener(move |bar, event: &MouseMoveEvent, _, cx| {
                            if !event.dragging() {
                                bar.hover_note(id, cx);
                            }
                        }))
                        .child(
                            div()
                                .id(("open-note", i))
                                .role(Role::Button)
                                .aria_label(title.clone())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(title.clone())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |bar, e: &MouseDownEvent, _, cx| {
                                        bar.hover = None;
                                        bar.hovered_note = None;
                                        bar.preview = None;
                                        bar.member = Some(MemberDrag {
                                            id,
                                            start: cursor(),
                                            moved: false,
                                            grab: (
                                            f32::from(e.position.x)-ox-x as f32,
                                            f32::from(e.position.y)-oy-y as f32,
                                            ),
                                            from_capsule: true,
                                            original_monitor: bar.monitor,
                                            original_hidden: bar.state.hidden,
                                            original_collapsed: bar.state.collapsed,
                                        });
                                        cx.notify();
                                    }),
                                )
                                .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                                    if matches!(event, ClickEvent::Keyboard(_)) {
                                        cx.defer(move|cx|expand(id,false,cx));
                                    }
                                })),
                        )
                        .child(
                            div()
                                .id(("hide-note", i))
                                .role(Role::Button)
                                .aria_label(format!(
                                    "{} {title}",
                                    crate::i18n::tr("从胶囊栏移除，保留便签", "Remove from bar and keep note")
                                ))
                                .tooltip(|_, cx| cx.new(|_| gpui_kit::component::tooltip::Tooltip::new(
                                    crate::i18n::tr("从胶囊栏移除，保留便签", "Remove from bar and keep note")
                                )).into())
                                .size(px(24.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |d| d.bg(hover))
                                .child(Icon::new(IconName::Close).size(px(10.)))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.remove_note(id, cx);
                                    view.hover = None;
                                    view.preview = None;
                                })),
                        ))
                }))
            })
            .when_some(target.filter(|i|!collapsed && layout.visible(*i)), |d, index| {
                let (x,y)=layout.item(index);
                d.child(pill().left(px(ox+x as f32)).top(px(oy+y as f32))
                        .w(px(160.))
                        .bg(accent)
                        .opacity(0.35),
                )
            })
            .on_children_prepainted(move |bounds, window, _| {
                let scale = window.scale_factor();
                let viewport = Bounds::new(point(px(0.), px(0.)), window.viewport_size());
                let bounds: Vec<_> = bounds
                    .into_iter()
                    .map(|bounds| bounds.intersect(&viewport))
                    .filter(|bounds| !bounds.is_empty())
                    .map(|bounds| bounds.scale(scale))
                    .collect();
                if *hit_bounds.borrow() != bounds {
                    *hit_bounds.borrow_mut() = bounds.clone();
                    window.on_next_frame(move |window, cx| {
                        if let Err(error) = platform::host::set_window_region(window, &bounds) {
                            platform::startup_error(error.to_string(), cx).detach();
                        }
                    });
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{CapsuleBarState, DockEdge, Layout};
    #[test]
    fn release_always_docks() {
        for (x, y, edge) in [
            (150., 300., DockEdge::Left),
            (850., 300., DockEdge::Right),
            (500., 200., DockEdge::Top),
            (500., 450., DockEdge::Bottom),
        ] {
            assert_eq!(super::nearest(x, y, 1000., 600.).0, edge);
        }
    }

    #[test]
    fn scrolled_insertion_matches_visible_pills() {
        let mut l = Layout {
            first: 4,
            capacity: 2,
            width: 160,
            ..Default::default()
        };
        assert_eq!(l.item(4), (0, 40));
        assert_eq!(l.insertion(30., 48., 8), Some(4));
        assert_eq!(l.insertion(30., 76., 8), Some(5));
        assert!(!l.visible(3) && l.visible(5) && !l.visible(6));
        l.horizontal = true;
        l.width = super::master_width(8) + 336;
        assert_eq!(l.item(4), (112, 0));
        assert_eq!(l.insertion(120., 16., 8), Some(4));
        assert_eq!(l.insertion(276., 16., 8), Some(5));
        assert_eq!(l.insertion(25., 16., 8), Some(8));
        assert_eq!(l.insertion(25., 58., 8), None);
    }

    #[test]
    fn insertion_follows_expansion_direction() {
        for up in [false, true] {
            let layout = Layout {
                x: 50,
                y: 20,
                master_x: 56,
                master_y: if up { 120 } else { 0 },
                up,
                ..Default::default()
            };
            let at = |dy: f32| {
                layout.insertion(
                    140.,
                    (layout.y + layout.master_y) as f32 + if up { 32. - dy } else { dy },
                    3,
                )
            };
            assert_eq!(at(16.), Some(3));
            assert_eq!(at(36.), Some(0));
            assert_eq!(at(76.), Some(1));
            assert_eq!(at(116.), Some(2));
            assert_eq!(at(148.), Some(3));
            assert_eq!(at(170.), None);
            assert_eq!(layout.insertion(49., 80., 3), None);
        }
    }

    #[test]
    fn empty_master_accepts_first_note() {
        assert_eq!(Layout::default().insertion(50., 16., 0), Some(0));
        assert_eq!(Layout::default().insertion(50., 48., 0), None);
    }

    #[test]
    fn existing_group_keeps_order_and_remembers_sizes() {
        let mut state: CapsuleBarState =
            serde_json::from_str(r#"{"edge":"top","offset_y":45,"note_ids":[5,2]}"#).unwrap();
        assert_eq!(state.note_ids, [5, 2]);
        assert_eq!(state.offset_y, 45);
        state.edge = DockEdge::Free;
        state.offset_x = 300;
        state.sizes.insert(5, (410, 320));
        assert_eq!(
            serde_json::from_slice::<CapsuleBarState>(&serde_json::to_vec(&state).unwrap())
                .unwrap(),
            state
        );
    }
}
