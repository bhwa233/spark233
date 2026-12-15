use crate::{
    ai, app,
    translation::{self, Entry, Language},
    ui,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::time::Duration;

// Match the existing translation window's pause before translating typed text.
const TYPING_PAUSE: Duration = Duration::from_millis(600);

pub struct TranslationPanel {
    embedded: bool,
    history_focus: FocusHandle,
    source: Entity<TextareaState>,
    result: Entity<TextareaState>,
    _source_changes: Subscription,
    observed: String,
    target: Option<Language>,
    request: Option<Task<()>>,
    partial: String,
    history: Vec<Entry>,
    recording: bool,
    show_history: bool,
    history_task: Option<Task<()>>,
    error: Option<String>,
}

enum HistoryChange {
    Read,
    Record(bool),
    Remove(Option<Entry>),
}

impl TranslationPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(crate::i18n::tr("源文本", "Source text"))
        });
        let result = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(crate::i18n::tr("翻译", "Translation"))
        });
        let source_changes = cx.subscribe_in(
            &source,
            window,
            |view, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = view.source.read(cx).value().trim().to_owned();
                    if text != view.observed {
                        view.observed = text;
                        view.translate(true, window, cx);
                    }
                }
            },
        );
        Self {
            embedded: false,
            history_focus: cx.focus_handle(),
            source,
            result,
            _source_changes: source_changes,
            observed: String::new(),
            target: None,
            request: None,
            partial: String::new(),
            history: Vec::new(),
            recording: false,
            show_history: false,
            history_task: None,
            error: None,
        }
    }

    pub(crate) fn embedded(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut panel = Self::new(window, cx);
        panel.embedded = true;
        panel
    }

    pub fn show(&mut self, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_history = false;
        if let Some(text) = text {
            self.set_source(text, window, cx);
            self.translate(false, window, cx);
        }
        self.source
            .update(cx, |source, cx| source.focus(window, cx));
        cx.notify();
    }

    fn set_source(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.observed = text.trim().to_owned();
        self.source
            .update(cx, |source, cx| source.set_value(text, window, cx));
    }

    fn translate(&mut self, typed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !app::host_settings(cx).module_enabled(crate::settings::ModuleId::Ai) {
            self.stop(window, cx);
            self.error = Some(crate::i18n::tr("AI 模块已停用", "AI is disabled").to_owned());
            cx.notify();
            return;
        }
        self.request = None;
        self.error = None;
        self.partial.clear();
        self.result
            .update(cx, |result, cx| result.set_value("", window, cx));
        if self.observed.is_empty() {
            cx.notify();
            return;
        }

        let source = self.observed.clone();
        let target = translation::target(&source, self.target).name();
        let delay = typed.then(|| cx.background_executor().timer(TYPING_PAUSE));
        let (send, receive) = async_channel::unbounded::<String>();
        let job = cx.background_spawn(async move {
            if let Some(delay) = delay {
                delay.await;
            }
            let data = crate::storage::data_directory()?;
            let settings = ai::Settings::read(&data)?;
            let endpoint = settings.endpoint(settings.active);
            let prompt = ai::translation_prompt(target);
            let message = ai::Message {
                role: ai::Role::User,
                text: source,
            };
            let mut result = String::new();
            ai::stream(
                &endpoint,
                std::slice::from_ref(&message),
                Some(&prompt),
                true,
                |delta| {
                    result.push_str(&delta);
                    send.try_send(delta)?;
                    Ok(())
                },
            )
            .await?;
            if !result.trim().is_empty() {
                translation::remember(
                    &data,
                    &Entry {
                        source: message.text,
                        target: target.to_owned(),
                        result,
                    },
                )?;
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        });
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(delta) = receive.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.partial.push_str(&delta);
                    cx.notify();
                });
            }
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.stop(window, cx);
                    view.error = result.err().map(|error| error.to_string());
                    if view.show_history && view.history_task.is_none() {
                        view.change_history(HistoryChange::Read, cx);
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    pub(crate) fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.take().is_some() {
            let text = std::mem::take(&mut self.partial);
            self.result
                .update(cx, |result, cx| result.set_value(text, window, cx));
            cx.notify();
        }
    }

    fn change_history(&mut self, change: HistoryChange, cx: &mut Context<Self>) {
        let job = cx.background_spawn(async move {
            let data = crate::storage::data_directory()?;
            match change {
                HistoryChange::Read => {}
                HistoryChange::Record(enabled) => translation::set_remember(&data, enabled)?,
                HistoryChange::Remove(entry) => translation::remove(&data, entry.as_ref())?,
            }
            translation::history(&data)
        });
        self.history_task = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                view.history_task = None;
                match result {
                    Ok((recording, history)) => {
                        view.recording = recording;
                        view.history = history;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn editor(&self, original: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let state = if original { &self.source } else { &self.result };
        let streaming = !original && self.request.is_some();
        let label = if original {
            crate::i18n::tr("源文本", "Source")
        } else {
            crate::i18n::tr("翻译", "Translation")
        };
        let lookup = if original {
            crate::i18n::tr("离线查找所选源文本", "Look up selected source text offline")
        } else {
            crate::i18n::tr("离线查找所选译文", "Look up selected translation offline")
        };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(label)
                    .child(
                        Button::new(if original {
                            "source-lookup"
                        } else {
                            "result-lookup"
                        })
                        .icon(IconName::BookOpen)
                        .ghost()
                        .tooltip(lookup)
                        .accessibility_label(lookup)
                        .disabled(streaming)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let state = if original { &view.source } else { &view.result };
                            let text = state.read(cx).selected_text().to_string();
                            if text.trim().is_empty() {
                                view.error = Some(
                                    crate::i18n::tr(
                                        "选择单词或短语进行查词",
                                        "Select a word or phrase to look it up",
                                    )
                                    .to_owned(),
                                );
                                cx.notify();
                            } else {
                                app::open_dictionary(Some(text), cx);
                            }
                        })),
                    ),
            )
            .child(
                div()
                    .id(if original {
                        "translation-source"
                    } else {
                        "translation-result"
                    })
                    .flex_1()
                    .min_h_0()
                    .when(!streaming, |body| {
                        body.child(
                            Textarea::new(state)
                                .aria_label(if original {
                                    crate::i18n::tr("源文本", "Source text")
                                } else {
                                    crate::i18n::tr("译文", "Translated text")
                                })
                                .readonly(!original)
                                .size_full(),
                        )
                    })
                    .when(streaming, |body| {
                        body.overflow_y_scroll().child(self.partial.clone())
                    }),
            )
    }

    fn render_history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.history_task.is_some();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        Button::new("translation-record")
                            .label(if self.recording {
                                crate::i18n::tr("暂停历史记录", "Pause history")
                            } else {
                                crate::i18n::tr("记录翻译", "Record translations")
                            })
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.change_history(HistoryChange::Record(!view.recording), cx);
                            })),
                    )
                    .child(
                        Button::new("translation-clear-history")
                            .label(crate::i18n::tr("清空历史", "Clear history"))
                            .ghost()
                            .disabled(busy || self.history.is_empty())
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.change_history(HistoryChange::Remove(None), cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("translation-history")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.history.is_empty() && !busy, |list| {
                        list.child(
                            div()
                                .id("translation-history-empty")
                                .role(Role::Status)
                                .aria_label(crate::i18n::tr(
                                    "没有翻译历史",
                                    "No translation history",
                                ))
                                .child(crate::i18n::tr("没有翻译历史", "No translation history")),
                        )
                    })
                    .children(
                        self.history
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(index, entry)| {
                                let previous = entry.clone();
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_start()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .p_1()
                                            .id(("translation-history-entry", index))
                                            .cursor_pointer()
                                            .child(div().child(entry.source.clone()))
                                            .child(div().text_sm().child(entry.result.clone()))
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.request = None;
                                                view.partial.clear();
                                                view.target =
                                                    Language::ALL.into_iter().find(|language| {
                                                        language.name() == previous.target
                                                    });
                                                view.set_source(
                                                    previous.source.clone(),
                                                    window,
                                                    cx,
                                                );
                                                view.result.update(cx, |result, cx| {
                                                    result.set_value(
                                                        previous.result.clone(),
                                                        window,
                                                        cx,
                                                    )
                                                });
                                                view.show_history = false;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new(("translation-delete", index))
                                            .icon(IconName::Trash)
                                            .ghost()
                                            .tooltip(crate::i18n::tr(
                                                "删除翻译",
                                                "Delete translation",
                                            ))
                                            .accessibility_label(crate::i18n::tr(
                                                "删除翻译",
                                                "Delete translation",
                                            ))
                                            .disabled(busy)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.change_history(
                                                    HistoryChange::Remove(Some(entry.clone())),
                                                    cx,
                                                );
                                            })),
                                    )
                            }),
                    ),
            )
    }
}

impl Render for TranslationPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::i18n::refresh_placeholder!(
            self.source,
            crate::i18n::tr("源文本", "Source text"),
            window,
            cx
        );
        crate::i18n::refresh_placeholder!(
            self.result,
            crate::i18n::tr("翻译", "Translation"),
            window,
            cx
        );

        let running = self.request.is_some();
        let detected = translation::detect(&self.observed)
            .map_or(crate::i18n::tr("自动检测", "Auto detect"), Language::label);
        let target = translation::target(&self.observed, self.target);
        let view = cx.weak_entity();
        ui::form_with_tab_navigation()
            .size_full()
            .bg(cx.theme().background)
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.alt || key.modifiers.shift || key.modifiers.platform {
                    return;
                }
                match (key.key.as_str(), key.modifiers.control) {
                    ("enter", true) => view.translate(false, window, cx),
                    ("escape", false) if view.show_history => {
                        view.show_history = false;
                        view.history_focus.focus(window, cx);
                    }
                    ("escape", false) => {
                        view.set_source(String::new(), window, cx);
                        view.translate(false, window, cx);
                        view.source
                            .update(cx, |source, cx| source.focus(window, cx));
                    }
                    ("w", true) if !view.embedded => {
                        view.stop(window, cx);
                        app::dismiss(window, cx, true);
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .flex()
            .flex_col()
            .child(
                app::chrome::secondary_header(
                    IconName::Languages,
                    if self.show_history {
                        crate::i18n::tr("翻译历史", "Translation history")
                    } else {
                        crate::i18n::tr("翻译", "Translate")
                    },
                    cx,
                )
                .when(!self.show_history, |header| {
                    header.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(detected)
                            .child("→")
                            .child(
                                Button::new("translation-language")
                                    .small()
                                    .label(if self.target.is_none() {
                                        crate::i18n::tr_format!(
                                            "自动 · {}",
                                            "Auto · {}",
                                            target.label()
                                        )
                                    } else {
                                        target.label().to_owned()
                                    })
                                    .ghost()
                                    .dropdown_menu(move |menu, _, _| {
                                        std::iter::once(None)
                                            .chain(Language::ALL.into_iter().map(Some))
                                            .fold(menu, |menu, language| {
                                                let view = view.clone();
                                                menu.item(
                                                    PopupMenuItem::new(language.map_or(
                                                        crate::i18n::tr("自动", "Auto"),
                                                        Language::label,
                                                    ))
                                                    .on_click(move |_, window, cx| {
                                                        let _ = view.update(cx, |view, cx| {
                                                            view.target = language;
                                                            view.translate(false, window, cx);
                                                        });
                                                    }),
                                                )
                                            })
                                    }),
                            )
                            .child(
                                Button::new("translation-run")
                                    .small()
                                    .when(!running, |b| b.primary())
                                    .when(running, |b| b.danger())
                                    .label(if running {
                                        crate::i18n::tr("停止", "Stop")
                                    } else {
                                        crate::i18n::tr("翻译", "Translate")
                                    })
                                    .disabled(self.observed.is_empty())
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        if running {
                                            view.stop(window, cx);
                                        } else {
                                            view.translate(false, window, cx);
                                        }
                                    })),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(
                            Button::new("translation-open-dictionary")
                                .icon(IconName::BookOpen)
                                .ghost()
                                .tooltip(crate::i18n::tr("离线词典", "Offline dictionary"))
                                .accessibility_label(crate::i18n::tr(
                                    "离线词典",
                                    "Offline dictionary",
                                ))
                                .on_click(|_, _, cx| app::open_dictionary(None, cx)),
                        )
                        .child(
                            Button::new("translation-provider-settings")
                                .icon(IconName::Settings)
                                .ghost()
                                .tooltip(crate::i18n::tr("AI 服务商设置", "AI provider settings"))
                                .accessibility_label(crate::i18n::tr(
                                    "AI 服务商设置",
                                    "AI provider settings",
                                ))
                                .on_click(|_, _, cx| app::open_ai_settings(cx)),
                        )
                        .child(
                            Button::new("translation-history-toggle")
                                .track_focus(&self.history_focus)
                                .icon(IconName::Clock)
                                .ghost()
                                .tooltip(crate::i18n::tr("翻译历史", "Translation history"))
                                .accessibility_label(crate::i18n::tr(
                                    "翻译历史",
                                    "Translation history",
                                ))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.show_history = !view.show_history;
                                    view.error = None;
                                    if view.show_history && view.history_task.is_none() {
                                        view.change_history(HistoryChange::Read, cx);
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(!self.embedded, |tools| {
                            tools
                                .child(app::chrome::window_caption_controls(
                                    "translation-win",
                                    window,
                                    false,
                                ))
                                .child(
                                    Button::new("translation-close")
                                        .icon(IconName::X)
                                        .ghost()
                                        .tooltip(crate::i18n::tr("关闭", "Close"))
                                        .accessibility_label(crate::i18n::tr("关闭", "Close"))
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.stop(window, cx);
                                            app::dismiss(window, cx, true);
                                        })),
                                )
                        }),
                ),
            )
            .when(self.show_history, |panel| {
                panel.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .child(self.render_history(cx)),
                )
            })
            .when(!self.show_history, |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(div().flex_1().min_w_0().p_4().child(self.editor(true, cx)))
                        .child(Separator::vertical())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .bg(cx.theme().group_box)
                                .p_4()
                                .child(self.editor(false, cx)),
                        ),
                )
            })
            .when_some(self.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .px_4()
                        .pb_2()
                        .child(Alert::error("translation-error-alert", error)),
                )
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
                                    .child(Kbd::label("Ctrl+Enter"))
                                    .child(crate::i18n::tr("翻译", "Translate")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(Kbd::label("Esc"))
                                    .child(crate::i18n::tr("清空", "Clear")),
                            ),
                    )
                    .child(crate::i18n::tr_format!(
                        "{} 个字符",
                        "{} chars",
                        self.observed.chars().count()
                    )),
            )
    }
}
