use crate::{
    ai, app, clipboard,
    launcher::commands::PaneBuiltinAction,
    platform,
    plugins::{self, SuperSelection, SuperSelectionKind},
    settings::ModuleId,
    translation,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use url::Url;
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;

#[derive(Default)]
pub struct SuperPanel {
    text: Option<String>,
    target: Option<platform::selection::SelectionAnchor>,
    files: Vec<PathBuf>,
    actions: Vec<(plugins::Plugin, SuperSelectionKind, plugins::Hit)>,
    selection: Option<Task<()>>,
    open_target: Option<PathBuf>,
    target_probe: Option<Task<()>>,
    plugin_list: Option<Task<()>>,
    action: Option<Task<()>>,
    request: Option<Task<()>>,
    answer: String,
    answer_ready: bool,
    replacement_plugin: Option<plugins::Plugin>,
    status: Option<String>,
    mouse_notice: Option<String>,
}

impl SuperPanel {
    pub fn mouse_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.mouse_notice = Some(error);
        cx.notify();
    }

    pub fn show_selection(
        &mut self,
        source: platform::selection::SelectionSource,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !source.matches_foreground() {
            return;
        }
        self.text = None;
        self.target = None;
        self.open_target = None;
        self.target_probe = None;
        self.files.clear();
        self.actions.clear();
        self.status = None;
        self.action = None;
        self.request = None;
        self.answer.clear();
        self.answer_ready = false;
        self.replacement_plugin = None;
        self.plugin_list = None;
        let foreground = source.window;
        let clipboard_fallback = app::super_settings(cx).clipboard_fallback;
        let selection = cx.background_spawn(async move {
            if foreground == 0 || !source.matches_foreground() {
                return Ok((None, Vec::new(), None));
            }
            let files = platform::selection::selected_files(foreground)?;
            let (selected, target) = if files.is_empty() {
                let anchor = platform::selection::SelectionAnchor::capture(foreground);
                let text =
                    platform::selection::selected_text_with_copy(foreground, clipboard_fallback)?;
                let anchor = anchor.filter(|original| {
                    platform::selection::SelectionAnchor::capture(foreground).as_ref()
                        == Some(original)
                });
                (text, anchor)
            } else {
                (None, None)
            };
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((selected, files, target))
        });
        self.selection = Some(cx.spawn_in(window, async move |view, cx| {
            let result = selection.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.selection = None;
                    if !source.matches_foreground()
                        || !app::host_settings(cx).module_enabled(ModuleId::SuperPanel)
                    {
                        return;
                    }
                    match result {
                        Ok((Some(text), _, target)) => {
                            let selected = text.clone();
                            let probe = cx
                                .background_spawn(async move { selection_open_target(&selected) });
                            view.target_probe = Some(cx.spawn_in(window, async move |view, cx| {
                                let target = probe.await;
                                let _ = view.update(cx, |view, cx| {
                                    view.open_target = target;
                                    view.target_probe = None;
                                    cx.notify();
                                });
                            }));
                            view.text = Some(text);
                            view.target = target;
                            view.load_plugins(&[SuperSelectionKind::Text], window, cx);
                            if view.text.as_deref().and_then(translation::detect)
                                != Some(translation::Language::Chinese)
                            {
                                view.run_ai(None, window, cx);
                            }
                        }
                        Ok((None, files, _)) if !files.is_empty() => {
                            let kinds = if let [path] = files.as_slice()
                                && image::ImageFormat::from_path(path).is_ok()
                            {
                                &[SuperSelectionKind::Files, SuperSelectionKind::Image][..]
                            } else {
                                &[SuperSelectionKind::Files][..]
                            };
                            view.files = files;
                            view.load_plugins(kinds, window, cx);
                        }
                        Ok((None, _, _)) => {}
                        Err(error) => view.status = Some(error.to_string()),
                    }
                    app::show_super(window, cx);
                    cx.notify();
                });
            });
        }));
    }

    fn load_plugins(
        &mut self,
        kinds: &'static [SuperSelectionKind],
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let job = cx.background_spawn(async move {
            let data = clipboard::data_directory()?;
            let mut actions = Vec::new();
            let mut errors = Vec::new();
            for plugin in plugins::list(&data)? {
                for kind in kinds
                    .iter()
                    .copied()
                    .filter(|kind| plugin.offers_super_actions(*kind))
                {
                    match plugin.super_actions(kind).await {
                        Ok(hits) => {
                            actions.extend(hits.into_iter().map(|hit| (plugin.clone(), kind, hit)))
                        }
                        Err(error) => errors.push(format!("{}: {error}", plugin.manifest.name)),
                    }
                }
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((actions, errors))
        });
        self.plugin_list = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                view.plugin_list = None;
                match result {
                    Ok((actions, errors)) => {
                        view.actions = actions;
                        if !errors.is_empty() {
                            view.status = Some(errors.join("\n"));
                        }
                    }
                    Err(error) => view.status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn run_ai(&mut self, preset: Option<ai::Preset>, window: &Window, cx: &mut Context<Self>) {
        let Some(text) = self.text.clone() else {
            return;
        };
        self.request = None;
        self.answer.clear();
        self.answer_ready = false;
        self.replacement_plugin = None;
        self.status = None;
        let (send, receive) = async_channel::unbounded::<String>();
        let job = cx.background_spawn(async move {
            let settings = ai::Settings::read(&clipboard::data_directory()?)?;
            let endpoint = settings.endpoint(settings.active);
            let chosen = match preset {
                Some(preset) => preset,
                None if settings.auto_translate_selection && endpoint.has_key() => {
                    // Carry over the limit for automatic requests. Manual translation is unrestricted.
                    let length = text.encode_utf16().count();
                    if length > 2000 {
                        return Err(std::io::Error::other(format!("Selection contains {length} characters. Use Translate to send it manually.")).into());
                    }
                    ai::Preset::Translate
                }
                None => return Ok(false),
            };
            chosen.run(&endpoint, text, |delta| {
                send.try_send(delta)?;
                Ok(())
            }).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(true)
        });
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(delta) = receive.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.answer.push_str(&delta);
                    cx.notify();
                });
            }
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                view.request = None;
                match result {
                    Ok(done) => view.answer_ready = done && !view.answer.trim().is_empty(),
                    Err(error) => view.status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn replace_selection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (Some(original), Some(target)) = (self.text.clone(), self.target.clone()) else {
            return;
        };
        let answer = self.answer.clone();
        let replacement_plugin = self.replacement_plugin.clone();
        let clipboard_fallback = app::super_settings(cx).clipboard_fallback;
        let job = cx.background_spawn(async move {
            if platform::foreground() as usize != target.window
                || platform::selection::SelectionAnchor::capture(target.window).as_ref()
                    != Some(&target)
                || platform::selection::selected_text_with_copy(target.window, clipboard_fallback)?
                    .as_deref()
                    != Some(original.as_str())
                || platform::selection::SelectionAnchor::capture(target.window).as_ref()
                    != Some(&target)
            {
                return Err(std::io::Error::other("The original selection changed").into());
            }
            let content = platform::clipboard::prepare(clipboard::Content::Text {
                plain: answer,
                html: None,
                rtf: None,
            })?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((target, content))
        });
        self.action = Some(cx.spawn_in(window, async move |view, cx| {
            let content = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.action = None;
                    let result = content.and_then(|(target, content)| {
                        if let Some(plugin) = &replacement_plugin {
                            plugin.check_authorized("selection.write")?;
                        }
                        if platform::foreground() as usize != target.window
                            || !target.native_focus_matches()
                        {
                            return Err(
                                std::io::Error::other("The original input lost focus").into()
                            );
                        }
                        platform::begin_paste(window, target.window as *mut _, content)?.send()?;
                        Ok(())
                    });
                    match result {
                        Ok(()) => view.close(window, cx),
                        Err(error) => {
                            view.status = Some(error.to_string());
                            cx.notify();
                        }
                    }
                });
            });
        }));
        cx.notify();
    }

    fn execute(
        &mut self,
        plugin: plugins::Plugin,
        kind: SuperSelectionKind,
        id: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.text.clone();
        let files = self.files.clone();
        self.request = None;
        self.answer.clear();
        self.answer_ready = false;
        self.replacement_plugin = None;
        self.status = None;
        let (progress, chunks) = async_channel::unbounded();
        let replacement_plugin = plugin.clone();
        let job = cx.background_spawn(async move {
            let selection = match (kind, text.as_deref(), files.as_slice()) {
                (SuperSelectionKind::Text, Some(text), _) => SuperSelection::Text { text },
                (SuperSelectionKind::Files, _, paths) if !paths.is_empty() => {
                    SuperSelection::Files { paths }
                }
                (SuperSelectionKind::Image, _, [path]) => SuperSelection::Image { path },
                _ => return Err(std::io::Error::other("The selection changed").into()),
            };
            plugin.super_action(&id, selection, Some(progress)).await
        });
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(delta) = chunks.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.answer.push_str(&delta);
                    cx.notify();
                });
            }
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.request = None;
                    match result {
                        Ok(plugins::SuperEffect::Copy { text }) => {
                            let status = match platform::clipboard::write_text(window, text) {
                                Ok(()) => "Copied".to_owned(),
                                Err(error) => error.to_string(),
                            };
                            view.status = Some(status);
                        }
                        Ok(plugins::SuperEffect::Message { text }) => {
                            if view.answer.is_empty() {
                                view.status = Some(text);
                            } else if !text.is_empty() {
                                view.answer = text;
                            }
                        }
                        Ok(plugins::SuperEffect::ReplaceSelection { text }) => {
                            view.answer = text;
                            view.answer_ready = true;
                            view.replacement_plugin = Some(replacement_plugin);
                        }
                        Err(error) => {
                            view.answer.clear();
                            view.status = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn copy_and_close(&mut self, text: String, window: &Window, cx: &mut Context<Self>) {
        match platform::clipboard::write_text(window, text) {
            Ok(()) => self.close(window, cx),
            Err(error) => {
                self.status = Some(error.to_string());
                cx.notify();
            }
        }
    }

    pub fn close(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.selection = None;
        self.action = None;
        self.request = None;
        self.plugin_list = None;
        self.actions.clear();
        self.text = None;
        self.target = None;
        self.open_target = None;
        self.target_probe = None;
        self.answer.clear();
        self.answer_ready = false;
        self.replacement_plugin = None;
        self.files.clear();
        self.status = None;
        app::dismiss(window, cx, true);
        cx.notify();
    }
}

impl Render for SuperPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.action.is_some();
        let running = self.request.is_some();
        let host = app::host_settings(cx);
        use PaneBuiltinAction as Action;
        let (target_icon, target_label) = if self.open_target.is_some() {
            (IconName::FolderOpen, "Open selected target")
        } else {
            (IconName::Search, "Search the web")
        };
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
                    .child("Super panel")
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .when(self.text.is_some(), |buttons| {
                                buttons
                                    .child(
                                        Button::new("translate-selection")
                                            .icon(IconName::Languages)
                                            .ghost()
                                            .tooltip("Translate selection")
                                            .accessibility_label("Translate selection")
                                            .disabled(self.text.is_none())
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                if let Some(text) = view.text.clone() {
                                                    view.close(window, cx);
                                                    app::open_translation(Some(text), cx);
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("ai-selection")
                                            .icon(IconName::MessageSquare)
                                            .ghost()
                                            .tooltip("Open in AI chat")
                                            .accessibility_label("Open in AI chat")
                                            .disabled(self.text.is_none())
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                if let Some(text) = view.text.clone() {
                                                    view.close(window, cx);
                                                    app::open_ai(Some(text), cx);
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("dictionary-selection")
                                            .icon(IconName::BookOpen)
                                            .ghost()
                                            .tooltip("Look up offline")
                                            .accessibility_label("Look up offline")
                                            .disabled(self.text.is_none())
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                if let Some(text) = view.text.clone() {
                                                    view.close(window, cx);
                                                    app::open_dictionary(Some(text), cx);
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("copy-selection")
                                            .icon(IconName::Copy)
                                            .ghost()
                                            .tooltip("Copy selection")
                                            .accessibility_label("Copy selection")
                                            .disabled(self.text.is_none())
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                if let Some(text) = view.text.clone() {
                                                    view.copy_and_close(text, window, cx);
                                                }
                                            })),
                                    )
                            })
                            .when(self.text.is_some(), |buttons| {
                                buttons.child(
                                    Button::new("search-selection")
                                        .icon(target_icon)
                                        .ghost()
                                        .tooltip(target_label)
                                        .accessibility_label(target_label)
                                        .disabled(self.text.is_none())
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            if let Some(text) = view.text.as_ref() {
                                                let result = if let Some(target) = &view.open_target
                                                {
                                                    platform::open(window, target)
                                                } else {
                                                    let address = Url::parse_with_params(
                                                        "https://www.bing.com/search",
                                                        [("q", text)],
                                                    )
                                                    .expect("fixed Bing search URL");
                                                    platform::open(
                                                        window,
                                                        Path::new(address.as_str()),
                                                    )
                                                };
                                                match result {
                                                    Ok(()) => view.close(window, cx),
                                                    Err(error) => {
                                                        view.status = Some(error.to_string());
                                                        cx.notify();
                                                    }
                                                }
                                            }
                                        })),
                                )
                            })
                            .when(!self.files.is_empty(), |actions| {
                                actions
                                    .child(
                                        Button::new("copy-paths")
                                            .icon(IconName::Copy)
                                            .ghost()
                                            .tooltip("Copy file paths")
                                            .accessibility_label("Copy file paths")
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.copy_and_close(
                                                    file_text(&view.files, false),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("copy-names")
                                            .icon(IconName::FileText)
                                            .ghost()
                                            .tooltip("Copy file names")
                                            .accessibility_label("Copy file names")
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.copy_and_close(
                                                    file_text(&view.files, true),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("launcher-files")
                                            .icon(IconName::ArrowRight)
                                            .ghost()
                                            .tooltip("Send files to launcher")
                                            .accessibility_label("Send files to launcher")
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                let paths = view.files.clone();
                                                view.close(window, cx);
                                                app::launcher_files(paths, cx);
                                            })),
                                    )
                            })
                            .child(
                                Button::new("close-super")
                                    .icon(IconName::X)
                                    .ghost()
                                    .tooltip("Close")
                                    .accessibility_label("Close")
                                    .on_click(
                                        cx.listener(|view, _, window, cx| view.close(window, cx)),
                                    ),
                            ),
                    ),
            )
            .when(
                self.selection.is_none() && self.text.is_none() && self.files.is_empty(),
                |pane| {
                    let shortcuts = app::launcher_shortcuts(cx);
                    let favorites: Vec<_> = app::super_settings(cx)
                        .apps
                        .iter()
                        .filter_map(|id| shortcuts.iter().find(|app| app.id() == *id))
                        .map(|app| (app.name.clone(), app.path.clone()))
                        .collect();
                    let tools = [
                        (
                            ModuleId::Clipboard,
                            Action::OpenClipboard,
                            IconName::Clipboard,
                            "Clipboard",
                        ),
                        (
                            ModuleId::Notes,
                            Action::NewDesktopNote,
                            IconName::Plus,
                            "New note",
                        ),
                        (
                            ModuleId::Launcher,
                            Action::OpenFiles,
                            IconName::FolderOpen,
                            "File search",
                        ),
                        (
                            ModuleId::Launcher,
                            Action::OpenLauncher,
                            IconName::Search,
                            "Launcher",
                        ),
                        (
                            ModuleId::SuperPanel,
                            Action::OpenSuperSettings,
                            IconName::Settings,
                            "Super panel settings",
                        ),
                    ];
                    pane.when(!favorites.is_empty(), |pane| {
                        pane.child(
                            div()
                                .id("super-favorite-apps")
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .children(favorites.into_iter().enumerate().map(
                                    |(index, (name, path))| {
                                        Button::new(("super-favorite", index))
                                            .icon(IconName::Play)
                                            .label(name.clone())
                                            .tooltip(name)
                                            .ghost()
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                match platform::open(window, &path) {
                                                    Ok(()) => view.close(window, cx),
                                                    Err(error) => {
                                                        view.status = Some(error.to_string());
                                                        cx.notify();
                                                    }
                                                }
                                            }))
                                    },
                                )),
                        )
                    })
                    .child(
                        div().flex().flex_wrap().gap_2().children(
                            tools
                                .into_iter()
                                .enumerate()
                                .filter(|(_, (module, _, _, _))| host.module_enabled(*module))
                                .map(|(index, (_, action, icon, label))| {
                                    Button::new(("super-home", index))
                                        .icon(icon)
                                        .label(label)
                                        .ghost()
                                        .on_click(cx.listener(move |view, _, window, cx| {
                                            view.close(window, cx);
                                            cx.defer(move |cx| app::run_builtin_action(action, cx));
                                        }))
                                }),
                        ),
                    )
                },
            )
            .when_some(
                if self.answer.is_empty() {
                    self.text.clone()
                } else {
                    Some(self.answer.clone())
                },
                |pane, text| {
                    pane.child(
                        div()
                            .id("super-selection")
                            .role(Role::Status)
                            .aria_label(text.clone())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(text),
                    )
                },
            )
            .when(
                self.text.is_some() || running || !self.answer.is_empty(),
                |pane| {
                    pane.child(
                        div()
                            .id("super-ai-actions")
                            .flex()
                            .gap_1()
                            .overflow_x_scroll()
                            .when(self.text.is_some(), |actions| {
                                actions.children(ai::Preset::ALL.into_iter().enumerate().map(
                                    |(index, preset)| {
                                        Button::new(("super-ai", index))
                                            .label(preset.name())
                                            .ghost()
                                            .disabled(busy)
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.run_ai(Some(preset), window, cx)
                                            }))
                                    },
                                ))
                            })
                            .when(running, |actions| {
                                actions.child(
                                    Button::new("super-stop").label("Stop").ghost().on_click(
                                        cx.listener(|view, _, _, cx| {
                                            view.request = None;
                                            cx.notify();
                                        }),
                                    ),
                                )
                            })
                            .when(!self.answer.is_empty(), |actions| {
                                actions.child(
                                    Button::new("super-copy-result")
                                        .icon(IconName::Copy)
                                        .ghost()
                                        .tooltip("Copy result")
                                        .accessibility_label("Copy result")
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            let result = platform::clipboard::write_text(
                                                window,
                                                view.answer.clone(),
                                            );
                                            view.status = Some(match result {
                                                Ok(()) => "Copied".to_owned(),
                                                Err(error) => error.to_string(),
                                            });
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(self.answer_ready && self.target.is_some(), |actions| {
                                actions.child(
                                    Button::new("super-replace-selection")
                                        .label("Replace")
                                        .disabled(busy)
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.replace_selection(window, cx)
                                        })),
                                )
                            }),
                    )
                },
            )
            .when(!self.files.is_empty() && self.answer.is_empty(), |pane| {
                pane.child(
                    div()
                        .id("super-files")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .children(
                            self.files
                                .iter()
                                .map(|path| div().child(path.to_string_lossy().into_owned())),
                        ),
                )
            })
            .when(!self.actions.is_empty(), |pane| {
                pane.child(
                    div()
                        .id("super-actions")
                        .flex()
                        .gap_1()
                        .overflow_x_scroll()
                        .children(self.actions.iter().enumerate().map(
                            |(index, (plugin, kind, hit))| {
                                let plugin = plugin.clone();
                                let kind = *kind;
                                let id = hit.id.clone();
                                Button::new(("super-action", index))
                                    .label(hit.title.clone())
                                    .disabled(busy)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.execute(plugin.clone(), kind, id.clone(), window, cx)
                                    }))
                            },
                        )),
                )
            })
            .when_some(
                self.status.clone().or_else(|| self.mouse_notice.clone()),
                |pane, status| {
                    pane.child(
                        div()
                            .id("super-status")
                            .role(Role::Status)
                            .aria_label(status.clone())
                            .text_sm()
                            .child(status),
                    )
                },
            )
    }
}

fn selection_open_target(text: &str) -> Option<PathBuf> {
    if text.contains([
        '\r', '\n', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}', '\0',
    ]) {
        return None;
    }
    let text = text.trim();
    let text = [('"', '"'), ('\'', '\''), ('<', '>')]
        .into_iter()
        .find_map(|(left, right)| text.strip_prefix(left)?.strip_suffix(right))
        .unwrap_or(text);
    let starts_with_www = text
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."));
    let has_web_scheme = text.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    if starts_with_www || has_web_scheme {
        if text.chars().any(char::is_whitespace) {
            return None;
        }
        let address = if starts_with_www {
            format!("https://{text}")
        } else {
            text.to_owned()
        };
        let url = Url::parse(&address).ok()?;
        return url.has_host().then(|| PathBuf::from(url.as_str()));
    }
    let path = if let Ok(url) = Url::parse(text)
        && url.scheme() == "file"
    {
        url.to_file_path().ok()?
    } else if text.contains('%') {
        let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
        let length = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), null_mut(), 0) };
        let mut expanded = vec![0u16; length as usize];
        let written =
            unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), expanded.as_mut_ptr(), length) };
        if written == 0 || written > length {
            return None;
        }
        PathBuf::from(OsString::from_wide(&expanded[..written as usize - 1]))
    } else {
        PathBuf::from(text)
    };
    // Match the original panel's drive and UNC paths, excluding device paths and streams.
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return None;
    };
    (matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
        && path.is_absolute()
        && !components.any(|part| part.as_os_str().to_string_lossy().contains(':'))
        && path.exists())
    .then_some(path)
}

pub fn file_text(paths: &[PathBuf], names: bool) -> String {
    paths
        .iter()
        .map(|path| {
            let name = if names {
                path.file_name().unwrap_or(path.as_os_str())
            } else {
                path.as_os_str()
            };
            name.to_string_lossy()
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::selection_open_target;
    use std::path::PathBuf;
    use url::Url;

    #[test]
    fn single_web_address_or_existing_path_is_opened_directly() {
        assert_eq!(
            selection_open_target(" <WWW.Example.org/path> "),
            Some(PathBuf::from("https://www.example.org/path"))
        );
        assert_eq!(
            selection_open_target("https://example.org/a?q=a%20b"),
            Some(PathBuf::from("https://example.org/a?q=a%20b"))
        );
        let fixture = tempfile::tempdir().unwrap();
        let file = fixture.path().join("selected file.txt");
        std::fs::write(&file, "fixture").unwrap();
        let quoted = format!("\"{}\"", file.display());
        let file_url = Url::from_file_path(&file).unwrap();
        assert_eq!(selection_open_target(&quoted), Some(file.clone()));
        assert_eq!(selection_open_target(file_url.as_str()), Some(file.clone()));
        assert_eq!(
            selection_open_target(fixture.path().to_str().unwrap()),
            Some(fixture.path().into())
        );
        assert_eq!(
            selection_open_target("%SystemRoot%"),
            std::env::var_os("SystemRoot").map(PathBuf::from)
        );
        for text in [
            "plain query",
            "open https://example.org in a browser",
            "https://example.org\nhttps://example.net",
            "https:example.org",
            "shell:startup",
            "relative.txt",
        ] {
            assert_eq!(selection_open_target(text), None, "{text}");
        }
        assert_eq!(
            selection_open_target(fixture.path().join("missing.txt").to_str().unwrap()),
            None
        );
    }
}
