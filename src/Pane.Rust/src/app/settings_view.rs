use super::{Mode, WindowHost};
use crate::{
    clipboard,
    data_transfer::{self, TransferScope},
    i18n::{Language, tr},
    launcher::{
        LauncherState,
        state::{IconStyle, QuickLink, QuickLinkKind},
    },
    platform, plugins,
    settings::{BackdropKind, HostSettings, ModuleId, ThemeMode, WordsJoinMode},
    sync, updates,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

struct SettingsHost(AnyWindowHandle, WeakEntity<SettingsView>);
impl Global for SettingsHost {}
type QuitCompletion = Box<dyn FnOnce(&mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    ModulesPlugins,
    Launcher,
    WordsHotkeys,
    CloudSync,
    DataBackup,
    UpdatesAbout,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::General,
        Self::ModulesPlugins,
        Self::Launcher,
        Self::WordsHotkeys,
        Self::CloudSync,
        Self::DataBackup,
        Self::UpdatesAbout,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => tr("通用与外观", "一般與外觀", "General & Appearance"),
            Self::ModulesPlugins => tr("能力与插件", "能力與外掛", "Capabilities & Plugins"),
            Self::Launcher => tr("启动器", "啟動器", "Launcher"),
            Self::WordsHotkeys => tr(
                "热键、分词与模块",
                "快捷鍵、分詞與模組",
                "Hotkeys & Modules",
            ),
            Self::CloudSync => tr("云同步", "雲端同步", "Cloud Sync"),
            Self::DataBackup => tr("数据与备份", "資料與備份", "Data & Backup"),
            Self::UpdatesAbout => tr("更新与关于", "更新與關於", "Updates & About"),
        }
    }
}

pub(crate) fn open(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |v, cx| v.refresh(cx));
                })
                .is_ok()
            {
                return;
            }
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(820.), px(560.)),
                cx,
            ))),
            kind: WindowKind::PopUp,
            titlebar: None,
            show: false,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 Settings");
            cx.new(|cx| SettingsView::new(window, cx))
        }) {
            Ok((handle, view)) => {
                cx.set_global(SettingsHost(handle, view.downgrade()));
                let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(crate) fn stop_from_launcher(plugin: plugins::Plugin, uninstall: bool, cx: &mut App) {
    open(cx);
    cx.defer(move |cx| {
        if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
            let (handle, view) = (*handle, view.clone());
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.tab = Tab::ModulesPlugins;
                    if !super::plugin_views::is_draining(cx)
                        && view.reload_queue.is_none()
                        && !view.stopping_plugins.contains_key(&plugin.manifest.id)
                    {
                        view.stop_plugin(
                            plugin,
                            if uninstall {
                                PluginStop::Uninstall
                            } else {
                                PluginStop::Disable
                            },
                            window,
                            cx,
                        );
                    }
                });
            });
        }
    });
}

pub(crate) fn reload_from_launcher(cx: &mut App) {
    open(cx);
    cx.defer(|cx| {
        if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
            let (handle, view) = (*handle, view.clone());
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.tab = Tab::ModulesPlugins;
                    if view.reload_queue.is_some() || !view.stopping_plugins.is_empty() {
                        view.status = Some("A plugin is already stopping".into());
                        cx.notify();
                        return;
                    }
                    match super::plugin_views::begin_drain(false, cx) {
                        Ok(plugins) => view.reload_queue = Some(plugins.into()),
                        Err(error) => {
                            view.status = Some(error);
                            cx.notify();
                            return;
                        }
                    }
                    view.reload_next(window, cx);
                });
            });
        }
    });
}

pub(crate) fn show_plugin_status(message: String, cx: &mut App) {
    open(cx);
    cx.defer(move |cx| {
        if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
            let (handle, view) = (*handle, view.clone());
            let _ = handle.update(cx, |_, _, cx| {
                view.update(cx, |view, cx| {
                    view.tab = Tab::ModulesPlugins;
                    view.status = Some(message);
                    cx.notify();
                })
            });
        }
    });
}

pub(crate) fn mark_quit_aborted(message: String, cx: &mut App) {
    if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
        let (handle, view) = (*handle, view.clone());
        let _ = handle.update(cx, |_, _, cx| {
            view.update(cx, |view, cx| {
                view.status = Some(message);
                cx.notify();
            })
        });
    }
}

pub(super) fn show_backup_status(message: String, cx: &mut App) {
    open(cx);
    cx.defer(move |cx| {
        if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
            let (handle, view) = (*handle, view.clone());
            let _ = handle.update(cx, |_, _, cx| {
                view.update(cx, |view, cx| {
                    view.tab = Tab::DataBackup;
                    view.status = Some(message);
                    cx.notify();
                })
            });
        }
    });
}

pub(crate) fn quit_after_plugins(
    plugins: Vec<plugins::Plugin>,
    done: QuitCompletion,
    cx: &mut App,
) {
    open(cx);
    cx.defer(move |cx| {
        let started = if let Some(SettingsHost(handle, view)) = cx.try_global::<SettingsHost>() {
            let (handle, view) = (*handle, view.clone());
            handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.tab = Tab::ModulesPlugins;
                        view.quit_completion = Some(done);
                        view.quit_cancelled = false;
                        view.reload_queue = Some(plugins.into());
                        view.reload_next(window, cx);
                    })
                })
                .is_ok_and(|result| result.is_ok())
        } else {
            false
        };
        if !started {
            super::recover_after_failed_quit(cx);
            platform::startup_error("Could not open plugin shutdown controls".to_owned(), cx)
                .detach();
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PluginStop {
    Disable,
    Uninstall,
    Reload,
}

struct SettingsView {
    tab: Tab,
    host: HostSettings,
    launcher: LauncherState,
    plugins: Vec<plugins::Plugin>,
    stopping_plugins: HashMap<String, Option<plugins::session::Session>>,
    reload_queue: Option<VecDeque<plugins::Plugin>>,
    quit_completion: Option<QuitCompletion>,
    quit_cancelled: bool,
    fonts: Vec<String>,
    sync_creds: Option<sync::StoredCredentials>,
    sync_server: Entity<InputState>,
    sync_code: Entity<InputState>,
    sync_device: Entity<InputState>,
    ql_name: Entity<InputState>,
    ql_keyword: Entity<InputState>,
    ql_target: Entity<InputState>,
    launcher_width: Entity<InputState>,
    launcher_max_rows: Entity<InputState>,
    hk_launcher: Entity<InputState>,
    hk_clipboard: Entity<InputState>,
    hk_notes: Entity<InputState>,
    hk_words: Entity<InputState>,
    hk_screenshots: Entity<InputState>,
    hk_screenshot_history: Entity<InputState>,
    hk_super_panel: Entity<InputState>,
    hk_gesture_pause: Entity<InputState>,
    hk_desktop_cards: Entity<InputState>,
    large_files_input: Entity<InputState>,
    mirror_input: Entity<InputState>,
    backup_scope: TransferScope,
    busy: bool,
    status: Option<String>,
    update_info: Option<updates::ReleaseInfo>,
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut host = super::host_settings(cx);
        if let Ok(enabled) = platform::host::autostart_enabled() {
            host.start_with_windows = enabled;
        }
        let dir = clipboard::data_directory().ok();
        let launcher = dir
            .as_deref()
            .and_then(|d| LauncherState::read(d).ok())
            .unwrap_or_default();
        let plugin_list = dir
            .as_deref()
            .and_then(|d| plugins::list(d).ok())
            .unwrap_or_default();
        let sync_creds = dir
            .as_deref()
            .and_then(|d| sync::StoredCredentials::read(d).ok())
            .flatten();
        let fonts = platform::host::installed_fonts();

        let sync_server = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Pairing site address");
            let site = sync_creds
                .as_ref()
                .map_or(sync::DEFAULT_SITE, |c| &c.site_url);
            input.set_value(site.to_owned(), window, cx);
            input
        });
        let sync_code =
            cx.new(|cx| InputState::new(window, cx).placeholder("6-digit pairing code"));
        let sync_device = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Device name");
            let default_name =
                std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-PC".to_owned());
            input.set_value(default_name, window, cx);
            input
        });
        let ql_name = cx.new(|cx| InputState::new(window, cx).placeholder("Quick link name"));
        let ql_keyword = cx.new(|cx| InputState::new(window, cx).placeholder("Keyword"));
        let ql_target =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://.../{query} or path"));
        let launcher_width = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Width (px)");
            input.set_value(launcher.width.to_string(), window, cx);
            input
        });
        let launcher_max_rows = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Max rows");
            input.set_value(launcher.max_rows.to_string(), window, cx);
            input
        });
        let mk_hk =
            |spec: crate::settings::HotkeySpec, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut input = InputState::new(window, cx).placeholder("Ctrl+Alt+Key");
                    input.set_value(spec.format(), window, cx);
                    input
                })
            };
        let hk_launcher = mk_hk(host.hotkeys.launcher, window, cx);
        let hk_clipboard = mk_hk(host.hotkeys.clipboard, window, cx);
        let hk_notes = mk_hk(host.hotkeys.notes, window, cx);
        let hk_words = mk_hk(host.hotkeys.words, window, cx);
        let hk_screenshots = mk_hk(host.hotkeys.screenshots, window, cx);
        let hk_screenshot_history = mk_hk(host.hotkeys.screenshot_history, window, cx);
        let hk_super_panel = mk_hk(host.hotkeys.super_panel, window, cx);
        let hk_gesture_pause = mk_hk(host.hotkeys.gesture_pause, window, cx);
        let hk_desktop_cards = mk_hk(host.hotkeys.desktop_cards, window, cx);
        let large_files_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder("Optional custom directory for large files");
            if let Some(p) = &host.large_files_directory {
                input.set_value(p.to_string_lossy().into_owned(), window, cx);
            }
            input
        });
        let mirror_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder("Optional update mirror API URL");
            if !host.update.mirror_url.is_empty() {
                input.set_value(host.update.mirror_url.clone(), window, cx);
            }
            input
        });

        Self {
            tab: Tab::General,
            host,
            launcher,
            plugins: plugin_list,
            stopping_plugins: HashMap::new(),
            reload_queue: None,
            quit_completion: None,
            quit_cancelled: false,
            fonts,
            sync_creds,
            sync_server,
            sync_code,
            sync_device,
            ql_name,
            ql_keyword,
            ql_target,
            launcher_width,
            launcher_max_rows,
            hk_launcher,
            hk_clipboard,
            hk_notes,
            hk_words,
            hk_screenshots,
            hk_screenshot_history,
            hk_super_panel,
            hk_gesture_pause,
            hk_desktop_cards,
            large_files_input,
            mirror_input,
            backup_scope: TransferScope::all(),
            busy: false,
            status: None,
            update_info: super::pending_update(cx),
        }
    }

    fn stop_plugin(
        &mut self,
        plugin: plugins::Plugin,
        action: PluginStop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = plugin.manifest.id.clone();
        let session = plugin.take_session();
        super::plugin_views::begin_shutdown(&id, cx);
        let shutdown = match session
            .as_ref()
            .map(|session| session.request_shutdown())
            .transpose()
        {
            Ok(shutdown) => shutdown,
            Err(error) => {
                super::plugin_views::release_hotkeys(&id, cx);
                if action == PluginStop::Reload {
                    self.batch_failed(error, cx);
                } else {
                    self.status = Some(error);
                }
                cx.notify();
                return;
            }
        };
        self.stopping_plugins.insert(id.clone(), session.clone());
        self.status = Some(format!("Stopping {}...", plugin.manifest.name));
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                if let Some(shutdown) = shutdown {
                    shutdown
                        .recv()
                        .await
                        .map_err(|_| "Plugin session closed".to_owned())??;
                }
                cx.background_spawn(async move {
                    match action {
                        PluginStop::Uninstall => plugins::uninstall(&plugin),
                        PluginStop::Disable => plugins::enable(&plugin, false),
                        PluginStop::Reload => Ok(()),
                    }
                })
                .await
                .map_err(|error| error.to_string())
            }
            .await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.stopping_plugins.remove(&id);
                    super::plugin_views::release_hotkeys(&id, cx);
                    match result {
                        Ok(()) if action == PluginStop::Reload => {
                            this.reload_next(window, cx);
                            return;
                        }
                        Ok(()) if action == PluginStop::Uninstall => {
                            this.status = Some("Plugin uninstalled".into())
                        }
                        Ok(()) => this.status = Some("Plugin disabled".into()),
                        Err(error) => {
                            if action == PluginStop::Reload {
                                this.batch_failed(error, cx);
                                return;
                            }
                            this.status = Some(error);
                        }
                    }
                    this.refresh(cx);
                    super::reload_launcher_plugins(cx);
                })
            });
        })
        .detach();
    }

    fn reload_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(plugin) = self.reload_queue.as_mut().and_then(VecDeque::pop_front) {
            self.stop_plugin(plugin, PluginStop::Reload, window, cx);
            return;
        }
        self.reload_queue = None;
        if let Some(done) = self.quit_completion.take() {
            self.status = Some("Saving data and exiting...".into());
            cx.notify();
            done(cx);
            return;
        }
        let cancelled = std::mem::take(&mut self.quit_cancelled);
        super::plugin_views::end_drain(cx);
        let result = clipboard::data_directory()
            .map_err(|error| error.to_string())
            .and_then(|dir| plugins::list(&dir).map_err(|error| error.to_string()))
            .and_then(|plugins| {
                if cancelled {
                    super::plugin_views::restore_missing(&plugins, cx)
                } else {
                    super::plugin_views::reload_hotkeys(&plugins, cx)
                }
            });
        self.status = Some(match result {
            Ok(()) if cancelled => "Quit cancelled".into(),
            Ok(()) => "Plugins reloaded".into(),
            Err(error) => {
                format!("Reload failed: {error}. Some plugins may be stopped; retry reload.")
            }
        });
        self.refresh(cx);
        super::reload_launcher_plugins(cx);
    }

    fn batch_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.reload_queue = None;
        self.quit_completion = None;
        self.quit_cancelled = false;
        super::cancel_pending_install(cx);
        super::plugin_views::end_drain(cx);
        let recovery = clipboard::data_directory()
            .map_err(|error| error.to_string())
            .and_then(|dir| plugins::list(&dir).map_err(|error| error.to_string()))
            .and_then(|plugins| super::plugin_views::restore_missing(&plugins, cx));
        self.status = Some(match recovery {
            Ok(()) => format!("Plugin shutdown failed: {error}. Eligible plugins were restored."),
            Err(recovery) => {
                format!("Plugin shutdown failed: {error}; could not restart plugins: {recovery}")
            }
        });
        self.refresh(cx);
        super::reload_launcher_plugins(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.host = super::host_settings(cx);
        if self.update_info.is_none() {
            self.update_info = super::pending_update(cx);
        }
        if let Ok(dir) = clipboard::data_directory() {
            if let Ok(state) = LauncherState::read(&dir) {
                self.launcher = state;
            }
            if let Ok(list) = plugins::list(&dir) {
                self.plugins = list;
            }
            if let Ok(creds) = sync::StoredCredentials::read(&dir) {
                self.sync_creds = creds;
            }
        }
        cx.notify();
    }

    fn save_host(&mut self, cx: &mut Context<Self>) {
        match super::apply_host_settings(self.host.clone(), true, cx) {
            Ok(()) => {
                self.status = Some(tr("已保存设置", "已儲存設定", "Settings saved").to_owned())
            }
            Err(error) => self.status = Some(error),
        }
        cx.notify();
    }

    fn save_launcher(&mut self, cx: &mut Context<Self>) {
        match clipboard::data_directory()
            .map_err(Into::into)
            .and_then(|d| self.launcher.save(&d))
        {
            Ok(()) => {
                super::reload_launcher_state(cx);
                self.status = Some("Launcher settings saved".to_owned());
            }
            Err(error) => self.status = Some(error.to_string()),
        }
        cx.notify();
    }

    fn pair_sync(&mut self, window: &Window, cx: &mut Context<Self>) {
        let server = self.sync_server.read(cx).value().trim().to_owned();
        let code = self.sync_code.read(cx).value().trim().to_owned();
        let device = self.sync_device.read(cx).value().trim().to_owned();
        self.busy = true;
        self.status = Some("Pairing device...".to_owned());
        cx.notify();
        let job = cx.background_spawn(async move {
            let dir = clipboard::data_directory()?;
            sync::pair_device(&dir, &server, &code, &device).await
        });
        cx.spawn_in(window, async move |view, cx| {
            let res = job.await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(creds) => {
                        this.status = Some(format!("Paired device {}", creds.device_name));
                        this.sync_creds = Some(creds);
                    }
                    Err(e) => this.status = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_sync(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(creds) = self.sync_creds.clone() else {
            self.status = Some("Pair a device before syncing".to_owned());
            cx.notify();
            return;
        };
        self.busy = true;
        self.status = Some("Syncing...".to_owned());
        cx.notify();
        let job = cx.background_spawn(async move {
            let dir = clipboard::data_directory()?;
            sync::sync_once(&dir, &creds).await
        });
        cx.spawn_in(window, async move |view, cx| {
            let res = job.await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                this.status = Some(match res {
                    Ok(report) => {
                        if let Ok(dir) = clipboard::data_directory()
                            && let Ok(store) = sync::SyncStore::open(&dir)
                            && let Ok(Some((Some(payload), _, false))) =
                                store.read_record("setting", "host", "general")
                            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&payload)
                        {
                            this.host.apply_sync_allowlist(&val);
                            let _ = super::apply_host_settings(this.host.clone(), false, cx);
                        }
                        let total_conflicts = clipboard::data_directory()
                            .ok()
                            .and_then(|d| sync::SyncStore::open(&d).ok())
                            .and_then(|s| s.conflict_count().ok())
                            .unwrap_or(0);
                        format!(
                            "Synced: pushed {} records / {} clipboard, pulled {} records, {} conflicts ({total_conflicts} stored, cursor {})",
                            report.pushed_records,
                            report.pushed_clipboard,
                            report.pulled_records,
                            report.conflicts,
                            report.cursor
                        )
                    }
                    Err(e) => e.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn check_updates(&mut self, window: &Window, cx: &mut Context<Self>) {
        let mirror = self.mirror_input.read(cx).value().trim().to_owned();
        self.host.update.mirror_url = mirror.clone();
        self.save_host(cx);
        self.busy = true;
        self.update_info = None;
        self.status = Some("Checking for updates...".to_owned());
        cx.notify();
        let job = cx.background_spawn(async move { updates::check_latest(&mirror).await });
        cx.spawn_in(window, async move |view, cx| {
            let res = job.await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(Some(info)) => {
                        this.status = Some(format!("New version available: {}", info.version));
                        this.update_info = Some(info);
                    }
                    Ok(None) => {
                        this.status = Some(format!("Up to date ({})", updates::CURRENT_VERSION));
                    }
                    Err(e) => this.status = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_backup(&mut self, window: &Window, cx: &mut Context<Self>) {
        let scope = self.backup_scope;
        let picker = cx.prompt_for_new_path(
            &clipboard::data_directory().unwrap_or_else(|_| PathBuf::from(".")),
            Some("pane-backup.pane-backup.gz"),
        );
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let target = picker.await??;
                let Some(path) = target else {
                    return Ok(None);
                };
                cx.background_spawn(async move {
                    let dir = clipboard::data_directory()?;
                    data_transfer::export_backup(&dir, &path, scope).map(Some)
                })
                .await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Some(sum)) => {
                        this.status = Some(format!(
                            "Exported {} file(s) ({} bytes)",
                            sum.files, sum.bytes
                        ));
                    }
                    Ok(None) => {}
                    Err(e) => this.status = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_backup(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: Some("Select a Pane backup archive".into()),
        });
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let paths = picker.await??;
                let Some(path) = paths.and_then(|p| p.into_iter().next()) else {
                    return Ok(None);
                };
                cx.background_spawn(async move {
                    let directory = clipboard::data_directory()?;
                    data_transfer::stage_import(&directory, &path).map(Some)
                })
                .await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Some(backup)) => {
                        this.status = Some(match super::request_backup_restore(backup, cx) {
                            Ok(()) => "Closing spark233 to restore the backup".into(),
                            Err(error) => error,
                        });
                    }
                    Ok(None) => {}
                    Err(e) => this.status = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let fonts = self.fonts.clone();
        div()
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
                    .child(tr("spark233 设置中心", "spark233 設定中心", "spark233 Settings Center"))
                    .child(
                        Button::new("settings-center-close")
                            .icon(IconName::X)
                            .ghost()
                            .tooltip(tr("关闭设置", "關閉設定", "Close settings"))
                            .accessibility_label(tr("关闭设置", "關閉設定", "Close settings"))
                            .on_click(|_, window, cx| WindowHost::hide(window, cx, true)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .w(px(190.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(Tab::ALL.into_iter().enumerate().map(|(i, tab)| {
                                Button::new(("settings-tab", i))
                                    .label(tab.label())
                                    .when(self.tab != tab, |b| b.ghost())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.tab = tab;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .id("settings-body")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when(self.tab == Tab::General, |body| {
                                let w_lang = weak.clone();
                                let w_theme = weak.clone();
                                let w_bg = weak.clone();
                                let w_font = weak.clone();
                                let font_choices: Vec<String> = fonts.iter().take(40).cloned().collect();
                                body.child(
                                    div().flex().items_center().justify_between().child("Language").child(
                                        Button::new("set-lang")
                                            .label(self.host.language.label())
                                            .dropdown_menu(move |menu, _, _| {
                                                Language::ALL.into_iter().fold(menu, |menu, lang| {
                                                    let w = w_lang.clone();
                                                    menu.item(PopupMenuItem::new(lang.label()).on_click(
                                                        move |_, _, cx| {
                                                            let _ = w.update(cx, |v, cx| {
                                                                v.host.language = lang;
                                                                v.save_host(cx);
                                                            });
                                                        },
                                                    ))
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    div().flex().items_center().justify_between().child("Theme").child(
                                        Button::new("set-theme")
                                            .label(self.host.theme.label())
                                            .dropdown_menu(move |menu, _, _| {
                                                ThemeMode::ALL.into_iter().fold(menu, |menu, mode| {
                                                    let w = w_theme.clone();
                                                    menu.item(PopupMenuItem::new(mode.label()).on_click(
                                                        move |_, _, cx| {
                                                            let _ = w.update(cx, |v, cx| {
                                                                v.host.theme = mode;
                                                                v.save_host(cx);
                                                            });
                                                        },
                                                    ))
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    div().flex().items_center().justify_between().child("Glass Backdrop").child(
                                        Button::new("set-backdrop")
                                            .label(self.host.glass_dark.backdrop.label())
                                            .dropdown_menu(move |menu, _, _| {
                                                BackdropKind::ALL.into_iter().fold(menu, |menu, kind| {
                                                    let w = w_bg.clone();
                                                    menu.item(PopupMenuItem::new(kind.label()).on_click(
                                                        move |_, _, cx| {
                                                            let _ = w.update(cx, |v, cx| {
                                                                v.host.glass_light.backdrop = kind;
                                                                v.host.glass_dark.backdrop = kind;
                                                                v.save_host(cx);
                                                            });
                                                        },
                                                    ))
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    div().flex().items_center().justify_between().child("Font Family").child(
                                        Button::new("set-font")
                                            .label(self.host.font_family.clone())
                                            .dropdown_menu(move |menu, _, _| {
                                                font_choices.iter().fold(menu, |menu, name| {
                                                    let w = w_font.clone();
                                                    let name = name.clone();
                                                    menu.item(PopupMenuItem::new(name.clone()).on_click(
                                                        move |_, _, cx| {
                                                            let _ = w.update(cx, |v, cx| {
                                                                v.host.font_family = name.clone();
                                                                v.save_host(cx);
                                                            });
                                                        },
                                                    ))
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    Checkbox::new("set-autostart")
                                        .label("Start spark233 with Windows")
                                        .checked(self.host.start_with_windows)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.host.start_with_windows = *checked;
                                            let _ = platform::host::set_autostart(*checked);
                                            v.save_host(cx);
                                        })),
                                )
                                .child(
                                    Checkbox::new("set-tray")
                                        .label("Show notification area tray icon")
                                        .checked(self.host.show_tray_icon)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.host.show_tray_icon = *checked;
                                            v.save_host(cx);
                                        })),
                                )
                                .child(
                                    Checkbox::new("set-card-desktop-trigger")
                                        .label(tr("显示桌面卡片入口", "顯示桌面卡片入口", "Show card desktop trigger"))
                                        .checked(self.host.show_card_desktop_trigger)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.host.show_card_desktop_trigger = *checked;
                                            v.save_host(cx);
                                        })),
                                )
                            })
                            .when(self.tab == Tab::ModulesPlugins, |body| {
                                let plugins = self.plugins.clone();
                                body.child("Built-in Capabilities (toggle on/off):")
                                    .children(ModuleId::ALL.into_iter().enumerate().map(|(i, id)| {
                                        let enabled = self.host.module_enabled(id);
                                        Checkbox::new(("mod-toggle", i))
                                            .label(id.label())
                                            .checked(enabled)
                                            .on_click(cx.listener(move |v, checked: &bool, _, cx| {
                                                v.host.set_module_enabled(id, *checked);
                                                v.save_host(cx);
                                            }))
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child("External Plugins")
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("settings-plugin-install-zip")
                                                            .label("Install Plugin .zip")
                                                            .disabled(super::plugin_views::is_draining(cx))
                                                            .ghost()
                                                            .on_click(cx.listener(|v, _, window, cx| {
                                                                let picker = cx.prompt_for_paths(PathPromptOptions {
                                                                    directories: false,
                                                                    files: true,
                                                                    multiple: false,
                                                                    prompt: Some("Select plugin .zip archive".into()),
                                                                });
                                                                cx.spawn_in(window, async move |view, cx| {
                                                                    if let Ok(Ok(Some(paths))) = picker.await
                                                                        && let Some(path) = paths.into_iter().next()
                                                                    {
                                                                        let res = cx.background_spawn(async move {
                                                                            let data = clipboard::data_directory()?;
                                                                            plugins::install_zip(&data, &path)
                                                                        }).await;
                                                                        let _ = view.update(cx, |this, cx| {
                                                                            this.status = Some(match res {
                                                                                Ok(_) => "Plugin archive installed (disabled until authorized)".to_owned(),
                                                                                Err(e) => e.to_string(),
                                                                            });
                                                                            this.refresh(cx);
                                                                            super::reload_launcher_plugins(cx);
                                                                        });
                                                                    }
                                                                }).detach();
                                                                v.status = Some("Choose a plugin .zip archive...".to_owned());
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("settings-plugin-install")
                                                            .label("Install Plugin Folder")
                                                            .disabled(super::plugin_views::is_draining(cx))
                                                            .on_click(cx.listener(|v, _, window, cx| {
                                                                let picker = cx.prompt_for_paths(PathPromptOptions {
                                                                    directories: true,
                                                                    files: false,
                                                                    multiple: false,
                                                                    prompt: Some("Select plugin folder".into()),
                                                                });
                                                                cx.spawn_in(window, async move |view, cx| {
                                                                    if let Ok(Ok(Some(paths))) = picker.await
                                                                        && let Some(path) = paths.into_iter().next()
                                                                    {
                                                                        let res = cx.background_spawn(async move {
                                                                            let data = clipboard::data_directory()?;
                                                                            plugins::install(&data, &path)
                                                                        }).await;
                                                                        let _ = view.update(cx, |this, cx| {
                                                                            this.status = Some(match res {
                                                                                Ok(_) => "Plugin installed (disabled until authorized)".to_owned(),
                                                                                Err(e) => e.to_string(),
                                                                            });
                                                                            this.refresh(cx);
                                                                            super::reload_launcher_plugins(cx);
                                                                        });
                                                                    }
                                                                }).detach();
                                                                v.status = Some("Choose a plugin folder...".to_owned());
                                                                cx.notify();
                                                            })),
                                                    ),
                                            ),
                                    )
                                    .children(plugins.into_iter().enumerate().map(|(i, plugin)| {
                                        let enabled = plugin.enabled();
                                        let plugin_settings = plugin.manifest.extensions.settings.clone();
                                        let plugin_id = plugin.manifest.id.clone();
                                        let plugin_name = plugin.manifest.name.clone();
                                        let p_toggle = plugin.clone();
                                        let p_dir = plugin.directory().to_path_buf();
                                        let p_remove = plugin.clone();
                                        let stopping = self.stopping_plugins.contains_key(&plugin.manifest.id);
                                        let reloading = super::plugin_views::is_draining(cx);
                                        let perms = if plugin.manifest.permissions.is_empty() {
                                            "no permissions".to_owned()
                                        } else {
                                            plugin.manifest.permissions.join(", ")
                                        };
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div().flex_1().min_w_0().child(format!(
                                                    "{} v{} ({perms})",
                                                    plugin.manifest.name, plugin.manifest.version
                                                )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_shrink_0()
                                                    .gap_1()
                                                    .child(
                                                        Button::new(("plug-toggle", i))
                                                            .label(if stopping { "Stopping" } else if enabled { "Disable" } else { "Authorize & Enable" })
                                                            .disabled(stopping || reloading)
                                                            .on_click(cx.listener(move |v, _, window, cx| {
                                                                if enabled {
                                                                    v.stop_plugin(p_toggle.clone(), PluginStop::Disable, window, cx);
                                                                    return;
                                                                }
                                                                if let Err(e) = plugins::enable(&p_toggle, !enabled) {
                                                                    v.status = Some(e.to_string());
                                                                } else {
                                                                    if let Err(error) = super::plugin_views::register_hotkeys(&p_toggle, cx) {
                                                                        v.status = Some(match plugins::enable(&p_toggle, false) {
                                                                            Ok(()) => error,
                                                                            Err(rollback) => format!("{error}; could not disable plugin: {rollback}"),
                                                                        });
                                                                    } else {
                                                                        v.status = Some("Updated plugin state".to_owned());
                                                                    }
                                                                    super::reload_launcher_plugins(cx);
                                                                }
                                                                v.refresh(cx);
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new(("plug-dir", i))
                                                            .icon(IconName::FolderOpen)
                                                            .ghost()
                                                            .accessibility_label("Open plugin folder")
                                                            .tooltip("Open plugin folder")
                                                            .on_click(move |_, _, _| {
                                                                let _ = platform::host::open_target(
                                                                    &p_dir.to_string_lossy(),
                                                                    None,
                                                                    false,
                                                                );
                                                            }),
                                                    )
                                                    .when_some(plugin_settings, |row, page| {
                                                        let label = format!("Configure {plugin_name}");
                                                        row.child(Button::new(("plug-settings", i))
                                                            .icon(IconName::Settings)
                                                            .ghost()
                                                            .disabled(!enabled || stopping || reloading)
                                                            .accessibility_label(label.clone())
                                                            .tooltip(label)
                                                            .on_click(move |_, _, cx| {
                                                                let id = plugin_id.clone();
                                                                let page = page.clone();
                                                                cx.defer(move |cx| super::plugin_views::open_by_id(
                                                                    &id, plugins::ViewKind::Settings, &page, cx,
                                                                ));
                                                            }))
                                                    })
                                                    .child(
                                                        Button::new(("plug-remove", i))
                                                            .icon(IconName::Trash)
                                                            .ghost()
                                                            .accessibility_label("Uninstall plugin")
                                                            .disabled(stopping || reloading)
                                                            .on_click(cx.listener(move |v, _, window, cx| {
                                                                v.stop_plugin(p_remove.clone(), PluginStop::Uninstall, window, cx);
                                                            })),
                                                    ),
                                            )
                                    }))
                            })
                            .when(self.tab == Tab::Launcher, |body| {
                                let w_icon = weak.clone();
                                body.child(
                                    div().flex().items_center().justify_between().child("Icon Style").child(
                                        Button::new("set-icon-style")
                                            .label(self.launcher.icon_style.label())
                                            .dropdown_menu(move |menu, _, _| {
                                                IconStyle::ALL.into_iter().fold(menu, |menu, style| {
                                                    let w = w_icon.clone();
                                                    menu.item(PopupMenuItem::new(style.label()).on_click(
                                                        move |_, _, cx| {
                                                            let _ = w.update(cx, |v, cx| {
                                                                v.launcher.icon_style = style;
                                                                v.save_launcher(cx);
                                                            });
                                                        },
                                                    ))
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    Checkbox::new("set-web-suggest")
                                        .label("Show online web search suggestions")
                                        .checked(self.launcher.web_suggestions)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.launcher.web_suggestions = *checked;
                                            v.save_launcher(cx);
                                        })),
                                )
                                .child(
                                    Checkbox::new("set-hide-blur")
                                        .label("Hide launcher when focus is lost")
                                        .checked(self.launcher.hide_on_blur)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.launcher.hide_on_blur = *checked;
                                            v.save_launcher(cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child("Width:")
                                        .child(div().w(px(90.)).child(Input::new(&self.launcher_width)))
                                        .child("Max rows:")
                                        .child(div().w(px(70.)).child(Input::new(&self.launcher_max_rows)))
                                        .child(Button::new("apply-launcher-size").label("Apply Size").on_click(
                                            cx.listener(|v, _, _, cx| {
                                                let w = v.launcher_width.read(cx).value().trim().parse::<u32>();
                                                let r = v.launcher_max_rows.read(cx).value().trim().parse::<usize>();
                                                match (w, r) {
                                                    (Ok(width), Ok(rows)) if (420..=1200).contains(&width) && (3..=16).contains(&rows) => {
                                                        v.launcher.width = width as f32;
                                                        v.launcher.max_rows = rows;
                                                        v.save_launcher(cx);
                                                    }
                                                    _ => {
                                                        v.status = Some("Width must be 420-1200 and rows 3-16".to_owned());
                                                        cx.notify();
                                                    }
                                                }
                                            }),
                                        )),
                                )
                                .child(format!(
                                    "Pinned apps: {} · Hidden items: {} · Aliases: {} · App hotkeys: {}",
                                    self.launcher.pinned.len(),
                                    self.launcher.hidden.len(),
                                    self.launcher.aliases.len(),
                                    self.launcher.app_hotkeys.len()
                                ))
                                .when(!self.launcher.hidden.is_empty(), |col| {
                                    col.child(
                                        Button::new("unhide-all")
                                            .label("Restore all hidden items")
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.launcher.hidden.clear();
                                                v.save_launcher(cx);
                                            })),
                                    )
                                })
                                .child("Quick Links:")
                                .children(self.launcher.quick_links.iter().enumerate().map(|(i, ql)| {
                                    div()
                                        .flex()
                                        .justify_between()
                                        .child(format!("[{}] {} -> {}", ql.keyword, ql.name, ql.target))
                                        .child(
                                            Button::new(("del-ql", i))
                                                .icon(IconName::Close)
                                                .ghost()
                                                .tooltip("Remove quick link")
                                                .accessibility_label(format!("Remove quick link {}", ql.name))
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    if i < v.launcher.quick_links.len() {
                                                        v.launcher.quick_links.remove(i);
                                                        v.save_launcher(cx);
                                                    }
                                                })),
                                        )
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(div().w(px(120.)).child(Input::new(&self.ql_name)))
                                        .child(div().w(px(90.)).child(Input::new(&self.ql_keyword)))
                                        .child(div().flex_1().child(Input::new(&self.ql_target)))
                                        .child(Button::new("add-ql").label("+ Add").on_click(
                                            cx.listener(|v, _, _, cx| {
                                                let name = v.ql_name.read(cx).value().trim().to_owned();
                                                let keyword = v.ql_keyword.read(cx).value().trim().to_owned();
                                                let target = v.ql_target.read(cx).value().trim().to_owned();
                                                if !name.is_empty() && !target.is_empty() {
                                                    v.launcher.quick_links.push(QuickLink {
                                                        id: uuid::Uuid::new_v4().to_string(),
                                                        name,
                                                        keyword,
                                                        kind: if target.starts_with("http") {
                                                            QuickLinkKind::Url
                                                        } else {
                                                            QuickLinkKind::Executable
                                                        },
                                                        target,
                                                        args: String::new(),
                                                    });
                                                    v.save_launcher(cx);
                                                }
                                            }),
                                        )),
                                )
                            })
                            .when(self.tab == Tab::WordsHotkeys, |body| {
                                let w_join = weak.clone();
                                let hk_cell = |label: &'static str, field: &Entity<InputState>| {
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(div().text_sm().child(label))
                                        .child(div().w(px(170.)).child(Input::new(field)))
                                };
                                let hk_pair = |a: (&'static str, &Entity<InputState>),
                                               b: (&'static str, &Entity<InputState>)| {
                                    div()
                                        .flex()
                                        .gap_3()
                                        .child(hk_cell(a.0, a.1))
                                        .child(hk_cell(b.0, b.1))
                                };
                                body.child("Global Hotkeys (e.g. Ctrl+Alt+Shift+L, Alt+Space):")
                                    .child(hk_pair(
                                        ("Launcher", &self.hk_launcher),
                                        ("Clipboard", &self.hk_clipboard),
                                    ))
                                    .child(hk_pair(
                                        ("Notes", &self.hk_notes),
                                        ("Words", &self.hk_words),
                                    ))
                                    .child(hk_pair(
                                        ("Screenshots", &self.hk_screenshots),
                                        ("Screenshot History", &self.hk_screenshot_history),
                                    ))
                                    .child(hk_pair(
                                        ("Super Panel", &self.hk_super_panel),
                                        ("Pause Gestures", &self.hk_gesture_pause),
                                    ))
                                    .child(div().w_1_2().child(hk_cell("Desktop Cards", &self.hk_desktop_cards)))
                                    .child(
                                        Button::new("apply-hotkeys")
                                            .label("Apply Hotkeys")
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                use crate::settings::HotkeySpec;
                                                let parse = |f: &Entity<InputState>, name: &str| {
                                                    let raw = f.read(cx).value().trim().to_owned();
                                                    HotkeySpec::parse(&raw).ok_or_else(|| {
                                                        format!("Invalid hotkey for {name}: {raw}")
                                                    })
                                                };
                                                let parsed = (|| -> Result<_, String> {
                                                    Ok(crate::settings::HotkeysConfig {
                                                        launcher: parse(&v.hk_launcher, "Launcher")?,
                                                        clipboard: parse(&v.hk_clipboard, "Clipboard")?,
                                                        notes: parse(&v.hk_notes, "Notes")?,
                                                        words: parse(&v.hk_words, "Words")?,
                                                        screenshots: parse(&v.hk_screenshots, "Screenshots")?,
                                                        screenshot_history: parse(&v.hk_screenshot_history, "Screenshot History")?,
                                                        super_panel: parse(&v.hk_super_panel, "Super Panel")?,
                                                        gesture_pause: parse(&v.hk_gesture_pause, "Pause Gestures")?,
                                                        desktop_cards: parse(&v.hk_desktop_cards, "Desktop Cards")?,
                                                    })
                                                })();
                                                match parsed {
                                                    Ok(cfg) => {
                                                        v.host.hotkeys = cfg;
                                                        v.save_host(cx);
                                                    }
                                                    Err(err) => {
                                                        v.status = Some(err);
                                                        cx.notify();
                                                    }
                                                }
                                            })),
                                    )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(Button::new("open-super-cfg").label("Super Panel Settings").on_click(|_, _, cx| super::super_settings_view::open(cx)))
                                        .child(Button::new("open-gesture-cfg").label("Gesture Editor").on_click(|_, _, cx| super::gesture_views::open_editor(cx)))
                                        .child(Button::new("open-fj-cfg").label("Folder Jump Settings").on_click(|_, _, cx| super::folder_jump_view::show_settings(cx)))
                                        .child(Button::new("open-ai-cfg").label("AI & Providers").on_click(|_, _, cx| super::open_ai_settings(cx)))
                                        .child(Button::new("open-cards-cfg").label("Desktop Cards Overview").on_click(|_, _, cx| super::desktop_cards_view::open_overview(cx))),
                                )
                                .child("Words Settings:")
                                .child(
                                    Checkbox::new("words-close-copy")
                                        .label("Close words panel after copying")
                                        .checked(self.host.words.close_after_copy)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.host.words.close_after_copy = *checked;
                                            v.save_host(cx);
                                        })),
                                )
                                .child(
                                    Checkbox::new("words-drag-punct")
                                        .label("Include punctuation when dragging words")
                                        .checked(self.host.words.drag_punctuation)
                                        .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                            v.host.words.drag_punctuation = *checked;
                                            v.save_host(cx);
                                        })),
                                )
                                .child(
                                    div().flex().items_center().justify_between().child("Join mode").child(
                                        Button::new("words-join-mode")
                                            .label(self.host.words.join.label())
                                            .dropdown_menu(move |menu, _, _| {
                                                WordsJoinMode::ALL.into_iter().fold(menu, |menu, mode| {
                                                    let w = w_join.clone();
                                                    menu.item(PopupMenuItem::new(mode.label()).on_click(
                                                        move |_, _, cx| {
                                                            let _ = w.update(cx, |v, cx| {
                                                                v.host.words.join = mode;
                                                                v.save_host(cx);
                                                            });
                                                        },
                                                    ))
                                                })
                                            }),
                                    ),
                                )
                            })
                            .when(self.tab == Tab::CloudSync, |body| {
                                body.child(match &self.sync_creds {
                                    Some(c) => format!(
                                        "Paired: {} on {} (space: {}, key: {})",
                                        c.device_name, c.server_url, c.space, c.key_id
                                    ),
                                    None => "Not paired with a sync server".to_owned(),
                                })
                                .child(Input::new(&self.sync_server))
                                .child(Input::new(&self.sync_device))
                                .child(Input::new(&self.sync_code))
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            Button::new("sync-pair")
                                                .label("Pair Device")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(|v, _, window, cx| v.pair_sync(window, cx))),
                                        )
                                        .child(
                                            Button::new("sync-now")
                                                .label("Sync Now")
                                                .disabled(self.busy || self.sync_creds.is_none())
                                                .on_click(cx.listener(|v, _, window, cx| v.run_sync(window, cx))),
                                        )
                                        .when(self.sync_creds.is_some(), |row| {
                                            row.child(
                                                Button::new("sync-revoke")
                                                    .label("Revoke Device")
                                                    .ghost()
                                                    .disabled(self.busy)
                                                    .on_click(cx.listener(|v, _, window, cx| {
                                                        if let Some(creds) = v.sync_creds.clone() {
                                                            v.busy = true;
                                                            cx.notify();
                                                            let job = cx.background_spawn(async move {
                                                                let dir = clipboard::data_directory()?;
                                                                sync::revoke_current_device(&dir, &creds).await
                                                            });
                                                            cx.spawn_in(window, async move |view, cx| {
                                                                let res = job.await;
                                                                let _ = view.update(cx, |this, cx| {
                                                                    this.busy = false;
                                                                    match res {
                                                                        Ok(remote_error) => {
                                                                            this.sync_creds = None;
                                                                            this.status = Some(match remote_error {
                                                                                Some(error) => format!("Device unpaired locally. Server revocation failed ({error}). Revoke the device in own."),
                                                                                None => "Device revoked".to_owned(),
                                                                            });
                                                                        }
                                                                        Err(e) => this.status = Some(e.to_string()),
                                                                    }
                                                                    cx.notify();
                                                                });
                                                            }).detach();
                                                        }
                                                    })),
                                            )
                                        }),
                                )
                            })
                            .when(self.tab == Tab::DataBackup, |body| {
                                let data_path = clipboard::data_directory()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|_| "unknown".to_owned());
                                body.child(format!("Data directory: {data_path}"))
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(div().flex_1().child(Input::new(&self.large_files_input)))
                                            .child(Button::new("save-large-dir").label("Set Large Files Dir").on_click(
                                                cx.listener(|v, _, _, cx| {
                                                    let raw = v.large_files_input.read(cx).value().trim().to_owned();
                                                    if raw.is_empty() {
                                                        v.host.large_files_directory = None;
                                                        v.save_host(cx);
                                                    } else {
                                                        let p = PathBuf::from(raw);
                                                        match HostSettings::validate_large_files_dir(&p) {
                                                            Ok(()) => {
                                                                v.host.large_files_directory = Some(p);
                                                                v.save_host(cx);
                                                            }
                                                            Err(e) => {
                                                                v.status = Some(e.to_string());
                                                                cx.notify();
                                                            }
                                                        }
                                                    }
                                                }),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(Checkbox::new("bk-settings").label("Settings").checked(self.backup_scope.settings).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.settings = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-launcher").label("Launcher").checked(self.backup_scope.launcher).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.launcher = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-clip").label("Clipboard").checked(self.backup_scope.clipboard).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.clipboard = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-notes").label("Notes").checked(self.backup_scope.notes).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.notes = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-ocr").label("Screenshots/OCR").checked(self.backup_scope.screenshots_ocr).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.screenshots_ocr = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-gestures").label("Gestures").checked(self.backup_scope.gestures).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.gestures = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-ai").label("AI Configuration").checked(self.backup_scope.ai_config).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.ai_config = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-cards").label("Desktop Cards").checked(self.backup_scope.desktop_cards).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.desktop_cards = *c; cx.notify(); })))
                                            .child(Checkbox::new("bk-plugins").label("Plugins").checked(self.backup_scope.plugins).on_click(cx.listener(|v, c: &bool, _, cx| { v.backup_scope.plugins = *c; cx.notify(); }))),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(Button::new("bk-export").label("Export Backup").disabled(self.busy).on_click(cx.listener(|v, _, window, cx| v.export_backup(window, cx))))
                                            .child(Button::new("bk-import").label("Restore Backup").disabled(self.busy).on_click(cx.listener(|v, _, window, cx| v.import_backup(window, cx))))
                                            .child(Button::new("open-crash-log").label("Crash Diagnostics").ghost().on_click(cx.listener(|v, _, _, cx| {
                                                if let Ok(dir) = clipboard::data_directory() {
                                                    let log = platform::host::crash_log_path(&dir);
                                                    if log.exists() {
                                                        let _ = platform::host::reveal_in_explorer(&log);
                                                    } else {
                                                        v.status = Some("No crash logs recorded".to_owned());
                                                        cx.notify();
                                                    }
                                                }
                                            }))),
                                    )
                            })
                            .when(self.tab == Tab::UpdatesAbout, |body| {
                                body.child(format!("spark233 v{} (GPUI Kit 0.12.0 · GPL-3.0 + Apache-2.0)", updates::CURRENT_VERSION))
                                    .child(Input::new(&self.mirror_input))
                                    .child(
                                        Checkbox::new("upd-auto")
                                            .label("Check for updates automatically")
                                            .checked(self.host.update.auto_update)
                                            .on_click(cx.listener(|v, c: &bool, _, cx| {
                                                v.host.update.auto_update = *c;
                                                v.save_host(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("upd-check")
                                            .label("Check for Updates")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|v, _, window, cx| v.check_updates(window, cx))),
                                    )
                                    .when_some(self.update_info.clone(), |col, info| {
                                        let url = info.html_url.clone();
                                        let can_install = info.asset_url.is_some()
                                            && info.checksums_url.is_some();
                                        let install_info = info.clone();
                                        col.child(format!("Version {}: {}", info.version, info.notes))
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap_2()
                                                    .when(can_install, |row| {
                                                        row.child(
                                                            Button::new("upd-install")
                                                                .label("Download, Verify & Install")
                                                                .disabled(self.busy)
                                                                .on_click(cx.listener(
                                                                    move |v, _, window, cx| {
                                                                        let info = install_info.clone();
                                                                        v.busy = true;
                                                                        v.status = Some(
                                                                            "Downloading and verifying SHA-256..."
                                                                                .to_owned(),
                                                                        );
                                                                        cx.notify();
                                                                        let job = cx.background_spawn(
                                                                            async move {
                                                                                let dir = clipboard::data_directory()?;
                                                                                let staged = updates::download_and_stage_update(&info, &dir).await?;
                                                                                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((staged, dir))
                                                                            },
                                                                        );
                                                                        cx.spawn_in(
                                                                            window,
                                                                            async move |view, cx| {
                                                                                let res = job.await;
                                                                                let _ = view.update(cx, |this, cx| {
                                                                                    this.busy = false;
                                                                                    match res {
                                                                                        Ok((staged, dir)) => {
                                                                                            this.status = Some("Update staged; restarting...".to_owned());
                                                                                            if let Err(error) = super::request_update_install(staged, dir, cx) {
                                                                                                this.status = Some(error);
                                                                                                cx.notify();
                                                                                            }
                                                                                        }
                                                                                        Err(e) => {
                                                                                            this.status = Some(e.to_string());
                                                                                            cx.notify();
                                                                                        }
                                                                                    }
                                                                                });
                                                                            },
                                                                        )
                                                                        .detach();
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .child(
                                                        Button::new("upd-open")
                                                            .label("Open Release Page")
                                                            .on_click(move |_, _, _| {
                                                                let _ = platform::host::open_target(
                                                                    &url, None, false,
                                                                );
                                                            }),
                                                    ),
                                            )
                                    })
                            }),
                    ),
            )
            .when_some(self.status.clone(), |pane, msg| {
                pane.child(
                    div()
                        .id("settings-status")
                        .role(Role::Status)
                        .aria_label(msg.clone())
                        .text_sm()
                        .child(msg),
                )
            })
            .when(!self.stopping_plugins.is_empty(), |pane| {
                pane.child(div().flex().flex_wrap().gap_2().children(self.plugins.iter().filter_map(|plugin| {
                    let session = self.stopping_plugins.get(&plugin.manifest.id)?.clone()?;
                    let id = plugin.manifest.id.clone();
                    let label = if self.stopping_plugins.len() == 1 {
                        "Force stop".to_owned()
                    } else {
                        format!("Force stop {}", plugin.manifest.name)
                    };
                    Some(Button::new(SharedString::from(format!("force-stop-plugin-{id}")))
                        .label(label)
                        .on_click(cx.listener(move |_, _, window, cx| {
                            let (session, id) = (session.clone(), id.clone());
                            cx.spawn_in(window, async move |view, cx| {
                                if let Err(error) = session.stop().await {
                                    let _ = view.update(cx, |view, cx| {
                                        if view.stopping_plugins.contains_key(&id) {
                                            view.status = Some(error);
                                            cx.notify();
                                        }
                                    });
                                }
                            }).detach();
                        })))
                })))
            })
            .when(self.quit_completion.is_some(), |pane| {
                pane.child(Button::new("cancel-plugin-quit").label("Cancel quit").on_click(cx.listener(|view, _, window, cx| {
                    view.quit_completion = None;
                    view.quit_cancelled = true;
                    super::cancel_pending_install(cx);
                    if let Some(queue) = &mut view.reload_queue { queue.clear(); }
                    view.status = Some("Quit cancelled; waiting for the current plugin. You can force it to stop.".into());
                    if view.stopping_plugins.is_empty() { view.reload_next(window, cx); }
                    cx.notify();
                })))
            })
    }
}
