use super::*;

pub(crate) fn open_ai_settings(cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(AiWindow(handle, view)) = cx.try_global::<AiWindow>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| view.reload(window, cx));
                })
                .is_ok()
            {
                return;
            }
        }
        let options = WindowOptions {
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            titlebar: None,
            show: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(620.), px(560.)),
                cx,
            ))),
            window_min_size: Some(size(px(480.), px(420.))),
            window_background: WindowBackgroundAppearance::MicaBackdrop,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title(crate::i18n::tr("AI 服务商", "AI Providers"));
            cx.new(|cx| AiPanel::new(window, cx))
        }) {
            Ok((handle, view)) => {
                cx.set_global(AiWindow(handle, view.downgrade()));
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(super) type LauncherHandoff = (
    AnyWindowHandle,
    Option<windows_sys::Win32::Foundation::HWND>,
);

pub(crate) fn open_translation(text: Option<String>, cx: &mut App) {
    show_translation(text, None, cx);
}

pub(crate) fn continue_launcher_translation(text: String, launcher: &Window, cx: &mut App) {
    show_translation(
        Some(text),
        Some((launcher.window_handle(), WindowHost::previous(launcher, cx))),
        cx,
    );
}

fn show_translation(text: Option<String>, launcher: Option<LauncherHandoff>, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(TranslationWindow(handle, view)) = cx.try_global::<TranslationWindow>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| view.show(text.clone(), window, cx));
                })
                .is_ok()
            {
                WindowHost::finish_launcher_handoff(launcher, handle, cx);
                return;
            }
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(760.), px(460.)),
                cx,
            ))),
            window_min_size: Some(size(px(560.), px(340.))),
            titlebar: None,
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            show: true,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title(crate::i18n::tr("翻译", "Translate"));
            cx.new(|cx| {
                let mut view = TranslationPanel::new(window, cx);
                view.show(text, window, cx);
                view
            })
        }) {
            Ok((handle, view)) => {
                cx.set_global(TranslationWindow(handle, view.downgrade()));
                WindowHost::finish_launcher_handoff(launcher, handle, cx);
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(crate) fn open_dictionary(text: Option<String>, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(DictionaryWindow(handle, view)) = cx.try_global::<DictionaryWindow>() {
            let (handle, view) = (*handle, view.clone());
            if handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| view.show(text.clone(), window, cx));
                })
                .is_ok()
            {
                return;
            }
        }
        let options = WindowOptions {
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            titlebar: None,
            show: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(655.), px(390.)),
                cx,
            ))),
            window_min_size: Some(size(px(480.), px(300.))),
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title(crate::i18n::tr("离线词典", "Offline Dictionary"));
            cx.new(|cx| {
                let mut view = DictionaryPanel::new(window, cx);
                view.show(text, window, cx);
                view
            })
        }) {
            Ok((handle, view)) => cx.set_global(DictionaryWindow(handle, view.downgrade())),
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(crate) fn show_files_error(window: &mut Window, cx: &mut App) {
    WindowHost::show(window, cx);
}

pub(crate) fn open_file_search(query: String, launcher: &Window, cx: &mut App) {
    WindowHost::hide(launcher, cx, true);
    show_file_search(query, None, cx);
}

pub(super) fn show_file_search(
    query: String,
    dialog: Option<crate::file_panel::DialogTarget>,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        let existing = cx
            .try_global::<FileSearchWindow>()
            .map(|entry| (entry.0, entry.1.clone()));
        if let Some((handle, view)) = existing
            && handle
                .update(cx, |_, window, cx| {
                    WindowHost::show(window, cx);
                    let _ = view.update(cx, |view, cx| {
                        view.search(&query, dialog.clone(), window, cx)
                    });
                })
                .is_ok()
        {
            return;
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(880.), px(580.)),
                cx,
            ))),
            window_min_size: Some(size(px(640.), px(420.))),
            titlebar: None,
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            show: false,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title(crate::i18n::tr("文件搜索", "File Search"));
            cx.new(|cx| {
                let mut view = FilePanel::new(window, cx);
                view.search(&query, dialog, window, cx);
                view
            })
        }) {
            Ok((handle, view)) => {
                cx.set_global(FileSearchWindow(handle, view.downgrade()));
                let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
            }
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

pub(crate) fn show_words_window(window: &mut Window, cx: &mut App) {
    WindowHost::show(window, cx);
}

pub(crate) fn words_from_history(text: String, window: &Window, cx: &mut App) {
    dismiss(window, cx, true);
    cx.defer(move |cx| {
        if let Ok((handle, view)) = ensure_words_window(cx) {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.load(WordsSource::History(text), window, cx)
                });
            });
        }
    });
}

pub(super) fn ensure_words_window(
    cx: &mut App,
) -> Result<(AnyWindowHandle, WeakEntity<WordsPanel>), String> {
    if let Some(WordsWindow(handle, view)) = cx.try_global::<WordsWindow>() {
        return Ok((*handle, view.clone()));
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(610.), px(380.)),
            cx,
        ))),
        window_min_size: Some(size(px(460.), px(280.))),
        titlebar: None,
        kind: WindowKind::Normal,
        is_resizable: true,
        is_minimizable: true,
        show: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Activate, cx, |window, cx| {
        window.set_window_title(crate::i18n::tr("分词", "Words"));
        window.on_window_should_close(cx, |window, cx| {
            dismiss(window, cx, true);
            false
        });
        cx.new(WordsPanel::new)
    })?;
    let weak = view.downgrade();
    cx.set_global(WordsWindow(handle, weak.clone()));
    Ok((handle, weak))
}
