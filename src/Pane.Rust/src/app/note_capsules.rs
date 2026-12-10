use super::{Mode, WindowHost};
use crate::{clipboard, notes, platform, screenshots::PinBounds, storage};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapsuleBarState {
    pub hidden: bool,
    pub edge: DockEdge,
    pub offset_y: i32,
    pub collapsed: bool,
    pub note_ids: Vec<i64>,
}

impl Default for CapsuleBarState {
    fn default() -> Self {
        Self {
            hidden: true,
            edge: DockEdge::Right,
            offset_y: 120,
            collapsed: false,
            note_ids: Vec::new(),
        }
    }
}

impl CapsuleBarState {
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
    let state = clipboard::data_directory()
        .ok()
        .and_then(|d| CapsuleBarState::read(&d).ok())
        .unwrap_or_default();
    if !state.hidden && !state.note_ids.is_empty() {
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
    let state = initial.unwrap_or_else(|| {
        clipboard::data_directory()
            .ok()
            .and_then(|d| CapsuleBarState::read(&d).ok())
            .unwrap_or_default()
    });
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
        window_background: WindowBackgroundAppearance::Blurred,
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

pub(crate) fn fold_note(id: i64, cx: &mut App) {
    let Ok((handle, view)) = ensure_window(None, false, cx) else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        let _ = view.update(cx, |bar, cx| {
            if !bar.state.note_ids.contains(&id) {
                bar.state.note_ids.push(id);
            }
            bar.state.hidden = false;
            bar.persist();
            bar.reload_titles(cx);
        });
        if !platform::visible(window) {
            WindowHost::show(window, cx);
        }
    });
    position_bar(cx);
}

pub(crate) fn toggle_bar(cx: &mut App) {
    let Ok((handle, view)) = ensure_window(None, false, cx) else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        let visible = platform::visible(window);
        let _ = view.update(cx, |bar, cx| {
            bar.state.hidden = visible;
            bar.persist();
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
    if let Some(CapsuleHost(handle, _)) = cx.try_global::<CapsuleHost>() {
        let handle = *handle;
        let _ = handle.update(cx, |_, window, cx| {
            if let Ok(bounds) = platform::pin_bounds(window) {
                let _ = platform::host::set_topmost(
                    window,
                    super::desktop_cards_view::cards_topmost(bounds, cx),
                );
            }
        });
    }
}

fn position_bar(cx: &mut App) {
    let Some(CapsuleHost(handle, view)) = cx.try_global::<CapsuleHost>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    let _ = handle.update(cx, |_, window, cx| {
        let (edge, offset_y, collapsed, count) = view
            .upgrade()
            .map(|v| {
                let b = v.read(cx);
                (
                    b.state.edge,
                    b.state.offset_y,
                    b.state.collapsed,
                    b.state.note_ids.len(),
                )
            })
            .unwrap_or((DockEdge::Right, 120, false, 1));
        if let Some(mon) = platform::host::cursor_monitor() {
            let width = if collapsed { 42 } else { 150 };
            let height = (44 + (count.max(1) as i32) * 34).min(mon.work.bottom - mon.work.top - 40);
            let x = match edge {
                DockEdge::Left => mon.work.left,
                DockEdge::Right => mon.work.right - width,
            };
            let y = (mon.work.top + offset_y).clamp(mon.work.top, mon.work.bottom - height);
            let bounds = PinBounds {
                x,
                y,
                width,
                height,
            };
            let _ = platform::set_pin_bounds(
                window,
                bounds,
                super::desktop_cards_view::cards_topmost(bounds, cx),
            );
        }
    });
}

struct CapsuleBarView {
    state: CapsuleBarState,
    items: Vec<(i64, String, String)>,
    hovered_preview: Option<String>,
    hit_bounds: Rc<RefCell<Vec<Bounds<ScaledPixels>>>>,
}

impl CapsuleBarView {
    fn new(state: CapsuleBarState, cx: &mut Context<Self>) -> Self {
        let mut bar = Self {
            state,
            items: Vec::new(),
            hovered_preview: None,
            hit_bounds: Rc::default(),
        };
        bar.reload_titles(cx);
        bar
    }

    fn persist(&self) {
        if let Ok(dir) = clipboard::data_directory() {
            let _ = self.state.save(&dir);
        }
    }

    fn reload_titles(&mut self, cx: &mut Context<Self>) {
        let ids = self.state.note_ids.clone();
        let job = cx.background_spawn(async move {
            let dir = clipboard::data_directory().ok()?;
            let db = notes::open(&dir.join("notes.sqlite3")).ok()?;
            let list = notes::list(&db, false).ok()?;
            let mut out = Vec::new();
            for id in ids {
                if let Some(note) = list.iter().find(|n| n.id == id) {
                    let preview: String = note.draft.body.chars().take(60).collect();
                    out.push((note.id, note.draft.title.clone(), preview));
                }
            }
            Some(out)
        });
        cx.spawn(async move |view, cx| {
            if let Some(items) = job.await {
                let _ = view.update(cx, |bar, cx| {
                    bar.items = items;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Render for CapsuleBarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hit_bounds = self.hit_bounds.clone();
        let collapse_label = if self.state.collapsed {
            crate::i18n::tr("展开胶囊", "Expand capsules")
        } else {
            crate::i18n::tr("收起胶囊", "Collapse capsules")
        };
        div()
            .size_full()
            .p_1()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("capsule-collapse")
                            .ghost()
                            .icon(if self.state.collapsed {
                                IconName::ChevronLeft
                            } else {
                                IconName::ChevronRight
                            })
                            .tooltip(collapse_label)
                            .accessibility_label(collapse_label)
                            .on_click(cx.listener(|bar, _, _, cx| {
                                bar.state.collapsed = !bar.state.collapsed;
                                bar.persist();
                                position_bar(cx);
                                cx.notify();
                            })),
                    )
                    .when(!self.state.collapsed, |row| {
                        row.child(
                            Button::new("capsule-edge")
                                .ghost()
                                .label(match self.state.edge {
                                    DockEdge::Left => "L",
                                    DockEdge::Right => "R",
                                })
                                .tooltip(crate::i18n::tr("切换屏幕边缘", "Switch screen edge"))
                                .accessibility_label(match self.state.edge {
                                    DockEdge::Left => crate::i18n::tr(
                                        "将胶囊移至右侧边缘",
                                        "Move capsules to right edge",
                                    ),
                                    DockEdge::Right => crate::i18n::tr(
                                        "将胶囊移至左侧边缘",
                                        "Move capsules to left edge",
                                    ),
                                })
                                .on_click(cx.listener(|bar, _, _, cx| {
                                    bar.state.edge = match bar.state.edge {
                                        DockEdge::Left => DockEdge::Right,
                                        DockEdge::Right => DockEdge::Left,
                                    };
                                    bar.persist();
                                    position_bar(cx);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(!self.state.collapsed, |bar| {
                bar.children(
                    self.items
                        .iter()
                        .enumerate()
                        .map(|(i, (id, title, preview))| {
                            let id = *id;
                            let preview_text = preview.clone();
                            Button::new(("capsule-note", i))
                                .ghost()
                                .label(title.clone())
                                .tooltip(preview_text)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.hovered_preview = None;
                                    super::open_note(id, cx);
                                }))
                        }),
                )
            })
            .when_some(self.hovered_preview.clone(), |bar, text| {
                bar.child(div().text_xs().px_1().child(text))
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
