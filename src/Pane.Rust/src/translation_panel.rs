use crate::{
    ai, app, clipboard,
    translation::{self, Entry, Language},
    ui,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::time::Duration;

// Match the existing translation window's pause before translating typed text.
const TYPING_PAUSE: Duration = Duration::from_millis(600);

pub struct TranslationPanel {
    embedded: bool,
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
        let source = cx.new(|cx| TextareaState::new(window, cx).placeholder("Source text"));
        let result = cx.new(|cx| TextareaState::new(window, cx).placeholder("Translation"));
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
            let data = clipboard::data_directory()?;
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

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.take().is_some() {
            let text = std::mem::take(&mut self.partial);
            self.result
                .update(cx, |result, cx| result.set_value(text, window, cx));
            cx.notify();
        }
    }

    fn change_history(&mut self, change: HistoryChange, cx: &mut Context<Self>) {
        let job = cx.background_spawn(async move {
            let data = clipboard::data_directory()?;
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
        let label = if original { "Source" } else { "Translation" };
        let lookup = if original {
            "Look up selected source text offline"
        } else {
            "Look up selected translation offline"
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
                                view.error =
                                    Some("Select a word or phrase to look it up".to_owned());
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
                                    "Source text"
                                } else {
                                    "Translated text"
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
                                "Pause history"
                            } else {
                                "Record translations"
                            })
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.change_history(HistoryChange::Record(!view.recording), cx);
                            })),
                    )
                    .child(
                        Button::new("translation-clear-history")
                            .label("Clear history")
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
                                .aria_label("No translation history")
                                .child("No translation history"),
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
                                            .tooltip("Delete translation")
                                            .accessibility_label("Delete translation")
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.request.is_some();
        let detected = translation::detect(&self.observed).map_or("Auto detect", Language::name);
        let target = translation::target(&self.observed, self.target);
        let view = cx.weak_entity();
        ui::form_with_tab_navigation()
            .size_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if self.show_history {
                        "Translation history"
                    } else {
                        "Translate"
                    })
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("translation-provider-settings")
                                    .icon(IconName::Settings)
                                    .ghost()
                                    .tooltip("AI provider settings")
                                    .accessibility_label("AI provider settings")
                                    .on_click(|_, _, cx| app::open_ai_settings(cx)),
                            )
                            .child(
                                Button::new("translation-history-toggle")
                                    .icon(IconName::Clock)
                                    .ghost()
                                    .tooltip("Translation history")
                                    .accessibility_label("Translation history")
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
                                tools.child(
                                    Button::new("translation-close")
                                        .icon(IconName::X)
                                        .ghost()
                                        .tooltip("Close")
                                        .accessibility_label("Close")
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.stop(window, cx);
                                            app::dismiss(window, cx, true);
                                        })),
                                )
                            }),
                    ),
            )
            .when(self.show_history, |panel| {
                panel.child(self.render_history(cx))
            })
            .when(!self.show_history, |panel| {
                panel
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(detected)
                            .child(
                                Button::new("translation-language")
                                    .label(if self.target.is_none() {
                                        format!("Auto · {}", target.name())
                                    } else {
                                        target.name().to_owned()
                                    })
                                    .ghost()
                                    .dropdown_menu(move |menu, _, _| {
                                        std::iter::once(None)
                                            .chain(Language::ALL.into_iter().map(Some))
                                            .fold(menu, |menu, language| {
                                                let view = view.clone();
                                                menu.item(
                                                    PopupMenuItem::new(
                                                        language.map_or("Auto", Language::name),
                                                    )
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
                                    .label(if running { "Stop" } else { "Translate" })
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
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .flex_1()
                            .min_h_0()
                            .child(self.editor(true, cx))
                            .child(self.editor(false, cx)),
                    )
            })
            .when_some(self.error.clone(), |panel, error| {
                panel.child(div().text_sm().child(error))
            })
    }
}
