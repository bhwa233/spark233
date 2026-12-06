use crate::{
    app, clipboard, platform,
    words::{self, Join, Split},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::BTreeSet;

pub enum Source {
    ForegroundSelection,
    Clipboard,
    History(String),
}

pub struct WordsPanel {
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
    pub fn new() -> Self {
        Self {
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
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn select_range(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((anchor, include, base)) = &self.drag
            && let Some(split) = &self.split
        {
            self.selected.clone_from(base);
            let (first, last) = ((*anchor).min(index), (*anchor).max(index));
            for (index, piece) in (first..=last).zip(&split.pieces[first..=last]) {
                if first != last && !self.punctuation && piece.punctuation {
                    self.selected.remove(&index);
                } else if *include {
                    self.selected.insert(index);
                } else {
                    self.selected.remove(&index);
                }
            }
            cx.notify();
        }
    }

    fn hide(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.loading = None;
        self.drag = None;
        app::dismiss(window, cx, true);
    }
}

impl Render for WordsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child("Words")
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("load-clipboard")
                                    .icon(IconName::Clipboard)
                                    .ghost()
                                    .tooltip("Load clipboard")
                                    .accessibility_label("Load clipboard")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load(Source::Clipboard, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("close-words")
                                    .icon(IconName::X)
                                    .ghost()
                                    .tooltip("Close")
                                    .accessibility_label("Close words")
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.hide(window, cx)),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .id("word-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div().flex().flex_wrap().gap_1().children(
                            self.split
                                .iter()
                                .flat_map(|split| {
                                    split.pieces.iter().enumerate().map(move |(index, piece)| {
                                        (index, &split.source[piece.range.clone()])
                                    })
                                })
                                .map(|(index, text)| {
                                    let selected = self.selected.contains(&index);
                                    Button::new(("word", index))
                                        .label(text.to_owned())
                                        .when(!selected, |button| button.ghost())
                                        .toggled(selected)
                                        .on_click(cx.listener(move |this, event, _, cx| {
                                            // Mouse selection happens on press so it can extend as the pointer moves.
                                            if !matches!(event, ClickEvent::Mouse(_)) {
                                                if !this.selected.remove(&index) {
                                                    this.selected.insert(index);
                                                }
                                                cx.notify();
                                            }
                                        }))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.drag = Some((
                                                    index,
                                                    !this.selected.contains(&index),
                                                    this.selected.clone(),
                                                ));
                                                this.select_range(index, cx);
                                            }),
                                        )
                                        .on_mouse_move(cx.listener(
                                            move |this, event: &MouseMoveEvent, _, cx| {
                                                if event.pressed_button == Some(MouseButton::Left) {
                                                    this.select_range(index, cx);
                                                }
                                            },
                                        ))
                                }),
                        ),
                    )
                    .when(!has_words, |area| {
                        area.child(if self.loading.is_some() {
                            "Loading words"
                        } else {
                            "No text selected"
                        })
                    }),
            )
            .when(!joined.is_empty(), |pane| {
                pane.child(
                    div()
                        .id("words-preview")
                        .role(Role::Group)
                        .aria_label(joined.clone())
                        .max_h(px(86.))
                        .overflow_y_scroll()
                        .text_sm()
                        .child(joined.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div().flex().gap_1().children(
                            [
                                (Join::Smart, "Smart"),
                                (Join::Space, "Space"),
                                (Join::Line, "Line"),
                            ]
                            .into_iter()
                            .map(|(join, label)| {
                                Button::new(label)
                                    .label(label)
                                    .when(self.join != join, |button| button.ghost())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.join = join;
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(
                        Button::new("select-all-words")
                            .label("Select all")
                            .ghost()
                            .disabled(!has_words)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(split) = &this.split {
                                    this.selected = (0..split.pieces.len()).collect();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("copy-words")
                            .label("Copy")
                            .icon(IconName::Copy)
                            .disabled(joined.is_empty())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let result =
                                    platform::clipboard::prepare(clipboard::Content::Text {
                                        plain: joined.clone(),
                                        html: None,
                                        rtf: None,
                                    })
                                    .and_then(|content| {
                                        platform::clipboard::write(window, content)
                                    });
                                match result {
                                    Ok(()) if this.close_after_copy => this.hide(window, cx),
                                    Ok(()) => this.error = None,
                                    Err(error) => this.error = Some(error.to_string()),
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(
                        Checkbox::new("words-punctuation")
                            .label("Include punctuation")
                            .checked(self.punctuation)
                            .on_change(cx.listener(|this, enabled, _, cx| {
                                this.punctuation = *enabled;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("words-close-copy")
                            .label("Close after copy")
                            .checked(self.close_after_copy)
                            .on_change(cx.listener(|this, enabled, _, cx| {
                                this.close_after_copy = *enabled;
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.error.clone(), |pane, error| {
                pane.child(div().text_sm().child(error))
            })
    }
}
