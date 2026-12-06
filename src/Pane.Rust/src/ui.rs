use crate::{
    app, clipboard,
    launcher::{
        self, LauncherState,
        commands::{self, CommandTarget, SystemCommand},
        state::{IconStyle, QuickLinkHit, QuickLinkKind, WebSearchHit},
    },
    notes, platform, plugins,
    power_timer::{self, LauncherAction},
    settings::HotkeySpec,
    super_panel,
};
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::list::{List, ListDelegate, ListEvent, ListItem, ListState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{IconName, IndexPath, Theme};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::PathBuf;

actions!(
    pane,
    [
        LauncherOpenSecondary,
        LauncherTranslate,
        LauncherChat,
        FormFocusNext,
        FormFocusPrevious,
    ]
);

pub(crate) fn bind_keys(cx: &mut App) {
    // Match the focused input and list contexts to take precedence over Kit's Tab bindings.
    let context = Some("PaneLauncher || (PaneLauncher > (List || Input))");
    cx.bind_keys([
        KeyBinding::new("tab", LauncherOpenSecondary, context),
        KeyBinding::new("shift-tab", LauncherTranslate, context),
        KeyBinding::new("ctrl-tab", LauncherChat, context),
        KeyBinding::new("tab", FormFocusNext, Some("PaneForm > Input")),
        KeyBinding::new("shift-tab", FormFocusPrevious, Some("PaneForm > Input")),
    ]);
}

pub(crate) fn form_with_tab_navigation() -> Div {
    div()
        .key_context("PaneForm")
        .on_action(|_: &FormFocusNext, window, cx| window.focus_next(cx))
        .on_action(|_: &FormFocusPrevious, window, cx| window.focus_prev(cx))
}

#[derive(Clone)]
enum Row {
    Power(LauncherAction),
    Calculator(String),
    Terminal(String),
    QuickLink(QuickLinkHit),
    WebSearch(WebSearchHit),
    WebSuggestion {
        engine: String,
        query: String,
        url: String,
    },
    System(&'static SystemCommand),
    Note {
        id: i64,
        title: String,
        preview: String,
    },
    App(usize),
    Plugin(Box<plugins::Plugin>, plugins::Hit),
}

struct Apps {
    shortcuts: Vec<launcher::Shortcut>,
    icons: HashMap<String, PathBuf>,
    state: LauncherState,
    rows: Vec<Row>,
    query: String,
    plugins: Vec<plugins::Plugin>,
    plugin_hits: Vec<(plugins::Plugin, plugins::Hit)>,
    note_hits: Vec<(i64, String, String)>,
    web_suggestions: Vec<String>,
    plugin_error: Option<String>,
    plugin_action: Option<Task<()>>,
    power_command_running: bool,
    plugins_suspended: bool,
    selected: Option<IndexPath>,
    loading: bool,
    error: Option<String>,
    catalog_errors: Vec<String>,
}

impl Apps {
    fn rebuild_rows(&mut self) {
        let mut rows = Vec::new();
        let trimmed = self.query.trim();
        if let Some(power) = power_timer::launcher_action(trimmed, chrono::Local::now()) {
            rows.push(Row::Power(power));
        }
        if let Some(value) = launcher::calculate(trimmed) {
            rows.push(Row::Calculator(value));
        }
        if let Some(cmd) = trimmed.strip_prefix('>').map(str::trim) {
            if !cmd.is_empty() {
                rows.push(Row::Terminal(cmd.to_owned()));
            }
            for hist in &self.state.terminal_history {
                if cmd.is_empty() || hist.to_lowercase().contains(&cmd.to_lowercase()) {
                    rows.push(Row::Terminal(hist.clone()));
                }
            }
        }
        for hit in self.state.match_quick_links(trimmed) {
            rows.push(Row::QuickLink(hit));
        }
        if let Some(web) = self.state.match_web_search(trimmed) {
            rows.push(Row::WebSearch(web));
        }
        for cmd in commands::match_system_commands(trimmed) {
            rows.push(Row::System(cmd));
        }
        for index in launcher::search_with_state(&self.shortcuts, trimmed, &self.state) {
            rows.push(Row::App(index));
        }
        for (id, title, preview) in &self.note_hits {
            rows.push(Row::Note {
                id: *id,
                title: title.clone(),
                preview: preview.clone(),
            });
        }
        for (plugin, hit) in &self.plugin_hits {
            rows.push(Row::Plugin(Box::new(plugin.clone()), hit.clone()));
        }
        for suggestion in &self.web_suggestions {
            if let Some(hit) = self.state.default_web_search(suggestion) {
                rows.push(Row::WebSuggestion {
                    engine: hit.engine,
                    query: hit.query,
                    url: hit.url,
                });
            }
        }
        self.rows = rows;
    }

    fn selected_app(&self) -> Option<&launcher::Shortcut> {
        let row = self.selected?.row;
        match self.rows.get(row)? {
            Row::App(index) => self.shortcuts.get(*index),
            _ => None,
        }
    }

    fn persist_state(&self, cx: &mut Context<ListState<Self>>) {
        let state = self.state.clone();
        cx.background_spawn(async move {
            if let Ok(data) = clipboard::data_directory() {
                let _ = state.save(&data);
            }
        })
        .detach();
    }

    fn open_selected_app(
        &mut self,
        index: usize,
        admin: bool,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        let Some(shortcut) = self.shortcuts.get(index) else {
            return;
        };
        let id = shortcut.id();
        let name = shortcut.name.clone();
        let path = shortcut.path.clone();
        let res = if admin {
            platform::host::open_target(&path.to_string_lossy(), None, true)
        } else {
            platform::open(window, &path)
        };
        match res {
            Ok(()) => {
                self.state.record_launch(&self.query, &id);
                self.persist_state(cx);
                app::dismiss(window, cx, false);
            }
            Err(error) => {
                self.error = Some(format!("Could not open {name}: {error}"));
                cx.notify();
            }
        }
    }

    fn run_plugin_action(
        &mut self,
        plugin: plugins::Plugin,
        hit: String,
        action: Option<String>,
        attachment: Option<plugins::LauncherAttachment>,
        window: &Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.plugin_error = None;
        let job = cx.background_spawn(async move {
            plugin.execute(&hit, action.as_deref(), attachment).await
        });
        self.plugin_action = Some(cx.spawn_in(window, async move |list, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = list.update(cx, |list, cx| {
                    list.delegate_mut().plugin_action = None;
                    match result {
                        Ok(plugins::Effect::Copy { text }) => {
                            match platform::clipboard::write_text(window, text) {
                                Ok(()) => app::dismiss(window, cx, true),
                                Err(error) => {
                                    list.delegate_mut().plugin_error = Some(error.to_string());
                                }
                            }
                        }
                        Ok(plugins::Effect::Message { text }) => {
                            list.delegate_mut().plugin_error = Some(text)
                        }
                        Err(error) => list.delegate_mut().plugin_error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }
}

impl ListDelegate for Apps {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let list = cx.weak_entity();
        let row = self.rows.get(index.row)?;
        match row {
            Row::Power(power) => {
                let name = power.name();
                Some(
                    ListItem::new("power-timer")
                        .accessibility_label(name.clone())
                        .child(name),
                )
            }
            Row::Calculator(value) => Some(
                ListItem::new("calculator")
                    .accessibility_label(format!("Copy result {value}"))
                    .child(format!("= {value}")),
            ),
            Row::Terminal(cmd) => Some(
                ListItem::new(("terminal", index.row))
                    .accessibility_label(format!("Run terminal command {cmd}"))
                    .child(format!("> {cmd}")),
            ),
            Row::QuickLink(hit) => Some(
                ListItem::new(("quick-link", index.row))
                    .accessibility_label(format!("Quick link {}", hit.name))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(hit.name.clone())
                            .child(div().text_xs().child(hit.detail.clone())),
                    ),
            ),
            Row::WebSearch(hit) => Some(
                ListItem::new(("web-search", index.row))
                    .accessibility_label(format!("Search {} for {}", hit.engine, hit.query))
                    .child(format!("Search {}: {}", hit.engine, hit.query)),
            ),
            Row::WebSuggestion { engine, query, .. } => Some(
                ListItem::new(("web-suggestion", index.row))
                    .accessibility_label(format!("Suggestion {query}"))
                    .child(format!("{engine}: {query}")),
            ),
            Row::System(cmd) => Some(
                ListItem::new(SharedString::from(cmd.id))
                    .accessibility_label(cmd.name)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .w_full()
                            .child(cmd.name)
                            .child(div().text_xs().child(cmd.detail)),
                    ),
            ),
            Row::Note { title, preview, .. } => Some(
                ListItem::new(("note", index.row))
                    .accessibility_label(format!("Note {title}"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(format!("[Note] {title}"))
                            .when(!preview.is_empty(), |item| {
                                item.child(div().text_xs().child(preview.clone()))
                            }),
                    ),
            ),
            Row::Plugin(plugin, hit) => Some(
                ListItem::new(("plugin-result", index.row))
                    .accessibility_label(format!("{}: {}", plugin.manifest.name, hit.title))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(hit.icon.clone(), |row, path| {
                                row.child(
                                    div()
                                        .id(("plugin-result-icon", index.row))
                                        .role(Role::Image)
                                        .aria_label(format!("{} icon", hit.title))
                                        .size(px(18.))
                                        .flex_shrink_0()
                                        .child(
                                            img(path).size_full().object_fit(ObjectFit::Contain),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(hit.title.clone())
                                    .when_some(hit.detail.clone(), |pane, detail| {
                                        pane.child(div().text_sm().child(detail))
                                    }),
                            ),
                    ),
            ),
            Row::App(shortcut_index) => {
                let shortcut = self.shortcuts.get(*shortcut_index)?;
                let id = shortcut.id();
                let pinned = self.state.is_pinned(&id);
                let label = if pinned {
                    format!("★ {}", shortcut.name)
                } else {
                    shortcut.name.clone()
                };
                let icon_path = (self.state.icon_style != IconStyle::Hidden)
                    .then(|| self.icons.get(&id).cloned())
                    .flatten();
                let rounded = self.state.icon_style == IconStyle::Rounded;
                Some(
                    ListItem::new(("app", index.row))
                        .accessibility_label(shortcut.name.clone())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when_some(icon_path, |row, path| {
                                    row.child(
                                        img(path).size(px(18.)).when(rounded, |el| el.rounded_sm()),
                                    )
                                })
                                .child(label),
                        ),
                )
            }
        }
        // Kit exposes selection on the outer row. Expose activation on its labelled content.
        .map(|item| {
            item.role(Role::Group)
                .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                    let _ = list.update(cx, |list, cx| {
                        list.set_right_clicked_index(None, window, cx);
                        list.set_selected_index(Some(index), window, cx);
                        list.delegate_mut().confirm(false, window, cx);
                        cx.emit(ListEvent::Confirm(index));
                        cx.notify();
                    });
                })
        })
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div().px_3().py_2().text_sm().child(crate::i18n::tr(
            "没有匹配项",
            "沒有符合項目",
            "No matching items",
        ))
    }

    fn loading(&self, _: &App) -> bool {
        self.loading
    }

    fn perform_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_owned();
        self.plugin_hits.clear();
        self.note_hits.clear();
        self.web_suggestions.clear();
        self.plugin_error = None;
        self.plugin_action = None;
        if !self.shortcuts.is_empty() {
            self.error = None;
        }
        self.rebuild_rows();
        cx.notify();

        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            return Task::ready(());
        }
        let selected_plugins: Vec<_> = if self.plugins_suspended {
            Vec::new()
        } else {
            self.plugins
                .iter()
                .filter(|plugin| plugin.matches(&trimmed))
                .cloned()
                .collect()
        };
        let want_suggestions = self.state.web_suggestions && !trimmed.starts_with('>');
        let job = cx.background_spawn(async move {
            let mut hits = Vec::new();
            let mut errors = Vec::new();
            for plugin in selected_plugins {
                match plugin.search(&trimmed).await {
                    Ok(result) => hits.extend(result.into_iter().map(|hit| (plugin.clone(), hit))),
                    Err(error) => errors.push(format!("{}: {error}", plugin.manifest.name)),
                }
            }
            let note_hits = clipboard::data_directory()
                .ok()
                .and_then(|dir| notes::open(&dir.join("notes.sqlite3")).ok())
                .and_then(|db| notes::list(&db, false).ok())
                .map(|list| {
                    let needle = trimmed.to_lowercase();
                    list.into_iter()
                        .filter(|n| {
                            n.draft.title.to_lowercase().contains(&needle)
                                || n.draft.body.to_lowercase().contains(&needle)
                        })
                        .take(5)
                        .map(|n| {
                            let preview = n.draft.body.lines().next().unwrap_or("").to_owned();
                            (n.id, n.draft.title, preview)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let suggestions = if want_suggestions {
                commands::fetch_web_suggestions(&trimmed)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            (trimmed, hits, note_hits, suggestions, errors)
        });
        cx.spawn_in(window, async move |list, cx| {
            let (query, hits, note_hits, suggestions, errors) = job.await;
            let _ = cx.update(|window, cx| {
                let _ = list.update(cx, |list, cx| {
                    let delegate = list.delegate_mut();
                    if delegate.query.trim() != query {
                        return;
                    }
                    delegate.plugin_hits = hits;
                    delegate.note_hits = note_hits;
                    delegate.web_suggestions = suggestions;
                    delegate.plugin_error = (!errors.is_empty()).then(|| errors.join("\n"));
                    delegate.rebuild_rows();
                    let has_rows = !delegate.rows.is_empty();
                    if list.selected_index().is_none() && has_rows {
                        list.set_selected_index(Some(IndexPath::default()), window, cx);
                    }
                    cx.notify();
                });
            });
        })
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = index;
    }

    fn confirm(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if self.power_command_running {
            return;
        }
        let Some(index) = self.selected else {
            return;
        };
        let Some(row) = self.rows.get(index.row).cloned() else {
            return;
        };
        match row {
            Row::Power(power) => app::run_timer_action(power, window, cx),
            Row::Calculator(value) => {
                cx.write_to_clipboard(ClipboardItem::new_string(value));
                app::dismiss(window, cx, true);
            }
            Row::Terminal(cmd) => match commands::execute_terminal(&cmd) {
                Ok(()) => {
                    self.state.record_terminal(&cmd);
                    self.persist_state(cx);
                    app::dismiss(window, cx, false);
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                }
            },
            Row::QuickLink(hit) => {
                let result = match hit.kind {
                    QuickLinkKind::Url | QuickLinkKind::Executable => {
                        platform::host::open_target(&hit.target, hit.args.as_deref(), secondary)
                    }
                    QuickLinkKind::Command => commands::execute_terminal(&hit.target),
                };
                match result {
                    Ok(()) => app::dismiss(window, cx, false),
                    Err(error) => {
                        self.error = Some(error.to_string());
                        cx.notify();
                    }
                }
            }
            Row::WebSearch(hit) => match platform::host::open_target(&hit.url, None, false) {
                Ok(()) => {
                    self.state.record_web_search(&hit.query);
                    self.persist_state(cx);
                    app::dismiss(window, cx, false);
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                }
            },
            Row::WebSuggestion { query, url, .. } => {
                match platform::host::open_target(&url, None, false) {
                    Ok(()) => {
                        self.state.record_web_search(&query);
                        self.persist_state(cx);
                        app::dismiss(window, cx, false);
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        cx.notify();
                    }
                }
            }
            Row::System(cmd)
                if matches!(
                    cmd.target,
                    CommandTarget::SignOut | CommandTarget::Hibernate
                ) =>
            {
                let prompt = matches!(cmd.target, CommandTarget::SignOut).then(|| {
                    window.prompt(
                        PromptLevel::Warning,
                        "Sign out of Windows?",
                        None,
                        &["Cancel", "Sign out"],
                        cx,
                    )
                });
                self.power_command_running = true;
                cx.spawn_in(window, async move |list, cx| {
                    let confirmed = match prompt {
                        Some(prompt) => matches!(prompt.await, Ok(1)),
                        None => true,
                    };
                    let result = if confirmed {
                        Some(
                            cx.background_spawn(
                                async move { commands::execute_system_command(cmd) },
                            )
                            .await,
                        )
                    } else {
                        None
                    };
                    let _ = cx.update(|window, cx| {
                        let _ = list.update(cx, |list, cx| {
                            list.delegate_mut().power_command_running = false;
                            match result {
                                Some(Ok(_)) => app::dismiss(window, cx, false),
                                Some(Err(error)) => {
                                    list.delegate_mut().error = Some(error.to_string());
                                    cx.notify();
                                }
                                None => {}
                            }
                        });
                    });
                })
                .detach();
            }
            Row::System(cmd) => match commands::execute_system_command(cmd) {
                Ok(Some(commands::PaneBuiltinAction::CardDesktop)) => {
                    app::card_workspace::open_from_launcher(window, cx);
                }
                Ok(Some(action)) => {
                    app::dismiss(window, cx, false);
                    app::run_builtin_action(action, cx);
                }
                Ok(None) => app::dismiss(window, cx, false),
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                }
            },
            Row::Note { id, .. } => {
                app::dismiss(window, cx, false);
                app::open_note_from_launcher(id, cx);
            }
            Row::Plugin(plugin, hit) => {
                self.run_plugin_action(*plugin, hit.id, None, None, window, cx);
            }
            Row::App(shortcut_index) => {
                self.open_selected_app(shortcut_index, secondary, window, cx)
            }
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        app::dismiss(window, cx, true);
    }
}

pub(crate) struct Launcher {
    apps: Entity<ListState<Apps>>,
    files: Vec<std::path::PathBuf>,
    attached_text: Option<String>,
    portable_dirs: Vec<std::path::PathBuf>,
    editing_app: Option<(String, String)>,
    alias_input: Entity<InputState>,
    hotkey_input: Entity<InputState>,
    managing_plugins: bool,
    _appearance: Subscription,
    _apps_changed: Subscription,
}

impl Launcher {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        apply_appearance(window, cx);
        let initial_state = clipboard::data_directory()
            .ok()
            .and_then(|dir| LauncherState::read(&dir).ok())
            .unwrap_or_default();
        let apps = cx.new(|cx| {
            ListState::new(
                Apps {
                    shortcuts: Vec::new(),
                    icons: HashMap::new(),
                    state: initial_state.clone(),
                    rows: Vec::new(),
                    query: String::new(),
                    plugins: Vec::new(),
                    plugin_hits: Vec::new(),
                    note_hits: Vec::new(),
                    web_suggestions: Vec::new(),
                    plugin_error: None,
                    plugin_action: None,
                    power_command_running: false,
                    plugins_suspended: false,
                    selected: None,
                    loading: true,
                    error: None,
                    catalog_errors: Vec::new(),
                },
                window,
                cx,
            )
            .searchable(true)
        });
        apps.update(cx, |apps, cx| apps.focus(window, cx));
        let alias_input = cx.new(|cx| InputState::new(window, cx).placeholder("Alias e.g. wx"));
        let hotkey_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Hotkey e.g. Ctrl+Alt+1"));
        let width = initial_state.width.clamp(420.0, 960.0);
        let height =
            (140.0 + (initial_state.max_rows.clamp(4, 16) as f32) * 32.0).clamp(260.0, 640.0);
        let _ = platform::resize_window(window, width, height);
        let mut launcher = Self {
            _apps_changed: cx.observe(&apps, |_, _, cx| cx.notify()),
            apps,
            files: Vec::new(),
            attached_text: None,
            portable_dirs: Vec::new(),
            editing_app: None,
            alias_input,
            hotkey_input,
            managing_plugins: false,
            _appearance: window.observe_window_appearance(apply_appearance),
        };
        launcher.manage_plugins(PluginChange::Sync, window, cx);
        launcher
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.apps.update(cx, |list, cx| list.focus(window, cx));
    }

    pub fn attach_files(
        &mut self,
        files: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files = files;
        self.attached_text = None;
        self.focus(window, cx);
        cx.notify();
    }

    pub fn attach_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.attached_text = Some(text);
        self.files.clear();
        self.focus(window, cx);
        cx.notify();
    }

    pub fn reload_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(dir) = clipboard::data_directory()
            && let Ok(state) = LauncherState::read(&dir)
        {
            let width = state.width.clamp(420.0, 960.0);
            let height = (140.0 + (state.max_rows.clamp(4, 16) as f32) * 32.0).clamp(260.0, 640.0);
            let _ = platform::resize_window(window, width, height);
            self.apps.update(cx, |list, cx| {
                list.delegate_mut().state = state;
                list.delegate_mut().rebuild_rows();
                cx.notify();
            });
            apply_appearance(window, cx);
        }
    }

    pub fn shortcuts_map(&self, cx: &App) -> HashMap<String, PathBuf> {
        self.shortcuts(cx)
            .iter()
            .map(|s| (s.id(), s.path.clone()))
            .collect()
    }

    pub(crate) fn shortcuts<'a>(&self, cx: &'a App) -> &'a [launcher::Shortcut] {
        &self.apps.read(cx).delegate().shortcuts
    }

    pub fn set_index(
        &mut self,
        result: std::io::Result<launcher::Catalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apps.update(cx, |list, cx| {
            let delegate = list.delegate_mut();
            delegate.loading = false;
            match result {
                Ok(catalog) => {
                    self.portable_dirs = catalog.portable_directories;
                    delegate.shortcuts = catalog.apps;
                    delegate.catalog_errors = catalog.errors;
                    delegate.error = None;
                    delegate.rebuild_rows();
                    let selected = (!delegate.rows.is_empty()).then(IndexPath::default);
                    list.set_selected_index(selected, window, cx);
                }
                Err(error) => {
                    delegate.error = Some(format!("Could not load launcher apps: {error}"));
                }
            }
            cx.notify();
        });
        let targets: Vec<(String, PathBuf)> = self
            .apps
            .read(cx)
            .delegate()
            .shortcuts
            .iter()
            .map(|s| (s.id(), s.path.clone()))
            .collect();
        if !targets.is_empty() {
            let apps = self.apps.clone();
            let job = cx.background_spawn(async move {
                let mut map = HashMap::new();
                if let Ok(dir) = clipboard::data_directory() {
                    for (id, path) in targets {
                        if let Ok(Some(png)) = launcher::icons::cached_icon_png(&dir, &path) {
                            map.insert(id, png);
                        }
                    }
                }
                map
            });
            cx.spawn(async move |_, cx| {
                let icons = job.await;
                apps.update(cx, |list, cx| {
                    list.delegate_mut().icons = icons;
                    cx.notify();
                });
            })
            .detach();
            app::reload_app_hotkeys(cx);
        }
    }

    fn effective_text(&self, cx: &App) -> Option<String> {
        if let Some(text) = &self.attached_text
            && !text.trim().is_empty()
        {
            return Some(text.clone());
        }
        let q = self.apps.read(cx).delegate().query.trim().to_owned();
        (!q.is_empty()).then_some(q)
    }

    fn run_text_action(&self, slot: usize, window: &Window, cx: &mut Context<Self>) {
        let text = self.effective_text(cx);
        match slot {
            1 => {
                app::dismiss(window, cx, true);
                app::open_translation(text, cx);
            }
            2 => {
                app::dismiss(window, cx, true);
                app::open_ai(text, cx);
            }
            3 => {
                let query = text.unwrap_or_default();
                app::open_file_search(query, window, cx);
            }
            4 => {
                if let Some(q) = text
                    && let Some(hit) = self.apps.read(cx).delegate().state.default_web_search(&q)
                    && platform::host::open_target(&hit.url, None, false).is_ok()
                {
                    app::dismiss(window, cx, false);
                }
            }
            5 => {
                app::dismiss(window, cx, true);
                app::open_dictionary(text, cx);
            }
            _ => {}
        }
    }

    fn change_portable_directory(
        &mut self,
        remove: Option<std::path::PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.apps.update(cx, |list, cx| {
            list.delegate_mut().loading = true;
            cx.notify();
        });
        let picker = remove.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                directories: true,
                files: false,
                multiple: false,
                prompt: Some("Add portable apps folder".into()),
            })
        });
        cx.spawn_in(window, async move |view, cx| {
            let selection = if let Some(picker) = picker {
                picker
                    .await
                    .map_err(std::io::Error::other)
                    .and_then(|selection| {
                        selection.map_err(std::io::Error::other).map(|paths| {
                            paths
                                .and_then(|paths| paths.into_iter().next())
                                .map(launcher::DirectoryChange::Add)
                        })
                    })
            } else {
                Ok(remove.map(launcher::DirectoryChange::Remove))
            };
            let result = match selection {
                Ok(Some(change)) => cx
                    .background_spawn(async move {
                        launcher::index(
                            &clipboard::data_directory()?,
                            &platform::programs_folders()?,
                            Some(change),
                        )
                    })
                    .await
                    .map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| match result {
                    Ok(None) => view.apps.update(cx, |list, cx| {
                        list.delegate_mut().loading = false;
                        cx.notify();
                    }),
                    Ok(Some(catalog)) => view.set_index(Ok(catalog), window, cx),
                    Err(error) => view.set_index(Err(error), window, cx),
                });
            });
        })
        .detach();
    }

    pub fn reload_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manage_plugins(PluginChange::Sync, window, cx);
    }

    fn manage_plugins(
        &mut self,
        change: PluginChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.managing_plugins = true;
        self.apps.update(cx, |list, cx| {
            list.delegate_mut().plugin_error = None;
            list.delegate_mut().plugin_hits.clear();
            list.delegate_mut().plugin_action = None;
            list.delegate_mut().plugins_suspended = true;
            let query = list.delegate().query.clone();
            list.set_query(&query, window, cx);
            cx.notify();
        });
        let picker = matches!(change, PluginChange::Install).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                directories: true,
                files: false,
                multiple: false,
                prompt: Some("Select a folder containing a plugin manifest".into()),
            })
        });
        let completed_change = change.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let path = if let Some(picker) = picker {
                    picker.await??.and_then(|paths| paths.into_iter().next())
                } else {
                    None
                };
                cx.background_spawn(async move {
                    let data = clipboard::data_directory()?;
                    match change {
                        PluginChange::Sync => {}
                        PluginChange::Install => {
                            if let Some(path) = path {
                                plugins::install(&data, &path)?;
                            }
                        }
                        PluginChange::Enable(plugin) => plugins::enable(&plugin, true)?,
                    }
                    plugins::list(&data)
                })
                .await
            }
            .await;
            let mut result: clipboard::Result<Vec<plugins::Plugin>> = result;
            let _ = cx.update(|window, cx| {
                if result.is_ok()
                    && let PluginChange::Enable(ref plugin) = completed_change
                    && let Err(error) = app::plugin_views::register_hotkeys(plugin, cx)
                {
                    let message = match plugins::enable(plugin, false) {
                        Ok(()) => error,
                        Err(rollback) => format!("{error}; could not disable plugin: {rollback}"),
                    };
                    result = Err(std::io::Error::other(message).into());
                }
                let _ = view.update(cx, |view, cx| {
                    view.managing_plugins = false;
                    view.apps.update(cx, |list, cx| {
                        list.delegate_mut().plugins_suspended = false;
                        match result {
                            Ok(plugins) => {
                                let query = list.delegate().query.clone();
                                list.delegate_mut().plugins = plugins;
                                list.set_query(&query, window, cx);
                            }
                            Err(error) => {
                                list.delegate_mut().plugin_error = Some(error.to_string());
                                cx.notify();
                            }
                        }
                    });
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }
}

#[derive(Clone)]
enum PluginChange {
    Sync,
    Install,
    Enable(Box<plugins::Plugin>),
}

pub(crate) fn apply_appearance(window: &mut Window, cx: &mut App) {
    let settings = app::host_settings(cx);
    let system_dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    let dark = match settings.theme {
        crate::settings::ThemeMode::System => system_dark,
        crate::settings::ThemeMode::Dark => true,
        crate::settings::ThemeMode::Light => false,
    };
    let glass = if dark {
        settings.glass_dark
    } else {
        settings.glass_light
    };
    let alpha = ((glass.tint_opacity.clamp(0.1, 1.0)) * 255.0) as u32;
    let tint = if dark {
        0x1C1C2000 | alpha
    } else {
        0xF6F6F800 | alpha
    };
    Theme::sync_system_appearance(Some(window), cx);
    Theme::update(cx, |theme| {
        theme.tokens.background = Hsla::from(rgba(tint)).into();
    });
    platform::host::apply_glass(window, dark, glass.backdrop, settings.panel_radius > 0.0);
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.apps.read(cx).delegate();
        let loading = model.loading;
        let query_text = model.query.trim().to_owned();
        let has_text = !query_text.is_empty() || self.attached_text.is_some();
        let selected_app = model.selected_app().map(|s| {
            (
                s.id(),
                s.name.clone(),
                s.path.clone(),
                model.state.is_pinned(&s.id()),
            )
        });
        let selected_plugin = model
            .selected
            .and_then(|index| model.rows.get(index.row))
            .and_then(|row| match row {
                Row::Plugin(plugin, hit) => Some((plugin.as_ref().clone(), hit.clone())),
                _ => None,
            });
        let plugin_preview = selected_plugin
            .as_ref()
            .and_then(|(_, hit)| hit.preview.clone());
        let plugin_busy = model.plugin_action.is_some();
        let error = model.error.clone().or_else(|| {
            (!model.catalog_errors.is_empty()).then(|| model.catalog_errors.join("\n"))
        });
        let plugin_error = model.plugin_error.clone();
        let plugins = model.plugins.clone();
        let directories = self.portable_dirs.clone();
        let launcher = cx.weak_entity();
        let plugin_launcher = launcher.clone();
        let apps_entity = self.apps.clone();
        div()
            .id("launcher")
            .key_context("PaneLauncher")
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .on_action(cx.listener(|view, _: &LauncherOpenSecondary, window, cx| {
                let model = view.apps.read(cx).delegate();
                let query = model.query.clone();
                let trimmed = query.trim();
                if let Some(rest) = trimmed
                    .strip_prefix("tr ")
                    .or_else(|| trimmed.strip_prefix("翻译 "))
                {
                    app::dismiss(window, cx, true);
                    app::open_translation(Some(rest.trim().to_owned()), cx);
                } else if let Some(rest) = trimmed
                    .strip_prefix("ai ")
                    .or_else(|| trimmed.strip_prefix('?'))
                {
                    app::dismiss(window, cx, true);
                    app::open_ai(Some(rest.trim().to_owned()), cx);
                } else {
                    let mut matches = model
                        .plugins
                        .iter()
                        .filter(|plugin| !model.plugins_suspended && plugin.enabled())
                        .filter_map(|plugin| plugin.manifest.extensions.tab_panels.get(trimmed).map(|panel| {
                            (plugin.manifest.id.clone(), panel.clone())
                        }));
                    match (matches.next(), matches.next()) {
                        (Some((plugin, panel)), None) => {
                            app::dismiss(window, cx, false);
                            cx.defer(move |cx| app::plugin_views::open_by_id(
                                &plugin, plugins::ViewKind::Panel, &panel, cx,
                            ));
                        }
                        (Some(_), Some(_)) => view.apps.update(cx, |list, cx| {
                            list.delegate_mut().plugin_error =
                                Some(format!("Multiple plugins registered Tab for {trimmed}"));
                            cx.notify();
                        }),
                        _ => app::open_file_search(query, window, cx),
                    }
                }
            }))
            .on_action(cx.listener(|view, _: &LauncherTranslate, window, cx| {
                app::dismiss(window, cx, true);
                app::open_translation(view.effective_text(cx), cx);
            }))
            .on_action(cx.listener(|view, _: &LauncherChat, window, cx| {
                app::dismiss(window, cx, true);
                app::open_ai(view.effective_text(cx), cx);
            }))
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape" && view.apps.read(cx).delegate().loading {
                    app::dismiss(window, cx, true);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if key.modifiers.alt && !key.modifiers.control && !key.modifiers.shift {
                    let slot = match key.key.as_str() {
                        "1" => Some(1),
                        "2" => Some(2),
                        "3" => Some(3),
                        "4" => Some(4),
                        "5" => Some(5),
                        _ => None,
                    };
                    if let Some(slot) = slot {
                        view.run_text_action(slot, window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                }
                if key.modifiers.control && !key.modifiers.alt && key.key.eq_ignore_ascii_case("p") {
                    view.apps.update(cx, |list, cx| {
                        if let Some(app_id) = list.delegate().selected_app().map(|s| s.id()) {
                            list.delegate_mut().state.toggle_pin(&app_id);
                            list.delegate().persist_state(cx);
                            list.delegate_mut().rebuild_rows();
                            cx.notify();
                        }
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .when_some(selected_plugin.filter(|(_, hit)| !hit.actions.is_empty()), |bar, (plugin, hit)| {
                                let launcher = launcher.clone();
                                let has_text = self.attached_text.is_some();
                                let has_files = !self.files.is_empty();
                                bar.child(
                                    Button::new("plugin-hit-actions")
                                        .icon(IconName::Ellipsis)
                                        .ghost()
                                        .disabled(plugin_busy)
                                        .tooltip("Plugin result actions")
                                        .accessibility_label("Plugin result actions")
                                        .dropdown_menu(move |menu, _, _| {
                                            hit.actions.iter().fold(menu, |menu, action| {
                                                let kind = action.attachment;
                                                let disabled = match kind {
                                                    Some(plugins::AttachmentKind::Text) => !has_text,
                                                    Some(plugins::AttachmentKind::Files) => !has_files,
                                                    None => false,
                                                };
                                                let action_id = action.id.clone();
                                                let hit_id = hit.id.clone();
                                                let launcher = launcher.clone();
                                                let plugin = plugin.clone();
                                                menu.item(PopupMenuItem::new(action.label.clone()).disabled(disabled)
                                                    .on_click(move |_, window, cx| {
                                                        let _ = launcher.update(cx, |view, cx| {
                                                            let attachment = match kind {
                                                                Some(plugins::AttachmentKind::Text) => {
                                                                    let Some(text) = view.attached_text.clone() else { return };
                                                                    Some(plugins::LauncherAttachment::Text { text })
                                                                }
                                                                Some(plugins::AttachmentKind::Files) => {
                                                                    if view.files.is_empty() { return; }
                                                                    Some(plugins::LauncherAttachment::Files { paths: view.files.clone() })
                                                                }
                                                                None => None,
                                                            };
                                                            view.apps.update(cx, |list, cx| {
                                                                list.delegate_mut().run_plugin_action(
                                                                    plugin.clone(),
                                                                    hit_id.clone(),
                                                                    Some(action_id.clone()),
                                                                    attachment,
                                                                    window,
                                                                    cx,
                                                                )
                                                            });
                                                        });
                                                    }))
                                            })
                                        }),
                                )
                            })
                            .when_some(selected_app.clone(), |bar, (app_id, name, path, pinned)| {
                                let apps_pin = apps_entity.clone();
                                let apps_hide = apps_entity.clone();
                                let launcher_for_app = launcher.clone();
                                let pin_id = app_id.clone();
                                let hide_id = app_id.clone();
                                let open_path = path.clone();
                                let admin_path = path.clone();
                                bar.child(
                                    Button::new("selected-app-actions")
                                        .ghost()
                                        .label(format!("{name} ▾"))
                                        .dropdown_menu(move |menu, _, _| {
                                            let apps_pin = apps_pin.clone();
                                            let apps_hide = apps_hide.clone();
                                            let launcher_for_app = launcher_for_app.clone();
                                            let pin_id = pin_id.clone();
                                            let hide_id = hide_id.clone();
                                            let open_path = open_path.clone();
                                            let admin_path = admin_path.clone();
                                            menu.item(
                                                PopupMenuItem::new(if pinned {
                                                    "Unpin from home (Ctrl+P)"
                                                } else {
                                                    "Pin to home (Ctrl+P)"
                                                })
                                                .on_click(move |_, _, cx| {
                                                    apps_pin.update(cx, |list, cx| {
                                                        list.delegate_mut().state.toggle_pin(&pin_id);
                                                        list.delegate().persist_state(cx);
                                                        list.delegate_mut().rebuild_rows();
                                                        cx.notify();
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Open containing folder").on_click(
                                                    move |_, _, _| {
                                                        let _ = platform::host::reveal_in_explorer(&open_path);
                                                    },
                                                ),
                                            )
                                            .item(
                                                PopupMenuItem::new("Run as administrator (Ctrl+Enter)")
                                                    .on_click(move |_, window, cx| {
                                                        if platform::host::open_target(
                                                            &admin_path.to_string_lossy(),
                                                            None,
                                                            true,
                                                        )
                                                        .is_ok()
                                                        {
                                                            app::dismiss(window, cx, false);
                                                        }
                                                    }),
                                            )
                                            .item(PopupMenuItem::new("Set alias / hotkey...").on_click(
                                                {
                                                    let launcher = launcher_for_app.clone();
                                                    let app_id = app_id.clone();
                                                    let app_name = name.clone();
                                                    move |_, _, cx| {
                                                        let _ = launcher.update(cx, |view, cx| {
                                                            view.editing_app =
                                                                Some((app_id.clone(), app_name.clone()));
                                                            cx.notify();
                                                        });
                                                    }
                                                },
                                            ))
                                            .item(PopupMenuItem::new("Hide from launcher").on_click(
                                                move |_, _, cx| {
                                                    apps_hide.update(cx, |list, cx| {
                                                        list.delegate_mut().state.hide(&hide_id);
                                                        list.delegate().persist_state(cx);
                                                        list.delegate_mut().rebuild_rows();
                                                        cx.notify();
                                                    });
                                                },
                                            ))
                                        }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("launcher-settings")
                                    .icon(IconName::Settings)
                                    .ghost()
                                    .tooltip("Settings Center")
                                    .accessibility_label("Settings Center")
                                    .on_click(|_, window, cx| {
                                        app::dismiss(window, cx, false);
                                        app::open_settings(cx);
                                    }),
                            )
                            .child(
                                Button::new("launcher-translate")
                                    .icon(gpui_kit::assets::IconName::Languages)
                                    .ghost()
                                    .tooltip("Translate (Alt+1)")
                                    .accessibility_label("Translate")
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.run_text_action(1, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("launcher-ai")
                                    .icon(gpui_kit::assets::IconName::MessageSquare)
                                    .ghost()
                                    .tooltip("Open AI chat (Alt+2)")
                                    .accessibility_label("Open AI chat")
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.run_text_action(2, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("plugins")
                                    .icon(IconName::LayoutDashboard)
                                    .ghost()
                                    .disabled(self.managing_plugins)
                                    .tooltip("Manage plugins")
                                    .accessibility_label("Manage plugins")
                                    .dropdown_menu(move |menu, _, _| {
                                        let install = plugin_launcher.clone();
                                        let menu = menu
                                            .item(PopupMenuItem::new("Install plugin folder").on_click(
                                                move |_, window, cx| {
                                                    let _ = install.update(cx, |launcher, cx| {
                                                        launcher.manage_plugins(
                                                            PluginChange::Install,
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                },
                                            ))
                                            .item(PopupMenuItem::new("Reload plugins").on_click(
                                                move |_, window, cx| {
                                                    app::dismiss(window, cx, false);
                                                    app::settings_view::reload_from_launcher(cx);
                                                },
                                            ));
                                        plugins.iter().fold(menu, |menu, plugin| {
                                            let enable = plugin_launcher.clone();
                                            let enabled = plugin.enabled();
                                            let permissions = if plugin.manifest.permissions.is_empty() {
                                                "no host permissions".to_owned()
                                            } else {
                                                plugin.manifest.permissions.join(", ")
                                            };
                                            let label = if enabled {
                                                format!("Disable {}", plugin.manifest.name)
                                            } else {
                                                format!(
                                                    "Enable {} ({permissions}, runs as your user)",
                                                    plugin.manifest.name
                                                )
                                            };
                                            let remove = plugin.clone();
                                            let remove_label =
                                                format!("Uninstall {}", remove.manifest.name);
                                            let toggle = plugin.clone();
                                            let menu = menu
                                                .item(PopupMenuItem::new(label).on_click(
                                                    move |_, window, cx| {
                                                        if enabled {
                                                            app::dismiss(window, cx, false);
                                                            app::settings_view::stop_from_launcher(toggle.clone(), false, cx);
                                                            return;
                                                        }
                                                        let _ = enable.update(cx, |launcher, cx| {
                                                            launcher.manage_plugins(
                                                                PluginChange::Enable(Box::new(toggle.clone())),
                                                                window,
                                                                cx,
                                                            )
                                                        });
                                                    },
                                                ))
                                                .item(PopupMenuItem::new(remove_label).on_click(
                                                    move |_, window, cx| {
                                                        app::dismiss(window, cx, false);
                                                        app::settings_view::stop_from_launcher(remove.clone(), true, cx);
                                                    },
                                                ));
                                            let views = plugin
                                                .manifest
                                                .extensions
                                                .panels
                                                .iter()
                                                .map(|id| (plugins::ViewKind::Panel, id))
                                                .chain(
                                                    plugin
                                                        .manifest
                                                        .extensions
                                                        .cards
                                                        .iter()
                                                        .map(|id| (plugins::ViewKind::Card, id)),
                                                );
                                            views
                                                .filter(|(kind, id)| plugin.allows_view(*kind, id))
                                                .fold(menu, |menu, (kind, id)| {
                                                    let plugin = plugin.clone();
                                                    let id = id.clone();
                                                    let launcher = plugin_launcher.clone();
                                                    let label = format!("{}: {}", plugin.manifest.name, id);
                                                    menu.item(PopupMenuItem::new(label).on_click(
                                                        move |_, _, cx| {
                                                            let plugin = plugin.clone();
                                                            let id = id.clone();
                                                            let launcher = launcher.clone();
                                                            cx.defer(move |cx| {
                                                                if let Err(error) = app::plugin_views::open(
                                                                    plugin, kind, id, cx,
                                                                ) {
                                                                    let _ =
                                                                        launcher.update(cx, |view, cx| {
                                                                            view.apps.update(
                                                                                cx,
                                                                                |list, cx| {
                                                                                    list.delegate_mut()
                                                                                        .plugin_error =
                                                                                        Some(error);
                                                                                    cx.notify();
                                                                                },
                                                                            )
                                                                        });
                                                                }
                                                            });
                                                        },
                                                    ))
                                                })
                                        })
                                    }),
                            )
                            .child(
                                Button::new("portable-directories")
                                    .icon(IconName::FolderOpen)
                                    .ghost()
                                    .disabled(loading)
                                    .tooltip("Manage portable apps folders")
                                    .accessibility_label("Manage portable apps folders")
                                    .dropdown_menu(move |menu, _, _| {
                                        let add = launcher.clone();
                                        let menu = menu.item(PopupMenuItem::new("Add folder").on_click(
                                            move |_, window, cx| {
                                                let _ = add.update(cx, |launcher, cx| {
                                                    launcher.change_portable_directory(None, window, cx)
                                                });
                                            },
                                        ));
                                        directories.iter().fold(menu, |menu, path| {
                                            let launcher = launcher.clone();
                                            let path = path.clone();
                                            menu.item(
                                                PopupMenuItem::new(format!("Remove {}", path.display()))
                                                    .on_click(move |_, window, cx| {
                                                        let _ = launcher.update(cx, |launcher, cx| {
                                                            launcher.change_portable_directory(
                                                                Some(path.clone()),
                                                                window,
                                                                cx,
                                                            )
                                                        });
                                                    }),
                                            )
                                        })
                                    }),
                            ),
                    ),
            )
            .when(has_text, |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .px_1()
                        .child(
                            Button::new("action-translate")
                                .ghost()
                                .label("Alt+1 Translate")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.run_text_action(1, window, cx)
                                })),
                        )
                        .child(
                            Button::new("action-ai")
                                .ghost()
                                .label("Alt+2 Ask AI")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.run_text_action(2, window, cx)
                                })),
                        )
                        .child(
                            Button::new("action-files")
                                .ghost()
                                .label("Alt+3 Files")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.run_text_action(3, window, cx)
                                })),
                        )
                        .child(
                            Button::new("action-web")
                                .ghost()
                                .label("Alt+4 Web")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.run_text_action(4, window, cx)
                                })),
                        )
                        .child(
                            Button::new("action-dict")
                                .ghost()
                                .label("Alt+5 Dict")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.run_text_action(5, window, cx)
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(List::new(&self.apps).search_placeholder(
                        crate::i18n::tr(
                            "搜索应用、命令、便签或输入 > 执行终端",
                            "搜尋應用程式、指令、便箋或輸入 > 執行終端機",
                            "Search apps, commands, notes, or > terminal",
                        ),
                    )),
            )
            .when_some(plugin_preview, |panel, preview| {
                panel.child(
                    div()
                        .id("plugin-result-preview")
                        .role(Role::Status)
                        .aria_label(preview.clone())
                        .max_h(px(72.))
                        .overflow_y_scroll()
                        .px_2()
                        .text_sm()
                        .child(preview),
                )
            })
            .when_some(self.attached_text.clone(), |panel, text| {
                let preview: String = text.chars().take(48).collect();
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_2()
                        .child(format!("Attached: {preview}"))
                        .child(
                            Button::new("clear-attached-text")
                                .icon(IconName::Close)
                                .ghost()
                                .accessibility_label("Clear attachment")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.attached_text = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(!self.files.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(format!("{} files attached", self.files.len()))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(
                                    Button::new("copy-attachment-paths")
                                        .icon(IconName::Copy)
                                        .ghost()
                                        .tooltip("Copy file paths")
                                        .accessibility_label("Copy file paths")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                super_panel::file_text(&view.files, false),
                                            ));
                                        })),
                                )
                                .child(
                                    Button::new("copy-attachment-names")
                                        .icon(IconName::FileText)
                                        .ghost()
                                        .tooltip("Copy file names")
                                        .accessibility_label("Copy file names")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                super_panel::file_text(&view.files, true),
                                            ));
                                        })),
                                )
                                .child(
                                    Button::new("remove-file-attachment")
                                        .icon(IconName::Close)
                                        .ghost()
                                        .tooltip("Remove file attachment")
                                        .accessibility_label("Remove file attachment")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.files.clear();
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when_some(self.editing_app.clone(), |panel, (app_id, app_name)| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .child(div().text_xs().child(format!("{app_name}:")))
                        .child(div().w(px(110.)).child(Input::new(&self.alias_input)))
                        .child(div().w(px(125.)).child(Input::new(&self.hotkey_input)))
                        .child(Button::new("save-app-meta").label("Save").on_click(
                            cx.listener(move |view, _, _, cx| {
                                let alias = view.alias_input.read(cx).value().trim().to_owned();
                                let hk_text = view.hotkey_input.read(cx).value().trim().to_owned();
                                view.apps.update(cx, |list, cx| {
                                    if !alias.is_empty() {
                                        list.delegate_mut().state.add_alias(&app_id, &alias);
                                    }
                                    if !hk_text.is_empty()
                                        && let Some(spec) = HotkeySpec::parse(&hk_text)
                                    {
                                        list.delegate_mut().state.set_app_hotkey(
                                            app_id.clone(),
                                            app_name.clone(),
                                            Some(spec),
                                        );
                                    }
                                    list.delegate().persist_state(cx);
                                    list.delegate_mut().rebuild_rows();
                                    cx.notify();
                                });
                                app::reload_app_hotkeys(cx);
                                view.editing_app = None;
                                cx.notify();
                            }),
                        ))
                        .child(Button::new("cancel-app-meta").icon(IconName::Close).ghost().on_click(
                            cx.listener(|view, _, _, cx| {
                                view.editing_app = None;
                                cx.notify();
                            }),
                        )),
                )
            })
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .child("Enter Open · Tab Files (Shift+Tab Translate · Ctrl+Tab AI) · Ctrl+P Pin · Alt+1..5 Actions"),
            )
            .when_some(error, |panel, error| {
                panel.child(div().px_3().text_sm().child(error))
            })
            .when_some(plugin_error, |panel, message| {
                panel.child(div().id("launcher-plugin-status").role(Role::Status)
                    .aria_label(message.clone()).px_3().text_sm().child(message))
            })
    }
}

pub(crate) struct CardProbe;

impl Render for CardProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_3().child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child("spark233 Desktop Card Preview")
                .child(
                    Button::new("close")
                        .icon(IconName::Close)
                        .ghost()
                        .accessibility_label("Close")
                        .tooltip("Close")
                        .on_click(|_, window, cx| app::close_probe(window, cx)),
                ),
        )
    }
}
