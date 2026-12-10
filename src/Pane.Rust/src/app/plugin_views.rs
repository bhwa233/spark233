use super::{Mode, WindowHost};
use crate::{
    clipboard,
    desktop_cards::CardKind,
    platform,
    plugins::{self, Effect, Plugin, ViewBlock, ViewDocument, ViewKind, ViewUpdate},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::HashMap;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key(String, ViewKind, String);

#[derive(Default)]
struct Views(HashMap<Key, AnyWindowHandle>);

impl Global for Views {}

#[derive(Default)]
struct Hotkeys(HashMap<String, Vec<(platform::Hotkey, Task<()>)>>);

impl Global for Hotkeys {}

struct Service {
    plugin: Plugin,
    session: plugins::session::Session,
    dynamic: HashMap<String, (platform::Hotkey, Task<()>)>,
    stopping: bool,
    _listener: Task<()>,
}

#[derive(Default)]
struct Services(HashMap<String, Service>);
impl Global for Services {}

#[derive(Default)]
struct Lifecycle {
    draining: bool,
    quitting: bool,
}
impl Global for Lifecycle {}

pub(crate) fn begin_drain(quitting: bool, cx: &mut App) -> Result<Vec<Plugin>, String> {
    if cx.global::<Lifecycle>().draining
        || cx
            .global::<Services>()
            .0
            .values()
            .any(|service| service.stopping)
    {
        return Err("A plugin is already stopping".into());
    }
    let lifecycle = cx.global_mut::<Lifecycle>();
    lifecycle.draining = true;
    lifecycle.quitting = quitting;
    Ok(cx
        .global::<Services>()
        .0
        .values()
        .map(|service| service.plugin.clone())
        .collect())
}

pub(crate) fn end_drain(cx: &mut App) {
    let lifecycle = cx.global_mut::<Lifecycle>();
    lifecycle.draining = false;
    lifecycle.quitting = false;
}

pub(crate) fn quit_draining(cx: &App) -> bool {
    cx.global::<Lifecycle>().quitting
}

pub(crate) fn is_draining(cx: &App) -> bool {
    cx.global::<Lifecycle>().draining
}

pub(super) fn install(cx: &mut App) {
    cx.set_global(Views::default());
    cx.set_global(Hotkeys::default());
    cx.set_global(Services::default());
    cx.set_global(Lifecycle::default());
    cx.on_app_quit(|cx| {
        let services = std::mem::take(&mut cx.global_mut::<Services>().0);
        for (_, service) in services {
            let result = if service.stopping {
                futures_lite::future::block_on(service.session.stop())
                    .map_err(std::io::Error::other)
            } else {
                service.plugin.stop_session().map_err(std::io::Error::other)
            };
            if let Err(error) = result {
                eprintln!("Could not stop plugin: {error}");
            }
        }
        std::future::ready(())
    })
    .detach();
    cx.on_window_closed(|cx, window| {
        let removed: Vec<Key> = cx
            .global::<Views>()
            .0
            .iter()
            .filter(|(_, handle)| handle.window_id() == window)
            .map(|(k, _)| k.clone())
            .collect();
        cx.global_mut::<Views>()
            .0
            .retain(|_, handle| handle.window_id() != window);
        for key in removed {
            if key.1 == ViewKind::Card && !quit_draining(cx) {
                super::desktop_cards_view::remove_card(
                    &CardKind::Plugin {
                        plugin_id: key.0,
                        view_id: key.2,
                    }
                    .key(),
                    cx,
                );
            }
        }
    })
    .detach();
}

pub(super) fn restore_hotkeys(cx: &mut App) -> Result<(), String> {
    let directory = clipboard::data_directory().map_err(|error| error.to_string())?;
    let plugins = plugins::list(&directory).map_err(|error| error.to_string())?;
    reload_hotkeys(&plugins, cx)?;
    super::desktop_cards_view::restore_plugin_cards(&plugins, cx);
    Ok(())
}

pub(crate) fn reload_hotkeys(plugins: &[Plugin], cx: &mut App) -> Result<(), String> {
    release_all_hotkeys(cx)?;
    let mut failures = Vec::new();
    for plugin in plugins.iter().filter(|plugin| plugin.enabled()) {
        if let Err(error) = register_hotkeys(plugin, cx) {
            failures.push(error);
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    Ok(())
}

pub(crate) fn restore_missing(plugins: &[Plugin], cx: &mut App) -> Result<(), String> {
    let mut failures = Vec::new();
    for plugin in plugins.iter().filter(|plugin| plugin.enabled()) {
        if !cx.global::<Services>().0.contains_key(&plugin.manifest.id)
            && let Err(error) = register_hotkeys(plugin, cx)
        {
            failures.push(error);
        }
    }
    if failures.is_empty() {
        super::desktop_cards_view::restore_plugin_cards(plugins, cx);
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

pub(crate) fn release_all_hotkeys(cx: &mut App) -> Result<(), String> {
    if cx
        .global::<Services>()
        .0
        .values()
        .any(|service| service.stopping)
    {
        return Err("A plugin is still stopping; wait or force it to stop before reloading".into());
    }
    cx.global_mut::<Hotkeys>().0.clear();
    let services = std::mem::take(&mut cx.global_mut::<Services>().0);
    let mut errors = Vec::new();
    for (_, service) in services {
        if let Err(error) = service.plugin.stop_session() {
            errors.push(format!("{}: {error}", service.plugin.manifest.name));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

pub(crate) fn register_hotkeys(plugin: &Plugin, cx: &mut App) -> Result<(), String> {
    if cx.global::<Lifecycle>().draining {
        return Err("Plugins are stopping; try again after the current operation".into());
    }
    let mut bindings = Vec::new();
    for binding in &plugin.manifest.hotkeys {
        let spec = crate::settings::HotkeySpec::parse(&binding.key).ok_or_else(|| {
            crate::i18n::tr_format!(
                "插件快捷键无效：{}",
                "Invalid plugin hotkey: {}",
                binding.key
            )
        })?;
        let (hotkey, presses) = platform::Hotkey::register_spec(spec).map_err(|error| {
            crate::i18n::tr_format!(
                "无法为 {} 注册 {}：{error}",
                "Could not register {} for {}: {error}",
                binding.key,
                plugin.manifest.name
            )
        })?;
        let plugin_id = plugin.manifest.id.clone();
        let panel = binding.panel.clone();
        let task = cx.spawn(async move |cx| {
            while presses.recv().await.is_ok() {
                cx.update(|cx| open_by_id(&plugin_id, ViewKind::Panel, &panel, cx));
            }
        });
        bindings.push((hotkey, task));
    }
    let (session, events) = plugin.start_session().map_err(|error| error.to_string())?;
    let observed = session.clone();
    let owner = plugin.clone();
    let listener = cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| match event {
                plugins::session::Event::Request {
                    method,
                    params,
                    reply,
                } => {
                    reply.send(host_request(&owner, &observed, &method, params, cx));
                }
                plugins::session::Event::Closed { reason, expected } => {
                    if owner.forget_session(&observed) {
                        cx.global_mut::<Services>().0.remove(&owner.manifest.id);
                        cx.global_mut::<Hotkeys>().0.remove(&owner.manifest.id);
                        close_for(Some(&owner.manifest.id), cx);
                        if !expected {
                            platform::startup_error(
                                format!("{}: {reason}", owner.manifest.name),
                                cx,
                            )
                            .detach();
                        }
                    }
                }
            });
        }
    });
    cx.global_mut::<Services>().0.insert(
        plugin.manifest.id.clone(),
        Service {
            plugin: plugin.clone(),
            session,
            dynamic: HashMap::new(),
            stopping: false,
            _listener: listener,
        },
    );
    cx.global_mut::<Hotkeys>()
        .0
        .insert(plugin.manifest.id.clone(), bindings);
    Ok(())
}

pub(crate) fn release_hotkeys(plugin: &str, cx: &mut App) {
    cx.global_mut::<Hotkeys>().0.remove(plugin);
    cx.global_mut::<Services>().0.remove(plugin);
}

pub(crate) fn begin_shutdown(plugin: &str, cx: &mut App) {
    cx.global_mut::<Hotkeys>().0.remove(plugin);
    if let Some(service) = cx.global_mut::<Services>().0.get_mut(plugin) {
        service.stopping = true;
        service.dynamic.clear();
    }
    close_for(Some(plugin), cx);
}

fn host_request(
    plugin: &Plugin,
    session: &plugins::session::Session,
    method: &str,
    params: serde_json::Value,
    cx: &mut App,
) -> Result<serde_json::Value, String> {
    if !plugin.session_is_current(session)
        || !cx
            .global::<Services>()
            .0
            .get(&plugin.manifest.id)
            .is_some_and(|service| service.session.same(session) && !service.stopping)
    {
        return Err("Plugin session is no longer active".into());
    }
    let permission = match method {
        "host/clipboard/read" => "clipboard.read",
        "host/clipboard/write" => "clipboard.write",
        "host/config/get" => "config.read",
        "host/config/set" => "config.write",
        "host/notification/show" => "notification.show",
        "host/shell/open" => "shell.open",
        "host/hotkey/register" | "host/hotkey/unregister" => "hotkey.register",
        _ => return Err("Unknown host method".into()),
    };
    plugin
        .check_authorized(permission)
        .map_err(|error| error.to_string())?;
    match method {
        "host/notification/show" => {
            let text = params["text"]
                .as_str()
                .filter(|text| !text.trim().is_empty() && !text.contains('\0'))
                .ok_or("Missing or invalid notification text")?;
            super::notify_tray(&plugin.manifest.name, text, cx)?;
            return Ok(serde_json::json!(true));
        }
        "host/config/get" | "host/config/set" => {
            let key = params["key"]
                .as_str()
                .filter(|key| !key.trim().is_empty())
                .ok_or("Missing configuration key")?;
            let value = if method == "host/config/set" {
                Some(params.get("value").ok_or("Missing configuration value")?)
            } else {
                None
            };
            let data = clipboard::data_directory().map_err(|error| error.to_string())?;
            return plugin
                .config(&data, key, value)
                .map_err(|error| error.to_string());
        }
        "host/clipboard/read" => {
            return platform::clipboard::current_text()
                .map(|text| serde_json::json!(text))
                .map_err(|error| error.to_string());
        }
        "host/clipboard/write" => {
            let text = params["text"]
                .as_str()
                .filter(|text| !text.contains('\0'))
                .ok_or("Missing or invalid clipboard text")?;
            let owner = cx
                .try_global::<super::LauncherWindow>()
                .map(|launcher| launcher.0)
                .ok_or("The clipboard owner window is unavailable")?;
            owner
                .update(cx, |_, window, _| {
                    platform::clipboard::write_text(window, text.to_owned())
                })
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            return Ok(serde_json::json!(true));
        }
        "host/shell/open" => {
            let target = params["target"]
                .as_str()
                .filter(|target| !target.trim().is_empty() && !target.contains('\0'))
                .ok_or("Missing or invalid shell target")?;
            platform::host::open_target(target, None, false).map_err(|error| error.to_string())?;
            return Ok(serde_json::json!(true));
        }
        _ => {}
    }
    let id = params["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("Missing hotkey id")?
        .to_owned();
    match method {
        "host/hotkey/register" => {
            let key = params["key"].as_str().ok_or("Missing hotkey")?;
            let spec = crate::settings::HotkeySpec::parse(key).ok_or("Invalid hotkey")?;
            if cx
                .global::<Services>()
                .0
                .get(&plugin.manifest.id)
                .is_some_and(|service| service.dynamic.contains_key(&id))
            {
                return Err("Hotkey id is already registered".into());
            }
            let (hotkey, presses) =
                platform::Hotkey::register_spec(spec).map_err(|error| error.to_string())?;
            let target = session.clone();
            let owner = plugin.clone();
            let binding_id = id.clone();
            let task = cx.spawn(async move |cx| {
                while presses.recv().await.is_ok() {
                    if !owner.session_is_current(&target)
                        || owner.check_authorized("hotkey.register").is_err()
                    {
                        cx.update(|cx| {
                            let message = match owner.stop_session() {
                                Ok(()) => {
                                    crate::i18n::tr_format!(
                                        "{} 已取消授权",
                                        "{} is no longer authorized",
                                        owner.manifest.name
                                    )
                                }
                                Err(error) => {
                                    crate::i18n::tr_format!(
                                        "无法停止 {}：{error}",
                                        "Could not stop {}: {error}",
                                        owner.manifest.name
                                    )
                                }
                            };
                            release_hotkeys(&owner.manifest.id, cx);
                            close_for(Some(&owner.manifest.id), cx);
                            platform::startup_error(message, cx).detach();
                        });
                        break;
                    }
                    if target
                        .notify("pane/hotkey", serde_json::json!({"id":binding_id}))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let service = cx
                .global_mut::<Services>()
                .0
                .get_mut(&plugin.manifest.id)
                .ok_or("Plugin session is no longer active")?;
            if !service.session.same(session) {
                return Err("Plugin session is no longer active".into());
            }
            service.dynamic.insert(id, (hotkey, task));
            Ok(serde_json::json!(true))
        }
        "host/hotkey/unregister" => {
            let service = cx
                .global_mut::<Services>()
                .0
                .get_mut(&plugin.manifest.id)
                .ok_or("Plugin session is no longer active")?;
            if !service.session.same(session) {
                return Err("Plugin session is no longer active".into());
            }
            if service.dynamic.remove(&id).is_none() {
                return Err("Hotkey id is not registered".into());
            }
            Ok(serde_json::json!(true))
        }
        _ => Err("Unknown host method".into()),
    }
}

pub(crate) fn open_by_id(plugin_id: &str, kind: ViewKind, view_id: &str, cx: &mut App) {
    let plugin = clipboard::data_directory()
        .map_err(|error| error.to_string())
        .and_then(|dir| plugins::list(&dir).map_err(|error| error.to_string()))
        .and_then(|list| {
            list.into_iter()
                .find(|p| p.manifest.id == plugin_id)
                .ok_or_else(|| {
                    crate::i18n::tr_format!(
                        "插件 {plugin_id} 已卸载",
                        "Plugin {plugin_id} is no longer installed"
                    )
                })
        });
    if let Err(error) = plugin.and_then(|plugin| open(plugin, kind, view_id.to_owned(), cx)) {
        platform::startup_error(error, cx).detach();
    }
}

pub(crate) fn close_for(plugin: Option<&str>, cx: &mut App) {
    let handles: Vec<_> = cx
        .global::<Views>()
        .0
        .iter()
        .filter(|(key, _)| plugin.is_none_or(|id| key.0 == id))
        .map(|(_, handle)| *handle)
        .collect();
    for handle in handles {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

pub(crate) fn open(plugin: Plugin, kind: ViewKind, id: String, cx: &mut App) -> Result<(), String> {
    if !plugin.allows_view(kind, &id)
        || is_draining(cx)
        || !cx
            .global::<Services>()
            .0
            .get(&plugin.manifest.id)
            .is_some_and(|service| !service.stopping && plugin.session_is_current(&service.session))
    {
        return Err("The plugin view is unavailable".to_owned());
    }
    let key = Key(plugin.manifest.id.clone(), kind, id.clone());
    if let Some(handle) = cx.global::<Views>().0.get(&key).copied()
        && handle
            .update(cx, |_, window, cx| {
                if kind == ViewKind::Card {
                    super::desktop_cards_view::show_card(window, cx);
                } else {
                    WindowHost::show(window, cx);
                }
            })
            .is_ok()
    {
        return Ok(());
    }
    let card = kind == ViewKind::Card;
    let card_kind = card.then(|| CardKind::Plugin {
        plugin_id: plugin.manifest.id.clone(),
        view_id: id.clone(),
    });
    let saved = card_kind
        .as_ref()
        .and_then(|kind| super::desktop_cards_view::saved_bounds(kind, cx));
    let size = if card {
        size(px(280.), px(160.))
    } else {
        size(px(510.), px(350.))
    };
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        is_resizable: !card,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let mode = if card { Mode::Card } else { Mode::Activate };
    let plugin_title = plugin.manifest.name.clone();
    let (handle, view_entity) = WindowHost::open(options, mode, cx, |window, cx| {
        window.set_window_title(&plugin.manifest.name);
        cx.new(|cx| {
            let mut view = View {
                plugin,
                kind,
                id,
                document: None,
                request: None,
                notice: None,
            };
            view.request(None, window, cx);
            view
        })
    })?;
    if let Some(kind_key) = card_kind {
        let placed = handle.update(cx, |_, window, cx| {
            if let Some(bounds) = saved {
                let bounds = platform::recover_pin_bounds(bounds)?;
                platform::set_pin_bounds(
                    window,
                    bounds,
                    super::desktop_cards_view::cards_topmost(bounds, cx),
                )?;
                window.bounds_changed(cx);
            }
            if let Ok(pin) = platform::pin_bounds(window) {
                super::desktop_cards_view::record_card(
                    kind_key.clone(),
                    plugin_title.clone(),
                    pin,
                    window,
                    cx,
                );
            }
            view_entity.update(cx, |_, cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    if let Ok(pin) = platform::pin_bounds(window) {
                        super::desktop_cards_view::record_card(
                            kind_key.clone(),
                            plugin_title.clone(),
                            pin,
                            window,
                            cx,
                        );
                    }
                })
                .detach();
            });
            super::desktop_cards_view::show_card(window, cx);
            Ok::<_, std::io::Error>(())
        });
        if let Err(error) = placed
            .map_err(|error| error.to_string())
            .and_then(|result| result.map_err(|error| error.to_string()))
        {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            return Err(error);
        }
    } else {
        handle
            .update(cx, |_, window, cx| WindowHost::show(window, cx))
            .map_err(|error| error.to_string())?;
    }
    cx.global_mut::<Views>().0.insert(key, handle);
    Ok(())
}

struct View {
    plugin: Plugin,
    kind: ViewKind,
    id: String,
    document: Option<ViewDocument>,
    request: Option<Task<()>>,
    notice: Option<String>,
}

impl View {
    fn request(&mut self, action: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let plugin = self.plugin.clone();
        let kind = self.kind;
        let id = self.id.clone();
        self.notice = None;
        let job = cx.background_spawn(async move {
            if let Some(action) = action {
                plugin.view_action(kind, &id, &action).await
            } else {
                let document = plugin.view(kind, &id).await?;
                Ok(ViewUpdate {
                    document: Some(document),
                    effect: None,
                })
            }
        });
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.request = None;
                    match result {
                        Ok(result) => {
                            if let Some(document) = result.document {
                                window.set_window_title(&document.title);
                                view.document = Some(document);
                            }
                            match result.effect {
                                Some(Effect::Message { text }) => view.notice = Some(text),
                                Some(Effect::Copy { text }) => {
                                    view.notice = platform::clipboard::write_text(window, text)
                                        .err()
                                        .map(|error| error.to_string());
                                }
                                None => {}
                            }
                        }
                        Err(error) => view.notice = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .document
            .as_ref()
            .map(|doc| &doc.title)
            .unwrap_or(&self.plugin.manifest.name)
            .clone();
        let busy = self.request.is_some();
        let close = Button::new("close-plugin-view")
            .icon(IconName::X)
            .ghost()
            .tooltip(crate::i18n::tr("关闭", "Close"))
            .accessibility_label(crate::i18n::tr("关闭", "Close"))
            .on_click(|_, window, _| window.remove_window());
        div()
            .size_full()
            .when(self.kind == ViewKind::Card, |view| view.p_3().gap_2())
            .flex()
            .flex_col()
            .child(if self.kind == ViewKind::Card {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(title)
                    .child(close)
            } else {
                super::chrome::secondary_header(IconName::LayoutDashboard, title, cx).child(close)
            })
            .child(
                div()
                    .id("plugin-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.kind == ViewKind::Panel, |body| body.px(px(18.)).py_3())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when_some(self.document.as_ref(), |body, doc| {
                        body.children(doc.blocks.iter().enumerate().map(
                            |(index, block)| match block {
                                ViewBlock::Text { text } => {
                                    div().child(text.clone()).into_any_element()
                                }
                                ViewBlock::Action { id, label } => {
                                    let id = id.clone();
                                    Button::new(("plugin-action", index))
                                        .label(label.clone())
                                        .disabled(busy)
                                        .on_click(cx.listener(move |view, _, window, cx| {
                                            view.request(Some(id.clone()), window, cx)
                                        }))
                                        .into_any_element()
                                }
                            },
                        ))
                    }),
            )
            .when_some(self.notice.clone(), |view, notice| {
                view.child(
                    div()
                        .id("plugin-view-status")
                        .role(Role::Status)
                        .aria_label(notice.clone())
                        .px_3()
                        .pb_2()
                        .child(Alert::info("plugin-view-status-alert", notice)),
                )
            })
    }
}
