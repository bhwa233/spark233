use crate::{ai, app, clipboard, platform};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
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
    auto_translate_selection: bool,
    load: Option<Task<()>>,
    error: Option<String>,
    models: Vec<String>,
}

impl AiPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::tr("API 基础地址", "API base URL"))
        });
        let model = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::tr("聊天模型", "Chat model"))
        });
        let translation_model = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::tr("翻译模型", "Translation model"))
        });
        let proxy = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::tr("代理主机:端口", "Proxy host:port"))
        });
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::tr("API 密钥", "API key"))
                .masked(true)
        });
        let mut view = Self {
            settings: ai::Settings::default(),
            provider: ai::Provider::default(),
            reasoning: ai::Reasoning::Default,
            url,
            model,
            translation_model,
            proxy,
            key,
            auto_translate_selection: false,
            load: None,
            error: None,
            models: Vec::new(),
        };
        view.reload(window, cx);
        view
    }

    pub(crate) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async { ai::Settings::read(&clipboard::data_directory()?) });
        self.load = Some(cx.spawn_in(window, async move |entity, cx| {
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
                        }
                        Err(error) => {
                            view.error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            });
        }));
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
                            view.settings = settings;
                            view.key.update(cx, |key, cx| key.set_value("", window, cx));
                        }
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        }));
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
            .bg(cx.theme().background)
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
                            .label(crate::i18n::tr_format!(
                                "推理强度：{}",
                                "Reasoning: {}",
                                self.reasoning.label()
                            ))
                            .ghost()
                            .disabled(busy)
                            .dropdown_menu(move |menu, _, _| {
                                ai::Reasoning::ALL
                                    .into_iter()
                                    .fold(menu, |menu, selection| {
                                        let reasoning = reasoning.clone();
                                        menu.item(PopupMenuItem::new(selection.label()).on_click(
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
                    .label(crate::i18n::tr(
                        "超级面板自动翻译外语文本",
                        "Automatically translate foreign text in the super panel",
                    ))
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
                            .label(crate::i18n::tr("获取模型", "Fetch models"))
                            .ghost()
                            .disabled(busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.fetch_models(window, cx)),
                            ),
                    )
                    .when(!self.models.is_empty(), |row| {
                        row.child(self.model_menu(
                            "select-chat-model",
                            crate::i18n::tr("聊天模型", "Chat model"),
                            self.model.clone(),
                        ))
                        .child(self.model_menu(
                            "select-translation-model",
                            crate::i18n::tr("翻译模型", "Translation model"),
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
                            .label(crate::i18n::tr("保存服务商", "Save provider"))
                            .disabled(busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.store(false, window, cx)),
                            ),
                    )
                    .when(has_key, |row| {
                        row.child(
                            Button::new("remove-ai-key")
                                .label(crate::i18n::tr("移除密钥", "Remove key"))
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
                                .label(crate::i18n::tr("使用 ChatGPT 登录", "Sign in with ChatGPT"))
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
                                                    view.error = Some(crate::i18n::tr_format!(
                                                        "已登录：{}",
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
                                .label(crate::i18n::tr("退出登录", "Sign out"))
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.error = None;
                                    view.models.clear();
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
                                                Ok(()) => crate::i18n::tr(
                                                    "已退出 ChatGPT 账户",
                                                    "Signed out of ChatGPT account",
                                                )
                                                .to_owned(),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::i18n::refresh_placeholder!(
            self.url,
            crate::i18n::tr("API 基础地址", "API base URL"),
            window,
            cx
        );
        crate::i18n::refresh_placeholder!(
            self.model,
            crate::i18n::tr("聊天模型", "Chat model"),
            window,
            cx
        );
        crate::i18n::refresh_placeholder!(
            self.translation_model,
            crate::i18n::tr("翻译模型", "Translation model"),
            window,
            cx
        );
        crate::i18n::refresh_placeholder!(
            self.proxy,
            crate::i18n::tr("代理主机:端口", "Proxy host:port"),
            window,
            cx
        );
        crate::i18n::refresh_placeholder!(
            self.key,
            crate::i18n::tr("API 密钥", "API key"),
            window,
            cx
        );

        crate::ui::form_with_tab_navigation()
            .size_full()
            .capture_key_down(|event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if !key.modifiers.alt
                    && !key.modifiers.platform
                    && !key.modifiers.shift
                    && ((key.key == "w" && key.modifiers.control)
                        || (key.key == "escape" && !key.modifiers.control))
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    app::dismiss(window, cx, true);
                }
            })
            .bg(cx.theme().background)
            .flex()
            .flex_col()
            .child(
                app::chrome::secondary_header(
                    IconName::Settings,
                    crate::i18n::tr("AI 服务商", "AI providers"),
                    cx,
                )
                .child(
                    Button::new("ai-close")
                        .icon(IconName::X)
                        .ghost()
                        .tooltip(crate::i18n::tr("关闭", "Close"))
                        .accessibility_label(crate::i18n::tr("关闭", "Close"))
                        .on_click(|_, window, cx| app::dismiss(window, cx, true)),
                ),
            )
            .child(div().flex_1().min_h_0().p_4().child(self.edit_settings(cx)))
            .when_some(self.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .id("ai-error")
                        .role(Role::Status)
                        .aria_label(error.clone())
                        .px(px(18.))
                        .pb_2()
                        .child(Alert::error("ai-error-alert", error)),
                )
            })
    }
}
