use super::*;
use crate::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, Sizable};
use launcher_layout::key_hint;

// Pane's launcher card reserves two 27 DIP result lines and has 16/12 DIP outer margins.
const ANSWER_LINE_HEIGHT: f32 = 27.;
const CARD_VERTICAL_PADDING: f32 = 28.;

pub(super) struct Card {
    preset: Option<ai::Preset>,
    source: String,
    question: String,
    answer: String,
    model: String,
    needs_settings: bool,
    error: Option<String>,
    completed: bool,
    request: Option<Task<()>>,
    paste: Option<Task<()>>,
    scroll: ScrollHandle,
    pub(super) height: Option<f32>,
    chrome_height: f32,
}

enum Update {
    Model(String),
    NeedsSettings(&'static str),
    Answer(String),
}

impl Card {
    pub(super) fn pasting(&self) -> bool {
        self.paste.is_some()
    }
}

impl Launcher {
    pub(crate) fn stop_attachment_ai(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.ai_card {
            card.request = None;
            card.paste = None;
            card.completed = false;
            card.error = Some(
                tr(
                    "AI 模块已停用，已保留当前回答",
                    "AI is disabled. The current answer was preserved.",
                )
                .to_owned(),
            );
            cx.notify();
        }
    }

    pub(super) fn run_attachment_ai(
        &mut self,
        preset: Option<ai::Preset>,
        source: String,
        question: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !app::host_settings(cx).module_enabled(crate::settings::ModuleId::Ai) {
            self.apps.update(cx, |model, cx| {
                model.error = Some(tr("AI 模块已停用", "AI is disabled").to_owned());
                cx.notify();
            });
            return;
        }
        let mut card = Card {
            preset,
            source: source.clone(),
            question: question.clone(),
            answer: String::new(),
            model: String::new(),
            needs_settings: false,
            error: None,
            completed: false,
            request: None,
            paste: None,
            scroll: ScrollHandle::new(),
            height: None,
            chrome_height: 0.,
        };
        let (send, receive) = async_channel::unbounded();
        let job = cx.background_spawn(async move {
            let data = crate::storage::data_directory()?;
            let settings = ai::Settings::read(&data)?;
            let endpoint = settings.endpoint(settings.active);
            send.try_send(Update::Model(
                endpoint
                    .request_model(matches!(preset, Some(ai::Preset::Translate)))
                    .to_owned(),
            ))?;
            let settings_message = if endpoint.provider == ai::Provider::ChatGptAccount {
                let account = ai::login::load(&data)?;
                (!account.is_signed_in() && account.refresh_token.is_none()).then(|| {
                    tr(
                        "请先登录 ChatGPT 账号",
                        "Sign in to your ChatGPT account first",
                    )
                })
            } else {
                (!endpoint.has_key()).then(|| {
                    tr(
                        "请先配置 AI 服务的 API 密钥",
                        "Configure an API key for this provider",
                    )
                })
            };
            if let Some(message) = settings_message {
                send.try_send(Update::NeedsSettings(message))?;
                return Ok(());
            }
            let emit = |delta| {
                send.try_send(Update::Answer(delta))?;
                Ok(())
            };
            match preset {
                Some(preset) => preset.run(&endpoint, source, emit).await,
                None => {
                    // Pane's ask protocol puts the question before the complete attachment.
                    let text = format!("{question}\n\n---\n下面是附带的内容：\n{source}");
                    let messages = [ai::Message {
                        role: ai::Role::User,
                        text,
                    }];
                    ai::stream(&endpoint, &messages, None, false, emit).await
                }
            }
        });
        card.request = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(update) = receive.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if let Some(card) = &mut view.ai_card {
                        match update {
                            Update::Model(model) => card.model = model,
                            Update::NeedsSettings(message) => {
                                card.needs_settings = true;
                                card.error = Some(message.to_owned());
                            }
                            Update::Answer(delta) => {
                                if card.scroll.offset().y <= -card.scroll.max_offset().y {
                                    card.scroll.scroll_to_bottom();
                                }
                                card.answer.push_str(&delta);
                            }
                        }
                        cx.notify();
                    }
                });
            }
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(card) = &mut view.ai_card {
                    card.request = None;
                    card.completed = result.is_ok() && !card.needs_settings;
                    if let Err(error) = result {
                        card.error = Some(error.to_string());
                    }
                    cx.notify();
                }
            });
        }));
        self.ai_card = Some(card);
        self.focus(window, cx);
        cx.notify();
    }

    fn retry_ai_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.ai_card.take() else {
            return;
        };
        self.run_attachment_ai(card.preset, card.source, card.question, window, cx);
    }

    fn copy_ai_card(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.ai_card else {
            return;
        };
        if !card.answer.is_empty()
            && let Err(error) = platform::clipboard::write_text(window, card.answer.clone())
        {
            card.error = Some(error.to_string());
            cx.notify();
        }
    }

    fn continue_ai_card(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(card) = self.ai_card.take() else {
            return;
        };
        if matches!(card.preset, Some(ai::Preset::Translate)) {
            app::continue_launcher_translation(card.source, window, cx);
        }
    }

    fn paste_ai_card(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.ai_card else {
            return;
        };
        if card.answer.is_empty() || card.pasting() {
            return;
        }
        let content = clipboard::Content::Text {
            plain: card.answer.clone(),
            html: None,
            rtf: None,
        };
        let target = match platform::clipboard::prepare(content)
            .and_then(|content| app::begin_clipboard_paste(window, content, cx))
        {
            Ok(target) => target,
            Err(error) => {
                card.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        card.paste = Some(cx.spawn_in(window, async move |view, cx| {
            let deadline = std::time::Instant::now() + platform::PASTE_FOCUS_BUDGET;
            loop {
                let done = cx.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        let Some(card) = &mut view.ai_card else {
                            return true;
                        };
                        let result = match target.ready(window) {
                            Ok(true) => target.send(),
                            Ok(false) if std::time::Instant::now() < deadline => return false,
                            Ok(false) => Err(std::io::Error::other(
                                "Windows did not activate the paste target",
                            )),
                            Err(error) => Err(error),
                        };
                        card.paste = None;
                        match result {
                            Ok(()) => {
                                view.ai_card = None;
                                app::dismiss(window, cx, false);
                            }
                            Err(error) => {
                                card.error = Some(error.to_string());
                                if !platform::has_foreground(window)
                                    && view.apps.read(cx).state.hide_on_blur
                                {
                                    eprintln!("Launcher AI paste failed: {error}");
                                    app::dismiss(window, cx, false);
                                }
                            }
                        }
                        cx.notify();
                        true
                    })
                });
                if !matches!(done, Ok(Ok(false))) {
                    break;
                }
                cx.background_executor()
                    .timer(platform::PASTE_FOCUS_POLL)
                    .await;
            }
        }));
    }

    pub(super) fn render_ai_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let dimensions = self.dimensions(window, cx);
        self.fit_window(dimensions, window, cx);
        let card = self.ai_card.as_ref().expect("AI card is open");
        let running = card.request.is_some();
        let title = card
            .preset
            .map_or(crate::i18n::tr("问 AI", "Ask AI"), ai::Preset::label);
        let answer = card.answer.clone();
        let status = card.error.clone().or_else(|| {
            (running && answer.is_empty()).then(|| tr("正在等待 AI…", "Waiting for AI…").to_owned())
        });
        let palette = launcher_layout::Palette::new(cx);
        let translate = matches!(card.preset, Some(ai::Preset::Translate));
        let continue_label = if translate {
            tr("翻译窗口", "Translation window")
        } else {
            tr("继续对话", "Continue in chat")
        };
        let paste_label = tr("贴回", "Paste back");
        let copy_label = tr("复制", "Copy");
        let retry_label = tr("重新生成", "Regenerate");
        let back_label = tr("返回", "Back");
        let icon = match card.preset {
            Some(ai::Preset::Translate) => IconName::Languages,
            Some(ai::Preset::Summarize) => IconName::FileText,
            Some(ai::Preset::Polish) => IconName::Pencil,
            Some(ai::Preset::Explain) => IconName::MessageSquare,
            None => IconName::LayoutDashboard,
        };
        let scroll = card.scroll.clone();
        let view = cx.weak_entity();
        let answer_scroll = card.scroll.clone();
        // Pane assigns the remaining 76% work-area budget to the answer after measuring
        // the header and footer, with a 300 DIP minimum for that scrolling viewport.
        let budget = ((launcher_layout::launcher_work_height(window) * 0.76).floor()
            - launcher_layout::SEARCH_HEIGHT
            - 1.)
            .max(360.);
        let answer_max = (budget - CARD_VERTICAL_PADDING - card.chrome_height).max(300.);
        let last_height = card.height;
        let last_chrome_height = card.chrome_height;
        div()
            .id("launcher-ai-card")
            .key_context("PaneLauncher")
            .size_full()
            .flex()
            .flex_col()
            .font(self.launcher_font(false, cx))
            .on_action(cx.listener(|view, _: &LauncherOpenSecondary, window, cx| {
                view.continue_ai_card(window, cx);
            }))
            .on_action(cx.listener(|view, _: &LauncherTranslate, window, cx| {
                view.continue_ai_card(window, cx);
            }))
            .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.alt || key.modifiers.platform {
                    return;
                }
                match (key.modifiers.control, key.key.as_str()) {
                    (true, "c")
                        if view.query_input.read(cx).selected_range().is_empty()
                            && view
                                .ai_card
                                .as_ref()
                                .is_some_and(|card| !card.answer.is_empty()) =>
                    {
                        view.copy_ai_card(window, cx);
                    }
                    (true, "r") => view.retry_ai_card(window, cx),
                    (false, "enter") => view.paste_ai_card(window, cx),
                    (false, "up" | "down" | "pageup" | "pagedown") => {
                        let mut position = scroll.offset();
                        let page =
                            (scroll.bounds().size.height - px(ANSWER_LINE_HEIGHT)).max(px(60.));
                        position.y += match key.key.as_str() {
                            "up" => px(72.),
                            "down" => -px(72.),
                            "pageup" => page,
                            _ => -page,
                        };
                        position.y = position.y.clamp(-scroll.max_offset().y, px(0.));
                        scroll.set_offset(position);
                        cx.notify();
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .child(self.search_row(None, palette, cx))
            .child(Separator::horizontal())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .w_full()
                    .gap(px(8.))
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .on_children_prepainted(move |bounds, window, _| {
                        let [header, result, footer] = bounds.as_slice() else {
                            return;
                        };
                        let content_height = f32::from(footer.bottom() - header.top()).ceil();
                        let height = launcher_layout::SEARCH_HEIGHT
                            + CARD_VERTICAL_PADDING
                            + content_height
                            + 1.;
                        let chrome_height = content_height - f32::from(result.size.height).ceil();
                        if last_height == Some(height) && last_chrome_height == chrome_height {
                            return;
                        }
                        let view = view.clone();
                        window.on_next_frame(move |_, cx| {
                            let _ = view.update(cx, |view, cx| {
                                if let Some(card) = &mut view.ai_card {
                                    card.height = Some(height);
                                    card.chrome_height = chrome_height;
                                    cx.notify();
                                }
                            });
                        });
                    })
                    .id("launcher-ai-content")
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(Icon::new(icon).size(px(16.)).text_color(palette.muted))
                                    .child(
                                        div()
                                            .id("launcher-ai-title")
                                            .role(Role::Heading)
                                            .aria_label(title)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_sm()
                                            .child(title),
                                    )
                                    .when(!card.model.is_empty(), |header| {
                                        header.child(
                                            div()
                                                .id("launcher-ai-model")
                                                .role(Role::Group)
                                                .aria_label(card.model.clone())
                                                .ml_auto()
                                                .text_xs()
                                                .text_color(palette.muted)
                                                .child(card.model.clone()),
                                        )
                                    }),
                            )
                            .when(!card.question.is_empty(), |body| {
                                body.child(
                                    div()
                                        .id("launcher-ai-question")
                                        .role(Role::Group)
                                        .aria_label(card.question.clone())
                                        .child(card.question.clone()),
                                )
                            })
                            .child(
                                div()
                                    .id("launcher-ai-source")
                                    .role(Role::Group)
                                    .aria_label(card.source.clone())
                                    .border_l_2()
                                    .border_color(palette.stroke)
                                    .pl(px(10.))
                                    .line_height(px(19.))
                                    .text_sm()
                                    .text_color(palette.muted)
                                    // Pane previews three lines. Requests and the accessibility label use the complete source.
                                    .child(div().line_clamp(3).child(card.source.clone())),
                            ),
                    )
                    .child(
                        div()
                            .id("launcher-ai-result")
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .min_h(px(ANSWER_LINE_HEIGHT * 2.))
                            .max_h(px(answer_max))
                            .overflow_y_scroll()
                            .track_scroll(&answer_scroll)
                            .text_size(px(16.))
                            .line_height(px(ANSWER_LINE_HEIGHT))
                            .when_some(status, |body, status| {
                                let waiting = running && answer.is_empty() && card.error.is_none();
                                body.child(if card.error.is_some() {
                                    div()
                                        .id("launcher-ai-status")
                                        .role(Role::Status)
                                        .aria_label(status.clone())
                                        .child(Alert::error("launcher-ai-error-alert", status))
                                } else {
                                    div()
                                        .id("launcher-ai-status")
                                        .role(Role::Status)
                                        .aria_label(status.clone())
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .when(waiting, |row| row.child(Spinner::new().small()))
                                        .child(status)
                                })
                            })
                            .when(card.needs_settings, |body| {
                                body.child(
                                    Button::new("launcher-ai-open-settings")
                                        .label(tr("前往设置", "Go to settings"))
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.ai_card = None;
                                            app::dismiss(window, cx, true);
                                            app::open_ai_settings(cx);
                                        })),
                                )
                            })
                            .when(!answer.is_empty(), |body| {
                                body.child(
                                    div()
                                        .id("launcher-ai-answer")
                                        .role(Role::Group)
                                        .aria_label(answer.clone())
                                        .flex_shrink_0()
                                        .child(TextView::markdown("launcher-ai-markdown", answer)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .text_xs()
                            .border_t_1()
                            .border_color(palette.stroke)
                            .pt(px(8.))
                            .child(
                                Button::new("launcher-ai-paste")
                                    .ghost()
                                    .accessibility_label(paste_label)
                                    .child(key_hint("Enter", paste_label, palette))
                                    .disabled(card.answer.is_empty() || card.pasting())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.paste_ai_card(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("launcher-ai-copy")
                                    .ghost()
                                    .accessibility_label(copy_label)
                                    .child(key_hint("Ctrl+C", copy_label, palette))
                                    .disabled(card.answer.is_empty())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.copy_ai_card(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("launcher-ai-retry")
                                    .ghost()
                                    .accessibility_label(retry_label)
                                    .child(key_hint("Ctrl+R", retry_label, palette))
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.retry_ai_card(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("launcher-ai-continue")
                                    .ghost()
                                    .accessibility_label(continue_label)
                                    .child(key_hint("Tab", continue_label, palette))
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.continue_ai_card(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("launcher-ai-back")
                                    .ghost()
                                    .accessibility_label(back_label)
                                    .child(key_hint("Esc", back_label, palette))
                                    .on_click(
                                        cx.listener(|view, _, window, cx| view.escape(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
