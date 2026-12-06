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
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Component, PathBuf, Prefix},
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
    focus: Option<FocusHandle>,
    selected: usize,
    ai_preset: Option<Option<ai::Preset>>,
}

impl SuperPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: Some(cx.focus_handle()),
            ..Self::default()
        }
    }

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
        self.selected = 0;
        self.ai_preset = None;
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
                            if app::host_settings(cx).module_enabled(ModuleId::Ai)
                                && view.text.as_deref().and_then(translation::detect)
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
                    if let Some(focus) = &view.focus {
                        focus.focus(window, cx);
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
        self.ai_preset = Some(preset);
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
        self.ai_preset = None;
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
        self.ai_preset = None;
        app::dismiss(window, cx, true);
        cx.notify();
    }
}

#[derive(Clone)]
enum TileAction {
    Ai(ai::Preset),
    Translate,
    Chat,
    Dictionary,
    Search,
    CopySelection,
    CopyFiles { names: bool },
    AttachFiles,
    Favorite(PathBuf),
    Tool(PaneBuiltinAction),
    Plugin(usize),
}

struct Tile {
    label: SharedString,
    accessible_label: SharedString,
    icon: IconName,
    action: TileAction,
}

impl Tile {
    fn new(label: impl Into<SharedString>, icon: IconName, action: TileAction) -> Self {
        let label = label.into();
        Self {
            accessible_label: label.clone(),
            label,
            icon,
            action,
        }
    }

    fn accessible_label(mut self, label: &'static str) -> Self {
        self.accessible_label = label.into();
        self
    }
}

impl SuperPanel {
    fn tiles(&self, cx: &App) -> Vec<Vec<Tile>> {
        use crate::i18n::tr;
        use PaneBuiltinAction as Action;

        let mut rows = if self.text.is_some() {
            let (label, icon, aria_label) = if self.open_target.is_some() {
                (
                    tr("打开", "開啟", "Open"),
                    IconName::FolderOpen,
                    "Open selected target",
                )
            } else {
                (
                    tr("搜索", "搜尋", "Search"),
                    IconName::Globe,
                    "Search the web",
                )
            };
            let ai_enabled = app::host_settings(cx).module_enabled(ModuleId::Ai);
            let mut primary: Vec<_> = ai::Preset::ALL
                .into_iter()
                .filter(|_| ai_enabled)
                .map(|preset| {
                    let (simplified, traditional, icon) = match preset {
                        ai::Preset::Translate => ("翻译", "翻譯", IconName::Languages),
                        ai::Preset::Summarize => ("总结", "摘要", IconName::FileText),
                        ai::Preset::Polish => ("润色", "潤色", IconName::Pencil),
                        ai::Preset::Explain => ("解释", "解釋", IconName::MessageSquare),
                    };
                    Tile::new(
                        tr(simplified, traditional, preset.name()),
                        icon,
                        TileAction::Ai(preset),
                    )
                })
                .collect();
            primary.extend([
                Tile::new(label, icon, TileAction::Search).accessible_label(aria_label),
                Tile::new(
                    tr("复制", "複製", "Copy"),
                    IconName::Copy,
                    TileAction::CopySelection,
                )
                .accessible_label("Copy selection"),
            ]);
            vec![
                primary,
                vec![
                    Tile::new(
                        tr("翻译窗口", "翻譯視窗", "Translation window"),
                        IconName::Languages,
                        TileAction::Translate,
                    )
                    .accessible_label("Translate selection"),
                    Tile::new(
                        tr("问 AI", "問 AI", "Ask AI"),
                        IconName::MessageSquare,
                        TileAction::Chat,
                    )
                    .accessible_label("Open in AI chat"),
                    Tile::new(
                        tr("离线查词", "離線查詞", "Dictionary"),
                        IconName::BookOpen,
                        TileAction::Dictionary,
                    )
                    .accessible_label("Look up offline"),
                ],
            ]
        } else if !self.files.is_empty() {
            vec![vec![
                Tile::new(
                    tr("复制路径", "複製路徑", "Copy paths"),
                    IconName::Copy,
                    TileAction::CopyFiles { names: false },
                )
                .accessible_label("Copy file paths"),
                Tile::new(
                    tr("复制名称", "複製名稱", "Copy names"),
                    IconName::FileText,
                    TileAction::CopyFiles { names: true },
                )
                .accessible_label("Copy file names"),
                Tile::new(
                    tr("发送到启动器", "傳送至啟動器", "Send to launcher"),
                    IconName::ArrowRight,
                    TileAction::AttachFiles,
                )
                .accessible_label("Send files to launcher"),
            ]]
        } else if self.selection.is_none() {
            let shortcuts = app::launcher_shortcuts(cx);
            let settings = app::super_settings(cx);
            let mut favorites = settings
                .apps
                .iter()
                .filter_map(|id| shortcuts.iter().find(|app| app.id() == *id))
                .map(|app| {
                    Tile::new(
                        app.name.clone(),
                        IconName::Play,
                        TileAction::Favorite(app.path.clone()),
                    )
                });
            // The original favorites grid uses four columns. The settings already cap it at two rows.
            let mut rows = Vec::new();
            loop {
                let row: Vec<_> = favorites.by_ref().take(4).collect();
                if row.is_empty() {
                    break;
                }
                rows.push(row);
            }
            let host = app::host_settings(cx);
            rows.push(
                [
                    (
                        ModuleId::Clipboard,
                        Action::OpenClipboard,
                        IconName::Clipboard,
                        tr("剪贴板", "剪貼簿", "Clipboard"),
                    ),
                    (
                        ModuleId::Notes,
                        Action::NewDesktopNote,
                        IconName::Plus,
                        tr("新建便签", "新增便箋", "New note"),
                    ),
                    (
                        ModuleId::Launcher,
                        Action::OpenFiles,
                        IconName::FolderOpen,
                        tr("文件搜索", "檔案搜尋", "File search"),
                    ),
                    (
                        ModuleId::Launcher,
                        Action::OpenLauncher,
                        IconName::Search,
                        tr("启动器", "啟動器", "Launcher"),
                    ),
                    (
                        ModuleId::SuperPanel,
                        Action::OpenSuperSettings,
                        IconName::Settings,
                        tr("设置", "設定", "Super panel settings"),
                    ),
                ]
                .into_iter()
                .filter(|(module, _, _, _)| host.module_enabled(*module))
                .map(|(_, action, icon, label)| Tile::new(label, icon, TileAction::Tool(action)))
                .collect(),
            );
            rows
        } else {
            Vec::new()
        };
        rows.extend(self.actions.chunks(3).enumerate().map(|(row, actions)| {
            actions
                .iter()
                .enumerate()
                .map(|(column, (_, _, action))| {
                    Tile::new(
                        action.title.clone(),
                        IconName::Play,
                        TileAction::Plugin(row * 3 + column),
                    )
                })
                .collect()
        }));
        rows.retain(|row| !row.is_empty());
        rows
    }

    fn run_tile(&mut self, action: TileAction, window: &Window, cx: &mut Context<Self>) {
        match action {
            TileAction::Ai(preset) => self.run_ai(Some(preset), window, cx),
            TileAction::Translate | TileAction::Chat | TileAction::Dictionary => {
                let text = self.text.clone();
                self.close(window, cx);
                match action {
                    TileAction::Translate => app::open_translation(text, cx),
                    TileAction::Chat => app::open_ai(text, cx),
                    _ => app::open_dictionary(text, cx),
                }
            }
            TileAction::Search | TileAction::Favorite(_) => {
                let target = match action {
                    TileAction::Favorite(path) => path,
                    _ => self.open_target.clone().unwrap_or_else(|| {
                        PathBuf::from(
                            Url::parse_with_params(
                                "https://www.bing.com/search",
                                [("q", self.text.as_deref().unwrap_or_default())],
                            )
                            .expect("fixed Bing search URL")
                            .as_str(),
                        )
                    }),
                };
                match platform::open(window, &target) {
                    Ok(()) => self.close(window, cx),
                    Err(error) => {
                        self.status = Some(error.to_string());
                        cx.notify();
                    }
                }
            }
            TileAction::CopySelection => {
                if let Some(text) = self.text.clone() {
                    self.copy_and_close(text, window, cx);
                }
            }
            TileAction::CopyFiles { names } => {
                self.copy_and_close(file_text(&self.files, names), window, cx);
            }
            TileAction::AttachFiles => {
                let paths = self.files.clone();
                self.close(window, cx);
                app::launcher_files(paths, cx);
            }
            TileAction::Tool(action) => {
                self.close(window, cx);
                cx.defer(move |cx| app::run_builtin_action(action, cx));
            }
            TileAction::Plugin(index) => {
                if let Some((plugin, kind, action)) = self.actions.get(index).cloned() {
                    self.execute(plugin, kind, action.id, window, cx);
                }
            }
        }
    }

    fn copy_answer(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.status = Some(
            match platform::clipboard::write_text(window, self.answer.clone()) {
                Ok(()) => crate::i18n::tr("已复制", "已複製", "Copied").to_owned(),
                Err(error) => error.to_string(),
            },
        );
        cx.notify();
    }

    fn handle_key(
        &mut self,
        key: &str,
        control: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == "escape" {
            self.close(window, cx);
            return true;
        }
        if self.action.is_some() {
            return false;
        }
        match (key, control) {
            ("c", true) if !self.answer.is_empty() => self.copy_answer(window, cx),
            ("r", true) if let Some(preset) = self.ai_preset => self.run_ai(preset, window, cx),
            ("tab", false)
                if self
                    .ai_preset
                    .is_some_and(|preset| matches!(preset, None | Some(ai::Preset::Translate)))
                    && (self.request.is_some() || !self.answer.is_empty()) =>
            {
                self.run_tile(TileAction::Translate, window, cx)
            }
            ("enter", false) if self.answer_ready && self.target.is_some() => {
                self.replace_selection(window, cx)
            }
            (_, true) => return false,
            _ => {
                let rows = self.tiles(cx);
                let tiles = rows.iter().flatten();
                let count = tiles.clone().count();
                if count == 0 {
                    return false;
                }
                let selected = self.selected.min(count - 1);
                match key {
                    "left" => self.selected = (selected + count - 1) % count,
                    "right" => self.selected = (selected + 1) % count,
                    "up" | "down" => {
                        let mut start = 0;
                        for (row, tiles) in rows.iter().enumerate() {
                            let end = start + tiles.len();
                            if selected < end {
                                let column = selected - start;
                                if key == "up" && row > 0 {
                                    let width = rows[row - 1].len();
                                    self.selected = start - width + column.min(width - 1);
                                } else if key == "down"
                                    && let Some(next) = rows.get(row + 1)
                                {
                                    self.selected = end + column.min(next.len() - 1);
                                }
                                break;
                            }
                            start = end;
                        }
                    }
                    "enter" => {
                        if let Some(tile) = tiles.clone().nth(selected) {
                            self.run_tile(tile.action.clone(), window, cx);
                        }
                    }
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => {
                        let number = usize::from(key.as_bytes()[0] - b'1');
                        let has_selection = self.text.is_some() || !self.files.is_empty();
                        let tile = tiles.clone().nth(number);
                        if let Some(tile) = tile.filter(|tile| {
                            if has_selection {
                                number < 6
                            } else {
                                matches!(tile.action, TileAction::Favorite(_))
                            }
                        }) {
                            self.run_tile(tile.action.clone(), window, cx);
                        }
                    }
                    _ => return false,
                }
            }
        }
        cx.notify();
        true
    }
}

impl Render for SuperPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::i18n::tr;
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let busy = self.action.is_some();
        let running = self.request.is_some();
        let rows = self.tiles(cx);
        let selected = self
            .selected
            .min(rows.iter().flatten().count().saturating_sub(1));
        let dim = cx.theme().muted_foreground;
        let has_selection = self.text.is_some() || !self.files.is_empty();
        let files = self.files.first().map(|first| {
            // The original header shows the first three names. Copy actions still use every path.
            let names = self
                .files
                .iter()
                .take(3)
                .map(|path| {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                })
                .collect::<Vec<_>>()
                .join(tr("、", "、", ", "));
            let title = if self.files.len() == 1 {
                names.clone()
            } else {
                format!("{} {}", self.files.len(), tr("个文件", "個檔案", "files"))
            };
            let detail = if self.files.len() == 1 {
                first
                    .parent()
                    .map(|parent| parent.display().to_string())
                    .unwrap_or_default()
            } else if self.files.len() > 3 {
                format!("{names} …")
            } else {
                names
            };
            (
                title,
                detail,
                if image::ImageFormat::from_path(first).is_ok() {
                    IconName::Image
                } else {
                    IconName::Files
                },
            )
        });
        let panel = cx.entity().downgrade();
        let available_height = platform::work_area(platform::hwnd(window) as usize)
            .map(|area| px((area.bottom - area.top) as f32 / window.scale_factor()));
        let mut index = 0;
        let content = div()
            .relative()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .relative()
                    .flex()
                    .items_start()
                    .gap_2()
                    .when(has_selection, |header| {
                        header.child(
                            div()
                                .absolute()
                                .inset_0()
                                .occlude()
                                .window_control_area(WindowControlArea::Drag),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when_some(self.text.clone(), |header, text| {
                                // The original quote is limited to two display lines.
                                header.child(
                                    div()
                                        .id("super-selection")
                                        .role(Role::Status)
                                        .aria_label(text.clone())
                                        .relative()
                                        .border_l_2()
                                        .border_color(dim)
                                        .pl(px(10.))
                                        .py(px(2.))
                                        .line_height(px(19.))
                                        .text_color(dim)
                                        .child(div().line_clamp(2).child(text)),
                                )
                            })
                            .when_some(files, |header, (title, detail, icon)| {
                                header.child(
                                    div()
                                        .id("super-files")
                                        .relative()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div()
                                                .size(px(40.))
                                                .rounded(px(9.))
                                                .bg(cx.theme().secondary)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(Icon::new(icon).size(px(19.))),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(title),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_xs()
                                                        .text_color(dim)
                                                        .child(detail),
                                                ),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div().relative().occlude().child(
                            Button::new("close-super")
                                .icon(IconName::X)
                                .ghost()
                                .tooltip(tr("关闭", "關閉", "Close"))
                                .accessibility_label(tr("关闭", "關閉", "Close"))
                                .on_click(
                                    cx.listener(|view, _, window, cx| view.close(window, cx)),
                                ),
                        ),
                    ),
            )
            .children(rows.into_iter().map(|row| {
                let columns = row.len() as f32;
                div()
                    .flex()
                    .gap(px(2.))
                    .children(row.into_iter().map(|tile| {
                        let item = index;
                        index += 1;
                        let icon_size = if matches!(tile.action, TileAction::Favorite(_)) {
                            28.
                        } else {
                            19.
                        };
                        let button_height = if icon_size == 28. { 65. } else { 52. };
                        Button::new(("super-tile", item))
                            .ghost()
                            .w(px((338. / columns) - 2.))
                            .h(px(button_height))
                            .p_0()
                            .when(item == selected, |button| button.bg(cx.theme().secondary))
                            .tooltip(tile.accessible_label.clone())
                            .accessibility_label(tile.accessible_label)
                            .disabled(busy)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(Icon::new(tile.icon).size(px(icon_size)))
                                    .child(
                                        div().max_w_full().text_xs().truncate().child(tile.label),
                                    ),
                            )
                            .on_hover(cx.listener(move |view, hovered, _, cx| {
                                if *hovered && view.selected != item {
                                    view.selected = item;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.run_tile(tile.action.clone(), window, cx)
                            }))
                    }))
            }))
            .when(running || !self.answer.is_empty(), |pane| {
                let result = self.answer.clone();
                pane.child(
                    div()
                        .id("super-answer")
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when(!result.is_empty(), |card| {
                            card.child(
                                div()
                                    .id("super-result-text")
                                    .role(Role::Status)
                                    .aria_label(result.clone())
                                    .child(result),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_1()
                                .when(running, |actions| {
                                    actions.child(
                                        Button::new("super-stop")
                                            .label(tr("停止", "停止", "Stop"))
                                            .ghost()
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                view.request = None;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(!self.answer.is_empty(), |actions| {
                                    actions.child(
                                        Button::new("super-copy-result")
                                            .icon(IconName::Copy)
                                            .ghost()
                                            .tooltip(tr("复制结果", "複製結果", "Copy result"))
                                            .accessibility_label(tr(
                                                "复制结果",
                                                "複製結果",
                                                "Copy result",
                                            ))
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.copy_answer(window, cx)
                                            })),
                                    )
                                })
                                .when(self.answer_ready && self.target.is_some(), |actions| {
                                    actions.child(
                                        Button::new("super-replace-selection")
                                            .label(tr("替换", "取代", "Replace"))
                                            .disabled(busy)
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.replace_selection(window, cx)
                                            })),
                                    )
                                }),
                        ),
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
            );
        div()
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(bound) = bounds.first() {
                    let height = bound.size.height;
                    let height = available_height.map_or(height, |available| height.min(available));
                    let height = f32::from(height).ceil();
                    if (f32::from(window.viewport_size().height) - height).abs() >= 1.0 {
                        let panel = panel.clone();
                        window.on_next_frame(move |window, cx| {
                            match platform::resize_window(window, 360., height) {
                                Ok(()) => window.bounds_changed(cx),
                                Err(error) => {
                                    let _ = panel.update(cx, |view, cx| {
                                        view.status = Some(error.to_string());
                                        cx.notify();
                                    });
                                }
                            }
                        });
                    }
                }
            })
            .child(
                div()
                    .id("super-panel")
                    .w(px(360.))
                    .track_focus(&focus)
                    .when_some(available_height, |pane, height| pane.max_h(height))
                    .overflow_y_scroll()
                    .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                        let key = &event.keystroke;
                        if !key.modifiers.alt
                            && !key.modifiers.shift
                            && !key.modifiers.platform
                            && view.handle_key(&key.key, key.modifiers.control, window, cx)
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }))
                    .child(content),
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
