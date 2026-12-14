use crate::{
    app, clipboard, platform,
    words::{self, Join, Split},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::BTreeSet;

pub enum Source {
    ForegroundSelection,
    Clipboard,
    History(String),
}

pub struct WordsPanel {
    focus: FocusHandle,
    scroll: ScrollHandle,
    cursor: usize,
    anchor: Option<usize>,
    shift_base: Option<BTreeSet<usize>>,
    keyboard: bool,
    split: Option<Split>,
    selected: BTreeSet<usize>,
    drag: Option<(usize, bool, BTreeSet<usize>)>,
    join: Join,
    punctuation: bool,
    close_after_copy: bool,
    loading: Option<Task<()>>,
    error: Option<String>,
}

impl WordsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            cursor: 0,
            anchor: None,
            shift_base: None,
            keyboard: false,
            split: None,
            selected: BTreeSet::new(),
            drag: None,
            join: Join::Smart,
            punctuation: false,
            close_after_copy: true,
            loading: None,
            error: None,
        }
    }

    pub fn load(&mut self, source: Source, window: &Window, cx: &mut Context<Self>) {
        let cfg = app::host_settings(cx).words;
        self.join = match cfg.join {
            crate::settings::WordsJoinMode::Smart => Join::Smart,
            crate::settings::WordsJoinMode::Space => Join::Space,
            crate::settings::WordsJoinMode::None => Join::Line,
        };
        self.punctuation = cfg.drag_punctuation;
        self.close_after_copy = cfg.close_after_copy;
        self.error = None;
        self.drag = None;
        self.selected.clear();
        self.split = None;
        self.cursor = 0;
        self.anchor = None;
        self.shift_base = None;
        self.keyboard = false;
        self.scroll.set_offset(point(px(0.), px(0.)));
        let read = cx.background_spawn(async move {
            let text = match source {
                Source::ForegroundSelection => match platform::selection::selected_text() {
                    Ok(Some(text)) => Some(text),
                    Ok(None) => platform::clipboard::current_text()?,
                    Err(error) => return Err(error.into()),
                },
                Source::Clipboard => platform::clipboard::current_text()?,
                Source::History(text) => Some(text),
            };
            let result = text
                .filter(|text| !text.trim().is_empty())
                .map(words::split);
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(result)
        });
        self.loading = Some(cx.spawn_in(window, async move |view, cx| {
            let result = read.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    match result {
                        Ok(split) => view.split = split,
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    view.loading = None;
                    if !platform::visible(window) {
                        app::show_words_window(window, cx);
                    }
                    view.focus.focus(window, cx);
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn select_range(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((anchor, include, base)) = self.drag.clone() {
            self.cursor = index;
            self.set_range(anchor, index, include, base, anchor == index);
            cx.notify();
        }
    }

    fn set_range(
        &mut self,
        anchor: usize,
        index: usize,
        include: bool,
        base: BTreeSet<usize>,
        single: bool,
    ) {
        let Some(split) = &self.split else { return };
        self.selected = base;
        let (first, last) = (anchor.min(index), anchor.max(index));
        for (index, piece) in (first..=last).zip(&split.pieces[first..=last]) {
            if include && (single || self.punctuation || !piece.punctuation) {
                self.selected.insert(index);
            } else {
                self.selected.remove(&index);
            }
        }
    }

    fn move_cursor(&mut self, key: &str, extend: bool) {
        let Some(split) = &self.split else { return };
        let count = split.pieces.len();
        if count == 0 {
            return;
        }
        let next = match key {
            "left" => self.cursor.saturating_sub(1),
            "right" => (self.cursor + 1).min(count - 1),
            _ => {
                let Some(origin) = self.scroll.bounds_for_item(self.cursor) else {
                    return;
                };
                let center = origin.center();
                (0..count)
                    .filter_map(|index| {
                        let bounds = self.scroll.bounds_for_item(index)?;
                        let dy = bounds.top() - origin.top();
                        if (key == "down" && dy <= px(4.)) || (key == "up" && dy >= px(-4.)) {
                            return None;
                        }
                        let distance = f32::from(dy).abs() * 4.
                            + f32::from(bounds.center().x - center.x).abs();
                        Some((index, distance))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map_or(self.cursor, |(index, _)| index)
            }
        };
        if extend {
            let anchor = *self.anchor.get_or_insert(self.cursor);
            let base = self
                .shift_base
                .get_or_insert_with(|| self.selected.clone())
                .clone();
            self.set_range(anchor, next, true, base, false);
        } else {
            self.shift_base = None;
        }
        self.cursor = next;
        self.keyboard = true;
        self.scroll.scroll_to_item(next);
    }

    fn send(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(split) = &self.split {
            let text = split.joined(&self.selected, self.join);
            if !text.is_empty() {
                self.hide(window, cx);
                app::launcher_text(text, cx);
            }
        }
    }

    fn hide(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.loading = None;
        self.drag = None;
        app::dismiss(window, cx, true);
    }

    fn copy(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(split) = self.split.as_ref() else {
            return;
        };
        let plain = split.joined(&self.selected, self.join);
        if plain.is_empty() {
            return;
        }
        let result = platform::clipboard::prepare(clipboard::Content::Text {
            plain,
            html: None,
            rtf: None,
        })
        .and_then(|content| platform::clipboard::write(window, content));
        match result {
            Ok(()) if self.close_after_copy => self.hide(window, cx),
            Ok(()) => self.error = None,
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }
}

impl Render for WordsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let joined = self
            .split
            .as_ref()
            .map(|split| split.joined(&self.selected, self.join))
            .unwrap_or_default();
        let has_words = self
            .split
            .as_ref()
            .is_some_and(|split| !split.pieces.is_empty());
        div()
            .id("words-panel")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.alt || key.modifiers.platform {
                    return;
                }
                match (key.key.as_str(), key.modifiers.control) {
                    ("left" | "right" | "up" | "down", false) => {
                        this.move_cursor(&key.key, key.modifiers.shift)
                    }
                    ("space", false)
                        if this
                            .split
                            .as_ref()
                            .is_some_and(|split| !split.pieces.is_empty()) =>
                    {
                        this.keyboard = true;
                        this.anchor = Some(this.cursor);
                        this.shift_base = None;
                        if !this.selected.remove(&this.cursor) {
                            this.selected.insert(this.cursor);
                        }
                    }
                    ("tab", false)
                        if app::host_settings(cx)
                            .module_enabled(crate::settings::ModuleId::Launcher) =>
                    {
                        this.send(window, cx)
                    }
                    ("escape", false) if !this.selected.is_empty() => {
                        this.selected.clear();
                        this.drag = None;
                        this.anchor = None;
                        this.shift_base = None;
                    }
                    ("escape", false) | ("w", true) => this.hide(window, cx),
                    ("a", true) => {
                        if let Some(split) = &this.split {
                            this.selected = (0..split.pieces.len()).collect();
                            this.anchor = Some(0);
                            this.shift_base = None;
                        }
                    }
                    ("enter", false) | ("c", true) => this.copy(window, cx),
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
                if !event.modifiers.shift {
                    this.shift_base = None;
                }
            }))
            .size_full()
            .bg(cx.theme().background)
            .flex()
            .flex_col()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .child(
                app::chrome::secondary_header(IconName::Type, crate::i18n::tr("分词", "Words"), cx)
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("load-clipboard")
                                    .icon(IconName::Clipboard)
                                    .ghost()
                                    .tooltip(crate::i18n::tr("读取剪贴板", "Load clipboard"))
                                    .accessibility_label(crate::i18n::tr(
                                        "读取剪贴板",
                                        "Load clipboard",
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load(Source::Clipboard, window, cx)
                                    })),
                            )
                            .child(app::chrome::window_caption_controls(
                                "words-win",
                                window,
                                false,
                            ))
                            .child(
                                Button::new("close-words")
                                    .icon(IconName::X)
                                    .ghost()
                                    .tooltip(crate::i18n::tr("关闭", "Close"))
                                    .accessibility_label(crate::i18n::tr("关闭分词", "Close words"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.hide(window, cx)),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .id("word-list")
                            .flex_1()
                            .min_h_0()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().group_box)
                            .p_4()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_start()
                            .content_start()
                            .children(
                                self.split
                                    .iter()
                                    .flat_map(|split| {
                                        split.pieces.iter().enumerate().map(
                                            move |(index, piece)| {
                                                (index, &split.source[piece.range.clone()])
                                            },
                                        )
                                    })
                                    .map(|(index, text)| {
                                        let selected = self.selected.contains(&index);
                                        Button::new(("word", index))
                                            .label(text.to_owned())
                                            .when(selected, |button| button.primary())
                                            .when(!selected, |button| button.ghost())
                                            .when(self.keyboard && self.cursor == index, |button| {
                                                button.border_1().border_color(cx.theme().primary)
                                            })
                                            .toggled(selected)
                                            .on_click(cx.listener(move |this, event, _, cx| {
                                                // Mouse selection happens on press so it can extend as the pointer moves.
                                                if !matches!(event, ClickEvent::Mouse(_)) {
                                                    this.cursor = index;
                                                    this.anchor = Some(index);
                                                    this.shift_base = None;
                                                    if !this.selected.remove(&index) {
                                                        this.selected.insert(index);
                                                    }
                                                    cx.notify();
                                                }
                                            }))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(
                                                    move |this, event: &MouseDownEvent, _, cx| {
                                                        this.cursor = index;
                                                        this.keyboard = false;
                                                        this.shift_base = None;
                                                        if event.modifiers.shift
                                                            && let Some(anchor) = this.anchor
                                                        {
                                                            this.set_range(
                                                                anchor,
                                                                index,
                                                                true,
                                                                this.selected.clone(),
                                                                false,
                                                            );
                                                            cx.notify();
                                                            return;
                                                        }
                                                        this.anchor = Some(index);
                                                        this.drag = Some((
                                                            index,
                                                            !this.selected.contains(&index),
                                                            this.selected.clone(),
                                                        ));
                                                        this.select_range(index, cx);
                                                    },
                                                ),
                                            )
                                            .on_mouse_move(cx.listener(
                                                move |this, event: &MouseMoveEvent, _, cx| {
                                                    if event.pressed_button
                                                        == Some(MouseButton::Left)
                                                    {
                                                        this.select_range(index, cx);
                                                    }
                                                },
                                            ))
                                    }),
                            )
                            .when(!has_words, |area| {
                                area.child(if self.loading.is_some() {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(Spinner::new().small())
                                        .child(crate::i18n::tr("正在分词", "Loading words"))
                                        .into_any_element()
                                } else {
                                    Empty::new()
                                        .header(EmptyHeader::new().description(
                                            EmptyDescription::new().child(crate::i18n::tr(
                                                "未选择文本",
                                                "No text selected",
                                            )),
                                        ))
                                        .into_any_element()
                                })
                            }),
                    ),
            )
            .when(!joined.is_empty(), |pane| {
                pane.child(
                    div()
                        .id("words-preview")
                        .role(Role::Group)
                        .aria_label(joined.clone())
                        .mx_4()
                        .px_3()
                        .py_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().group_box)
                        .max_h(px(86.))
                        .overflow_y_scroll()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_sm()
                        .child(joined.clone()),
                )
            })
            .child(
                div()
                    .px_4()
                    .pt_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        ButtonGroup::new("words-join-mode").small().children(
                            [
                                (Join::Smart, crate::i18n::tr("智能拼接", "Smart")),
                                (Join::Space, crate::i18n::tr("空格拼接", "Space")),
                                (Join::Line, crate::i18n::tr("换行拼接", "Line")),
                            ]
                            .into_iter()
                            .map(|(join, label)| {
                                Button::new(label)
                                    .label(label)
                                    .selected(self.join == join)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.join = join;
                                        let mut settings = app::host_settings(cx);
                                        settings.words.join = match join {
                                            Join::Smart => crate::settings::WordsJoinMode::Smart,
                                            Join::Space => crate::settings::WordsJoinMode::Space,
                                            Join::Line => crate::settings::WordsJoinMode::None,
                                        };
                                        this.error =
                                            app::apply_host_settings(settings, true, cx).err();
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(
                        Button::new("select-all-words")
                            .label(crate::i18n::tr("全选", "Select all"))
                            .ghost()
                            .disabled(!has_words)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(split) = &this.split {
                                    this.selected = (0..split.pieces.len()).collect();
                                    this.anchor = Some(0);
                                    this.shift_base = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("copy-words")
                            .primary()
                            .label(crate::i18n::tr("复制", "Copy"))
                            .icon(IconName::Copy)
                            .disabled(joined.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
                    )
                    .when(
                        app::host_settings(cx).module_enabled(crate::settings::ModuleId::Launcher),
                        |bar| {
                            bar.child(
                                Button::new("send-words")
                                    .label(crate::i18n::tr("发送到启动器", "Send to Launcher"))
                                    .disabled(joined.is_empty())
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.send(window, cx)),
                                    ),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .px_4()
                    .py_2()
                    .flex()
                    .gap_4()
                    .child(
                        Switch::new("words-punctuation")
                            .label(crate::i18n::tr("包含标点", "Include punctuation"))
                            .checked(self.punctuation)
                            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                this.punctuation = *enabled;
                                cx.notify();
                            })),
                    )
                    .child(
                        Switch::new("words-close-copy")
                            .label(crate::i18n::tr("复制后关闭", "Close after copy"))
                            .checked(self.close_after_copy)
                            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                this.close_after_copy = *enabled;
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.error.clone(), |pane, error| {
                pane.child(Alert::error("words-error-alert", error))
            })
            .child(
                app::chrome::secondary_footer(cx)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(Kbd::label("Enter"))
                                    .child(crate::i18n::tr("复制", "Copy")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(Kbd::label("Esc"))
                                    .child(crate::i18n::tr("关闭", "Close")),
                            ),
                    )
                    .child(crate::i18n::tr_format!(
                        "{} 个词块 · {} 个字符",
                        "{} pieces · {} chars",
                        self.selected.len(),
                        joined.chars().count()
                    )),
            )
    }
}
