use crate::{ai, app, clipboard, platform};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct AiPanel {
    settings: ai::Settings,
    provider: ai::Provider,
    reasoning: ai::Reasoning,
    url: Entity<InputState>,
    model: Entity<InputState>,
    translation_model: Entity<InputState>,
    proxy: Entity<InputState>,
    key: Entity<InputState>,
    input: Entity<TextareaState>,
    messages: Vec<ai::Message>,
    partial: String,
    show_settings: bool,
    auto_translate_selection: bool,
    load: Option<Task<()>>,
    request: Option<Task<()>>,
    error: Option<String>,
    models: Vec<String>,
}

impl AiPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("API base URL"));
        let model = cx.new(|cx| InputState::new(window, cx).placeholder("Chat model"));
        let translation_model =
            cx.new(|cx| InputState::new(window, cx).placeholder("Translation model"));
        let proxy = cx.new(|cx| InputState::new(window, cx).placeholder("Proxy host:port"));
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("API key")
                .masked(true)
        });
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder("Message"));
        let mut view = Self {
            settings: ai::Settings::default(),
            provider: ai::Provider::default(),
            reasoning: ai::Reasoning::Default,
            url,
            model,
            translation_model,
            proxy,
            key,
            input,
            messages: Vec::new(),
            partial: String::new(),
            show_settings: false,
            auto_translate_selection: false,
            load: None,
            request: None,
            error: None,
            models: Vec::new(),
        };
        let read = cx.background_spawn(async { ai::Settings::read(&clipboard::data_directory()?) });
        view.load = Some(cx.spawn_in(window, async move |entity, cx| {
            let settings = read.await;
            let _ = cx.update(|window, cx| {
                let _ = entity.update(cx, |view, cx| {
                    view.load = None;
                    match settings {
                        Ok(settings) => {
                            view.auto_translate_selection = settings.auto_translate_selection;
                            view.settings = settings;
                            view.provider = view.settings.active;
                            view.load_provider(view.provider, window, cx);
                            view.show_settings |= !view.settings.endpoint(view.provider).has_key();
                        }
                        Err(error) => {
                            view.error = Some(error.to_string());
                            view.show_settings = true;
                        }
                    }
                    cx.notify();
                });
            });
        }));
        view
    }

    pub fn show(
        &mut self,
        text: Option<String>,
        settings: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if settings && !self.show_settings {
            self.show_settings = true;
            self.load_provider(self.settings.active, window, cx);
        }
        self.input.update(cx, |input, cx| {
            if let Some(text) = text {
                input.set_value(text, window, cx);
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn load_provider(
        &mut self,
        provider: ai::Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.provider = provider;
        self.models.clear();
        let endpoint = self.settings.endpoint(provider);
        self.reasoning = endpoint.reasoning;
        for (field, value) in [
            (&self.url, endpoint.base_url),
            (&self.model, endpoint.model),
            (&self.translation_model, endpoint.translation_model),
            (&self.proxy, endpoint.proxy),
            (&self.key, String::new()),
        ] {
            field.update(cx, |field, cx| field.set_value(value, window, cx));
        }
        cx.notify();
    }

    fn edited_endpoint(&self, cx: &App) -> ai::Endpoint {
        let mut endpoint = self.settings.endpoint(self.provider);
        endpoint.base_url = self.url.read(cx).value().trim().to_owned();
        endpoint.model = self.model.read(cx).value().trim().to_owned();
        endpoint.translation_model = self.translation_model.read(cx).value().trim().to_owned();
        endpoint.proxy = self.proxy.read(cx).value().trim().to_owned();
        endpoint.reasoning = self.reasoning;
        endpoint
    }

    fn fetch_models(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.error = None;
        self.models.clear();
        let mut endpoint = self.edited_endpoint(cx);
        let key = self.key.read(cx).value().trim().to_owned();
        let job = cx.background_spawn(async move {
            if !key.is_empty() {
                endpoint.change_key(Some(&key))?;
            }
            ai::models(&endpoint).await
        });
        self.load = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                view.load = None;
                match result {
                    Ok(models) => view.models = models,
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn store(&mut self, remove_key: bool, window: &Window, cx: &mut Context<Self>) {
        self.error = None;
        let mut settings = self.settings.clone();
        settings.auto_translate_selection = self.auto_translate_selection;
        let mut endpoint = self.edited_endpoint(cx);
        let key = self.key.read(cx).value().trim().to_owned();
        let job = cx.background_spawn(async move {
            if remove_key {
                endpoint.change_key(None)?;
            } else if !key.is_empty() {
                endpoint.change_key(Some(&key))?;
            }
            settings.save(&clipboard::data_directory()?, endpoint)?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(settings)
        });
        self.load = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.load = None;
                    match result {
                        Ok(settings) => {
                            view.show_settings = remove_key;
                            view.settings = settings;
                            view.key.update(cx, |key, cx| key.set_value("", window, cx));
                            view.input.update(cx, |input, cx| input.focus(window, cx));
                        }
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let endpoint = self.settings.endpoint(self.settings.active);
        if !endpoint.has_key() {
            self.show_settings = true;
            cx.notify();
            return;
        }
        self.error = None;
        self.messages.push(ai::Message {
            role: ai::Role::User,
            text,
        });
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.partial.clear();
        let messages = self.messages.clone();
        let (send, receive) = async_channel::unbounded::<String>();
        let job = cx.background_spawn(async move {
            ai::stream(&endpoint, &messages, None, false, |delta| {
                send.try_send(delta)?;
                Ok(())
            })
            .await
        });
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(delta) = receive.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.partial.push_str(&delta);
                    cx.notify();
                });
            }
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                view.request = None;
                if !view.partial.is_empty() {
                    view.messages.push(ai::Message {
                        role: ai::Role::Assistant,
                        text: std::mem::take(&mut view.partial),
                    });
                }
                view.error = result.err().map(|error| error.to_string());
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.request = None;
        if !self.partial.is_empty() {
            self.messages.push(ai::Message {
                role: ai::Role::Assistant,
                text: std::mem::take(&mut self.partial),
            });
        }
        cx.notify();
    }

    fn edit_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.load.is_some();
        let provider = cx.weak_entity();
        let reasoning = provider.clone();
        let has_key = self.settings.endpoint(self.provider).has_key();
        div()
            .id("ai-settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("ai-provider")
                            .label(self.provider.name())
                            .ghost()
                            .disabled(busy)
                            .dropdown_menu(move |menu, _, _| {
                                ai::Provider::ALL.into_iter().fold(menu, |menu, selection| {
                                    let provider = provider.clone();
                                    menu.item(PopupMenuItem::new(selection.name()).on_click(
                                        move |_, window, cx| {
                                            let _ = provider.update(cx, |view, cx| {
                                                view.load_provider(selection, window, cx)
                                            });
                                        },
                                    ))
                                })
                            }),
                    )
                    .child(
                        Button::new("reasoning-effort")
                            .label(format!("Reasoning: {}", self.reasoning.name()))
                            .ghost()
                            .disabled(busy)
                            .dropdown_menu(move |menu, _, _| {
                                ai::Reasoning::ALL
                                    .into_iter()
                                    .fold(menu, |menu, selection| {
                                        let reasoning = reasoning.clone();
                                        menu.item(PopupMenuItem::new(selection.name()).on_click(
                                            move |_, _, cx| {
                                                let _ = reasoning.update(cx, |view, cx| {
                                                    view.reasoning = selection;
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                    })
                            }),
                    ),
            )
            .child(Input::new(&self.url).disabled(busy))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.model).disabled(busy)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.translation_model).disabled(busy)),
                    ),
            )
            .child(Input::new(&self.proxy).disabled(busy))
            .child(Input::new(&self.key).disabled(busy))
            .child(
                Checkbox::new("auto-translate-selection")
                    .label("Automatically translate foreign text in the super panel")
                    .checked(self.auto_translate_selection)
                    .disabled(busy)
                    .on_click(cx.listener(|view, value: &bool, _, cx| {
                        view.auto_translate_selection = *value;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("load-models")
                            .label("Fetch models")
                            .ghost()
                            .disabled(busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.fetch_models(window, cx)),
                            ),
                    )
                    .when(!self.models.is_empty(), |row| {
                        row.child(self.model_menu(
                            "select-chat-model",
                            "Chat model",
                            self.model.clone(),
                        ))
                        .child(self.model_menu(
                            "select-translation-model",
                            "Translation model",
                            self.translation_model.clone(),
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("save-ai-provider")
                            .label("Save provider")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.store(false, window, cx)),
                            ),
                    )
                    .when(has_key, |row| {
                        row.child(
                            Button::new("remove-ai-key")
                                .label("Remove key")
                                .ghost()
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|view, _, window, cx| view.store(true, window, cx)),
                                ),
                        )
                    })
                    .when(self.provider == ai::Provider::ChatGptAccount, |row| {
                        row.child(
                            Button::new("chatgpt-sign-in")
                                .label("Sign in with ChatGPT")
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.error = None;
                                    let proxy = view.proxy.read(cx).value().trim().to_owned();
                                    let job = cx.background_spawn(async move {
                                        let data = clipboard::data_directory()?;
                                        ai::login::sign_in(
                                            &data,
                                            (!proxy.is_empty()).then_some(proxy.as_str()),
                                            None,
                                            |url| platform::host::open_target(url, None, false),
                                        )
                                        .await
                                    });
                                    view.load = Some(cx.spawn_in(window, async move |this, cx| {
                                        let result = job.await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.load = None;
                                            match result {
                                                Ok(rec) => {
                                                    view.error = Some(format!(
                                                        "Signed in: {}",
                                                        rec.display_summary()
                                                    ))
                                                }
                                                Err(e) => view.error = Some(e.to_string()),
                                            }
                                            cx.notify();
                                        });
                                    }));
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("chatgpt-sign-out")
                                .label("Sign out")
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.error = None;
                                    view.models.clear();
                                    if view.settings.active == ai::Provider::ChatGptAccount {
                                        view.stop(cx);
                                    }
                                    let proxy = view.edited_endpoint(cx).proxy;
                                    let job = cx.background_spawn(async move {
                                        let data = clipboard::data_directory()?;
                                        ai::login::sign_out(
                                            &data,
                                            (!proxy.is_empty()).then_some(proxy.as_str()),
                                            None,
                                        )
                                        .await
                                    });
                                    view.load = Some(cx.spawn_in(window, async move |this, cx| {
                                        let result = job.await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.load = None;
                                            view.error = Some(match result {
                                                Ok(()) => {
                                                    "Signed out of ChatGPT account".to_owned()
                                                }
                                                Err(error) => error.to_string(),
                                            });
                                            cx.notify();
                                        });
                                    }));
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }
    fn model_menu(
        &self,
        id: &'static str,
        label: &'static str,
        input: Entity<InputState>,
    ) -> impl IntoElement {
        let models = self.models.clone();
        Button::new(id)
            .label(label)
            .ghost()
            .disabled(self.load.is_some())
            .dropdown_menu(move |menu, _, _| {
                models.iter().fold(menu, |menu, model| {
                    let input = input.clone();
                    let model = model.clone();
                    menu.item(
                        PopupMenuItem::new(model.clone()).on_click(move |_, window, cx| {
                            input
                                .update(cx, |input, cx| input.set_value(model.clone(), window, cx));
                        }),
                    )
                })
            })
    }
}

impl Render for AiPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.settings.endpoint(self.settings.active);
        let running = self.request.is_some();
        crate::ui::form_with_tab_navigation()
            .size_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(if self.show_settings {
                        "AI providers".to_owned()
                    } else {
                        format!("{} · {}", active.provider.name(), active.model)
                    })
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("ai-settings-toggle")
                                    .icon(IconName::Settings)
                                    .ghost()
                                    .tooltip("Provider settings")
                                    .accessibility_label("Provider settings")
                                    .disabled(self.load.is_some() || running)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.show_settings = !view.show_settings;
                                        if view.show_settings {
                                            view.load_provider(view.settings.active, window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("ai-clear")
                                    .icon(IconName::Trash)
                                    .ghost()
                                    .tooltip("Clear conversation")
                                    .accessibility_label("Clear conversation")
                                    .disabled(running || self.messages.is_empty())
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.messages.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("ai-close")
                                    .icon(IconName::X)
                                    .ghost()
                                    .tooltip("Close")
                                    .accessibility_label("Close")
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.stop(cx);
                                        app::dismiss(window, cx, true);
                                    })),
                            ),
                    ),
            )
            .when(self.show_settings, |panel| {
                panel.child(self.edit_settings(cx))
            })
            .when(!self.show_settings, |panel| {
                panel
                    .child(
                        div()
                            .id("ai-conversation")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .children(self.messages.iter().enumerate().map(|(index, message)| {
                                let role = if message.role == ai::Role::User {
                                    "You"
                                } else {
                                    "Assistant"
                                };
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_sm().child(role))
                                    .child(TextView::markdown(
                                        ("ai-message", index),
                                        ai::tex::render_markdown_math(&message.text),
                                    ))
                            }))
                            .when(running, |conversation| {
                                conversation.child(div().child("Assistant").child(
                                    TextView::markdown(
                                        "ai-streaming",
                                        ai::tex::render_markdown_math(&self.partial),
                                    ),
                                ))
                            }),
                    )
                    .child(
                        div().h(px(90.)).child(
                            Textarea::new(&self.input)
                                .aria_label("Chat message")
                                .size_full(),
                        ),
                    )
                    .child(
                        div().flex().justify_end().child(
                            Button::new("ai-send")
                                .label(if running { "Stop" } else { "Send" })
                                .disabled(self.load.is_some())
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    if running {
                                        view.stop(cx);
                                    } else {
                                        view.send(window, cx);
                                    }
                                })),
                        ),
                    )
            })
            .when_some(self.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .id("ai-error")
                        .role(Role::Status)
                        .aria_label(error.clone())
                        .text_sm()
                        .child(error),
                )
            })
    }
}
